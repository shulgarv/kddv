//! Adapter between linked slice targets, physical cameras and W/C choices.
//!
//! The controller works in stack-local millimetres. This module maps its
//! in-plane target to the physical image coordinates of each participant's
//! actual source frame (IPP/IOP, slice origin and unequal pixel spacing) and
//! produces cameras with one common absolute screen scale in logical points
//! per millimetre. It contains no egui, images or threads.

use crate::camera::{Camera, MAX_POINTS_PER_MM, MIN_POINTS_PER_MM};
use crate::measure;
use crate::slice_geometry::SlicePlane;
use crate::sync::{SyncController, SyncError, SyncMember};

/// Shared physical screen scale of one linked group: logical points per mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SyncView {
    points_per_mm: f64,
}

impl SyncView {
    /// Validate and clamp a physical scale to the common linked bounds.
    pub fn new(points_per_mm: f64) -> Result<Self, SyncError> {
        if !points_per_mm.is_finite() || points_per_mm <= 0.0 {
            return Err(SyncError::NonFinite);
        }
        Ok(Self {
            points_per_mm: points_per_mm.clamp(MIN_POINTS_PER_MM, MAX_POINTS_PER_MM),
        })
    }

    /// Fit-one-image scale of a reference viewport, clamped to group bounds.
    pub fn fit(
        viewport_width: f64,
        viewport_height: f64,
        image_width: f64,
        image_height: f64,
    ) -> Option<Self> {
        let fit = Camera::fit_scale(viewport_width, viewport_height, image_width, image_height)?;
        Self::new(fit).ok()
    }

    pub fn points_per_mm(self) -> f64 {
        self.points_per_mm
    }

    /// Scale by a positive zoom factor, clamped to the common bounds.
    pub fn scaled_by(self, factor: f64) -> Result<Self, SyncError> {
        if !factor.is_finite() || factor <= 0.0 {
            return Err(SyncError::NonFinite);
        }
        let scaled = self.points_per_mm * factor;
        if scaled.is_nan() {
            return Err(SyncError::NonFinite);
        }
        Ok(Self {
            points_per_mm: scaled.clamp(MIN_POINTS_PER_MM, MAX_POINTS_PER_MM),
        })
    }
}

/// Snapshot of the common view at the start of one camera gesture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SyncBaseline {
    pub view: SyncView,
    pub offset_mm: [f64; 3],
}

impl SyncBaseline {
    pub fn capture(controller: &SyncController, view: SyncView) -> Self {
        Self {
            view,
            offset_mm: controller.common_offset_mm(),
        }
    }
}

fn finite2(value: [f64; 2]) -> bool {
    value[0].is_finite() && value[1].is_finite()
}

fn finite3(value: [f64; 3]) -> bool {
    value.iter().all(|component| component.is_finite())
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn plane(member: &SyncMember, frame_index: usize) -> Option<&SlicePlane> {
    member.stack().frames.get(frame_index)
}

/// Physical image size of one actual frame: columns*column spacing by
/// rows*row spacing.
pub fn image_size(member: &SyncMember, frame_index: usize) -> Option<[f64; 2]> {
    let plane = plane(member, frame_index)?;
    let spacing = plane.pixel_spacing;
    if !spacing
        .iter()
        .all(|value| value.is_finite() && *value > 0.0)
        || plane.columns == 0
        || plane.rows == 0
    {
        return None;
    }
    let size = [
        plane.columns as f64 * spacing[1],
        plane.rows as f64 * spacing[0],
    ];
    (size[0].is_finite() && size[1].is_finite() && size[0] > 0.0 && size[1] > 0.0).then_some(size)
}

/// Map stack-local in-plane millimetres to camera image coordinates of one
/// actual source frame. The target lies on the frame's infinite plane; the
/// frame's own IPP/orientation and spacing set its pixel position there.
pub fn local_mm_to_image_physical(
    member: &SyncMember,
    frame_index: usize,
    local_mm: [f64; 2],
) -> Option<[f64; 2]> {
    if !finite2(local_mm) {
        return None;
    }
    let plane = plane(member, frame_index)?;
    let stack = member.stack();
    let depth = plane.depth_mm;
    let mut patient = [0.0; 3];
    for axis in 0..3 {
        patient[axis] = stack.origin[axis]
            + stack.axis_column[axis] * local_mm[0]
            + stack.axis_row[axis] * local_mm[1]
            + stack.normal[axis] * depth;
    }
    if !finite3(patient) {
        return None;
    }
    let pixel = plane.patient_to_pixel(patient)?;
    if !finite2(pixel) {
        return None;
    }
    let physical = measure::pixel_to_physical(pixel, plane.pixel_spacing);
    finite2(physical).then_some(physical)
}

/// Map a camera image point of one actual source frame back to stack-local
/// in-plane millimetres.
pub fn image_physical_to_local_mm(
    member: &SyncMember,
    frame_index: usize,
    physical: [f64; 2],
) -> Option<[f64; 2]> {
    if !finite2(physical) {
        return None;
    }
    let plane = plane(member, frame_index)?;
    let pixel = measure::physical_to_pixel(physical, plane.pixel_spacing);
    if !finite2(pixel) {
        return None;
    }
    let patient = plane.pixel_to_patient(pixel[0], pixel[1])?;
    let delta = sub(patient, member.stack().origin);
    let local = [
        dot(delta, member.stack().axis_column),
        dot(delta, member.stack().axis_row),
    ];
    finite2(local).then_some(local)
}

/// Camera for one participant showing `frame_index` with the group scale and
/// its exact local in-plane target at the viewport centre.
pub fn camera_for_target(
    member: &SyncMember,
    frame_index: usize,
    target_local_mm: [f64; 2],
    view: SyncView,
) -> Option<Camera> {
    let center = local_mm_to_image_physical(member, frame_index, target_local_mm)?;
    let size = image_size(member, frame_index)?;
    Camera::physical(center, view.points_per_mm(), size[0], size[1])
}

/// Fit scale of one member frame in a viewport, clamped to group bounds.
pub fn fit_view(
    member: &SyncMember,
    frame_index: usize,
    viewport_width: f64,
    viewport_height: f64,
) -> Option<SyncView> {
    let size = image_size(member, frame_index)?;
    SyncView::fit(viewport_width, viewport_height, size[0], size[1])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::series::{Catalog, FrameRef, Series};
    use crate::slice_geometry::SliceStack;
    use crate::sync::SyncDirection;
    use crate::workspace::PlaceId;
    use std::path::PathBuf;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() <= 1e-9
    }

    fn close2(a: [f64; 2], b: [f64; 2]) -> bool {
        close(a[0], b[0]) && close(a[1], b[1])
    }

    fn series(
        name: &str,
        spacing: [f64; 2],
        columns: usize,
        rows: usize,
        shift: [f64; 2],
    ) -> Series {
        let frames = (0..4)
            .map(|slice| {
                let depth = slice as f64;
                let position = [shift[0] * depth, shift[1] * depth, depth];
                let path = PathBuf::from(format!("{name}-{slice}.dcm"));
                FrameRef {
                    path: path.clone(),
                    source: crate::source::FrameSource::File(path),
                    sop_instance_uid: format!("{name}.{slice}"),
                    instance_number: Some(slice as i64 + 1),
                    projection_mm: depth,
                    position,
                    orientation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
                    pixel_spacing: spacing,
                    rows,
                    columns,
                }
            })
            .collect();
        Series {
            study_instance_uid: "study".into(),
            series_instance_uid: name.into(),
            frames,
            ..Series::default()
        }
    }

    #[test]
    fn n15e_shifted_slice_origins_and_unequal_pixels_map_the_common_target() {
        let catalog = Catalog {
            series: vec![
                series("base", [1.0, 1.0], 8, 8, [0.0, 0.0]),
                series("shift", [1.5, 0.8], 20, 20, [0.5, -0.25]),
            ],
            skipped: 0,
            sources_total: 1,
            sources_failed: 0,
        };
        let base_stack = SliceStack::from_series(&catalog.series[0]).expect("base stack");
        let shift_stack = SliceStack::from_series(&catalog.series[1]).expect("shift stack");
        // Same patient landmark (2, 3, 1) fps in both series; the second
        // series has fractional pixel coordinates and unequal spacing.
        let base = SyncMember::new(PlaceId::ONE, base_stack, 1, [2.0, 3.0]).expect("base member");
        let shift = SyncMember::new(PlaceId::TWO, shift_stack, 1, [1.875, 3.25 / 1.5])
            .expect("shift member");
        let mut controller =
            SyncController::new(PlaceId::ONE, vec![base, shift]).expect("controller");
        assert!(matches!(
            controller.step(SyncDirection::Next).expect("step"),
            crate::sync::StepOutcome::Moved { .. }
        ));
        let plan = controller.plan().expect("plan");
        let member = controller.member(PlaceId::TWO).expect("member");
        let target = plan.target(PlaceId::TWO).expect("target");
        assert!(close(target.target_mm[2], 2.0));

        let local = [target.target_mm[0], target.target_mm[1]];
        let physical = local_mm_to_image_physical(member, 2, local).expect("physical");
        // Frame 2 IPP=(1, -0.5, 2); target patient (2, 3, 2) maps to
        // pixel (1.25, 2.333...) => physical ((1.25+0.5)*0.8, (2.333+0.5)*1.5).
        assert!(close2(physical, [1.4, 4.25]));
        let back = image_physical_to_local_mm(member, 2, physical).expect("back");
        assert!(close2(back, local));

        let view = SyncView::new(4.0).expect("view");
        let camera = camera_for_target(member, 2, local, view).expect("camera");
        assert_eq!(camera.physical_scale(), Some(4.0));
        assert!(close2(camera.center(), [1.4, 4.25]));
        // Same target in the base series maps to pixel (2,3) whose camera
        // physical centre includes the half-pixel offset.
        let base_member = controller.member(PlaceId::ONE).expect("base member");
        let base_physical =
            local_mm_to_image_physical(base_member, 2, local).expect("base physical");
        assert!(close2(base_physical, [2.5, 3.5]));
        let base_camera = camera_for_target(base_member, 2, local, view).expect("base camera");
        assert!(close2(base_camera.center(), [2.5, 3.5]));
        assert_eq!(base_camera.physical_scale(), camera.physical_scale());
    }
}
