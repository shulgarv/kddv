//! Position model of ordered parallel source frames in patient LPS.
//!
//! The model is built only from actual `ImagePositionPatient`,
//! `ImageOrientationPatient`, both `PixelSpacing` values and frame sizes. It
//! does not use `InstanceNumber`, `SliceThickness` or the catalog's
//! `projection_mm`. The regular N10 grid remains the exact fast path; shifted
//! and variable-step parallel stacks are described here and are not routed
//! through the old orthogonal volume builder.

use crate::mpr::MprError;
use crate::series::{normal_from_orientation, FrameRef, Series};

/// Unit length and orthogonality tolerance for IOP direction cosines.
pub const ORIENTATION_TOLERANCE: f64 = crate::series::ORIENTATION_TOLERANCE;
/// Absolute tolerance for each `PixelSpacing` component [mm].
pub const PIXEL_SPACING_TOLERANCE_MM: f64 = crate::series::PIXEL_SPACING_TOLERANCE_MM;
/// Maximum absolute lateral deviation from a regular grid line or linear
/// lateral-shift model, and minimum distinct depth separation [mm].
pub const POSITION_TOLERANCE_MM: f64 = 1e-3;
/// Slice-step uniformity: absolute + relative tolerance against the mean step.
pub const SLICE_STEP_REL_TOLERANCE: f64 = 1e-3;
pub const SLICE_STEP_ABS_TOLERANCE_MM: f64 = 1e-4;
/// Maximum supported depth gap between adjacent frames [mm]. Larger gaps are
/// rejected instead of interpolating across missing anatomy.
pub const MAX_SLICE_GAP_MM: f64 = 10.0;

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn norm(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn finite3(a: [f64; 3]) -> bool {
    a.iter().all(|value| value.is_finite())
}

fn normalize(a: [f64; 3]) -> Option<[f64; 3]> {
    if !finite3(a) {
        return None;
    }
    let length = norm(a);
    if !length.is_finite() || !(length > 0.0) {
        return None;
    }
    Some([a[0] / length, a[1] / length, a[2] / length])
}

/// Unit column/row directions and unit normal of one frame's IOP.
fn frame_vectors(orientation: [f64; 6]) -> Option<([f64; 3], [f64; 3], [f64; 3])> {
    if !orientation.iter().all(|value| value.is_finite()) {
        return None;
    }
    let normal = normal_from_orientation(orientation)?;
    let column = normalize([orientation[0], orientation[1], orientation[2]])?;
    let row = normalize([orientation[3], orientation[4], orientation[5]])?;
    Some((column, row, normal))
}

fn orientations_compatible(a: [f64; 6], b: [f64; 6]) -> bool {
    a.iter()
        .zip(b.iter())
        .all(|(x, y)| (x - y).abs() <= ORIENTATION_TOLERANCE)
}

fn spacing_compatible(a: [f64; 2], b: [f64; 2]) -> bool {
    (a[0] - b[0]).abs() <= PIXEL_SPACING_TOLERANCE_MM
        && (a[1] - b[1]).abs() <= PIXEL_SPACING_TOLERANCE_MM
}

/// Classification of the stack's parallel-frame geometry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliceStackClass {
    /// Regular normal depth and lateral offsets within the position tolerance:
    /// the exact orthogonal path N10.
    OrthogonalGrid,
    /// Regular normal depth with a constant lateral offset per unit depth
    /// (shear / gantry tilt); positions lie on a shifted 3D line.
    RegularLateralShift,
    /// Parallel frames with variable depth spacing and/or arbitrary known
    /// lateral offsets; interpolation uses the actual frame positions.
    ParallelVariable,
}

/// One source frame's actual plane and its position in the stack model.
#[derive(Clone, Debug, PartialEq)]
pub struct SlicePlane {
    /// Actual `ImagePositionPatient` (centre of pixel 0,0) in LPS.
    pub position: [f64; 3],
    /// Actual IOP preserved verbatim.
    pub orientation: [f64; 6],
    /// Unit direction of increasing column (first IOP triplet).
    pub column_dir: [f64; 3],
    /// Unit direction of increasing row (second IOP triplet).
    pub row_dir: [f64; 3],
    /// Unit normal `column_dir x row_dir`.
    pub normal: [f64; 3],
    /// DICOM `[row_spacing, column_spacing]` in millimetres.
    pub pixel_spacing: [f64; 2],
    pub columns: usize,
    pub rows: usize,
    /// Depth along the stack normal relative to the stack origin [mm].
    pub depth_mm: f64,
    /// Lateral offset relative to the origin along the reference stack
    /// column and row axes [mm].
    pub lateral_mm: [f64; 2],
    /// Physical image coverage in reference plane coordinates:
    /// `[min [u, v], max [u, v]]`, including the half-pixel outer border.
    pub bounds_mm: [[f64; 2]; 2],
}

impl SlicePlane {
    pub fn column_spacing_mm(&self) -> f64 {
        self.pixel_spacing[1]
    }

    pub fn row_spacing_mm(&self) -> f64 {
        self.pixel_spacing[0]
    }

    /// Patient LPS point of a continuous pixel coordinate on this frame's
    /// actual plane. Pixel centres are at integer coordinates; `(0,0)` is IPP.
    pub fn pixel_to_patient(&self, column: f64, row: f64) -> Option<[f64; 3]> {
        if !column.is_finite() || !row.is_finite() {
            return None;
        }
        let mut point = self.position;
        for axis in 0..3 {
            point[axis] += self.column_dir[axis] * column * self.pixel_spacing[1]
                + self.row_dir[axis] * row * self.pixel_spacing[0];
        }
        finite3(point).then_some(point)
    }

    /// Project a patient point onto this frame's plane and return continuous
    /// pixel coordinates `[column, row]`. Points off the plane are projected
    /// orthogonally; bounds/interpolation validity are the caller's concern.
    pub fn patient_to_pixel(&self, patient: [f64; 3]) -> Option<[f64; 2]> {
        if !finite3(patient) {
            return None;
        }
        let local = sub(patient, self.position);
        let column = dot(local, self.column_dir) / self.pixel_spacing[1];
        let row = dot(local, self.row_dir) / self.pixel_spacing[0];
        (column.is_finite() && row.is_finite()).then_some([column, row])
    }
}

/// Adjacent source frames around a depth, weighted by physical distances.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NeighborFrames {
    /// Frame at or below the requested depth.
    pub lower: usize,
    /// Frame at or above the requested depth; equals `lower` exactly on a
    /// source frame depth.
    pub upper: usize,
    /// Weight of `upper` in `[0, 1]` from physical depth distances.
    pub upper_weight: f64,
}

impl NeighborFrames {
    /// Weight of `lower`; `1` for an exact single frame.
    pub fn lower_weight(self) -> f64 {
        1.0 - self.upper_weight
    }
}

/// Validated model of ordered parallel source frames.
#[derive(Clone, Debug, PartialEq)]
pub struct SliceStack {
    pub class: SliceStackClass,
    /// First frame IPP in N04 order (reference origin for depth/lateral).
    pub origin: [f64; 3],
    /// Reference unit column, row and normal directions from the first frame.
    pub axis_column: [f64; 3],
    pub axis_row: [f64; 3],
    pub normal: [f64; 3],
    pub frames: Vec<SlicePlane>,
    /// Mean normal depth step; for regular classes it is the uniform step.
    pub mean_step_mm: f64,
    /// Lateral shift [column, row] per millimetre of depth for
    /// `RegularLateralShift`, zero for other classes.
    pub lateral_shift_per_depth: [f64; 2],
    /// True when every frame depth fits the uniform-step model within
    /// `SLICE_STEP_ABS_TOLERANCE_MM + SLICE_STEP_REL_TOLERANCE * mean_step`.
    pub uniform_depth: bool,
}

fn projected_bounds(
    plane_position: [f64; 3],
    column_dir: [f64; 3],
    row_dir: [f64; 3],
    pixel_spacing: [f64; 2],
    columns: usize,
    rows: usize,
    origin: [f64; 3],
    axis_column: [f64; 3],
    axis_row: [f64; 3],
) -> Option<[[f64; 2]; 2]> {
    let max_column = columns as f64 - 0.5;
    let max_row = rows as f64 - 0.5;
    let corners = [
        (-0.5, -0.5),
        (max_column, -0.5),
        (-0.5, max_row),
        (max_column, max_row),
    ];
    let mut min = [f64::INFINITY; 2];
    let mut max = [f64::NEG_INFINITY; 2];
    for (column, row) in corners {
        let mut point = plane_position;
        for axis in 0..3 {
            point[axis] += column_dir[axis] * column * pixel_spacing[1]
                + row_dir[axis] * row * pixel_spacing[0];
        }
        let delta = sub(point, origin);
        let uv = [dot(delta, axis_column), dot(delta, axis_row)];
        if !uv[0].is_finite() || !uv[1].is_finite() {
            return None;
        }
        for slot in 0..2 {
            min[slot] = min[slot].min(uv[slot]);
            max[slot] = max[slot].max(uv[slot]);
        }
    }
    (min.iter().all(|value| value.is_finite()) && max.iter().all(|value| value.is_finite()))
        .then_some([min, max])
}

impl SliceStack {
    pub fn from_series(series: &Series) -> Result<Self, MprError> {
        Self::from_frames(&series.frames)
    }

    /// Build the position model from frames in N04 depth order.
    pub fn from_frames(frames: &[FrameRef]) -> Result<Self, MprError> {
        if frames.len() < 2 {
            return Err(MprError::TooFewFrames);
        }
        let first = &frames[0];
        if first.rows == 0 || first.columns == 0 {
            return Err(MprError::IncompatibleGeometry);
        }
        if !finite3(first.position)
            || !first.orientation.iter().all(|value| value.is_finite())
            || !first.pixel_spacing.iter().all(|value| value.is_finite())
        {
            return Err(MprError::NonFinite);
        }
        if !(first.pixel_spacing[0] > 0.0 && first.pixel_spacing[1] > 0.0) {
            return Err(MprError::IncompatibleGeometry);
        }
        let first_vectors =
            frame_vectors(first.orientation).ok_or(MprError::AmbiguousOrientation)?;
        for frame in frames.iter().skip(1) {
            if !finite3(frame.position)
                || !frame.orientation.iter().all(|value| value.is_finite())
                || !frame.pixel_spacing.iter().all(|value| value.is_finite())
            {
                return Err(MprError::NonFinite);
            }
            if frame.rows != first.rows || frame.columns != first.columns {
                return Err(MprError::IncompatibleGeometry);
            }
            if !(frame.pixel_spacing[0] > 0.0 && frame.pixel_spacing[1] > 0.0)
                || !spacing_compatible(frame.pixel_spacing, first.pixel_spacing)
            {
                return Err(MprError::IncompatibleGeometry);
            }
            if !orientations_compatible(frame.orientation, first.orientation) {
                return Err(MprError::IncompatibleGeometry);
            }
            frame_vectors(frame.orientation).ok_or(MprError::AmbiguousOrientation)?;
        }

        let origin = first.position;
        let (axis_column, axis_row, normal) = first_vectors;
        let mut planes = Vec::with_capacity(frames.len());
        for frame in frames {
            let (column_dir, row_dir, frame_normal) =
                frame_vectors(frame.orientation).ok_or(MprError::AmbiguousOrientation)?;
            let delta = sub(frame.position, origin);
            if !finite3(delta) {
                return Err(MprError::NonFinite);
            }
            let depth_mm = dot(delta, normal);
            let lateral_mm = [dot(delta, axis_column), dot(delta, axis_row)];
            if !depth_mm.is_finite() || !lateral_mm[0].is_finite() || !lateral_mm[1].is_finite() {
                return Err(MprError::NonFinite);
            }
            let bounds_mm = projected_bounds(
                frame.position,
                column_dir,
                row_dir,
                frame.pixel_spacing,
                frame.columns,
                frame.rows,
                origin,
                axis_column,
                axis_row,
            )
            .ok_or(MprError::NonFinite)?;
            planes.push(SlicePlane {
                position: frame.position,
                orientation: frame.orientation,
                column_dir,
                row_dir,
                normal: frame_normal,
                pixel_spacing: frame.pixel_spacing,
                columns: frame.columns,
                rows: frame.rows,
                depth_mm,
                lateral_mm,
                bounds_mm,
            });
        }

        for index in 1..planes.len() {
            let gap = planes[index].depth_mm - planes[index - 1].depth_mm;
            if !gap.is_finite() {
                return Err(MprError::NonFinite);
            }
            if gap.abs() <= POSITION_TOLERANCE_MM {
                let distance = norm(sub(planes[index].position, planes[index - 1].position));
                if !distance.is_finite() {
                    return Err(MprError::NonFinite);
                }
                return Err(if distance <= POSITION_TOLERANCE_MM {
                    MprError::DuplicatePosition
                } else {
                    MprError::DuplicateDepth
                });
            }
            if gap < 0.0 {
                return Err(MprError::WrongOrder);
            }
            if gap > MAX_SLICE_GAP_MM {
                return Err(MprError::GapTooLarge);
            }
        }

        for index in 1..planes.len() {
            let previous = planes[index - 1].bounds_mm;
            let current = planes[index].bounds_mm;
            let overlap_u = current[1][0].min(previous[1][0]) - current[0][0].max(previous[0][0]);
            let overlap_v = current[1][1].min(previous[1][1]) - current[0][1].max(previous[0][1]);
            if !overlap_u.is_finite() || !overlap_v.is_finite() {
                return Err(MprError::NonFinite);
            }
            if overlap_u <= 0.0 || overlap_v <= 0.0 {
                return Err(MprError::NoOverlap);
            }
        }

        let slices = planes.len();
        let mean_step_mm = (planes[slices - 1].depth_mm - planes[0].depth_mm) / (slices - 1) as f64;
        if !mean_step_mm.is_finite() || !(mean_step_mm > 0.0) {
            return Err(MprError::IncompatibleGeometry);
        }
        let step_tolerance = SLICE_STEP_ABS_TOLERANCE_MM + SLICE_STEP_REL_TOLERANCE * mean_step_mm;
        let mut uniform_depth = true;
        for index in 1..slices {
            let delta = planes[index].depth_mm - planes[index - 1].depth_mm;
            let expected = index as f64 * mean_step_mm;
            if (delta - mean_step_mm).abs() > step_tolerance
                || (planes[index].depth_mm - expected).abs() > step_tolerance
            {
                uniform_depth = false;
                break;
            }
        }

        let lateral_within_grid = planes
            .iter()
            .all(|plane| plane.lateral_mm[0].hypot(plane.lateral_mm[1]) <= POSITION_TOLERANCE_MM);
        let lateral_steps_within_grid = planes.windows(2).all(|pair| {
            (pair[1].lateral_mm[0] - pair[0].lateral_mm[0])
                .hypot(pair[1].lateral_mm[1] - pair[0].lateral_mm[1])
                <= POSITION_TOLERANCE_MM
        });
        let mut class = SliceStackClass::ParallelVariable;
        let mut lateral_shift_per_depth = [0.0; 2];
        if uniform_depth && lateral_within_grid && lateral_steps_within_grid {
            class = SliceStackClass::OrthogonalGrid;
        } else if uniform_depth {
            let mut sum_tt = 0.0;
            let mut sum_tu = 0.0;
            let mut sum_tv = 0.0;
            for plane in &planes {
                let t = plane.depth_mm;
                sum_tt += t * t;
                sum_tu += t * plane.lateral_mm[0];
                sum_tv += t * plane.lateral_mm[1];
            }
            if !sum_tt.is_finite() || !sum_tu.is_finite() || !sum_tv.is_finite() {
                return Err(MprError::NonFinite);
            }
            if sum_tt > 0.0 {
                let slope = [sum_tu / sum_tt, sum_tv / sum_tt];
                if slope[0].is_finite() && slope[1].is_finite() {
                    let regular_shift = planes.iter().all(|plane| {
                        let du = plane.lateral_mm[0] - slope[0] * plane.depth_mm;
                        let dv = plane.lateral_mm[1] - slope[1] * plane.depth_mm;
                        du.hypot(dv) <= POSITION_TOLERANCE_MM
                    });
                    if regular_shift {
                        class = SliceStackClass::RegularLateralShift;
                        lateral_shift_per_depth = slope;
                    }
                }
            }
        }

        Ok(Self {
            class,
            origin,
            axis_column,
            axis_row,
            normal,
            frames: planes,
            mean_step_mm,
            lateral_shift_per_depth,
            uniform_depth,
        })
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    pub fn frame(&self, index: usize) -> Option<&SlicePlane> {
        self.frames.get(index)
    }

    /// Depth of a patient point relative to the first frame, along the stack
    /// normal [mm].
    pub fn projection(&self, patient: [f64; 3]) -> Option<f64> {
        if !finite3(patient) {
            return None;
        }
        let depth = dot(sub(patient, self.origin), self.normal);
        depth.is_finite().then_some(depth)
    }

    pub fn frame_depth(&self, index: usize) -> Option<f64> {
        Some(self.frames.get(index)?.depth_mm)
    }

    pub fn pixel_to_patient(&self, frame_index: usize, column: f64, row: f64) -> Option<[f64; 3]> {
        self.frames.get(frame_index)?.pixel_to_patient(column, row)
    }

    pub fn patient_to_pixel(&self, frame_index: usize, patient: [f64; 3]) -> Option<[f64; 2]> {
        self.frames.get(frame_index)?.patient_to_pixel(patient)
    }

    /// Adjacent real frames around a depth. Returns `None` outside the
    /// covered depth range; no extrapolation is performed.
    pub fn bracket_by_depth(&self, depth_mm: f64) -> Option<NeighborFrames> {
        if !depth_mm.is_finite() || self.frames.len() < 2 {
            return None;
        }
        let first = self.frames.first()?.depth_mm;
        let last = self.frames.last()?.depth_mm;
        if depth_mm < first || depth_mm > last {
            return None;
        }
        let index = self
            .frames
            .partition_point(|frame| frame.depth_mm < depth_mm);
        if index < self.frames.len() && self.frames[index].depth_mm == depth_mm {
            return Some(NeighborFrames {
                lower: index,
                upper: index,
                upper_weight: 0.0,
            });
        }
        let upper = index;
        let lower = upper.checked_sub(1)?;
        let lower_depth = self.frames[lower].depth_mm;
        let upper_depth = self.frames[upper].depth_mm;
        let span = upper_depth - lower_depth;
        if !span.is_finite() || !(span > 0.0) {
            return None;
        }
        let weight = ((depth_mm - lower_depth) / span).clamp(0.0, 1.0);
        weight.is_finite().then_some(NeighborFrames {
            lower,
            upper,
            upper_weight: weight,
        })
    }

    pub fn bracket_by_patient(&self, patient: [f64; 3]) -> Option<NeighborFrames> {
        self.bracket_by_depth(self.projection(patient)?)
    }

    /// Source frame nearest to a depth by projection; exact distance ties
    /// choose the smaller frame index.
    pub fn nearest_frame_index_for_depth(&self, depth_mm: f64) -> Option<usize> {
        if !depth_mm.is_finite() {
            return None;
        }
        let mut best: Option<(usize, f64)> = None;
        for (index, frame) in self.frames.iter().enumerate() {
            let distance = (frame.depth_mm - depth_mm).abs();
            if !distance.is_finite() {
                continue;
            }
            if best.is_none_or(|(_, previous)| distance < previous) {
                best = Some((index, distance));
            }
        }
        best.map(|(index, _)| index)
    }

    pub fn nearest_frame_index_for_patient(&self, patient: [f64; 3]) -> Option<usize> {
        self.nearest_frame_index_for_depth(self.projection(patient)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mpr::VolumeGeometry;
    use crate::source::FrameSource;
    use std::path::PathBuf;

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
            // Deliberately unrelated to geometry: the model must use IPP/IOP.
            instance_number: Some(9999),
            projection_mm: 123_456.0,
            position,
            orientation,
            pixel_spacing,
            rows,
            columns,
        }
    }

    fn test_series(frames: Vec<FrameRef>) -> Series {
        Series {
            study_instance_uid: "study".to_string(),
            series_instance_uid: "series".to_string(),
            series_number: Some(1),
            frames,
        }
    }

    fn ref_dot(a: [f64; 3], b: [f64; 3]) -> f64 {
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    }

    fn ref_cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    }

    fn ref_unit(a: [f64; 3]) -> [f64; 3] {
        let length = ref_dot(a, a).sqrt();
        [a[0] / length, a[1] / length, a[2] / length]
    }

    fn ref_normal(orientation: [f64; 6]) -> [f64; 3] {
        ref_unit(ref_cross(
            [orientation[0], orientation[1], orientation[2]],
            [orientation[3], orientation[4], orientation[5]],
        ))
    }

    fn ref_add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
        [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
    }

    fn ref_scale(a: [f64; 3], scale: f64) -> [f64; 3] {
        [a[0] * scale, a[1] * scale, a[2] * scale]
    }

    fn ref_frame_position(
        origin: [f64; 3],
        orientation: [f64; 6],
        depth: f64,
        lateral: [f64; 2],
    ) -> [f64; 3] {
        let column = [orientation[0], orientation[1], orientation[2]];
        let row = [orientation[3], orientation[4], orientation[5]];
        let normal = ref_normal(orientation);
        let point = ref_add(origin, ref_scale(normal, depth));
        let point = ref_add(point, ref_scale(column, lateral[0]));
        ref_add(point, ref_scale(row, lateral[1]))
    }

    fn ref_pixel(
        position: [f64; 3],
        orientation: [f64; 6],
        pixel_spacing: [f64; 2],
        column: f64,
        row: f64,
    ) -> [f64; 3] {
        let column_dir = [orientation[0], orientation[1], orientation[2]];
        let row_dir = [orientation[3], orientation[4], orientation[5]];
        let mut point = position;
        for axis in 0..3 {
            point[axis] += column_dir[axis] * column * pixel_spacing[1]
                + row_dir[axis] * row * pixel_spacing[0];
        }
        point
    }

    fn assert_close(actual: f64, expected: f64, tolerance: f64, label: &str) {
        assert!(
            (actual - expected).abs() <= tolerance,
            "{label}: {actual} vs {expected} (tol {tolerance})"
        );
    }

    #[test]
    fn n11g_regular_grid_maps_both_normals_permuted_axes_and_rounding_noise() {
        let angle = 20.0_f64.to_radians();
        let (sin, cos) = angle.sin_cos();
        let orientations = [
            [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            [1.0, 0.0, 0.0, 0.0, -1.0, 0.0],
            [-1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            [0.0, 1.0, 0.0, 1.0, 0.0, 0.0],
            [0.0, -1.0, 0.0, 1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.8, 0.0, 0.6],
            [0.0, 0.0, 1.0, 0.0, 1.0, 0.0],
            [1.0, 0.0, 0.0, 0.0, cos, sin],
        ];
        let origin = [10.5, -3.25, 4.75];
        let columns = 4usize;
        let rows = 3usize;
        let pixel_spacing = [0.6, 0.8];
        let slice_step = 1.25;
        let slices = 5usize;
        let round = |value: f64| (value * 10_000.0).round() / 10_000.0;
        let mut positive_z = false;
        let mut negative_z = false;
        for orientation in orientations {
            let column_dir = [orientation[0], orientation[1], orientation[2]];
            let row_dir = [orientation[3], orientation[4], orientation[5]];
            let normal = ref_normal(orientation);
            if normal[2] > 0.0 {
                positive_z = true;
            } else if normal[2] < 0.0 {
                negative_z = true;
            }
            let frames: Vec<FrameRef> = (0..slices)
                .map(|index| {
                    let nominal = ref_frame_position(
                        origin,
                        orientation,
                        index as f64 * slice_step,
                        [0.0, 0.0],
                    );
                    let position = [round(nominal[0]), round(nominal[1]), round(nominal[2])];
                    test_frame(
                        &format!("grid-{index}"),
                        position,
                        orientation,
                        pixel_spacing,
                        rows,
                        columns,
                    )
                })
                .collect();
            let stack =
                SliceStack::from_series(&test_series(frames.clone())).expect("regular grid model");
            assert_eq!(
                stack.class,
                SliceStackClass::OrthogonalGrid,
                "{orientation:?}"
            );
            assert!(stack.uniform_depth, "{orientation:?}");
            assert_eq!(stack.origin, origin);
            assert_close(stack.mean_step_mm, slice_step, 2e-3, "mean step");
            for axis in 0..3 {
                assert_close(stack.normal[axis], normal[axis], 1e-12, "normal");
                assert_close(stack.axis_column[axis], column_dir[axis], 1e-12, "column");
                assert_close(stack.axis_row[axis], row_dir[axis], 1e-12, "row");
            }
            for (index, frame) in stack.frames.iter().enumerate() {
                let input = &frames[index];
                assert_eq!(frame.position, input.position);
                assert_eq!(frame.orientation, orientation);
                assert_eq!(frame.pixel_spacing, pixel_spacing);
                assert_eq!(frame.columns, columns);
                assert_eq!(frame.rows, rows);
                let delta = [
                    input.position[0] - origin[0],
                    input.position[1] - origin[1],
                    input.position[2] - origin[2],
                ];
                let expected_depth = ref_dot(delta, normal);
                let expected_lateral = [ref_dot(delta, column_dir), ref_dot(delta, row_dir)];
                assert_close(frame.depth_mm, expected_depth, 1e-9, "depth");
                assert_close(frame.lateral_mm[0], expected_lateral[0], 1e-9, "lat u");
                assert_close(frame.lateral_mm[1], expected_lateral[1], 1e-9, "lat v");
                for (column, row) in [
                    (0.0, 0.0),
                    (columns as f64 - 1.0, 0.0),
                    (0.0, rows as f64 - 1.0),
                    (1.25, 0.75),
                ] {
                    let expected =
                        ref_pixel(input.position, orientation, pixel_spacing, column, row);
                    let actual = frame.pixel_to_patient(column, row).unwrap();
                    for axis in 0..3 {
                        assert_close(actual[axis], expected[axis], 1e-9, "pixel patient");
                    }
                    let pixel = frame.patient_to_pixel(expected).unwrap();
                    assert_close(pixel[0], column, 1e-9, "pixel column");
                    assert_close(pixel[1], row, 1e-9, "pixel row");
                    assert_eq!(stack.pixel_to_patient(index, column, row).unwrap(), actual);
                    assert_eq!(stack.patient_to_pixel(index, expected).unwrap(), pixel);
                }
            }
        }
        assert!(positive_z && negative_z, "both normal signs covered");
    }

    #[test]
    fn n11g_regular_shear_uses_depth_slope_and_accumulated_residuals() {
        let orientation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let origin = [1.0, 2.0, 3.0];
        let step = 1.5;
        let shift = [0.45, -0.3];
        let frames: Vec<FrameRef> = (0..6)
            .map(|index| {
                let position = ref_frame_position(
                    origin,
                    orientation,
                    index as f64 * step,
                    [index as f64 * shift[0], index as f64 * shift[1]],
                );
                test_frame(
                    &format!("shear-{index}"),
                    position,
                    orientation,
                    [0.7, 0.9],
                    4,
                    5,
                )
            })
            .collect();
        let stack = SliceStack::from_series(&test_series(frames)).expect("shear model");
        assert_eq!(stack.class, SliceStackClass::RegularLateralShift);
        assert!(stack.uniform_depth);
        assert_close(
            stack.lateral_shift_per_depth[0],
            shift[0] / step,
            1e-12,
            "slope u",
        );
        assert_close(
            stack.lateral_shift_per_depth[1],
            shift[1] / step,
            1e-12,
            "slope v",
        );
        for (index, frame) in stack.frames.iter().enumerate() {
            assert_close(
                frame.lateral_mm[0],
                index as f64 * shift[0],
                1e-12,
                "lateral u",
            );
            assert_close(
                frame.lateral_mm[1],
                index as f64 * shift[1],
                1e-12,
                "lateral v",
            );
        }

        // Each adjacent drift is below 0.001 mm, but the accumulated shift is
        // above it: this is a regular shift, never the orthogonal grid.
        let drift_frames: Vec<FrameRef> = (0..5)
            .map(|index| {
                let position = ref_frame_position(
                    origin,
                    orientation,
                    index as f64 * 2.0,
                    [index as f64 * 0.0004, 0.0],
                );
                test_frame(
                    &format!("drift-{index}"),
                    position,
                    orientation,
                    [0.7, 0.9],
                    4,
                    5,
                )
            })
            .collect();
        let drift = SliceStack::from_series(&test_series(drift_frames)).expect("drift model");
        assert_eq!(drift.class, SliceStackClass::RegularLateralShift);
        assert_ne!(drift.class, SliceStackClass::OrthogonalGrid);
        assert!(drift.frames[4].lateral_mm[0] > POSITION_TOLERANCE_MM);
        assert_close(
            drift.lateral_shift_per_depth[0],
            0.0002,
            1e-12,
            "drift slope",
        );

        // Residual vector [0, 1, -2, 1] is orthogonal to uniform depths
        // [0, 1, 2, 3], so the fitted slope is unchanged and the maximum
        // residual is 2*c. Check both sides of the 0.001 mm boundary.
        let residual_stack = |scale: f64| {
            let c = scale * POSITION_TOLERANCE_MM;
            let residual = [0.0, c, -2.0 * c, c];
            let frames: Vec<FrameRef> = (0..4)
                .map(|index| {
                    let depth = index as f64;
                    let lateral_u = 0.35 * depth + residual[index];
                    let position = ref_frame_position(origin, orientation, depth, [lateral_u, 0.0]);
                    test_frame(
                        &format!("residual-{index}"),
                        position,
                        orientation,
                        [0.7, 0.9],
                        4,
                        5,
                    )
                })
                .collect();
            SliceStack::from_series(&test_series(frames)).expect("residual geometry")
        };
        let inside = residual_stack(0.45);
        assert_eq!(inside.class, SliceStackClass::RegularLateralShift);
        let outside = residual_stack(0.55);
        assert_eq!(outside.class, SliceStackClass::ParallelVariable);
        assert!(outside.uniform_depth);

        // Non-linear lateral drift with all adjacent steps below 0.001 mm:
        // only the accumulated residual from the linear model reveals it.
        let nonlinear_lateral: Vec<FrameRef> = (0..21)
            .map(|index| {
                let depth = index as f64 * 2.0;
                let lateral_u = 2.4e-5 * (index * index) as f64;
                let position = ref_frame_position(origin, orientation, depth, [lateral_u, 0.0]);
                test_frame(
                    &format!("nonlinear-{index}"),
                    position,
                    orientation,
                    [0.7, 0.9],
                    4,
                    5,
                )
            })
            .collect();
        for pair in nonlinear_lateral.windows(2) {
            let delta = pair[1].position[0] - pair[0].position[0];
            assert!(
                delta.abs() <= POSITION_TOLERANCE_MM,
                "adjacent drift {delta}"
            );
        }
        let nonlinear =
            SliceStack::from_series(&test_series(nonlinear_lateral)).expect("nonlinear stack");
        assert_eq!(nonlinear.class, SliceStackClass::ParallelVariable);
        assert!(nonlinear.uniform_depth);

        // Small accumulated depth curvature, every adjacent delta still within
        // the per-step tolerance, but the global grid residual exceeds it.
        let depth_frames: Vec<FrameRef> = (0..21)
            .map(|index| {
                let depth = 1.5 * index as f64 + 2.0e-5 * (index * index) as f64;
                let position = ref_frame_position(origin, orientation, depth, [0.0, 0.0]);
                test_frame(
                    &format!("depth-{index}"),
                    position,
                    orientation,
                    [0.7, 0.9],
                    4,
                    5,
                )
            })
            .collect();
        let depth_stack = SliceStack::from_series(&test_series(depth_frames)).expect("depth stack");
        let mean = depth_stack.mean_step_mm;
        let step_tolerance = SLICE_STEP_ABS_TOLERANCE_MM + SLICE_STEP_REL_TOLERANCE * mean;
        for pair in depth_stack.frames.windows(2) {
            assert!(
                (pair[1].depth_mm - pair[0].depth_mm - mean).abs() <= step_tolerance,
                "per-step delta"
            );
        }
        assert!(!depth_stack.uniform_depth);
        assert_eq!(depth_stack.class, SliceStackClass::ParallelVariable);
    }

    #[test]
    fn n11g_variable_spacing_and_offsets_bracket_neighbors_and_nearest_by_projection() {
        for orientation in [
            [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            [0.0, 1.0, 0.0, 0.8, 0.0, 0.6],
        ] {
            let origin = [2.0, -5.0, 9.0];
            let depths = [0.0, 0.8, 2.3, 8.5];
            let laterals = [[0.0, 0.0], [0.2, -0.1], [0.5, 0.3], [0.3, 0.4]];
            let orientation_frames: Vec<FrameRef> = depths
                .iter()
                .zip(laterals.iter())
                .enumerate()
                .map(|(index, (depth, lateral))| {
                    let position = ref_frame_position(origin, orientation, *depth, *lateral);
                    test_frame(
                        &format!("variable-{index}"),
                        position,
                        orientation,
                        [0.8, 0.7],
                        6,
                        8,
                    )
                })
                .collect();
            let stack = SliceStack::from_series(&test_series(orientation_frames.clone()))
                .expect("variable stack");
            assert_eq!(stack.class, SliceStackClass::ParallelVariable);
            assert!(!stack.uniform_depth);
            assert_close(stack.mean_step_mm, 8.5 / 3.0, 1e-12, "mean step");
            for (index, frame) in stack.frames.iter().enumerate() {
                assert_close(frame.depth_mm, depths[index], 1e-9, "depth");
                assert_close(frame.lateral_mm[0], laterals[index][0], 1e-9, "lateral u");
                assert_close(frame.lateral_mm[1], laterals[index][1], 1e-9, "lateral v");
            }
            let frame = &stack.frames[1];
            assert_close(frame.bounds_mm[0][0], 0.2 - 0.35, 1e-9, "bounds min u");
            assert_close(frame.bounds_mm[0][1], -0.1 - 0.4, 1e-9, "bounds min v");
            assert_close(
                frame.bounds_mm[1][1],
                -0.1 + 5.5 * 0.8,
                1e-9,
                "bounds max v",
            );

            let normal = ref_normal(orientation);
            let column = [orientation[0], orientation[1], orientation[2]];
            let row = [orientation[3], orientation[4], orientation[5]];
            let point = ref_add(
                ref_add(
                    ref_add(origin, ref_scale(normal, 1.3)),
                    ref_scale(column, 0.1),
                ),
                ref_scale(row, -0.2),
            );
            let bracket = stack.bracket_by_patient(point).expect("bracket");
            assert_eq!((bracket.lower, bracket.upper), (1, 2));
            assert_close(
                bracket.upper_weight,
                (1.3 - 0.8) / (2.3 - 0.8),
                1e-12,
                "upper weight",
            );
            assert_close(
                bracket.lower_weight(),
                (2.3 - 1.3) / (2.3 - 0.8),
                1e-12,
                "lower weight",
            );
            for expected in 0..4 {
                let depth = stack.frame_depth(expected).unwrap();
                let exact = stack.bracket_by_depth(depth).expect("exact frame");
                assert_eq!((exact.lower, exact.upper), (expected, expected));
                assert_eq!(exact.upper_weight, 0.0);
            }
            let first_depth = stack.frame_depth(0).unwrap();
            let last_depth = stack.frame_depth(3).unwrap();
            assert!(stack.bracket_by_depth(first_depth - 1e-6).is_none());
            assert!(stack.bracket_by_depth(last_depth + 1e-6).is_none());
            assert!(stack.bracket_by_depth(f64::NAN).is_none());

            assert_eq!(stack.nearest_frame_index_for_depth(0.4001), Some(1));
            assert_eq!(stack.nearest_frame_index_for_depth(1.3), Some(1));
            assert_eq!(stack.nearest_frame_index_for_depth(100.0), Some(3));
            assert_eq!(stack.nearest_frame_index_for_depth(f64::NAN), None);
            assert_eq!(stack.nearest_frame_index_for_patient(point), Some(1));
            assert_eq!(
                stack.nearest_frame_index_for_patient([f64::NAN, 0.0, 0.0]),
                None
            );

            let mapping_frame = &stack.frames[2];
            for (column_pixel, row_pixel) in [(0.0, 0.0), (2.5, 1.25), (7.0, 5.0)] {
                let expected = ref_pixel(
                    orientation_frames[2].position,
                    orientation,
                    [0.8, 0.7],
                    column_pixel,
                    row_pixel,
                );
                let actual = mapping_frame
                    .pixel_to_patient(column_pixel, row_pixel)
                    .unwrap();
                for axis in 0..3 {
                    assert_close(actual[axis], expected[axis], 1e-9, "pixel mapping");
                }
                assert_close(mapping_frame.normal[0], normal[0], 1e-12, "frame normal x");
                assert_close(mapping_frame.normal[2], normal[2], 1e-12, "frame normal z");
                let pixel = mapping_frame.patient_to_pixel(expected).unwrap();
                assert_close(pixel[0], column_pixel, 1e-9, "inverse column");
                assert_close(pixel[1], row_pixel, 1e-9, "inverse row");
            }
        }

        // Exact equal distances choose the lower frame index.
        let orientation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let tie_frames: Vec<FrameRef> = (0..3)
            .map(|index| {
                test_frame(
                    &format!("tie-{index}"),
                    [0.0, 0.0, index as f64 * 2.0],
                    orientation,
                    [0.8, 0.7],
                    6,
                    8,
                )
            })
            .collect();
        let tie = SliceStack::from_series(&test_series(tie_frames)).expect("tie stack");
        assert_eq!(tie.nearest_frame_index_for_depth(1.0), Some(0));
        assert_eq!(tie.nearest_frame_index_for_depth(3.0), Some(1));
        assert_eq!(
            tie.nearest_frame_index_for_patient([0.0, 0.0, 1.0]),
            Some(0)
        );
    }

    fn frame_stack(
        orientation: [f64; 6],
        positions: &[[f64; 3]],
        pixel_spacing: [f64; 2],
        rows: usize,
        columns: usize,
    ) -> Result<SliceStack, MprError> {
        let frames = positions
            .iter()
            .enumerate()
            .map(|(index, position)| {
                test_frame(
                    &format!("case-{index}"),
                    *position,
                    orientation,
                    pixel_spacing,
                    rows,
                    columns,
                )
            })
            .collect();
        SliceStack::from_series(&test_series(frames))
    }

    #[test]
    fn n11g_gap_overlap_duplicate_and_compatibility_rejections() {
        let orientation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let spacing = [1.0, 1.0];
        let origin = [0.0, 0.0, 0.0];
        let pos =
            |depth: f64, lateral: [f64; 2]| ref_frame_position(origin, orientation, depth, lateral);

        // Gap boundary in physical millimetres.
        assert!(frame_stack(
            orientation,
            &[pos(0.0, [0.0, 0.0]), pos(MAX_SLICE_GAP_MM, [0.0, 0.0])],
            spacing,
            3,
            4,
        )
        .is_ok());
        assert_eq!(
            frame_stack(
                orientation,
                &[
                    pos(0.0, [0.0, 0.0]),
                    pos(MAX_SLICE_GAP_MM + POSITION_TOLERANCE_MM, [0.0, 0.0]),
                ],
                spacing,
                3,
                4,
            ),
            Err(MprError::GapTooLarge)
        );

        // Duplicate position and separate frames sharing the same depth.
        assert_eq!(
            frame_stack(
                orientation,
                &[
                    pos(0.0, [0.0, 0.0]),
                    pos(0.5 * POSITION_TOLERANCE_MM, [0.0, 0.0]),
                ],
                spacing,
                3,
                4,
            ),
            Err(MprError::DuplicatePosition)
        );
        assert_eq!(
            frame_stack(
                orientation,
                &[
                    pos(0.0, [0.0, 0.0]),
                    pos(
                        0.5 * POSITION_TOLERANCE_MM,
                        [2.0 * POSITION_TOLERANCE_MM, 0.0]
                    ),
                ],
                spacing,
                3,
                4,
            ),
            Err(MprError::DuplicateDepth)
        );
        assert_eq!(
            frame_stack(
                orientation,
                &[pos(0.0, [0.0, 0.0]), pos(-1.0, [0.0, 0.0])],
                spacing,
                3,
                4,
            ),
            Err(MprError::WrongOrder)
        );

        // In-plane coverage overlap in both lateral axes.
        assert_eq!(
            frame_stack(
                orientation,
                &[pos(0.0, [0.0, 0.0]), pos(1.0, [4.0, 0.0])],
                spacing,
                3,
                4,
            ),
            Err(MprError::NoOverlap)
        );
        assert_eq!(
            frame_stack(
                orientation,
                &[pos(0.0, [0.0, 0.0]), pos(1.0, [0.0, 3.0])],
                spacing,
                3,
                4,
            ),
            Err(MprError::NoOverlap)
        );
        assert_eq!(
            frame_stack(
                orientation,
                &[pos(0.0, [0.0, 0.0]), pos(1.0, [4.0, 1.0])],
                spacing,
                3,
                4,
            ),
            Err(MprError::NoOverlap)
        );
        let just_overlapping = frame_stack(
            orientation,
            &[pos(0.0, [0.0, 0.0]), pos(1.0, [3.99, 2.99])],
            spacing,
            3,
            4,
        )
        .expect("small positive overlap");
        assert_eq!(just_overlapping.class, SliceStackClass::RegularLateralShift);

        // Orientation and spacing tolerance boundaries and incompatible sizes.
        let small_angle = 0.5 * ORIENTATION_TOLERANCE;
        let (sin, cos) = small_angle.sin_cos();
        let inside_orientation = [cos, sin, 0.0, -sin, cos, 0.0];
        let frames_inside_orientation = vec![
            test_frame("inside-a", pos(0.0, [0.0, 0.0]), orientation, spacing, 3, 4),
            test_frame(
                "inside-b",
                pos(1.0, [0.0, 0.0]),
                inside_orientation,
                spacing,
                3,
                4,
            ),
        ];
        assert!(SliceStack::from_series(&test_series(frames_inside_orientation)).is_ok());
        let large_angle = 2.0 * ORIENTATION_TOLERANCE;
        let (sin, cos) = large_angle.sin_cos();
        let outside_orientation = [cos, sin, 0.0, -sin, cos, 0.0];
        let frames_outside_orientation = vec![
            test_frame("inside-a", pos(0.0, [0.0, 0.0]), orientation, spacing, 3, 4),
            test_frame(
                "inside-b",
                pos(1.0, [0.0, 0.0]),
                outside_orientation,
                spacing,
                3,
                4,
            ),
        ];
        assert_eq!(
            SliceStack::from_series(&test_series(frames_outside_orientation)),
            Err(MprError::IncompatibleGeometry)
        );
        let inside_spacing = [spacing[0], spacing[1] + 0.5 * PIXEL_SPACING_TOLERANCE_MM];
        let frames_inside_spacing = vec![
            test_frame(
                "spacing-a",
                pos(0.0, [0.0, 0.0]),
                orientation,
                spacing,
                3,
                4,
            ),
            test_frame(
                "spacing-b",
                pos(1.0, [0.0, 0.0]),
                orientation,
                inside_spacing,
                3,
                4,
            ),
        ];
        assert!(SliceStack::from_series(&test_series(frames_inside_spacing)).is_ok());
        let outside_spacing = [spacing[0], spacing[1] + 2.0 * PIXEL_SPACING_TOLERANCE_MM];
        let frames_outside_spacing = vec![
            test_frame(
                "spacing-a",
                pos(0.0, [0.0, 0.0]),
                orientation,
                spacing,
                3,
                4,
            ),
            test_frame(
                "spacing-b",
                pos(1.0, [0.0, 0.0]),
                orientation,
                outside_spacing,
                3,
                4,
            ),
        ];
        assert_eq!(
            SliceStack::from_series(&test_series(frames_outside_spacing)),
            Err(MprError::IncompatibleGeometry)
        );
        let different_sizes = vec![
            test_frame("size-a", pos(0.0, [0.0, 0.0]), orientation, spacing, 3, 4),
            test_frame("size-b", pos(1.0, [0.0, 0.0]), orientation, spacing, 3, 5),
        ];
        assert_eq!(
            SliceStack::from_series(&test_series(different_sizes)),
            Err(MprError::IncompatibleGeometry)
        );

        let bad_orientation = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        assert_eq!(
            frame_stack(
                bad_orientation,
                &[pos(0.0, [0.0, 0.0]), pos(1.0, [0.0, 0.0])],
                spacing,
                3,
                4,
            ),
            Err(MprError::AmbiguousOrientation)
        );
        assert_eq!(
            frame_stack(
                orientation,
                &[[f64::NAN, 0.0, 0.0], pos(1.0, [0.0, 0.0])],
                spacing,
                3,
                4,
            ),
            Err(MprError::NonFinite)
        );
        assert_eq!(
            frame_stack(orientation, &[pos(0.0, [0.0, 0.0])], spacing, 3, 4),
            Err(MprError::TooFewFrames)
        );
        assert_eq!(
            frame_stack(
                orientation,
                &[pos(0.0, [0.0, 0.0]), pos(1.0, [0.0, 0.0])],
                [0.0, 1.0],
                3,
                4,
            ),
            Err(MprError::IncompatibleGeometry)
        );

        // A common oblique IOP tilt is not a lateral IPP shift when positions
        // advance along that tilted normal.
        let angle = 30.0_f64.to_radians();
        let (sin, cos) = angle.sin_cos();
        let oblique = [1.0, 0.0, 0.0, 0.0, cos, sin];
        let oblique_frames: Vec<FrameRef> = (0..4)
            .map(|index| {
                test_frame(
                    &format!("oblique-{index}"),
                    ref_frame_position(origin, oblique, index as f64 * 1.2, [0.0, 0.0]),
                    oblique,
                    spacing,
                    3,
                    4,
                )
            })
            .collect();
        let oblique_stack =
            SliceStack::from_series(&test_series(oblique_frames)).expect("oblique grid");
        assert_eq!(oblique_stack.class, SliceStackClass::OrthogonalGrid);
        assert!(oblique_stack.normal[2] < 0.9);
        for frame in &oblique_stack.frames {
            assert_close(frame.lateral_mm[0], 0.0, 1e-12, "oblique lateral u");
            assert_close(frame.lateral_mm[1], 0.0, 1e-12, "oblique lateral v");
        }
        // The same tilted IOP stepped along patient Z has a real lateral IPP
        // component relative to its normal and is classified as a shift.
        let oblique_z_frames: Vec<FrameRef> = (0..4)
            .map(|index| {
                test_frame(
                    &format!("oblique-z-{index}"),
                    [origin[0], origin[1], origin[2] + index as f64 * 1.2],
                    oblique,
                    spacing,
                    3,
                    4,
                )
            })
            .collect();
        let oblique_z_stack = SliceStack::from_series(&test_series(oblique_z_frames))
            .expect("oblique patient-z step");
        assert_eq!(oblique_z_stack.class, SliceStackClass::RegularLateralShift);
        assert_close(
            oblique_z_stack.lateral_shift_per_depth[1],
            sin / cos,
            1e-12,
            "oblique patient-z lateral slope",
        );
        assert!(VolumeGeometry::from_series(&test_series(vec![
            test_frame("legacy-a", pos(0.0, [0.0, 0.0]), orientation, spacing, 3, 4,),
            test_frame("legacy-b", pos(1.0, [2.0, 0.0]), orientation, spacing, 3, 4,),
        ]))
        .is_err());
    }

    #[test]
    fn n11g_legacy_volume_geometry_rejects_new_classes_with_concrete_reason() {
        let orientation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let origin = [0.0, 0.0, 0.0];
        let spacing = [1.0, 1.0];
        let make = |positions: &[[f64; 3]]| {
            let frames = positions
                .iter()
                .enumerate()
                .map(|(index, position)| {
                    test_frame(
                        &format!("legacy-{index}"),
                        *position,
                        orientation,
                        spacing,
                        3,
                        4,
                    )
                })
                .collect();
            test_series(frames)
        };
        let shifted = make(&[
            ref_frame_position(origin, orientation, 0.0, [0.0, 0.0]),
            ref_frame_position(origin, orientation, 1.0, [0.5, 0.0]),
        ]);
        assert_eq!(
            VolumeGeometry::from_series(&shifted),
            Err(MprError::LateralShift)
        );
        let variable = make(&[
            ref_frame_position(origin, orientation, 0.0, [0.0, 0.0]),
            ref_frame_position(origin, orientation, 1.0, [0.0, 0.0]),
            ref_frame_position(origin, orientation, 2.5, [0.0, 0.0]),
        ]);
        assert_eq!(
            VolumeGeometry::from_series(&variable),
            Err(MprError::IrregularStep)
        );
        let regular = make(&[
            ref_frame_position(origin, orientation, 0.0, [0.0, 0.0]),
            ref_frame_position(origin, orientation, 1.25, [0.0, 0.0]),
            ref_frame_position(origin, orientation, 2.5, [0.0, 0.0]),
        ]);
        let geometry = VolumeGeometry::from_series(&regular).expect("N10 regular grid");
        assert_eq!(geometry.dimensions, [4, 3, 3]);
        assert_close(geometry.spacing_mm[2], 1.25, 1e-12, "N10 spacing");
    }
}
