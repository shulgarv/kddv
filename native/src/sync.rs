//! Physical model of synchronized 2D source slices by a common landmark.
//!
//! The controller works only with indexed series geometry (`SliceStack`) and
//! stable place identifiers; it does not depend on egui, decoded images or
//! threads and never loads voxels. Each member stores a reference point in
//! patient millimetres computed from its actual frame IPP/IOP,
//! `PixelSpacing` and a fractional pixel. A common offset (in-plane and
//! depth) plus an individual correction moves the target relative to those
//! references. Stepping follows the active series' real planes; the other
//! series get their nearest real slice, and targets beyond their extreme
//! frame centres report `OutOfCoverage` before any rounding.

use crate::mpr::MprError;
use crate::series::Series;
use crate::slice_geometry::SliceStack;
use crate::workspace::PlaceId;

/// Minimum and maximum linked places in one explicit group.
pub const MIN_MEMBERS: usize = 2;
pub const MAX_MEMBERS: usize = 4;
/// Maximum absolute difference of each corresponding unit axis component
/// between two linked stacks. It reuses the DICOM orientation tolerance
/// (`1e-4`, about 0.006 degrees); reversed axes differ by about 2 and fail.
pub const AXIS_TOLERANCE: f64 = crate::series::ORIENTATION_TOLERANCE;
/// Comparison tolerance [mm] for recognising that the exact common target
/// coincides with a real leader plane while stepping. It only absorbs the
/// floating-point roundtrip of `frame_depth - anchor_depth - correction`.
/// Coverage bounds are checked strictly, without this tolerance.
pub const PLANE_EQUALITY_TOLERANCE_MM: f64 = 1e-7;

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn finite3(value: [f64; 3]) -> bool {
    value.iter().all(|component| component.is_finite())
}

fn norm(vector: [f64; 3]) -> f64 {
    dot(vector, vector).sqrt()
}

/// Why a synchronization group cannot be built or updated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncError {
    GroupSize,
    DuplicatePlace,
    UnknownPlace,
    UnassignedPlace,
    SeriesMismatch,
    Geometry(MprError),
    NonFinite,
    InvalidFrame,
    IncompatibleAxes,
}

impl SyncError {
    pub fn message(self) -> &'static str {
        match self {
            Self::GroupSize => "Для связи нужно от двух до четырёх заполненных мест.",
            Self::DuplicatePlace => "Место указано в группе связи больше одного раза.",
            Self::UnknownPlace => "Место не входит в группу связи.",
            Self::UnassignedPlace => "Место не назначено для связи.",
            Self::SeriesMismatch => "Назначенная серия не совпадает с геометрией связи.",
            Self::Geometry(error) => error.message(),
            Self::NonFinite => "Нечисловые координаты, точка или смещение связи.",
            Self::InvalidFrame => "Кадр ориентира отсутствует в серии.",
            Self::IncompatibleAxes => {
                "Оси развёрнуты или различаются более чем на 5°. Связь недоступна."
            }
        }
    }
}

/// Reference point of one series for synchronization.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SyncAnchor {
    /// Source frame containing the point.
    pub frame_index: usize,
    /// Fractional pixel `[column, row]` in that frame, zero-based pixel centres.
    pub pixel: [f64; 2],
    /// Actual patient LPS point [mm] from frame IPP/IOP, spacing and pixel.
    pub patient_mm: [f64; 3],
    /// The same point in stack axes relative to stack origin: `[u, v, depth]` mm.
    pub local_mm: [f64; 3],
}

impl SyncAnchor {
    pub fn from_frame(
        stack: &SliceStack,
        frame_index: usize,
        pixel: [f64; 2],
    ) -> Result<Self, SyncError> {
        let plane = stack
            .frames
            .get(frame_index)
            .ok_or(SyncError::InvalidFrame)?;
        if !pixel.iter().all(|value| value.is_finite()) {
            return Err(SyncError::NonFinite);
        }
        let patient_mm = plane
            .pixel_to_patient(pixel[0], pixel[1])
            .ok_or(SyncError::NonFinite)?;
        let delta = sub(patient_mm, stack.origin);
        let local_mm = [
            dot(delta, stack.axis_column),
            dot(delta, stack.axis_row),
            // The point belongs to this real plane. Reprojecting the pixel
            // can put a tilted end frame a few ulps outside strict coverage.
            plane.depth_mm,
        ];
        if !finite3(patient_mm) || !finite3(local_mm) {
            return Err(SyncError::NonFinite);
        }
        Ok(Self {
            frame_index,
            pixel,
            patient_mm,
            local_mm,
        })
    }
}

fn validate_stack(stack: &SliceStack) -> Result<(), SyncError> {
    if stack.frames.len() < 2 {
        return Err(SyncError::Geometry(MprError::TooFewFrames));
    }
    if !finite3(stack.origin)
        || !finite3(stack.axis_column)
        || !finite3(stack.axis_row)
        || !finite3(stack.normal)
    {
        return Err(SyncError::NonFinite);
    }
    let axes = [stack.axis_column, stack.axis_row, stack.normal];
    for axis in axes {
        let length = norm(axis);
        if !length.is_finite() || (length - 1.0).abs() > AXIS_TOLERANCE {
            return Err(SyncError::Geometry(MprError::AmbiguousOrientation));
        }
    }
    if dot(stack.axis_column, stack.axis_row).abs() > AXIS_TOLERANCE
        || dot(stack.axis_column, stack.normal).abs() > AXIS_TOLERANCE
        || dot(stack.axis_row, stack.normal).abs() > AXIS_TOLERANCE
    {
        return Err(SyncError::Geometry(MprError::AmbiguousOrientation));
    }
    let expected_normal = cross(stack.axis_column, stack.axis_row);
    for axis in 0..3 {
        if (expected_normal[axis] - stack.normal[axis]).abs() > AXIS_TOLERANCE {
            return Err(SyncError::Geometry(MprError::AmbiguousOrientation));
        }
    }
    let mut previous = f64::NEG_INFINITY;
    for plane in &stack.frames {
        if !plane.depth_mm.is_finite() {
            return Err(SyncError::NonFinite);
        }
        if !(plane.depth_mm > previous) {
            return Err(SyncError::Geometry(MprError::IncompatibleGeometry));
        }
        previous = plane.depth_mm;
    }
    Ok(())
}

/// One filled place and its validated geometry/reference.
#[derive(Clone, Debug, PartialEq)]
pub struct SyncMember {
    place: PlaceId,
    stack: SliceStack,
    anchor: SyncAnchor,
}

impl SyncMember {
    pub fn new(
        place: PlaceId,
        stack: SliceStack,
        frame_index: usize,
        pixel: [f64; 2],
    ) -> Result<Self, SyncError> {
        validate_stack(&stack)?;
        let anchor = SyncAnchor::from_frame(&stack, frame_index, pixel)?;
        Ok(Self {
            place,
            stack,
            anchor,
        })
    }

    pub fn from_series(
        place: PlaceId,
        series: &Series,
        frame_index: usize,
        pixel: [f64; 2],
    ) -> Result<Self, SyncError> {
        let stack = SliceStack::from_series(series).map_err(SyncError::Geometry)?;
        Self::new(place, stack, frame_index, pixel)
    }

    pub fn place(&self) -> PlaceId {
        self.place
    }

    pub fn stack(&self) -> &SliceStack {
        &self.stack
    }

    pub fn anchor(&self) -> &SyncAnchor {
        &self.anchor
    }
}

/// Direction of one real-plane step in the active series.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncDirection {
    Next,
    Previous,
}

/// Result of a step along the active series.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StepOutcome {
    Moved { frame_index: usize, depth_mm: f64 },
    NoPlane,
}

/// Nearest-frame result or separate out-of-coverage state for one member.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SyncSliceTarget {
    Frame {
        index: usize,
        depth_mm: f64,
    },
    OutOfCoverage {
        first_depth_mm: f64,
        last_depth_mm: f64,
    },
}

/// Target and nearest real slice for one participant.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SyncParticipantPlan {
    pub place: PlaceId,
    /// Exact common target in the participant's stack axes relative to its
    /// origin: `[u, v, depth]` mm. Depth is not overwritten by the rounded
    /// nearest frame; in-plane components stay unrounded as well.
    pub target_mm: [f64; 3],
    pub slice: SyncSliceTarget,
}

impl SyncParticipantPlan {
    pub fn target_depth_mm(&self) -> f64 {
        self.target_mm[2]
    }
}

/// Complete fixed-order target plan for all group participants.
#[derive(Clone, Debug, PartialEq)]
pub struct SyncPlan {
    pub leader: PlaceId,
    pub participants: Vec<SyncParticipantPlan>,
}

impl SyncPlan {
    pub fn target(&self, place: PlaceId) -> Option<&SyncParticipantPlan> {
        self.participants
            .iter()
            .find(|participant| participant.place == place)
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Participant {
    member: SyncMember,
    correction_mm: [f64; 3],
}

/// Library-only physical synchronization model of one explicit place group.
#[derive(Clone, Debug, PartialEq)]
pub struct SyncController {
    tilt_degrees: Option<f64>,
    participants: Vec<Participant>,
    leader: PlaceId,
    common_offset_mm: [f64; 3],
}

fn axis_close(a: [f64; 3], b: [f64; 3]) -> bool {
    a.iter()
        .zip(b.iter())
        .all(|(x, y)| (x - y).abs() <= AXIS_TOLERANCE)
}

fn axes_compatible(stack: &SliceStack, axes: ([f64; 3], [f64; 3], [f64; 3])) -> bool {
    axis_close(stack.axis_column, axes.0)
        && axis_close(stack.axis_row, axes.1)
        && axis_close(stack.normal, axes.2)
}

impl SyncController {
    /// Build a group of 2-4 unique places. Origins, slice steps, image sizes
    /// and pixel spacings may differ; only local axis directions must agree.
    pub fn new(leader: PlaceId, members: Vec<SyncMember>) -> Result<Self, SyncError> {
        Self::with_axis_policy(leader, members, false)
    }

    pub fn is_approximate(&self) -> bool {
        self.tilt_degrees.is_some()
    }

    pub(crate) fn tilt_degrees(&self) -> Option<f64> {
        self.tilt_degrees
    }

    pub(crate) fn with_axis_policy(
        leader: PlaceId,
        members: Vec<SyncMember>,
        allow_tilt: bool,
    ) -> Result<Self, SyncError> {
        if !(MIN_MEMBERS..=MAX_MEMBERS).contains(&members.len()) {
            return Err(SyncError::GroupSize);
        }
        for (index, member) in members.iter().enumerate() {
            if members[..index]
                .iter()
                .any(|previous| previous.place == member.place)
            {
                return Err(SyncError::DuplicatePlace);
            }
        }
        for member in &members {
            validate_stack(&member.stack)?;
        }
        if !members.iter().any(|member| member.place == leader) {
            return Err(SyncError::UnknownPlace);
        }
        let reference_axes = {
            let reference = members
                .iter()
                .min_by_key(|member| member.place)
                .ok_or(SyncError::GroupSize)?;
            (
                reference.stack.axis_column,
                reference.stack.axis_row,
                reference.stack.normal,
            )
        };
        let approximate = members
            .iter()
            .any(|m| !axes_compatible(&m.stack, reference_axes));
        let mut max_angle = 0.0_f64;
        if approximate {
            if !allow_tilt {
                return Err(SyncError::IncompatibleAxes);
            }
            // Compare every pair, not just against a leader between two extremes.
            // No rotation is applied: navigation stays in each stack's local axes.
            let min_cos = 5.0_f64.to_radians().cos();
            for (i, member) in members.iter().enumerate() {
                let a = &member.stack;
                for other in &members[..i] {
                    let b = &other.stack;
                    for (u, v) in [
                        (a.axis_column, b.axis_column),
                        (a.axis_row, b.axis_row),
                        (a.normal, b.normal),
                    ] {
                        let cos = dot(u, v) / (norm(u) * norm(v));
                        if cos < min_cos {
                            return Err(SyncError::IncompatibleAxes);
                        }
                        max_angle = max_angle.max(cos.clamp(-1.0, 1.0).acos().to_degrees());
                    }
                }
            }
        }
        let mut participants: Vec<Participant> = members
            .into_iter()
            .map(|member| Participant {
                member,
                correction_mm: [0.0; 3],
            })
            .collect();
        participants.sort_by_key(|participant| participant.member.place);
        Ok(Self {
            tilt_degrees: approximate.then_some(max_angle),
            participants,
            leader,
            common_offset_mm: [0.0; 3],
        })
    }

    pub fn leader(&self) -> PlaceId {
        self.leader
    }

    pub fn members(&self) -> impl Iterator<Item = &SyncMember> {
        self.participants
            .iter()
            .map(|participant| &participant.member)
    }

    pub fn member(&self, place: PlaceId) -> Option<&SyncMember> {
        self.participants
            .iter()
            .find(|participant| participant.member.place == place)
            .map(|participant| &participant.member)
    }

    pub fn common_offset_mm(&self) -> [f64; 3] {
        self.common_offset_mm
    }

    pub fn correction_mm(&self, place: PlaceId) -> Option<[f64; 3]> {
        self.participants
            .iter()
            .find(|participant| participant.member.place == place)
            .map(|participant| participant.correction_mm)
    }

    pub fn set_leader(&mut self, place: PlaceId) -> Result<(), SyncError> {
        if self.index_of(place).is_none() {
            return Err(SyncError::UnknownPlace);
        }
        self.leader = place;
        Ok(())
    }

    pub fn set_common_offset(&mut self, offset_mm: [f64; 3]) -> Result<(), SyncError> {
        if !finite3(offset_mm) {
            return Err(SyncError::NonFinite);
        }
        self.common_offset_mm = offset_mm;
        Ok(())
    }

    pub fn set_common_depth(&mut self, depth_mm: f64) -> Result<(), SyncError> {
        if !depth_mm.is_finite() {
            return Err(SyncError::NonFinite);
        }
        self.common_offset_mm[2] = depth_mm;
        Ok(())
    }

    pub fn set_correction(
        &mut self,
        place: PlaceId,
        correction_mm: [f64; 3],
    ) -> Result<(), SyncError> {
        if !finite3(correction_mm) {
            return Err(SyncError::NonFinite);
        }
        let index = self.index_of(place).ok_or(SyncError::UnknownPlace)?;
        self.participants[index].correction_mm = correction_mm;
        Ok(())
    }

    /// Rebase the same member set on exact stack-local targets (for example
    /// the current points of a linked pair MPR). Each member anchor uses the
    /// nearest real frame and the fractional pixel on that actual plane; the
    /// residual depth is carried by the shared offset of the leader and by
    /// per-place corrections, so every plan target stays exact. Axis tolerance
    /// policy and leader are preserved.
    pub fn rebase_targets(
        &self,
        leader: PlaceId,
        targets: &[(PlaceId, [f64; 3])],
    ) -> Result<Self, SyncError> {
        if self.index_of(leader).is_none() {
            return Err(SyncError::UnknownPlace);
        }
        let mut members = Vec::with_capacity(self.participants.len());
        let mut residuals = Vec::with_capacity(self.participants.len());
        for participant in &self.participants {
            let place = participant.member.place;
            let target = targets
                .iter()
                .find(|(candidate, _)| *candidate == place)
                .map(|(_, value)| *value)
                .ok_or(SyncError::UnknownPlace)?;
            if !finite3(target) {
                return Err(SyncError::NonFinite);
            }
            let stack = &participant.member.stack;
            let frame_index = stack
                .nearest_frame_index_for_depth(target[2])
                .ok_or(SyncError::Geometry(MprError::IncompatibleGeometry))?;
            let plane = stack.frame(frame_index).ok_or(SyncError::InvalidFrame)?;
            let mut patient_at_frame = [0.0; 3];
            for axis in 0..3 {
                patient_at_frame[axis] = stack.origin[axis]
                    + stack.axis_column[axis] * target[0]
                    + stack.axis_row[axis] * target[1]
                    + stack.normal[axis] * plane.depth_mm;
            }
            let pixel = plane
                .patient_to_pixel(patient_at_frame)
                .ok_or(SyncError::NonFinite)?;
            let member = SyncMember::new(place, stack.clone(), frame_index, pixel)?;
            let anchor = member.anchor.local_mm;
            residuals.push((
                place,
                [
                    target[0] - anchor[0],
                    target[1] - anchor[1],
                    target[2] - anchor[2],
                ],
            ));
            members.push(member);
        }
        let mut controller = Self::with_axis_policy(leader, members, self.is_approximate())?;
        let leader_residual = residuals
            .iter()
            .find(|(place, _)| *place == leader)
            .map(|(_, residual)| *residual)
            .ok_or(SyncError::UnknownPlace)?;
        controller.set_common_offset(leader_residual)?;
        for (place, residual) in residuals {
            if place == leader {
                continue;
            }
            controller.set_correction(
                place,
                [
                    residual[0] - leader_residual[0],
                    residual[1] - leader_residual[1],
                    residual[2] - leader_residual[2],
                ],
            )?;
        }
        Ok(controller)
    }

    fn index_of(&self, place: PlaceId) -> Option<usize> {
        self.participants
            .iter()
            .position(|participant| participant.member.place == place)
    }

    /// Compute exactly where the common target lands and which real slice is
    /// nearest for every participant in fixed place order.
    pub fn plan(&self) -> Result<SyncPlan, SyncError> {
        let mut participants = Vec::with_capacity(self.participants.len());
        for participant in &self.participants {
            let member = &participant.member;
            let anchor = member.anchor.local_mm;
            let target_mm = [
                anchor[0] + self.common_offset_mm[0] + participant.correction_mm[0],
                anchor[1] + self.common_offset_mm[1] + participant.correction_mm[1],
                anchor[2] + self.common_offset_mm[2] + participant.correction_mm[2],
            ];
            if !finite3(target_mm) {
                return Err(SyncError::NonFinite);
            }
            let stack = &member.stack;
            let first_depth = stack
                .frame_depth(0)
                .ok_or(SyncError::Geometry(MprError::TooFewFrames))?;
            let last_index = stack
                .len()
                .checked_sub(1)
                .ok_or(SyncError::Geometry(MprError::TooFewFrames))?;
            let last_depth = stack
                .frame_depth(last_index)
                .ok_or(SyncError::Geometry(MprError::TooFewFrames))?;
            let depth = target_mm[2];
            let slice = if depth < first_depth || depth > last_depth {
                SyncSliceTarget::OutOfCoverage {
                    first_depth_mm: first_depth,
                    last_depth_mm: last_depth,
                }
            } else {
                let index = stack
                    .nearest_frame_index_for_depth(depth)
                    .ok_or(SyncError::NonFinite)?;
                let frame_depth = stack.frame_depth(index).ok_or(SyncError::NonFinite)?;
                SyncSliceTarget::Frame {
                    index,
                    depth_mm: frame_depth,
                }
            };
            participants.push(SyncParticipantPlan {
                place: member.place,
                target_mm,
                slice,
            });
        }
        Ok(SyncPlan {
            leader: self.leader,
            participants,
        })
    }

    /// Step the common target to the next or previous real plane of the
    /// active series relative to the exact common target. Other members keep
    /// their own anchor and correction. No plane in that direction leaves the
    /// target unchanged.
    pub fn step(&mut self, direction: SyncDirection) -> Result<StepOutcome, SyncError> {
        let leader_index = self.index_of(self.leader).ok_or(SyncError::UnknownPlace)?;
        let anchor_depth = self.participants[leader_index].member.anchor.local_mm[2];
        let correction_depth = self.participants[leader_index].correction_mm[2];
        let target_depth = anchor_depth + self.common_offset_mm[2] + correction_depth;
        if !target_depth.is_finite() {
            return Err(SyncError::NonFinite);
        }
        let stack = &self.participants[leader_index].member.stack;
        let first_depth = stack
            .frame_depth(0)
            .ok_or(SyncError::Geometry(MprError::TooFewFrames))?;
        let last_index = stack
            .len()
            .checked_sub(1)
            .ok_or(SyncError::Geometry(MprError::TooFewFrames))?;
        let last_depth = stack
            .frame_depth(last_index)
            .ok_or(SyncError::Geometry(MprError::TooFewFrames))?;
        let chosen = match direction {
            SyncDirection::Next => {
                if target_depth < first_depth {
                    Some(0)
                } else {
                    stack.frames.iter().position(|plane| {
                        plane.depth_mm > target_depth + PLANE_EQUALITY_TOLERANCE_MM
                    })
                }
            }
            SyncDirection::Previous => {
                if target_depth > last_depth {
                    Some(last_index)
                } else {
                    stack.frames.iter().rposition(|plane| {
                        plane.depth_mm < target_depth - PLANE_EQUALITY_TOLERANCE_MM
                    })
                }
            }
        };
        let Some(chosen_index) = chosen else {
            return Ok(StepOutcome::NoPlane);
        };
        let chosen_depth = stack
            .frame_depth(chosen_index)
            .ok_or(SyncError::Geometry(MprError::TooFewFrames))?;
        let new_common_depth = chosen_depth - anchor_depth - correction_depth;
        if !new_common_depth.is_finite() {
            return Err(SyncError::NonFinite);
        }
        self.common_offset_mm[2] = new_common_depth;
        Ok(StepOutcome::Moved {
            frame_index: chosen_index,
            depth_mm: chosen_depth,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mpr::MprError;
    use crate::series::{normal_from_orientation, FrameRef};
    use crate::source::FrameSource;
    use std::path::PathBuf;

    const IDENTITY: [f64; 6] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];

    fn assert_close(actual: f64, expected: f64, tolerance: f64, what: &str) {
        assert!(
            (actual - expected).abs() <= tolerance,
            "{what}: {actual} vs {expected} (tol {tolerance})"
        );
    }

    fn test_frame(
        sop: &str,
        position: [f64; 3],
        orientation: [f64; 6],
        pixel_spacing: [f64; 2],
        rows: usize,
        columns: usize,
    ) -> FrameRef {
        FrameRef {
            path: PathBuf::from(format!("{sop}.dcm")),
            source: FrameSource::File(PathBuf::from(format!("{sop}.dcm"))),
            sop_instance_uid: sop.to_string(),
            // Unrelated metadata must never reach the sync geometry.
            instance_number: Some(9999),
            projection_mm: 123_456.0,
            position,
            orientation,
            pixel_spacing,
            rows,
            columns,
        }
    }

    fn test_series(name: &str, frames: Vec<FrameRef>) -> Series {
        Series {
            study_instance_uid: format!("study-{name}"),
            series_instance_uid: format!("series-{name}"),
            series_number: Some(1),
            frames,
            ..Series::default()
        }
    }

    fn linear_depths(count: usize, step_mm: f64) -> Vec<f64> {
        (0..count).map(|index| index as f64 * step_mm).collect()
    }

    fn make_stack(
        name: &str,
        first_position: [f64; 3],
        depths: &[f64],
        orientation: [f64; 6],
        pixel_spacing: [f64; 2],
        rows: usize,
        columns: usize,
    ) -> SliceStack {
        let normal = normal_from_orientation(orientation).expect("test orientation");
        let frames: Vec<FrameRef> = depths
            .iter()
            .enumerate()
            .map(|(index, depth)| {
                let position = [
                    first_position[0] + normal[0] * depth,
                    first_position[1] + normal[1] * depth,
                    first_position[2] + normal[2] * depth,
                ];
                test_frame(
                    &format!("{name}-{index}"),
                    position,
                    orientation,
                    pixel_spacing,
                    rows,
                    columns,
                )
            })
            .collect();
        SliceStack::from_series(&test_series(name, frames)).expect("test stack geometry")
    }

    fn frame_index(plan: &SyncPlan, place: PlaceId) -> Option<usize> {
        match plan.target(place).expect("place is in plan").slice {
            SyncSliceTarget::Frame { index, .. } => Some(index),
            SyncSliceTarget::OutOfCoverage { .. } => None,
        }
    }

    struct RefSeries {
        first_position: [f64; 3],
        frames: usize,
        step_mm: f64,
        pixel_spacing: [f64; 2],
        rows: usize,
        columns: usize,
        landmark_index: usize,
        landmark_pixel: (usize, usize),
    }

    const N15A_LANDMARK_MM: [f64; 3] = [12.0, -8.0, 0.0];
    const N15A_SERIES: [RefSeries; 4] = [
        RefSeries {
            first_position: [2.0, -13.0, -5.0],
            frames: 9,
            step_mm: 1.25,
            pixel_spacing: [1.0, 1.0],
            rows: 16,
            columns: 16,
            landmark_index: 4,
            landmark_pixel: (10, 5),
        },
        RefSeries {
            first_position: [4.5, -24.5, -6.0],
            frames: 7,
            step_mm: 2.0,
            pixel_spacing: [1.5, 1.25],
            rows: 16,
            columns: 24,
            landmark_index: 3,
            landmark_pixel: (6, 11),
        },
        RefSeries {
            first_position: [-3.6, -13.6, -7.5],
            frames: 11,
            step_mm: 1.5,
            pixel_spacing: [0.8, 1.2],
            rows: 20,
            columns: 20,
            landmark_index: 5,
            landmark_pixel: (13, 7),
        },
        RefSeries {
            first_position: [9.0, -25.5, -2.5],
            frames: 3,
            step_mm: 2.5,
            pixel_spacing: [1.25, 0.75],
            rows: 20,
            columns: 16,
            landmark_index: 1,
            landmark_pixel: (4, 14),
        },
    ];

    /// Expected 1-based frame numbers from the documented N15a table, in
    /// `N15A_SERIES`/`PlaceId::ALL` order; `None` means out of coverage.
    const N15A_EXPECTED_FRAMES: [(f64, [Option<usize>; 4]); 15] = [
        (-7.6, [None, None, None, None]),
        (-7.5, [None, None, Some(1), None]),
        (-6.0, [None, Some(1), Some(2), None]),
        (-5.0, [Some(1), Some(1), Some(3), None]),
        (-2.6, [Some(3), Some(3), Some(4), None]),
        (-2.5, [Some(3), Some(3), Some(4), Some(1)]),
        (-1.25, [Some(4), Some(3), Some(5), Some(1)]),
        (0.0, [Some(5), Some(4), Some(6), Some(2)]),
        (1.25, [Some(6), Some(5), Some(7), Some(2)]),
        (2.5, [Some(7), Some(5), Some(8), Some(3)]),
        (2.6, [Some(7), Some(5), Some(8), None]),
        (5.0, [Some(9), Some(6), Some(9), None]),
        (6.0, [None, Some(7), Some(10), None]),
        (7.5, [None, None, Some(11), None]),
        (7.6, [None, None, None, None]),
    ];

    #[test]
    fn n15b_n15a_reference_matches_documented_frames() {
        let mut members = Vec::new();
        for (column, reference) in N15A_SERIES.iter().enumerate() {
            let stack = make_stack(
                &format!("n15a-{column}"),
                reference.first_position,
                &linear_depths(reference.frames, reference.step_mm),
                IDENTITY,
                reference.pixel_spacing,
                reference.rows,
                reference.columns,
            );
            let member = SyncMember::new(
                PlaceId::ALL[column],
                stack,
                reference.landmark_index,
                [
                    reference.landmark_pixel.0 as f64,
                    reference.landmark_pixel.1 as f64,
                ],
            )
            .expect("N15a member");
            for (axis, (actual, expected)) in member
                .anchor()
                .patient_mm
                .iter()
                .zip(N15A_LANDMARK_MM.iter())
                .enumerate()
            {
                assert_close(
                    *actual,
                    *expected,
                    1e-9,
                    &format!("N15a series {column} landmark axis {axis}"),
                );
            }
            assert_close(
                member.anchor().local_mm[2],
                reference.landmark_index as f64 * reference.step_mm,
                1e-9,
                &format!("N15a series {column} landmark depth"),
            );
            members.push(member);
        }
        let mut controller =
            SyncController::new(PlaceId::ONE, members).expect("N15a sync controller");
        assert_eq!(
            controller
                .members()
                .map(SyncMember::place)
                .collect::<Vec<_>>(),
            PlaceId::ALL.to_vec()
        );
        for &(offset, expected) in &N15A_EXPECTED_FRAMES {
            controller
                .set_common_offset([0.0, 0.0, offset])
                .expect("common offset");
            let plan = controller.plan().expect("N15a plan");
            for (column, expected_frame) in expected.iter().enumerate() {
                let place = PlaceId::ALL[column];
                let participant = plan.target(place).expect("N15a target");
                assert_eq!(
                    participant.target_depth_mm(),
                    controller.member(place).unwrap().anchor().local_mm[2] + offset,
                    "N15a series {column} offset {offset}: exact target depth"
                );
                let actual_frame = frame_index(&plan, place).map(|index| index + 1);
                assert_eq!(
                    actual_frame, *expected_frame,
                    "N15a series {column} offset {offset}"
                );
            }
        }
    }

    #[test]
    fn n15b_tilted_end_frame_anchors_stay_on_the_selected_planes() {
        let stack = make_stack(
            "tilted-edges",
            [91.3, -237.7, 114.2],
            &[0.0, 1.25, 2.5],
            [1.0, 0.0, 0.0, 0.0, 0.8, 0.6],
            [0.73, 0.81],
            512,
            512,
        );
        for index in [0, 2] {
            let depth = stack.frame_depth(index).unwrap();
            let members = [PlaceId::ONE, PlaceId::TWO]
                .into_iter()
                .map(|place| {
                    SyncMember::new(place, stack.clone(), index, [197.25, 255.75]).unwrap()
                })
                .collect();
            let mut controller = SyncController::new(PlaceId::ONE, members).unwrap();
            for target in controller.plan().unwrap().participants {
                assert_eq!(target.target_depth_mm(), depth);
                assert_eq!(
                    target.slice,
                    SyncSliceTarget::Frame {
                        index,
                        depth_mm: depth
                    }
                );
            }
            let direction = if index == 0 {
                SyncDirection::Next
            } else {
                SyncDirection::Previous
            };
            assert!(matches!(
                controller.step(direction).unwrap(),
                StepOutcome::Moved { frame_index: 1, .. }
            ));
        }
    }

    #[test]
    fn n15b_exact_coverage_bounds_and_midpoint_ties() {
        let first = make_stack(
            "bounds-a",
            [10.0, -5.0, 2.0],
            &[0.0, 2.0, 4.0],
            IDENTITY,
            [0.5, 0.75],
            8,
            10,
        );
        let second = make_stack(
            "bounds-b",
            [-30.0, 20.0, -7.0],
            &linear_depths(5, 1.5),
            IDENTITY,
            [1.0, 1.0],
            6,
            6,
        );
        let a = SyncMember::new(PlaceId::ONE, first, 1, [0.0, 0.0]).expect("member A");
        let b = SyncMember::new(PlaceId::TWO, second, 2, [1.5, 2.5]).expect("member B");
        let mut controller =
            SyncController::new(PlaceId::ONE, vec![a, b]).expect("bounds controller");
        // Anchor A is at frame 1 depth 2 mm, so target depth = 2 + offset.
        for (offset, expected) in [
            (
                -2.0,
                SyncSliceTarget::Frame {
                    index: 0,
                    depth_mm: 0.0,
                },
            ),
            (
                -2.0 - 1e-6,
                SyncSliceTarget::OutOfCoverage {
                    first_depth_mm: 0.0,
                    last_depth_mm: 4.0,
                },
            ),
            (
                2.0,
                SyncSliceTarget::Frame {
                    index: 2,
                    depth_mm: 4.0,
                },
            ),
            (
                2.0 + 1e-6,
                SyncSliceTarget::OutOfCoverage {
                    first_depth_mm: 0.0,
                    last_depth_mm: 4.0,
                },
            ),
            // Exact midpoint 1 mm between 0 and 2 ties to the smaller index.
            (
                -1.0,
                SyncSliceTarget::Frame {
                    index: 0,
                    depth_mm: 0.0,
                },
            ),
            // Exact midpoint 3 mm between 2 and 4 ties to the smaller index.
            (
                1.0,
                SyncSliceTarget::Frame {
                    index: 1,
                    depth_mm: 2.0,
                },
            ),
            (
                0.999999,
                SyncSliceTarget::Frame {
                    index: 1,
                    depth_mm: 2.0,
                },
            ),
            (
                1.000001,
                SyncSliceTarget::Frame {
                    index: 2,
                    depth_mm: 4.0,
                },
            ),
        ] {
            controller.set_common_depth(offset).expect("common depth");
            let plan = controller.plan().expect("bounds plan");
            let participant = plan.target(PlaceId::ONE).expect("bounds target");
            assert_eq!(participant.slice, expected, "offset {offset}");
            assert_close(
                participant.target_depth_mm(),
                2.0 + offset,
                1e-12,
                &format!("offset {offset} keeps exact target"),
            );
        }
    }

    #[test]
    fn n15b_variable_step_shifted_origins_and_fractional_pixel() {
        let first = make_stack(
            "variable-a",
            [100.0, -50.0, 20.0],
            &[0.0, 1.25, 3.0, 6.5],
            IDENTITY,
            [0.5, 0.75],
            12,
            10,
        );
        let second = make_stack(
            "variable-b",
            [-12.5, 44.0, -8.0],
            &[0.0, 2.0, 4.0, 6.0],
            IDENTITY,
            [1.25, 0.75],
            9,
            14,
        );
        let a = SyncMember::new(PlaceId::ONE, first, 1, [3.5, 2.25]).expect("member A");
        let b = SyncMember::new(PlaceId::TWO, second, 1, [4.0, 1.0]).expect("member B");
        // Fractional pixel uses actual PixelSpacing: [row_spacing, column_spacing].
        let anchor = a.anchor();
        assert_close(anchor.patient_mm[0], 100.0 + 3.5 * 0.75, 1e-9, "anchor x");
        assert_close(anchor.patient_mm[1], -50.0 + 2.25 * 0.5, 1e-9, "anchor y");
        assert_close(anchor.patient_mm[2], 21.25, 1e-9, "anchor z");
        assert_close(anchor.local_mm[0], 3.5 * 0.75, 1e-9, "anchor u");
        assert_close(anchor.local_mm[1], 2.25 * 0.5, 1e-9, "anchor v");
        assert_close(anchor.local_mm[2], 1.25, 1e-9, "anchor depth");

        let mut controller =
            SyncController::new(PlaceId::ONE, vec![a, b]).expect("variable controller");
        assert_eq!(
            frame_index(&controller.plan().unwrap(), PlaceId::ONE),
            Some(1)
        );
        assert_eq!(
            frame_index(&controller.plan().unwrap(), PlaceId::TWO),
            Some(1)
        );

        assert_eq!(
            controller.step(SyncDirection::Next).unwrap(),
            StepOutcome::Moved {
                frame_index: 2,
                depth_mm: 3.0
            }
        );
        let plan = controller.plan().unwrap();
        assert_eq!(frame_index(&plan, PlaceId::ONE), Some(2));
        // B target is 2 + 1.75 = 3.75 mm, not rounded to its frame depth 4.
        assert_close(
            plan.target(PlaceId::TWO).unwrap().target_depth_mm(),
            3.75,
            1e-9,
            "B exact target",
        );
        assert_eq!(frame_index(&plan, PlaceId::TWO), Some(2));

        assert_eq!(
            controller.step(SyncDirection::Next).unwrap(),
            StepOutcome::Moved {
                frame_index: 3,
                depth_mm: 6.5
            }
        );
        let plan = controller.plan().unwrap();
        assert_eq!(frame_index(&plan, PlaceId::ONE), Some(3));
        assert!(matches!(
            plan.target(PlaceId::TWO).unwrap().slice,
            SyncSliceTarget::OutOfCoverage {
                first_depth_mm: 0.0,
                last_depth_mm: 6.0
            }
        ));
        assert_close(
            plan.target(PlaceId::TWO).unwrap().target_depth_mm(),
            7.25,
            1e-9,
            "B out-of-coverage exact target",
        );

        assert_eq!(
            controller.step(SyncDirection::Next).unwrap(),
            StepOutcome::NoPlane
        );
        assert_close(
            controller.common_offset_mm()[2],
            5.25,
            1e-12,
            "no-plane step keeps target",
        );

        assert_eq!(
            controller.step(SyncDirection::Previous).unwrap(),
            StepOutcome::Moved {
                frame_index: 2,
                depth_mm: 3.0
            }
        );
        assert_eq!(
            frame_index(&controller.plan().unwrap(), PlaceId::TWO),
            Some(2)
        );
        assert_eq!(
            controller.step(SyncDirection::Previous).unwrap(),
            StepOutcome::Moved {
                frame_index: 1,
                depth_mm: 1.25
            }
        );
        assert_eq!(
            frame_index(&controller.plan().unwrap(), PlaceId::TWO),
            Some(1)
        );
        assert_eq!(
            controller.step(SyncDirection::Previous).unwrap(),
            StepOutcome::Moved {
                frame_index: 0,
                depth_mm: 0.0
            }
        );
        let plan = controller.plan().unwrap();
        assert_eq!(frame_index(&plan, PlaceId::ONE), Some(0));
        // B target is 2 - 1.25 = 0.75 mm, nearer to frame 0 than frame 1.
        assert_close(
            plan.target(PlaceId::TWO).unwrap().target_depth_mm(),
            0.75,
            1e-9,
            "B lower exact target",
        );
        assert_eq!(frame_index(&plan, PlaceId::TWO), Some(0));
        assert_eq!(
            controller.step(SyncDirection::Previous).unwrap(),
            StepOutcome::NoPlane
        );
        assert_close(
            controller.common_offset_mm()[2],
            -1.25,
            1e-12,
            "lower no-plane step keeps target",
        );
    }

    #[test]
    fn n15b_step_edges_outside_coverage_keep_target() {
        let first = make_stack(
            "edges-a",
            [0.0, 0.0, 0.0],
            &[0.0, 2.0, 4.0],
            IDENTITY,
            [1.0, 1.0],
            6,
            6,
        );
        let second = make_stack(
            "edges-b",
            [0.0, 0.0, 0.0],
            &linear_depths(4, 1.0),
            IDENTITY,
            [1.0, 1.0],
            6,
            6,
        );
        let a = SyncMember::new(PlaceId::ONE, first, 1, [0.0, 0.0]).expect("member A");
        let b = SyncMember::new(PlaceId::TWO, second, 1, [0.0, 0.0]).expect("member B");
        let mut controller = SyncController::new(PlaceId::ONE, vec![a, b]).unwrap();

        // Exact last centre: next has no plane, previous goes to frame 1.
        controller.set_common_depth(2.0).unwrap();
        assert_eq!(
            controller.step(SyncDirection::Next).unwrap(),
            StepOutcome::NoPlane
        );
        assert_eq!(
            frame_index(&controller.plan().unwrap(), PlaceId::ONE),
            Some(2)
        );
        assert_eq!(
            controller.step(SyncDirection::Previous).unwrap(),
            StepOutcome::Moved {
                frame_index: 1,
                depth_mm: 2.0
            }
        );

        // Just beyond the last centre still steps back to the last real plane.
        controller.set_common_depth(2.0 + 1e-6).unwrap();
        assert!(matches!(
            controller
                .plan()
                .unwrap()
                .target(PlaceId::ONE)
                .unwrap()
                .slice,
            SyncSliceTarget::OutOfCoverage { .. }
        ));
        assert_eq!(
            controller.step(SyncDirection::Next).unwrap(),
            StepOutcome::NoPlane
        );
        assert_eq!(
            controller.step(SyncDirection::Previous).unwrap(),
            StepOutcome::Moved {
                frame_index: 2,
                depth_mm: 4.0
            }
        );

        // Exact first centre: previous has no plane, next goes to frame 1.
        controller.set_common_depth(-2.0).unwrap();
        assert_eq!(
            controller.step(SyncDirection::Previous).unwrap(),
            StepOutcome::NoPlane
        );
        assert_eq!(
            controller.step(SyncDirection::Next).unwrap(),
            StepOutcome::Moved {
                frame_index: 1,
                depth_mm: 2.0
            }
        );

        // Just below the first centre steps forward to the first real plane.
        controller.set_common_depth(-2.0 - 1e-6).unwrap();
        assert!(matches!(
            controller
                .plan()
                .unwrap()
                .target(PlaceId::ONE)
                .unwrap()
                .slice,
            SyncSliceTarget::OutOfCoverage { .. }
        ));
        assert_eq!(
            controller.step(SyncDirection::Previous).unwrap(),
            StepOutcome::NoPlane
        );
        assert_eq!(
            controller.step(SyncDirection::Next).unwrap(),
            StepOutcome::Moved {
                frame_index: 0,
                depth_mm: 0.0
            }
        );
        assert_eq!(
            frame_index(&controller.plan().unwrap(), PlaceId::ONE),
            Some(0)
        );
    }

    #[test]
    fn n15b_leader_switch_keeps_plan_and_steps_by_new_leader() {
        let first = make_stack(
            "leader-a",
            [0.0, 0.0, 0.0],
            &linear_depths(5, 1.0),
            IDENTITY,
            [1.0, 1.0],
            6,
            6,
        );
        let second = make_stack(
            "leader-b",
            [5.0, 5.0, -3.0],
            &linear_depths(5, 1.5),
            IDENTITY,
            [0.8, 1.2],
            7,
            5,
        );
        let a = SyncMember::new(PlaceId::ONE, first, 2, [1.0, 1.0]).expect("member A");
        let b = SyncMember::new(PlaceId::TWO, second, 2, [2.0, 1.0]).expect("member B");
        let mut controller = SyncController::new(PlaceId::ONE, vec![a, b]).unwrap();
        controller.set_common_depth(0.5).unwrap();
        let before = controller.plan().unwrap();
        assert_eq!(frame_index(&before, PlaceId::ONE), Some(2));
        assert_close(
            before.target(PlaceId::ONE).unwrap().target_depth_mm(),
            2.5,
            1e-12,
            "A target",
        );
        assert_close(
            before.target(PlaceId::TWO).unwrap().target_depth_mm(),
            3.5,
            1e-12,
            "B target",
        );

        controller.set_leader(PlaceId::TWO).unwrap();
        let after = controller.plan().unwrap();
        assert_eq!(after.leader, PlaceId::TWO);
        assert_eq!(before.participants, after.participants);
        assert_eq!(controller.common_offset_mm(), [0.0, 0.0, 0.5]);

        assert_eq!(
            controller.step(SyncDirection::Next).unwrap(),
            StepOutcome::Moved {
                frame_index: 3,
                depth_mm: 4.5
            }
        );
        let plan = controller.plan().unwrap();
        assert_eq!(plan.leader, PlaceId::TWO);
        // B is on its real plane 4.5; A target is 2 + 1.5 = 3.5 exactly,
        // and its tie between depths 3 and 4 picks the smaller index.
        assert_eq!(
            plan.target(PlaceId::TWO).unwrap().slice,
            SyncSliceTarget::Frame {
                index: 3,
                depth_mm: 4.5
            }
        );
        assert_close(
            plan.target(PlaceId::ONE).unwrap().target_depth_mm(),
            3.5,
            1e-12,
            "A target after leader B step",
        );
        assert_eq!(
            plan.target(PlaceId::ONE).unwrap().slice,
            SyncSliceTarget::Frame {
                index: 3,
                depth_mm: 3.0
            }
        );

        let before_switch = controller.plan().unwrap();
        controller.set_leader(PlaceId::ONE).unwrap();
        let after_switch = controller.plan().unwrap();
        assert_eq!(before_switch.participants, after_switch.participants);
        assert_eq!(after_switch.leader, PlaceId::ONE);
    }

    #[test]
    fn n15b_thousands_of_reversed_steps_do_not_drift() {
        let first = make_stack(
            "drift-a",
            [3.0, -4.0, 5.0],
            &[0.0, 0.75, 2.0, 4.5, 5.0, 7.25],
            IDENTITY,
            [1.2, 0.9],
            8,
            9,
        );
        let second = make_stack(
            "drift-b",
            [-7.0, 2.0, 1.0],
            &linear_depths(6, 1.5),
            IDENTITY,
            [0.7, 1.1],
            5,
            7,
        );
        let a = SyncMember::new(PlaceId::ONE, first, 2, [0.0, 0.0]).expect("member A");
        let b = SyncMember::new(PlaceId::TWO, second, 1, [0.0, 0.0]).expect("member B");
        let mut controller = SyncController::new(PlaceId::ONE, vec![a, b]).unwrap();
        let initial_plan = controller.plan().unwrap();
        assert_eq!(frame_index(&initial_plan, PlaceId::ONE), Some(2));
        let mut total_steps = 0usize;
        for _cycle in 0..500 {
            for expected in [3usize, 4, 5, 4, 3, 2, 1, 0, 1, 2] {
                // Direction is derived from the expected index transition.
                let current = frame_index(&controller.plan().unwrap(), PlaceId::ONE).unwrap();
                let direction = if expected > current {
                    SyncDirection::Next
                } else {
                    SyncDirection::Previous
                };
                assert_eq!(
                    controller.step(direction).unwrap(),
                    StepOutcome::Moved {
                        frame_index: expected,
                        depth_mm: [0.0, 0.75, 2.0, 4.5, 5.0, 7.25][expected]
                    },
                    "step {total_steps} to frame {expected}"
                );
                total_steps += 1;
            }
            assert_eq!(
                controller.common_offset_mm(),
                [0.0, 0.0, 0.0],
                "cycle {_cycle} common offset drift"
            );
            assert_eq!(
                controller.plan().unwrap().participants,
                initial_plan.participants,
                "cycle {_cycle} plan drift"
            );
        }
        assert_eq!(total_steps, 5000);
    }

    #[test]
    fn n15b_common_in_plane_offset_and_individual_correction() {
        let first = make_stack(
            "correction-a",
            [0.0, 0.0, 0.0],
            &linear_depths(5, 1.0),
            IDENTITY,
            [1.0, 2.0],
            6,
            6,
        );
        let second = make_stack(
            "correction-b",
            [10.0, 20.0, 30.0],
            &linear_depths(5, 1.0),
            IDENTITY,
            [0.5, 1.5],
            8,
            8,
        );
        let a = SyncMember::new(PlaceId::ONE, first, 2, [2.5, 1.5]).expect("member A");
        let b = SyncMember::new(PlaceId::TWO, second, 2, [2.5, 1.5]).expect("member B");
        assert_close(a.anchor().local_mm[0], 5.0, 1e-9, "A anchor u");
        assert_close(a.anchor().local_mm[1], 1.5, 1e-9, "A anchor v");
        assert_close(b.anchor().local_mm[0], 3.75, 1e-9, "B anchor u");
        assert_close(b.anchor().local_mm[1], 0.75, 1e-9, "B anchor v");
        let mut controller = SyncController::new(PlaceId::ONE, vec![a, b]).unwrap();

        controller
            .set_common_offset([1.5, -0.75, 0.25])
            .expect("common offset");
        let base = controller.plan().unwrap();
        assert_eq!(frame_index(&base, PlaceId::ONE), Some(2));
        assert_eq!(frame_index(&base, PlaceId::TWO), Some(2));
        assert_close(
            base.target(PlaceId::ONE).unwrap().target_mm[0],
            6.5,
            1e-9,
            "A target u",
        );
        assert_close(
            base.target(PlaceId::ONE).unwrap().target_mm[1],
            0.75,
            1e-9,
            "A target v",
        );
        assert_close(
            base.target(PlaceId::TWO).unwrap().target_mm[0],
            5.25,
            1e-9,
            "B target u",
        );
        assert_close(
            base.target(PlaceId::TWO).unwrap().target_mm[1],
            0.0,
            1e-9,
            "B target v",
        );
        assert_close(
            base.target(PlaceId::ONE).unwrap().target_depth_mm(),
            2.25,
            1e-12,
            "A target depth",
        );

        // Correcting B changes only B; A and the common offset stay put.
        controller
            .set_correction(PlaceId::TWO, [0.0, 0.0, 0.75])
            .expect("B correction");
        let corrected = controller.plan().unwrap();
        assert_eq!(
            corrected.target(PlaceId::ONE),
            base.target(PlaceId::ONE),
            "correction must not move A"
        );
        assert_eq!(controller.common_offset_mm(), [1.5, -0.75, 0.25]);
        assert_eq!(controller.correction_mm(PlaceId::ONE), Some([0.0; 3]));
        assert_eq!(
            controller.correction_mm(PlaceId::TWO),
            Some([0.0, 0.0, 0.75])
        );
        assert_eq!(
            corrected.target(PlaceId::TWO).unwrap().slice,
            SyncSliceTarget::Frame {
                index: 3,
                depth_mm: 3.0
            }
        );
        assert_close(
            corrected.target(PlaceId::TWO).unwrap().target_depth_mm(),
            3.0,
            1e-12,
            "B corrected target",
        );

        // In-plane common offset changes the exact target point but not depth.
        controller
            .set_common_offset([3.0, 2.0, 0.25])
            .expect("updated common offset");
        let shifted = controller.plan().unwrap();
        assert_eq!(frame_index(&shifted, PlaceId::ONE), Some(2));
        assert_eq!(frame_index(&shifted, PlaceId::TWO), Some(3));
        assert_close(
            shifted.target(PlaceId::ONE).unwrap().target_mm[0],
            8.0,
            1e-9,
            "A shifted u",
        );
        assert_close(
            shifted.target(PlaceId::TWO).unwrap().target_mm[1],
            2.0 + 0.75,
            1e-9,
            "B shifted v",
        );
        assert_close(
            shifted.target(PlaceId::ONE).unwrap().target_depth_mm(),
            2.25,
            1e-12,
            "A depth after in-plane shift",
        );
    }

    #[test]
    fn n15b_axes_tolerance_accepts_small_tilt_and_rejects_reversed_or_large() {
        let base_stack = make_stack(
            "axes-base",
            [0.0, 0.0, 0.0],
            &[0.0, 1.0, 2.0],
            IDENTITY,
            [1.0, 1.0],
            5,
            5,
        );
        let base = SyncMember::new(PlaceId::ONE, base_stack.clone(), 1, [0.0, 0.0]).unwrap();

        let small_angle = 0.5 * AXIS_TOLERANCE;
        let (small_sin, small_cos) = small_angle.sin_cos();
        let small_orientation = [small_cos, small_sin, 0.0, -small_sin, small_cos, 0.0];
        let small_stack = make_stack(
            "axes-small",
            [7.0, -2.0, 1.0],
            &[0.0, 1.0, 2.0],
            small_orientation,
            [1.0, 1.0],
            5,
            5,
        );
        let small = SyncMember::new(PlaceId::TWO, small_stack, 1, [0.0, 0.0]).unwrap();
        let controller = SyncController::new(PlaceId::ONE, vec![base.clone(), small])
            .expect("small tilt within tolerance");
        assert_eq!(controller.plan().unwrap().participants.len(), 2);

        let large_angle = 2.0 * AXIS_TOLERANCE;
        let (large_sin, large_cos) = large_angle.sin_cos();
        let large_orientation = [large_cos, large_sin, 0.0, -large_sin, large_cos, 0.0];
        let large_stack = make_stack(
            "axes-large",
            [7.0, -2.0, 1.0],
            &[0.0, 1.0, 2.0],
            large_orientation,
            [1.0, 1.0],
            5,
            5,
        );
        let large = SyncMember::new(PlaceId::TWO, large_stack, 1, [0.0, 0.0]).unwrap();
        assert_eq!(
            SyncController::new(PlaceId::ONE, vec![base.clone(), large]).unwrap_err(),
            SyncError::IncompatibleAxes
        );

        for (angle, accepted) in [(4.9_f64, true), (5.1, false), (90.0, false), (180.0, false)] {
            let (s, c) = angle.to_radians().sin_cos();
            let stack = make_stack(
                "tilt",
                [0.0; 3],
                &[0.0, 1.0, 2.0],
                [c, s, 0.0, -s, c, 0.0],
                [1.0; 2],
                5,
                5,
            );
            let other = SyncMember::new(PlaceId::TWO, stack, 1, [0.0; 2]).unwrap();
            let pair = vec![base.clone(), other];
            assert!(SyncController::new(PlaceId::ONE, pair.clone()).is_err());
            let result = SyncController::with_axis_policy(PlaceId::ONE, pair, true);
            assert_eq!(result.is_ok(), accepted);
            if let Ok(mut link) = result {
                assert!(link.is_approximate());
                link.step(SyncDirection::Next).unwrap();
                assert_eq!(link.common_offset_mm()[2], 1.0);
            }
        }
        let flipped_stack = make_stack(
            "axes-flip",
            [0.0, 0.0, 0.0],
            &[0.0, 1.0, 2.0],
            [1.0, 0.0, 0.0, 0.0, -1.0, 0.0],
            [1.0, 1.0],
            5,
            5,
        );
        let flipped = SyncMember::new(PlaceId::TWO, flipped_stack, 1, [0.0, 0.0]).unwrap();
        assert_eq!(
            SyncController::new(PlaceId::ONE, vec![base.clone(), flipped]).unwrap_err(),
            SyncError::IncompatibleAxes
        );

        let perpendicular_stack = make_stack(
            "axes-perp",
            [0.0, 0.0, 0.0],
            &[0.0, 1.0, 2.0],
            [0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0],
            5,
            5,
        );
        let perpendicular =
            SyncMember::new(PlaceId::TWO, perpendicular_stack, 1, [0.0, 0.0]).unwrap();
        assert_eq!(
            SyncController::new(PlaceId::ONE, vec![base, perpendicular]).unwrap_err(),
            SyncError::IncompatibleAxes
        );
    }

    #[test]
    fn n15b_rejects_bad_groups_incompatible_geometry_and_non_numeric_inputs() {
        let base_stack = make_stack(
            "invalid-base",
            [0.0, 0.0, 0.0],
            &[0.0, 1.0, 2.0],
            IDENTITY,
            [1.0, 1.0],
            5,
            5,
        );
        let one = SyncMember::new(PlaceId::ONE, base_stack.clone(), 1, [0.0, 0.0]).unwrap();
        let two = SyncMember::new(PlaceId::TWO, base_stack.clone(), 1, [0.0, 0.0]).unwrap();

        assert_eq!(
            SyncController::new(PlaceId::ONE, vec![one.clone()]).unwrap_err(),
            SyncError::GroupSize
        );
        assert_eq!(
            SyncController::new(PlaceId::ONE, vec![one.clone(); 5]).unwrap_err(),
            SyncError::GroupSize
        );
        assert_eq!(
            SyncController::new(PlaceId::ONE, vec![one.clone(), one.clone()]).unwrap_err(),
            SyncError::DuplicatePlace
        );
        assert_eq!(
            SyncController::new(PlaceId::THREE, vec![one.clone(), two.clone()]).unwrap_err(),
            SyncError::UnknownPlace
        );

        let mut controller = SyncController::new(PlaceId::ONE, vec![one, two]).unwrap();
        assert_eq!(
            controller.set_leader(PlaceId::THREE).unwrap_err(),
            SyncError::UnknownPlace
        );
        assert_eq!(
            controller
                .set_correction(PlaceId::THREE, [0.0; 3])
                .unwrap_err(),
            SyncError::UnknownPlace
        );
        assert_eq!(controller.correction_mm(PlaceId::THREE), None);

        assert_eq!(
            controller
                .set_common_offset([f64::NAN, 0.0, 0.0])
                .unwrap_err(),
            SyncError::NonFinite
        );
        assert_eq!(controller.common_offset_mm(), [0.0; 3]);
        assert_eq!(
            controller.set_common_depth(f64::INFINITY).unwrap_err(),
            SyncError::NonFinite
        );
        assert_eq!(controller.common_offset_mm(), [0.0; 3]);
        assert_eq!(
            controller
                .set_correction(PlaceId::TWO, [0.0, 0.0, f64::NAN])
                .unwrap_err(),
            SyncError::NonFinite
        );
        assert_eq!(controller.correction_mm(PlaceId::TWO), Some([0.0; 3]));

        assert_eq!(
            SyncMember::new(PlaceId::ONE, base_stack.clone(), 1, [f64::NAN, 0.0]).unwrap_err(),
            SyncError::NonFinite
        );
        assert_eq!(
            SyncMember::new(PlaceId::ONE, base_stack.clone(), 1, [0.0, f64::INFINITY]).unwrap_err(),
            SyncError::NonFinite
        );
        assert_eq!(
            SyncMember::new(PlaceId::ONE, base_stack.clone(), 99, [0.0, 0.0]).unwrap_err(),
            SyncError::InvalidFrame
        );

        let mut malformed = base_stack.clone();
        malformed.axis_column = [0.0, 0.0, 0.0];
        assert_eq!(
            SyncMember::new(PlaceId::ONE, malformed, 1, [0.0, 0.0]).unwrap_err(),
            SyncError::Geometry(MprError::AmbiguousOrientation)
        );

        let one_frame = test_series(
            "one-frame",
            vec![test_frame(
                "one-frame-0",
                [0.0, 0.0, 0.0],
                IDENTITY,
                [1.0, 1.0],
                5,
                5,
            )],
        );
        assert_eq!(
            SyncMember::from_series(PlaceId::ONE, &one_frame, 0, [0.0, 0.0]).unwrap_err(),
            SyncError::Geometry(MprError::TooFewFrames)
        );

        let ambiguous = test_series(
            "ambiguous",
            vec![
                test_frame(
                    "ambiguous-0",
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                    [1.0, 1.0],
                    5,
                    5,
                ),
                test_frame(
                    "ambiguous-1",
                    [0.0, 0.0, 1.0],
                    [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                    [1.0, 1.0],
                    5,
                    5,
                ),
            ],
        );
        assert_eq!(
            SyncMember::from_series(PlaceId::ONE, &ambiguous, 0, [0.0, 0.0]).unwrap_err(),
            SyncError::Geometry(MprError::AmbiguousOrientation)
        );

        let non_finite_position = test_series(
            "non-finite-position",
            vec![
                test_frame("nan-0", [0.0, 0.0, 0.0], IDENTITY, [1.0, 1.0], 5, 5),
                test_frame("nan-1", [0.0, f64::NAN, 1.0], IDENTITY, [1.0, 1.0], 5, 5),
            ],
        );
        assert_eq!(
            SyncMember::from_series(PlaceId::ONE, &non_finite_position, 0, [0.0, 0.0]).unwrap_err(),
            SyncError::Geometry(MprError::NonFinite)
        );

        let non_finite_spacing = test_series(
            "non-finite-spacing",
            vec![
                test_frame(
                    "spacing-0",
                    [0.0, 0.0, 0.0],
                    IDENTITY,
                    [f64::NAN, 1.0],
                    5,
                    5,
                ),
                test_frame(
                    "spacing-1",
                    [0.0, 0.0, 1.0],
                    IDENTITY,
                    [f64::NAN, 1.0],
                    5,
                    5,
                ),
            ],
        );
        assert_eq!(
            SyncMember::from_series(PlaceId::ONE, &non_finite_spacing, 0, [0.0, 0.0]).unwrap_err(),
            SyncError::Geometry(MprError::NonFinite)
        );
    }
}
