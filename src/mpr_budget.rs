//! Budget policy for one or a linked pair of MPR volume builds.
//!
//! Pure checked arithmetic over controlled CPU allocations: compact HU data,
//! metadata, read/ZIP/decode workspace, visible planes, temporary replacement
//! planes and session reservations. No worker, reader, cache or publication
//! lives here; `mpr_load.rs` owns the background job and `memory.rs` owns the
//! platform snapshot and the OS/UI reserve.

use crate::dicom;
use crate::hu_store::{metadata_bytes as hu_metadata_bytes, HuFormat};
use crate::memory::{plan_pair_budget, plane_storage_bytes, PairBudgetInputs, PairBudgetPlan};
use crate::mpr::{MprError, PlaneKind, SampledGeometry, VolumeGeometry, MPR_MAX_PLANE_PIXELS};
use crate::mpr_load::MprLoadError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BudgetStage {
    /// Lower-bound check before any frame is read.
    Planning,
    PlaneUpdate,
    /// Check before reading the next frame buffer.
    BeforeRead {
        slice: usize,
        slices: usize,
    },
    /// Check before allocating compact storage for the next frame.
    Allocation {
        slice: usize,
        slices: usize,
    },
}

/// Checked memory and plane plan calculated before any allocation or read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VolumePlan {
    pub voxels: usize,
    pub frame_pixels: usize,
    /// Lower bound for compact HU data (i16) plus per-slice metadata.
    pub min_volume_bytes: usize,
    /// Per-slice metadata reserved up front for the whole volume.
    pub metadata_bytes: usize,
    /// Sum of all three visible plane HU buffers (`f64`) plus one-bit
    /// coverage masks (triptych worst case).
    pub plane_bytes: usize,
    /// One extra replacement plane while a panel is synchronized, including
    /// its coverage mask.
    pub replacement_bytes: usize,
    /// `plane_bytes + replacement_bytes`.
    pub plane_peak_bytes: usize,
    /// Temporary source/decoded frame workspace for one frame.
    pub temporary_bytes: usize,
    /// Lower bound for controlled peak allocation before reading any frame.
    pub min_peak_bytes: usize,
    /// Pixels in axial, sagittal and coronal planes.
    pub plane_pixels: [usize; 3],
}

/// Validate dimensions, plane sizes, checked arithmetic and the named budget.
/// `dicom::MAX_FILE_BYTES` bounds the temporary source/ZIP buffer of one frame;
/// `frame_bytes` bounds the decoded slice. Visible planes and one replacement
/// plane are included as controlled CPU allocations; process RSS and GPU
/// textures are not. The estimate is a lower bound: actual compact storage is
/// checked per frame during build. Nothing is allocated here.
pub fn plan_volume(
    geometry: &VolumeGeometry,
    budget_bytes: usize,
) -> Result<VolumePlan, MprLoadError> {
    let dimensions = geometry.dimensions;
    let mut plane_pixels = [0usize; 3];
    for (slot, kind) in [PlaneKind::Axial, PlaneKind::Sagittal, PlaneKind::Coronal]
        .into_iter()
        .enumerate()
    {
        let plane = geometry
            .plane_geometry(kind, 0)
            .ok_or(MprLoadError::Geometry(MprError::OutOfRange))?;
        let pixels = plane
            .columns
            .checked_mul(plane.rows)
            .ok_or(MprLoadError::Overflow)?;
        plane_pixels[slot] = pixels;
    }
    plan_with_plane_pixels(dimensions, plane_pixels, budget_bytes)
}

/// Plan a shifted or variable-step stack. Source storage keeps the original
/// frame dimensions; reconstructed sagittal/coronal plane sizes come from the
/// physical bounds and native steps of N11i, never from a resolution cap.
pub fn plan_sampled_volume(
    sampled: &SampledGeometry,
    budget_bytes: usize,
) -> Result<VolumePlan, MprLoadError> {
    let dimensions = sampled.source_dimensions();
    let mut plane_pixels = [0usize; 3];
    for (slot, kind) in [PlaneKind::Axial, PlaneKind::Sagittal, PlaneKind::Coronal]
        .into_iter()
        .enumerate()
    {
        let plane = sampled
            .plane_geometry(kind, 0)
            .ok_or(MprLoadError::Geometry(MprError::OutOfRange))?;
        let pixels = plane
            .columns
            .checked_mul(plane.rows)
            .ok_or(MprLoadError::Overflow)?;
        plane_pixels[slot] = pixels;
    }
    plan_with_plane_pixels(dimensions, plane_pixels, budget_bytes)
}

fn plan_with_plane_pixels(
    dimensions: [usize; 3],
    plane_pixels: [usize; 3],
    budget_bytes: usize,
) -> Result<VolumePlan, MprLoadError> {
    let [columns, rows, slices] = dimensions;
    if columns == 0 || rows == 0 || slices == 0 {
        return Err(MprLoadError::Geometry(MprError::IncompatibleGeometry));
    }
    let frame_pixels = columns.checked_mul(rows).ok_or(MprLoadError::Overflow)?;
    let voxels = frame_pixels
        .checked_mul(slices)
        .ok_or(MprLoadError::Overflow)?;
    let frame_bytes = frame_pixels
        .checked_mul(std::mem::size_of::<f64>())
        .ok_or(MprLoadError::Overflow)?;
    let min_data_bytes = voxels
        .checked_mul(HuFormat::I16.bytes_per_value())
        .ok_or(MprLoadError::Overflow)?;
    let metadata_bytes = hu_metadata_bytes(slices).ok_or(MprLoadError::Overflow)?;
    let min_volume_bytes = min_data_bytes
        .checked_add(metadata_bytes)
        .ok_or(MprLoadError::Overflow)?;
    let source_buffer =
        usize::try_from(dicom::MAX_FILE_BYTES).map_err(|_| MprLoadError::Overflow)?;
    let temporary_bytes = frame_bytes
        .checked_add(source_buffer)
        .ok_or(MprLoadError::Overflow)?;
    if plane_pixels
        .iter()
        .any(|&pixels| pixels == 0 || pixels > MPR_MAX_PLANE_PIXELS)
    {
        return Err(MprLoadError::PlaneTooLarge);
    }
    let max_plane_pixels = plane_pixels.iter().copied().max().unwrap_or(0);
    let plane_bytes = plane_pixels.iter().try_fold(0usize, |sum, &pixels| {
        plane_storage_bytes(pixels)
            .and_then(|bytes| sum.checked_add(bytes))
            .ok_or(MprLoadError::Overflow)
    })?;
    let replacement_bytes = plane_storage_bytes(max_plane_pixels).ok_or(MprLoadError::Overflow)?;
    let plane_peak_bytes = plane_bytes
        .checked_add(replacement_bytes)
        .ok_or(MprLoadError::Overflow)?;
    let peak_working_bytes = temporary_bytes.max(plane_peak_bytes);
    let min_peak_bytes = min_volume_bytes
        .checked_add(peak_working_bytes)
        .ok_or(MprLoadError::Overflow)?;
    if min_peak_bytes > budget_bytes {
        return Err(MprLoadError::BudgetExceeded {
            stage: BudgetStage::Planning,
            required_bytes: min_peak_bytes,
            budget_bytes,
        });
    }
    Ok(VolumePlan {
        voxels,
        frame_pixels,
        min_volume_bytes,
        metadata_bytes,
        plane_bytes,
        replacement_bytes,
        plane_peak_bytes,
        temporary_bytes,
        min_peak_bytes,
        plane_pixels,
    })
}

/// Why a linked pair budget plan was refused before any read or allocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairBudgetFailure {
    Overflow {
        side: usize,
    },
    BudgetExceeded {
        side: usize,
        required_bytes: usize,
        budget_bytes: usize,
    },
}

impl PairBudgetFailure {
    /// Index of the date the caller should name in the error.
    pub fn side(self) -> usize {
        match self {
            Self::Overflow { side } | Self::BudgetExceeded { side, .. } => side,
        }
    }

    pub fn error(self) -> MprLoadError {
        match self {
            Self::Overflow { .. } => MprLoadError::Overflow,
            Self::BudgetExceeded {
                required_bytes,
                budget_bytes,
                ..
            } => MprLoadError::BudgetExceeded {
                stage: BudgetStage::Planning,
                required_bytes,
                budget_bytes,
            },
        }
    }
}

/// Check the shared pair budget and choose the date named by a refusal.
/// The caller has already prepared both plans without applying a budget.
pub fn evaluate_pair_budget(
    inputs: &PairBudgetInputs,
) -> Result<PairBudgetPlan, PairBudgetFailure> {
    let Some(plan) = plan_pair_budget(inputs) else {
        return Err(PairBudgetFailure::Overflow { side: 1 });
    };
    if plan.fits(plan.volume_bytes) {
        return Ok(plan);
    }
    let Some(required_first) = plan.required_for([plan.volume_bytes[0], 0]) else {
        return Err(PairBudgetFailure::Overflow { side: 0 });
    };
    let first_fits = plan
        .occupied_bytes
        .checked_add(required_first)
        .is_some_and(|peak| peak <= plan.budget_bytes);
    let (side, required_bytes) = if first_fits {
        (1, plan.required_bytes)
    } else {
        (0, required_first)
    };
    Err(PairBudgetFailure::BudgetExceeded {
        side,
        required_bytes,
        budget_bytes: plan.available_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn n17g3_volume_plan_checks_lower_bound_and_refuses_at_the_boundary() {
        let dimensions = [4, 3, 2];
        let plane_pixels = [12, 8, 6];
        let plan = plan_with_plane_pixels(dimensions, plane_pixels, usize::MAX).unwrap();
        assert_eq!(plan.frame_pixels, 12);
        assert_eq!(plan.voxels, 24);
        let metadata = hu_metadata_bytes(2).unwrap();
        assert_eq!(plan.metadata_bytes, metadata);
        assert_eq!(plan.min_volume_bytes, 24 * 2 + metadata);
        let frame_bytes = 12 * std::mem::size_of::<f64>();
        let source = usize::try_from(dicom::MAX_FILE_BYTES).unwrap();
        assert_eq!(plan.temporary_bytes, frame_bytes + source);
        let plane_bytes = plane_pixels
            .iter()
            .map(|&pixels| plane_storage_bytes(pixels).unwrap())
            .sum::<usize>();
        assert_eq!(plan.plane_bytes, plane_bytes);
        assert_eq!(plan.replacement_bytes, plane_storage_bytes(12).unwrap());
        assert_eq!(
            plan.min_peak_bytes,
            plan.min_volume_bytes + plan.temporary_bytes.max(plan.plane_peak_bytes)
        );
        match plan_with_plane_pixels(dimensions, plane_pixels, plan.min_peak_bytes - 1).unwrap_err()
        {
            MprLoadError::BudgetExceeded {
                stage: BudgetStage::Planning,
                required_bytes,
                budget_bytes,
            } => {
                assert_eq!(required_bytes, plan.min_peak_bytes);
                assert_eq!(budget_bytes, plan.min_peak_bytes - 1);
            }
            other => panic!("unexpected error: {other:?}"),
        }
        assert!(plan_with_plane_pixels(dimensions, plane_pixels, plan.min_peak_bytes).is_ok());
    }

    #[test]
    fn n17g3_volume_plan_rejects_zero_dimensions_bad_plane_and_overflow() {
        assert!(matches!(
            plan_with_plane_pixels([0, 3, 2], [1, 1, 1], usize::MAX),
            Err(MprLoadError::Geometry(MprError::IncompatibleGeometry))
        ));
        assert!(matches!(
            plan_with_plane_pixels([2, 2, 1], [MPR_MAX_PLANE_PIXELS + 1, 1, 1], usize::MAX),
            Err(MprLoadError::PlaneTooLarge)
        ));
        assert!(matches!(
            plan_with_plane_pixels([usize::MAX, 2, 1], [1, 1, 1], usize::MAX),
            Err(MprLoadError::Overflow)
        ));
    }

    #[test]
    fn n17g3_pair_budget_names_the_failing_side_before_any_read() {
        let inputs = PairBudgetInputs {
            budget_bytes: 10_000,
            occupied_bytes: 1_000,
            volume_bytes: [2_000, 3_000],
            temporary_bytes: [500, 400],
            plane_pixels: [[16, 12, 8], [16, 12, 8]],
            retained_panel_bytes: 0,
        };
        let plan = evaluate_pair_budget(&inputs).unwrap();
        assert_eq!(plan.occupied_bytes, 1_000);
        assert_eq!(plan.volume_bytes, [2_000, 3_000]);
        let first = plan.required_for([2_000, 0]).unwrap();
        let first_budget = 1_000 + first + 1;
        let mut limited = inputs;
        limited.budget_bytes = first_budget;
        match evaluate_pair_budget(&limited).unwrap_err() {
            PairBudgetFailure::BudgetExceeded {
                side,
                required_bytes,
                budget_bytes,
            } => {
                assert_eq!(side, 1);
                assert_eq!(required_bytes, plan.required_bytes);
                assert_eq!(budget_bytes, first_budget - 1_000);
            }
            other => panic!("unexpected refusal: {other:?}"),
        }
        let mut too_small_for_first = inputs;
        too_small_for_first.budget_bytes = 1_000 + first - 1;
        match evaluate_pair_budget(&too_small_for_first).unwrap_err() {
            PairBudgetFailure::BudgetExceeded {
                side,
                required_bytes,
                budget_bytes,
            } => {
                assert_eq!(side, 0);
                assert_eq!(required_bytes, first);
                assert_eq!(budget_bytes, first - 1);
            }
            other => panic!("unexpected refusal: {other:?}"),
        }
        let mut overflow = inputs;
        overflow.volume_bytes = [usize::MAX, 1];
        assert_eq!(
            evaluate_pair_budget(&overflow).unwrap_err(),
            PairBudgetFailure::Overflow { side: 1 }
        );
    }
}
