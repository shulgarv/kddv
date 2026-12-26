//! Arbitrary-orientation MPR geometry (N11j): a shared patient-LPS point and
//! three mutually perpendicular, right-handed plane frames. The module is
//! pure CPU geometry plus an explicit navigation model; it does not handle
//! keys, egui, W/C or rendering.
//!
//! Axis conventions for N11k/N11l:
//! - Patient points and steps are millimetres in DICOM LPS.
//! - Every plane frame has unit, mutually perpendicular `column`, `row` and
//!   `normal` with `column x row = normal`. Image columns increase to the
//!   right of the screen and rows increase down the screen; this is the same
//!   right-handed convention as `mpr::PlaneGeometry`.
//! - A positive rotation angle in degrees is a right-hand rotation about the
//!   active plane normal `column x row`, which is clockwise on the active
//!   image because image rows point down. It keeps the active plane frame and
//!   its image fixed and rotates the two other planes and their intersections.
//! - `intersection_direction(a, b)` is the unit direction of `normal_a x
//!   normal_b` through the common point; the sign of a line is not drawn and
//!   may be ignored by callers.
//! - A plane grid is anchored to the projections of all source pixel centres
//!   onto its local axes. Its step along a unit local direction is
//!   `1 / sum(|dot(direction, reference_axis_i)| / spacing_i)`: it exactly
//!   reproduces base axis spacings, never advances farther than one source
//!   interval along any reference axis and never coarsens to fit a limit.
//!   Plane counts use `ceil(span / step - 1e-9) + 1`; grids whose area exceeds
//!   `MPR_MAX_PLANE_PIXELS` return `SampleError::PlaneTooLarge` instead of
//!   lowering resolution. `plane_sample_bytes` includes `f64` HU values and
//!   the one-bit N11h/N11i0 coverage mask.
//! - A plane whose frame and plane offset exactly match a base series plane
//!   keeps the direct N10/N11b/N11i grid (`PlanePath::SourceFrame` or
//!   `PlanePath::SeriesPlane`) and is never re-interpolated. Other planes are
//!   sampled directly from source HU through N11h (`PlanePath::Sampled`) with
//!   the explicit coverage mask.
//! - Reset restores the exact series basis, not a world basis. Snapping along
//!   the active base normal chooses the nearest base plane; for the axial
//!   projection that is the nearest actual source frame by IPP depth (ties
//!   choose the smaller index), for sagittal/coronal the nearest original
//!   grid plane (ties also choose the smaller index). The common point keeps
//!   its two in-plane physical coordinates and only moves along the normal.
//! - Navigation shifts the point along a local normal or in the local plane
//!   in physical millimetres, clamped to the physical source coverage box,
//!   without rounding the common point to a source voxel.

use crate::cancel::CancelFlag;
use crate::frame::Image;
use crate::mpr::{
    plane_sample_bytes, MprVolume, PlaneGeometry, PlaneKind, PlaneSampleSpec, SampleError,
    MPR_MAX_PLANE_PIXELS, SAMPLE_EXACT_TOLERANCE_MM,
};

const AXIS_TOLERANCE: f64 = 1e-9;
const BASIS_SNAP_TOLERANCE: f64 = 1e-12;
const RANGE_EPSILON_MM: f64 = 1e-12;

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

fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: [f64; 3], factor: f64) -> [f64; 3] {
    [a[0] * factor, a[1] * factor, a[2] * factor]
}

fn norm(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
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

fn cross_normalized(a: [f64; 3], b: [f64; 3]) -> Option<[f64; 3]> {
    normalize(cross(a, b))
}

fn rotate_about_axis(vector: [f64; 3], axis: [f64; 3], angle_rad: f64) -> [f64; 3] {
    let (sin, cos) = angle_rad.sin_cos();
    let along = dot(axis, vector);
    let perpendicular = cross(axis, vector);
    [
        vector[0] * cos + perpendicular[0] * sin + axis[0] * along * (1.0 - cos),
        vector[1] * cos + perpendicular[1] * sin + axis[1] * along * (1.0 - cos),
        vector[2] * cos + perpendicular[2] * sin + axis[2] * along * (1.0 - cos),
    ]
}

fn project_perpendicular(vector: [f64; 3], axis: [f64; 3]) -> Option<[f64; 3]> {
    let along = dot(vector, axis);
    normalize(sub(vector, scale(axis, along)))
}

fn kind_index(kind: PlaneKind) -> usize {
    match kind {
        PlaneKind::Axial => 0,
        PlaneKind::Sagittal => 1,
        PlaneKind::Coronal => 2,
    }
}

const KINDS: [PlaneKind; 3] = [PlaneKind::Axial, PlaneKind::Sagittal, PlaneKind::Coronal];

/// Right-handed screen frame of one plane: `column x row = normal`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlaneAxes {
    pub column: [f64; 3],
    pub row: [f64; 3],
    pub normal: [f64; 3],
}

impl PlaneAxes {
    /// Orthonormalize a plane geometry's directions without mirroring it.
    /// The normal is always `column x row`.
    pub fn from_geometry(geometry: &PlaneGeometry) -> Option<Self> {
        let column = normalize(geometry.column_dir())?;
        let raw_row = normalize(geometry.row_dir())?;
        let row = project_perpendicular(raw_row, column)?;
        let normal = cross_normalized(column, row)?;
        Some(Self {
            column,
            row,
            normal,
        })
    }

    fn is_orthonormal(&self) -> bool {
        let unit_column = (norm(self.column) - 1.0).abs() <= AXIS_TOLERANCE;
        let unit_row = (norm(self.row) - 1.0).abs() <= AXIS_TOLERANCE;
        let unit_normal = (norm(self.normal) - 1.0).abs() <= AXIS_TOLERANCE;
        let orthogonal = dot(self.column, self.row).abs() <= AXIS_TOLERANCE
            && dot(self.column, self.normal).abs() <= AXIS_TOLERANCE
            && dot(self.row, self.normal).abs() <= AXIS_TOLERANCE;
        let right_handed = self
            .normal
            .iter()
            .zip(cross(self.column, self.row).iter())
            .all(|(left, right)| (left - right).abs() <= AXIS_TOLERANCE);
        unit_column && unit_row && unit_normal && orthogonal && right_handed
    }

    fn matches(&self, other: &Self) -> bool {
        let close = |a: [f64; 3], b: [f64; 3]| {
            (0..3).all(|axis| (a[axis] - b[axis]).abs() <= AXIS_TOLERANCE)
        };
        close(self.column, other.column)
            && close(self.row, other.row)
            && close(self.normal, other.normal)
    }
}

/// Physical line of intersection of two planes through the common point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlaneLine {
    pub point: [f64; 3],
    pub direction: [f64; 3],
}

/// The same intersection line in the active plane's continuous pixel
/// coordinates: `point` is the common point in `[column, row]` pixels and
/// `direction` is a unit vector in column/row pixel units (rows point down).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PixelLine {
    pub point: [f64; 2],
    pub direction: [f64; 2],
}

/// Displacement ranges in millimetres from the current common point along a
/// plane's local column, row and normal axes. Each range is `[min, max]` and
/// contains zero while the point is inside the source coverage box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MovementRanges {
    pub column: (f64, f64),
    pub row: (f64, f64),
    pub normal: (f64, f64),
}

/// Which existing path a physical plane grid takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlanePath {
    /// Exact original source frame (N10/N11i direct path).
    SourceFrame(usize),
    /// Exact original orthogonal section grid of the volume.
    SeriesPlane { kind: PlaneKind, index: usize },
    /// New physical plane sampled directly from source HU through N11h.
    Sampled,
}

/// Stable geometry key for panel/measurement caches. Floating values are
/// quantized with an explicit rule: positions and spacings to 1e-6 mm,
/// directions to 1e-9. Identical constructed planes yield identical keys;
/// any change larger than half a quantum yields a different key. The key
/// includes the projection kind and whether values are interpolated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PlaneGeometryKey {
    kind: PlaneKind,
    columns: usize,
    rows: usize,
    column_step_q: i64,
    row_step_q: i64,
    position_q: [i64; 3],
    column_dir_q: [i64; 3],
    row_dir_q: [i64; 3],
    interpolated: bool,
}

fn quantize(value: f64, scale: f64) -> i64 {
    let scaled = value * scale;
    if !scaled.is_finite() {
        return 0;
    }
    scaled.round().clamp(i64::MIN as f64, i64::MAX as f64) as i64
}

impl PlaneGeometryKey {
    pub fn kind(&self) -> PlaneKind {
        self.kind
    }

    pub fn is_interpolated(&self) -> bool {
        self.interpolated
    }

    pub fn columns(&self) -> usize {
        self.columns
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    pub fn column_spacing_mm(&self) -> f64 {
        self.column_step_q as f64 / 1_000_000.0
    }

    pub fn row_spacing_mm(&self) -> f64 {
        self.row_step_q as f64 / 1_000_000.0
    }

    pub fn position(&self) -> [f64; 3] {
        self.position_q.map(|value| value as f64 / 1_000_000.0)
    }

    pub fn column_dir(&self) -> [f64; 3] {
        self.column_dir_q
            .map(|value| value as f64 / 1_000_000_000.0)
    }

    pub fn row_dir(&self) -> [f64; 3] {
        self.row_dir_q.map(|value| value as f64 / 1_000_000_000.0)
    }

    /// Orthonormal plane frame reconstructed from the quantized directions.
    pub fn plane_frame(&self) -> Option<PlaneAxes> {
        let column = normalize(self.column_dir())?;
        let raw_row = normalize(self.row_dir())?;
        let row = project_perpendicular(raw_row, column)?;
        let normal = cross_normalized(column, row)?;
        let frame = PlaneAxes {
            column,
            row,
            normal,
        };
        frame.is_orthonormal().then_some(frame)
    }

    /// Physical pixel spacing `[row_spacing, column_spacing]` in millimetres,
    /// matching DICOM `PixelSpacing` order used by measurements.
    pub fn pixel_spacing_mm(&self) -> [f64; 2] {
        [
            self.row_step_q as f64 / 1_000_000.0,
            self.column_step_q as f64 / 1_000_000.0,
        ]
    }

    pub fn from_plane(plane: &ObliquePlane) -> Self {
        Self {
            kind: plane.kind,
            columns: plane.columns,
            rows: plane.rows,
            column_step_q: quantize(plane.column_spacing_mm, 1e6),
            row_step_q: quantize(plane.row_spacing_mm, 1e6),
            position_q: plane.position.map(|value| quantize(value, 1e6)),
            column_dir_q: plane.column_dir.map(|value| quantize(value, 1e9)),
            row_dir_q: plane.row_dir.map(|value| quantize(value, 1e9)),
            interpolated: plane.interpolated,
        }
    }
}

/// Physical description of one plane through the common patient point.
#[derive(Clone, Debug, PartialEq)]
pub struct ObliquePlane {
    pub kind: PlaneKind,
    pub columns: usize,
    pub rows: usize,
    pub column_spacing_mm: f64,
    pub row_spacing_mm: f64,
    /// Patient LPS position of pixel centre `(0, 0)`.
    pub position: [f64; 3],
    pub column_dir: [f64; 3],
    pub row_dir: [f64; 3],
    pub normal: [f64; 3],
    /// Common point in continuous `[column, row]` pixel coordinates.
    pub point_pixel: [f64; 2],
    /// Rotation of this plane's normal from its base series normal, degrees.
    pub tilt_from_base_deg: f64,
    /// True when values are interpolated in patient coordinates (N11h/N11i).
    pub interpolated: bool,
    pub path: PlanePath,
}

impl ObliquePlane {
    pub fn spec(&self) -> PlaneSampleSpec {
        PlaneSampleSpec {
            origin: self.position,
            column_dir: self.column_dir,
            row_dir: self.row_dir,
            column_step_mm: self.column_spacing_mm,
            row_step_mm: self.row_spacing_mm,
            columns: self.columns,
            rows: self.rows,
        }
    }

    pub fn identity(&self) -> PlaneGeometryKey {
        PlaneGeometryKey::from_plane(self)
    }

    /// Controlled CPU bytes of one sampled plane: `f64` HU slots plus the
    /// one-bit coverage mask from N11h/N11i0. Direct paths still report the
    /// same upper-bound storage so N11f budgeting stays comparable.
    pub fn sample_bytes(&self) -> Option<usize> {
        plane_sample_bytes(self.columns, self.rows)
    }

    pub fn pixel_patient_position(&self, column: f64, row: f64) -> [f64; 3] {
        let mut point = self.position;
        for axis in 0..3 {
            point[axis] += self.column_dir[axis] * column * self.column_spacing_mm
                + self.row_dir[axis] * row * self.row_spacing_mm;
        }
        point
    }

    pub fn patient_to_pixel(&self, patient: [f64; 3]) -> [f64; 2] {
        let local = sub(patient, self.position);
        [
            dot(local, self.column_dir) / self.column_spacing_mm,
            dot(local, self.row_dir) / self.row_spacing_mm,
        ]
    }

    pub fn pixel_line_from_direction(
        &self,
        point: [f64; 3],
        direction: [f64; 3],
    ) -> Option<PixelLine> {
        if !finite3(point) || !finite3(direction) {
            return None;
        }
        let image_point = self.patient_to_pixel(point);
        let raw = [
            dot(direction, self.column_dir) / self.column_spacing_mm,
            dot(direction, self.row_dir) / self.row_spacing_mm,
        ];
        let length = (raw[0] * raw[0] + raw[1] * raw[1]).sqrt();
        if !image_point[0].is_finite()
            || !image_point[1].is_finite()
            || !length.is_finite()
            || !(length > 0.0)
        {
            return None;
        }
        Some(PixelLine {
            point: image_point,
            direction: [raw[0] / length, raw[1] / length],
        })
    }

    /// Produce the display/measurement image for this plane. Coinciding
    /// source/base grids use the previous direct path without re-interpolation;
    /// all other planes are resliced directly from source HU through N11h with
    /// its explicit coverage mask.
    pub fn sample_image(
        &self,
        volume: &MprVolume,
        cancel: &CancelFlag,
    ) -> Result<Image, SampleError> {
        match self.path {
            PlanePath::SourceFrame(index) => volume
                .plane_image(PlaneKind::Axial, index, cancel)?
                .ok_or(SampleError::Geometry),
            PlanePath::SeriesPlane { kind, index } => volume
                .plane_image(kind, index, cancel)?
                .ok_or(SampleError::Geometry),
            PlanePath::Sampled => {
                let sampled = volume.sample_plane_spec(&self.spec(), cancel)?;
                sampled.into_image().ok_or(SampleError::Geometry)
            }
        }
    }
}

/// Shared orthonormal triad of the three MPR planes and its exact base
/// orientation from the loaded series (N10/N11i).
#[derive(Clone, Debug, PartialEq)]
pub struct MprOrientation {
    base: [PlaneAxes; 3],
    current: [PlaneAxes; 3],
}

impl MprOrientation {
    /// Initialize from the real base plane geometries of the loaded volume.
    /// The base orientation is the series basis, never a standard world basis.
    pub fn from_volume(volume: &MprVolume) -> Option<Self> {
        let mut base = [PlaneAxes {
            column: [1.0, 0.0, 0.0],
            row: [0.0, 1.0, 0.0],
            normal: [0.0, 0.0, 1.0],
        }; 3];
        for (slot, kind) in KINDS.into_iter().enumerate() {
            let geometry = volume.plane_geometry(kind, 0)?;
            let axes = PlaneAxes::from_geometry(&geometry)?;
            if !axes.is_orthonormal() {
                return None;
            }
            base[slot] = axes;
        }
        for first in 0..3 {
            for second in (first + 1)..3 {
                if dot(base[first].normal, base[second].normal).abs() > AXIS_TOLERANCE {
                    return None;
                }
            }
        }
        Some(Self {
            base,
            current: base,
        })
    }

    /// Build an orientation that places `kind` exactly at `frame`, keeping
    /// the volume's real series basis for reset. A saved measurement stores
    /// one plane frame, which determines the rotation of the whole triad.
    pub fn from_plane_frame(volume: &MprVolume, kind: PlaneKind, frame: PlaneAxes) -> Option<Self> {
        if !frame.is_orthonormal() {
            return None;
        }
        let base = Self::from_volume(volume)?;
        let reference = base.frame(kind);
        let transform = |vector: [f64; 3]| -> [f64; 3] {
            let along = [
                dot(vector, reference.column),
                dot(vector, reference.row),
                dot(vector, reference.normal),
            ];
            add(
                add(scale(frame.column, along[0]), scale(frame.row, along[1])),
                scale(frame.normal, along[2]),
            )
        };
        let mut current = base.current;
        for (slot, base_frame) in base.current.iter().enumerate() {
            let column = normalize(transform(base_frame.column))?;
            let row = normalize(transform(base_frame.row))?;
            let normal = normalize(transform(base_frame.normal))?;
            let axes = PlaneAxes {
                column,
                row,
                normal,
            };
            if !axes.is_orthonormal() || (slot == kind_index(kind) && !axes.matches(&frame)) {
                return None;
            }
            current[slot] = axes;
        }
        // The requested frame is the one whose key is being restored; keep
        // its reconstructed directions instead of a rounded copy.
        current[kind_index(kind)] = frame;
        Some(Self {
            base: base.base,
            current,
        })
    }

    /// Build an orientation from the volume's series base and an already
    /// corrected Axial/Sagittal/Coronal frame triad (N16b pair bases). The
    /// base stays the real series basis so reset remains exact.
    pub fn from_frames(volume: &MprVolume, frames: [PlaneAxes; 3]) -> Option<Self> {
        let volume_orientation = Self::from_volume(volume)?;
        if !frames.iter().all(PlaneAxes::is_orthonormal) {
            return None;
        }
        for first in 0..3 {
            for second in (first + 1)..3 {
                if dot(frames[first].normal, frames[second].normal).abs() > 1e-6 {
                    return None;
                }
            }
        }
        Some(Self {
            base: volume_orientation.base,
            current: frames,
        })
    }

    pub fn base_frame(&self, kind: PlaneKind) -> PlaneAxes {
        self.base[kind_index(kind)]
    }

    pub fn frame(&self, kind: PlaneKind) -> PlaneAxes {
        self.current[kind_index(kind)]
    }

    pub fn is_series_basis(&self) -> bool {
        self.current == self.base
    }

    /// Restore the exact base series orientation. Returns true if the current
    /// orientation changed.
    pub fn reset(&mut self) -> bool {
        if self.is_series_basis() {
            return false;
        }
        self.current = self.base;
        true
    }

    /// Rotate the two non-active planes around the active plane normal through
    /// the common point. The active frame is left bit-exact, so its image does
    /// not move. A positive angle in degrees is clockwise on the active image
    /// (right-hand rotation about `column x row`). Returns false for zero,
    /// non-finite or degenerate input.
    pub fn rotate(&mut self, active: PlaneKind, angle_deg: f64) -> bool {
        if !angle_deg.is_finite() || angle_deg == 0.0 {
            return false;
        }
        let active_index = kind_index(active);
        let active_normal = self.current[active_index].normal;
        if !finite3(active_normal) || (norm(active_normal) - 1.0).abs() > AXIS_TOLERANCE {
            return false;
        }
        let mut others = [0usize; 2];
        let mut others_len = 0usize;
        for (index, _) in KINDS.iter().enumerate() {
            if index != active_index {
                others[others_len] = index;
                others_len += 1;
            }
        }
        let first = others[0];
        let second = others[1];
        let first_normal = self.current[first].normal;
        let second_normal = self.current[second].normal;
        if dot(active_normal, first_normal).abs() > AXIS_TOLERANCE
            || dot(active_normal, second_normal).abs() > AXIS_TOLERANCE
            || dot(first_normal, second_normal).abs() > AXIS_TOLERANCE
        {
            return false;
        }
        let handedness = if dot(cross(active_normal, first_normal), second_normal) >= 0.0 {
            1.0
        } else {
            -1.0
        };
        let angle_rad = angle_deg.to_radians();
        let rotated: [PlaneAxes; 3] = {
            let mut result = self.current;
            for index in 0..3 {
                if index == active_index {
                    continue;
                }
                let frame = self.current[index];
                result[index] = PlaneAxes {
                    column: rotate_about_axis(frame.column, active_normal, angle_rad),
                    row: rotate_about_axis(frame.row, active_normal, angle_rad),
                    normal: rotate_about_axis(frame.normal, active_normal, angle_rad),
                };
            }
            result
        };
        let Some(new_first_normal) = project_perpendicular(rotated[first].normal, active_normal)
        else {
            return false;
        };
        let Some(new_second_normal) = cross_normalized(active_normal, new_first_normal) else {
            return false;
        };
        let new_second_normal = scale(new_second_normal, handedness);
        let new_first_normal = normalize(new_first_normal).unwrap_or(first_normal);
        let new_second_normal = normalize(new_second_normal).unwrap_or(second_normal);
        let mut next = self.current;
        next[active_index] = self.current[active_index];
        for (index, new_normal) in [(first, new_first_normal), (second, new_second_normal)] {
            let Some(column) = project_perpendicular(rotated[index].column, new_normal) else {
                return false;
            };
            let Some(row) = cross_normalized(new_normal, column) else {
                return false;
            };
            if dot(row, rotated[index].row) < -0.5 {
                return false;
            }
            next[index] = PlaneAxes {
                column,
                row,
                normal: new_normal,
            };
            if !next[index].is_orthonormal() {
                return false;
            }
        }
        if !next[first].is_orthonormal() || !next[second].is_orthonormal() {
            return false;
        }
        let mut snapped = true;
        for index in 0..3 {
            let base_frame = self.base[index];
            for (frame, base_frame) in [
                (next[index].column, base_frame.column),
                (next[index].row, base_frame.row),
                (next[index].normal, base_frame.normal),
            ] {
                for axis in 0..3 {
                    if (frame[axis] - base_frame[axis]).abs() > BASIS_SNAP_TOLERANCE {
                        snapped = false;
                        break;
                    }
                }
                if !snapped {
                    break;
                }
            }
            if !snapped {
                break;
            }
        }
        if snapped {
            self.current = self.base;
        } else {
            self.current = next;
        }
        true
    }

    /// Unit direction of the intersection line of two planes. Since all
    /// planes pass through the common point, the line itself is this point
    /// plus a multiple of this direction.
    pub fn intersection_direction(&self, first: PlaneKind, second: PlaneKind) -> Option<[f64; 3]> {
        if first == second {
            return None;
        }
        cross_normalized(self.frame(first).normal, self.frame(second).normal)
    }

    pub fn intersection_line(
        &self,
        first: PlaneKind,
        second: PlaneKind,
        point: [f64; 3],
    ) -> Option<PlaneLine> {
        let direction = self.intersection_direction(first, second)?;
        finite3(point).then_some(PlaneLine { point, direction })
    }

    fn reference_axes(volume: &MprVolume) -> Option<[[f64; 3]; 3]> {
        let geometry = &volume.geometry;
        let axes = [geometry.axis_x, geometry.axis_y, geometry.axis_z];
        if axes
            .iter()
            .all(|axis| finite3(*axis) && (norm(*axis) - 1.0).abs() <= 1e-6)
            && [
                dot(axes[0], axes[1]),
                dot(axes[0], axes[2]),
                dot(axes[1], axes[2]),
            ]
            .iter()
            .all(|value| value.abs() <= 1e-6)
            && geometry
                .spacing_mm
                .iter()
                .all(|spacing| spacing.is_finite() && *spacing > 0.0)
        {
            Some(axes)
        } else {
            None
        }
    }

    /// Physical sample step for a unit direction in patient space.
    pub fn physical_step(volume: &MprVolume, direction: [f64; 3]) -> Option<f64> {
        let unit = normalize(direction)?;
        let geometry = &volume.geometry;
        let axes = Self::reference_axes(volume)?;
        let mut density = 0.0_f64;
        for (axis, spacing) in axes.iter().zip(geometry.spacing_mm.iter()) {
            density += dot(unit, *axis).abs() / *spacing;
        }
        if !density.is_finite() || !(density > 0.0) {
            return None;
        }
        let step = 1.0 / density;
        (step.is_finite() && step > 0.0).then_some(step)
    }

    fn source_position(volume: &MprVolume, slice: usize) -> [f64; 3] {
        if let Some(position) = volume.geometry.source_positions.get(slice) {
            return *position;
        }
        volume.geometry.voxel_to_patient([0.0, 0.0, slice as f64])
    }

    fn nearest_source_frame_index(volume: &MprVolume, point: [f64; 3]) -> Option<usize> {
        if let Some(index) = volume.nearest_source_frame_index(point) {
            return Some(index);
        }
        if !finite3(point) {
            return None;
        }
        let geometry = &volume.geometry;
        let normal = geometry.axis_z;
        let projection = dot(point, normal);
        if !projection.is_finite() {
            return None;
        }
        let mut best: Option<(usize, f64)> = None;
        for slice in 0..geometry.dimensions[2] {
            let position = Self::source_position(volume, slice);
            let frame_projection = dot(position, normal);
            if !frame_projection.is_finite() {
                continue;
            }
            let distance = (frame_projection - projection).abs();
            if best.is_none_or(|(_, previous)| distance < previous) {
                best = Some((slice, distance));
            }
        }
        best.map(|(index, _)| index)
    }

    fn nearest_grid_index(
        volume: &MprVolume,
        point: [f64; 3],
        kind: PlaneKind,
        normal: [f64; 3],
    ) -> Option<usize> {
        let dimension = volume.plane_dimension(kind);
        if dimension == 0 {
            return None;
        }
        let start = volume
            .plane_index_for_patient(kind, point)
            .unwrap_or(0)
            .min(dimension - 1);
        let target = dot(point, normal);
        let mut candidates = [Some(start), None, None];
        if start > 0 {
            candidates[1] = Some(start - 1);
        }
        if start + 1 < dimension {
            candidates[2] = Some(start + 1);
        }
        let mut best: Option<(usize, f64)> = None;
        for candidate in candidates.into_iter().flatten() {
            let Some(geometry) = volume.plane_geometry(kind, candidate) else {
                continue;
            };
            let offset = dot(geometry.position, normal);
            let distance = (offset - target).abs();
            if !distance.is_finite() {
                continue;
            }
            let replace = match best {
                None => true,
                Some((best_index, best_distance)) => {
                    distance < best_distance - 1e-12
                        || ((distance - best_distance).abs() <= 1e-12 && candidate < best_index)
                }
            };
            if replace {
                best = Some((candidate, distance));
            }
        }
        best.map(|(index, _)| index)
    }

    fn base_plane_match(
        &self,
        volume: &MprVolume,
        point: [f64; 3],
        requested: PlaneKind,
    ) -> Option<(PlanePath, PlaneGeometry)> {
        if !finite3(point) {
            return None;
        }
        let frame = self.frame(requested);
        let mut order = [requested, requested, requested];
        let mut slot = 0usize;
        for kind in KINDS {
            if kind != requested {
                order[slot] = kind;
                slot += 1;
            }
        }
        order[2] = requested;
        for base_kind in order {
            let index = match base_kind {
                PlaneKind::Axial => Self::nearest_source_frame_index(volume, point)?,
                _ => {
                    let base_normal = self.base[kind_index(base_kind)].normal;
                    Self::nearest_grid_index(volume, point, base_kind, base_normal)?
                }
            };
            let geometry = volume.plane_geometry(base_kind, index)?;
            let axes = PlaneAxes::from_geometry(&geometry)?;
            if !frame.matches(&axes) {
                continue;
            }
            let Some(raw_normal) = normalize(geometry.normal) else {
                continue;
            };
            let offset = dot(sub(point, geometry.position), raw_normal).abs();
            if offset > SAMPLE_EXACT_TOLERANCE_MM {
                continue;
            }
            let path = match base_kind {
                PlaneKind::Axial => PlanePath::SourceFrame(index),
                _ => PlanePath::SeriesPlane {
                    kind: base_kind,
                    index,
                },
            };
            return Some((path, geometry));
        }
        None
    }

    /// Build the physical plane through `point` for one projection.
    pub fn plane(
        &self,
        volume: &MprVolume,
        point: [f64; 3],
        kind: PlaneKind,
    ) -> Result<ObliquePlane, SampleError> {
        if !finite3(point) {
            return Err(SampleError::Geometry);
        }
        let frame = self.frame(kind);
        if !frame.is_orthonormal() {
            return Err(SampleError::Geometry);
        }
        let base = self.base[kind_index(kind)];
        let tilt = dot(frame.normal, base.normal)
            .clamp(-1.0, 1.0)
            .acos()
            .to_degrees();
        if let Some((path, geometry)) = self.base_plane_match(volume, point, kind) {
            let point_pixel = [
                dot(sub(point, geometry.position), frame.column) / geometry.column_spacing_mm,
                dot(sub(point, geometry.position), frame.row) / geometry.row_spacing_mm,
            ];
            if !point_pixel[0].is_finite() || !point_pixel[1].is_finite() {
                return Err(SampleError::Geometry);
            }
            let plane = ObliquePlane {
                kind,
                columns: geometry.columns,
                rows: geometry.rows,
                column_spacing_mm: geometry.column_spacing_mm,
                row_spacing_mm: geometry.row_spacing_mm,
                position: geometry.position,
                column_dir: frame.column,
                row_dir: frame.row,
                normal: frame.normal,
                point_pixel,
                tilt_from_base_deg: tilt,
                interpolated: geometry.interpolated,
                path,
            };
            if plane.sample_bytes().is_none() {
                return Err(SampleError::Overflow);
            }
            if plane
                .columns
                .checked_mul(plane.rows)
                .is_none_or(|pixels| pixels == 0 || pixels > MPR_MAX_PLANE_PIXELS)
            {
                return Err(SampleError::PlaneTooLarge);
            }
            return Ok(plane);
        }
        Self::reference_axes(volume).ok_or(SampleError::Geometry)?;
        let geometry = &volume.geometry;
        let columns_axis = frame.column;
        let rows_axis = frame.row;
        let column_step =
            Self::physical_step(volume, columns_axis).ok_or(SampleError::InvalidPlane)?;
        let row_step = Self::physical_step(volume, rows_axis).ok_or(SampleError::InvalidPlane)?;
        let [columns_count, rows_count, _] = geometry.dimensions;
        if columns_count == 0 || rows_count == 0 || geometry.dimensions[2] == 0 {
            return Err(SampleError::Geometry);
        }
        let [col_spacing, row_spacing, _] = geometry.spacing_mm;
        let mut min_column = f64::INFINITY;
        let mut max_column = f64::NEG_INFINITY;
        let mut min_row = f64::INFINITY;
        let mut max_row = f64::NEG_INFINITY;
        for slice in 0..geometry.dimensions[2] {
            let base_position = Self::source_position(volume, slice);
            for (cx, cy) in [
                (0.0_f64, 0.0_f64),
                ((columns_count - 1) as f64, 0.0),
                (0.0, (rows_count - 1) as f64),
                ((columns_count - 1) as f64, (rows_count - 1) as f64),
            ] {
                let corner = add(
                    add(base_position, scale(geometry.axis_x, cx * col_spacing)),
                    scale(geometry.axis_y, cy * row_spacing),
                );
                let column_projection = dot(corner, columns_axis);
                let row_projection = dot(corner, rows_axis);
                if !column_projection.is_finite() || !row_projection.is_finite() {
                    return Err(SampleError::Geometry);
                }
                min_column = min_column.min(column_projection);
                max_column = max_column.max(column_projection);
                min_row = min_row.min(row_projection);
                max_row = max_row.max(row_projection);
            }
        }
        let grid_count = |minimum: f64, maximum: f64, step: f64| -> Result<usize, SampleError> {
            let span = maximum - minimum;
            if !span.is_finite() || span < 0.0 {
                return Err(SampleError::Geometry);
            }
            let ratio = span / step;
            if !ratio.is_finite() {
                return Err(SampleError::Overflow);
            }
            let count = (ratio - 1e-9).ceil().max(0.0) + 1.0;
            if !count.is_finite() || count > MPR_MAX_PLANE_PIXELS as f64 {
                return Err(SampleError::PlaneTooLarge);
            }
            Ok(count as usize)
        };
        let columns = grid_count(min_column, max_column, column_step)?;
        let rows = grid_count(min_row, max_row, row_step)?;
        let pixels = columns.checked_mul(rows).ok_or(SampleError::Overflow)?;
        if pixels == 0 || pixels > MPR_MAX_PLANE_PIXELS {
            return Err(SampleError::PlaneTooLarge);
        }
        if plane_sample_bytes(columns, rows).is_none() {
            return Err(SampleError::Overflow);
        }
        let point_column = dot(point, columns_axis);
        let point_row = dot(point, rows_axis);
        let position = add(
            point,
            add(
                scale(columns_axis, min_column - point_column),
                scale(rows_axis, min_row - point_row),
            ),
        );
        if !finite3(position) {
            return Err(SampleError::Geometry);
        }
        let point_pixel = [
            (point_column - min_column) / column_step,
            (point_row - min_row) / row_step,
        ];
        if !point_pixel[0].is_finite() || !point_pixel[1].is_finite() {
            return Err(SampleError::Geometry);
        }
        Ok(ObliquePlane {
            kind,
            columns,
            rows,
            column_spacing_mm: column_step,
            row_spacing_mm: row_step,
            position,
            column_dir: frame.column,
            row_dir: frame.row,
            normal: frame.normal,
            point_pixel,
            tilt_from_base_deg: tilt,
            interpolated: true,
            path: PlanePath::Sampled,
        })
    }

    /// Physical source coverage box in reference coordinates: min/max of all
    /// source pixel centres (never an extrapolated half-pixel border).
    fn reference_bounds(volume: &MprVolume) -> Option<([f64; 3], [f64; 3])> {
        let axes = Self::reference_axes(volume)?;
        let geometry = &volume.geometry;
        let [columns, rows, slices] = geometry.dimensions;
        if columns == 0 || rows == 0 || slices == 0 {
            return None;
        }
        let origin = geometry.origin;
        let [col_spacing, row_spacing, _] = geometry.spacing_mm;
        let mut minimum = [f64::INFINITY; 3];
        let mut maximum = [f64::NEG_INFINITY; 3];
        for slice in 0..slices {
            let base_position = Self::source_position(volume, slice);
            let delta = sub(base_position, origin);
            let base_reference = [
                dot(delta, axes[0]),
                dot(delta, axes[1]),
                dot(delta, axes[2]),
            ];
            for (cx, cy) in [
                (0.0_f64, 0.0_f64),
                ((columns - 1) as f64, 0.0),
                (0.0, (rows - 1) as f64),
                ((columns - 1) as f64, (rows - 1) as f64),
            ] {
                let reference = [
                    base_reference[0] + cx * col_spacing,
                    base_reference[1] + cy * row_spacing,
                    base_reference[2],
                ];
                for axis in 0..3 {
                    if !reference[axis].is_finite() {
                        return None;
                    }
                    minimum[axis] = minimum[axis].min(reference[axis]);
                    maximum[axis] = maximum[axis].max(reference[axis]);
                }
            }
        }
        if minimum.iter().any(|value| !value.is_finite())
            || maximum.iter().any(|value| !value.is_finite())
            || (0..3).any(|axis| minimum[axis] > maximum[axis])
        {
            return None;
        }
        Some((minimum, maximum))
    }

    /// Allowed displacement interval in millimetres along `direction` from
    /// `point` while the common point remains inside the physical source
    /// coverage box. The direction is normalized internally.
    pub fn movement_range(
        volume: &MprVolume,
        point: [f64; 3],
        direction: [f64; 3],
    ) -> Option<(f64, f64)> {
        if !finite3(point) || !finite3(direction) {
            return None;
        }
        let unit = normalize(direction)?;
        let axes = Self::reference_axes(volume)?;
        let (minimum, maximum) = Self::reference_bounds(volume)?;
        let origin = volume.geometry.origin;
        let delta = sub(point, origin);
        let current = [
            dot(delta, axes[0]),
            dot(delta, axes[1]),
            dot(delta, axes[2]),
        ];
        let along = [dot(unit, axes[0]), dot(unit, axes[1]), dot(unit, axes[2])];
        let mut lower = f64::NEG_INFINITY;
        let mut upper = f64::INFINITY;
        for axis in 0..3 {
            if !current[axis].is_finite() || !along[axis].is_finite() {
                return None;
            }
            if along[axis].abs() <= 1e-15 {
                if current[axis] < minimum[axis] - 1e-9 || current[axis] > maximum[axis] + 1e-9 {
                    return None;
                }
                continue;
            }
            let first = (minimum[axis] - current[axis]) / along[axis];
            let second = (maximum[axis] - current[axis]) / along[axis];
            let (low, high) = if first <= second {
                (first, second)
            } else {
                (second, first)
            };
            lower = lower.max(low);
            upper = upper.min(high);
        }
        if !lower.is_finite() || !upper.is_finite() || lower > upper + 1e-9 || upper < lower {
            return None;
        }
        if lower > upper {
            return None;
        }
        Some((lower.min(0.0), upper.max(0.0)))
    }

    /// Displacement ranges in millimetres from `point` along one plane's local
    /// column, row and normal axes within the source coverage box.
    pub fn local_movement_ranges(
        &self,
        volume: &MprVolume,
        point: [f64; 3],
        kind: PlaneKind,
    ) -> Option<MovementRanges> {
        let frame = self.frame(kind);
        Some(MovementRanges {
            column: Self::movement_range(volume, point, frame.column)?,
            row: Self::movement_range(volume, point, frame.row)?,
            normal: Self::movement_range(volume, point, frame.normal)?,
        })
    }

    /// Move the common point by `distance_mm` along a unit direction, clamped
    /// to the source coverage box. The point is never rounded to a voxel.
    pub fn moved_point(
        volume: &MprVolume,
        point: [f64; 3],
        direction: [f64; 3],
        distance_mm: f64,
    ) -> Option<[f64; 3]> {
        if !distance_mm.is_finite() || distance_mm == 0.0 {
            return None;
        }
        let unit = normalize(direction)?;
        let (lower, upper) = Self::movement_range(volume, point, unit)?;
        let clamped = distance_mm.clamp(lower, upper);
        if !clamped.is_finite() || clamped.abs() <= RANGE_EPSILON_MM {
            return None;
        }
        let moved = add(point, scale(unit, clamped));
        if !finite3(moved) || moved == point {
            return None;
        }
        Some(moved)
    }

    /// Explicit reset snapping rule: project the point along the active base
    /// normal onto the nearest base plane without changing its two in-plane
    /// physical coordinates. For axial this is the nearest actual source frame
    /// by IPP depth; ties choose the smaller index. Returns the snapped point
    /// and chosen plane index.
    pub fn snap_to_series_plane(
        &self,
        volume: &MprVolume,
        point: [f64; 3],
        kind: PlaneKind,
    ) -> Option<([f64; 3], usize)> {
        if !finite3(point) {
            return None;
        }
        let base = self.base[kind_index(kind)];
        let normal = base.normal;
        let index = match kind {
            PlaneKind::Axial => Self::nearest_source_frame_index(volume, point)?,
            _ => Self::nearest_grid_index(volume, point, kind, normal)?,
        };
        let geometry = volume.plane_geometry(kind, index)?;
        let target = dot(geometry.position, normal);
        let current = dot(point, normal);
        let delta = target - current;
        if !delta.is_finite() {
            return None;
        }
        let snapped = add(point, scale(normal, delta));
        finite3(snapped).then_some((snapped, index))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::CoverageMask;
    use crate::hu_store::HuStoreBuilder;
    use crate::mpr::VolumeGeometry;
    use crate::series::{FrameRef, Series};
    use crate::slice_geometry::SliceStack;
    use crate::source::FrameSource;
    use std::path::PathBuf;
    use std::sync::Arc;

    fn linear_hu(point: [f64; 3]) -> f64 {
        2.0 * point[0] - 3.0 * point[1] + 5.0 * point[2] + 17.0
    }

    fn synthetic_volume(
        dimensions: [usize; 3],
        origin: [f64; 3],
        orientation: [f64; 6],
        spacing_mm: [f64; 3],
    ) -> Arc<MprVolume> {
        let normal = crate::series::normal_from_orientation(orientation).expect("normal");
        let axis_x = [orientation[0], orientation[1], orientation[2]];
        let axis_y = [orientation[3], orientation[4], orientation[5]];
        let positions: Vec<[f64; 3]> = (0..dimensions[2])
            .map(|slice| {
                [
                    origin[0] + normal[0] * spacing_mm[2] * slice as f64,
                    origin[1] + normal[1] * spacing_mm[2] * slice as f64,
                    origin[2] + normal[2] * spacing_mm[2] * slice as f64,
                ]
            })
            .collect();
        let geometry = VolumeGeometry {
            origin,
            axis_x,
            axis_y,
            axis_z: normal,
            spacing_mm,
            dimensions,
            source_orientation: orientation,
            source_positions: positions,
            oblique: false,
            tilt_deg: 0.0,
        };
        let [columns, rows, slices] = dimensions;
        let mut hu = Vec::with_capacity(columns * rows * slices);
        for slice in 0..slices {
            for row in 0..rows {
                for column in 0..columns {
                    let point =
                        geometry.voxel_to_patient([column as f64, row as f64, slice as f64]);
                    hu.push(linear_hu(point));
                }
            }
        }
        Arc::new(MprVolume::new(geometry, hu).expect("volume"))
    }

    fn standard_volume() -> Arc<MprVolume> {
        synthetic_volume(
            [7, 6, 5],
            [12.5, -30.25, 7.75],
            [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            [0.6, 0.8, 1.3],
        )
    }

    fn rotated_standard_volume() -> Arc<MprVolume> {
        // Non-identity series basis: in-plane 30-degree rotated IOP plus a
        // gantry tilt is not required; the base basis must come from this IOP.
        let angle = 30.0_f64.to_radians();
        let orientation = [
            angle.cos(),
            angle.sin(),
            0.0,
            -angle.sin(),
            angle.cos(),
            0.0,
        ];
        synthetic_volume([7, 6, 5], [10.0, 20.0, -5.0], orientation, [0.7, 1.1, 1.4])
    }

    fn center_point(volume: &MprVolume) -> [f64; 3] {
        let dimensions = volume.geometry.dimensions;
        volume.geometry.voxel_to_patient([
            (dimensions[0] / 2) as f64,
            (dimensions[1] / 2) as f64,
            (dimensions[2] / 2) as f64,
        ])
    }

    fn assert_orthonormal(orientation: &MprOrientation) {
        for kind in KINDS {
            let frame = orientation.frame(kind);
            assert!(frame.is_orthonormal(), "{kind:?} {frame:?}");
        }
        for first in KINDS {
            for second in KINDS {
                if first != second {
                    assert!(
                        dot(
                            orientation.frame(first).normal,
                            orientation.frame(second).normal
                        )
                        .abs()
                            <= 1e-10
                    );
                }
            }
        }
    }

    fn screen_line_angle(direction: [f64; 3], plane: &ObliquePlane) -> f64 {
        let horizontal = dot(direction, plane.column_dir);
        let vertical = dot(direction, plane.row_dir);
        vertical.atan2(horizontal)
    }

    fn reduced_line_angle(mut angle: f64) -> f64 {
        let pi = std::f64::consts::PI;
        angle %= pi;
        if angle <= -pi / 2.0 {
            angle += pi;
        }
        if angle > pi / 2.0 {
            angle -= pi;
        }
        angle
    }

    fn assert_plane_through(plane: &ObliquePlane, point: [f64; 3]) {
        let offset = dot(sub(point, plane.position), plane.normal);
        assert!(offset.abs() <= 1e-8, "plane offset {offset}");
        let pixel = plane.patient_to_pixel(point);
        assert!((pixel[0] - plane.point_pixel[0]).abs() <= 1e-8);
        assert!((pixel[1] - plane.point_pixel[1]).abs() <= 1e-8);
        let reconstructed = plane.pixel_patient_position(pixel[0], pixel[1]);
        for axis in 0..3 {
            assert!((reconstructed[axis] - point[axis]).abs() <= 1e-8);
        }
    }

    fn check_linear_samples(plane: &ObliquePlane, image: &Image, coverage: Option<&CoverageMask>) {
        let mut valid = 0usize;
        for row in 0..plane.rows {
            for column in 0..plane.columns {
                let index = row * plane.columns + column;
                let covered = coverage.map(|mask| mask.is_valid(index)).unwrap_or(true);
                if !covered {
                    assert!(image.hu_at(column, row).is_none());
                    continue;
                }
                let value = image.hu_at(column, row).expect("covered HU");
                let point = plane.pixel_patient_position(column as f64, row as f64);
                let expected = linear_hu(point);
                assert!(
                    (value - expected).abs() <= 1e-7,
                    "pixel ({column},{row}) {value} vs {expected}"
                );
                valid += 1;
            }
        }
        assert!(valid > 0, "plane has no covered pixels");
    }

    #[test]
    fn initial_orientation_uses_series_basis_and_reset_is_exact() {
        for volume in [standard_volume(), rotated_standard_volume()] {
            let orientation = MprOrientation::from_volume(&volume).expect("orientation");
            assert!(orientation.is_series_basis());
            assert_orthonormal(&orientation);
            for kind in KINDS {
                let geometry = volume.plane_geometry(kind, 0).expect("geometry");
                let expected = PlaneAxes::from_geometry(&geometry).expect("axes");
                assert_eq!(orientation.base_frame(kind), expected);
                assert_eq!(orientation.frame(kind), expected);
            }
        }
    }

    #[test]
    fn analytical_quarter_turns_and_inverse_restore_center_and_orthogonality() {
        let volume = standard_volume();
        let point = center_point(&volume);
        let base = MprOrientation::from_volume(&volume).expect("base");
        for active in KINDS {
            for angle in [90.0_f64, -90.0, 180.0] {
                let mut orientation = base.clone();
                assert!(orientation.rotate(active, angle));
                assert_eq!(orientation.frame(active), base.frame(active));
                assert_eq!(orientation.frame(active), orientation.base_frame(active));
                assert_orthonormal(&orientation);
                // The active plane image is bit-identical while the other
                // normals rotate by the exact analytical angle.
                let active_plane = orientation.plane(&volume, point, active).expect("plane");
                let base_plane = base.plane(&volume, point, active).expect("base plane");
                assert_eq!(active_plane.position, base_plane.position);
                assert_eq!(active_plane.column_dir, base_plane.column_dir);
                assert_eq!(active_plane.row_dir, base_plane.row_dir);
                assert_eq!(active_plane.normal, base_plane.normal);
                assert_eq!(active_plane.columns, base_plane.columns);
                assert_eq!(active_plane.rows, base_plane.rows);
                assert_eq!(active_plane.column_spacing_mm, base_plane.column_spacing_mm);
                assert_eq!(active_plane.row_spacing_mm, base_plane.row_spacing_mm);
                for other in KINDS {
                    if other == active {
                        continue;
                    }
                    let rotated_normal = rotate_about_axis(
                        base.frame(other).normal,
                        base.frame(active).normal,
                        angle.to_radians(),
                    );
                    for axis in 0..3 {
                        assert!(
                            (orientation.frame(other).normal[axis] - rotated_normal[axis]).abs()
                                <= 1e-12
                        );
                    }
                    let other_plane = orientation
                        .plane(&volume, point, other)
                        .expect("other plane");
                    let expected_tilt =
                        dot(orientation.frame(other).normal, base.frame(other).normal)
                            .clamp(-1.0, 1.0)
                            .acos()
                            .to_degrees();
                    assert!((other_plane.tilt_from_base_deg - expected_tilt).abs() <= 1e-9);
                }
                // Inverse rotation cancels analytically and snaps to base.
                assert!(orientation.rotate(active, -angle));
                assert!(orientation.is_series_basis());
                assert_orthonormal(&orientation);
                for kind in KINDS {
                    assert_eq!(orientation.frame(kind), base.frame(kind));
                }
                let plane_after = orientation.plane(&volume, point, active).expect("plane");
                assert_eq!(plane_after, base_plane);
            }
        }
    }

    #[test]
    fn positive_rotation_is_clockwise_on_screen_and_active_plane_stays_fixed() {
        let volume = standard_volume();
        let point = center_point(&volume);
        let mut orientation = MprOrientation::from_volume(&volume).expect("orientation");
        let active = PlaneKind::Axial;
        let base_plane = orientation.plane(&volume, point, active).expect("base");
        let other = PlaneKind::Sagittal;
        let intersection_before = orientation
            .intersection_line(active, other, point)
            .expect("line");
        let angle_before = screen_line_angle(intersection_before.direction, &base_plane);

        let angle_deg = 30.0_f64;
        assert!(orientation.rotate(active, angle_deg));
        let after_plane = orientation.plane(&volume, point, active).expect("after");
        assert_eq!(after_plane, base_plane);
        let intersection_after = orientation
            .intersection_line(active, other, point)
            .expect("line");
        let angle_after = screen_line_angle(intersection_after.direction, &after_plane);
        let delta = reduced_line_angle(angle_after - angle_before);
        let expected = angle_deg.to_radians();
        assert!((delta - expected).abs() <= 1e-9, "{delta} vs {expected}");
    }

    #[test]
    fn positive_rotation_sign_is_clockwise_for_reversed_storage_orientation() {
        for orientation_values in [
            [-1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            [0.0, 1.0, 0.0, 1.0, 0.0, 0.0],
        ] {
            let volume = synthetic_volume(
                [7, 6, 5],
                [12.5, -30.25, 7.75],
                orientation_values,
                [0.6, 0.8, 1.3],
            );
            let point = center_point(&volume);
            let mut orientation = MprOrientation::from_volume(&volume).expect("orientation");
            let active = PlaneKind::Axial;
            let other = PlaneKind::Sagittal;
            let base_plane = orientation.plane(&volume, point, active).expect("base");
            let before = orientation
                .intersection_line(active, other, point)
                .expect("line");
            let angle_before = screen_line_angle(before.direction, &base_plane);
            assert!(orientation.rotate(active, 30.0));
            let after = orientation
                .intersection_line(active, other, point)
                .expect("line");
            let angle_after = screen_line_angle(after.direction, &base_plane);
            let delta = reduced_line_angle(angle_after - angle_before);
            let expected = 30.0_f64.to_radians();
            assert!(
                (delta - expected).abs() <= 1e-9,
                "{orientation_values:?} delta {delta} expected {expected}"
            );
        }
    }

    #[test]
    fn sequential_rotations_in_two_panels_make_double_oblique_geometry() {
        let volume = standard_volume();
        let point = center_point(&volume);
        let base = MprOrientation::from_volume(&volume).expect("base");
        let mut orientation = base.clone();
        assert!(orientation.rotate(PlaneKind::Axial, 32.0));
        let after_first_sagittal = orientation.frame(PlaneKind::Sagittal);
        let after_first_coronal = orientation.frame(PlaneKind::Coronal);
        let axial_after_first = orientation.frame(PlaneKind::Axial);
        assert!(orientation.rotate(PlaneKind::Sagittal, 47.0));
        assert_eq!(orientation.frame(PlaneKind::Sagittal), after_first_sagittal);
        assert_ne!(
            orientation.frame(PlaneKind::Axial).normal,
            axial_after_first.normal
        );
        assert_orthonormal(&orientation);
        let expected_axial_normal = rotate_about_axis(
            axial_after_first.normal,
            after_first_sagittal.normal,
            47.0_f64.to_radians(),
        );
        let expected_coronal_normal = rotate_about_axis(
            after_first_coronal.normal,
            after_first_sagittal.normal,
            47.0_f64.to_radians(),
        );
        for axis in 0..3 {
            assert!(
                (orientation.frame(PlaneKind::Axial).normal[axis] - expected_axial_normal[axis])
                    .abs()
                    <= 1e-12
            );
            assert!(
                (orientation.frame(PlaneKind::Coronal).normal[axis]
                    - expected_coronal_normal[axis])
                    .abs()
                    <= 1e-12
            );
        }
        assert!(orientation
            .frame(PlaneKind::Axial)
            .normal
            .iter()
            .zip(base.frame(PlaneKind::Axial).normal.iter())
            .any(|(a, b)| (a - b).abs() > 1e-6));
        assert!(orientation
            .frame(PlaneKind::Sagittal)
            .normal
            .iter()
            .zip(base.frame(PlaneKind::Sagittal).normal.iter())
            .any(|(a, b)| (a - b).abs() > 1e-6));
        for kind in KINDS {
            let plane = orientation.plane(&volume, point, kind).expect("plane");
            assert_plane_through(&plane, point);
        }
    }

    #[test]
    fn thousands_of_small_steps_do_not_drift_scale_orthogonality_or_center() {
        let volume = standard_volume();
        let point = center_point(&volume);
        let base = MprOrientation::from_volume(&volume).expect("base");
        let mut orientation = base.clone();
        let active = PlaneKind::Axial;
        for step in 1..=12000 {
            assert!(orientation.rotate(active, 0.03));
            if step % 1000 == 0 {
                for kind in KINDS {
                    let plane = orientation.plane(&volume, point, kind).expect("plane");
                    assert_plane_through(&plane, point);
                }
            }
        }
        assert_eq!(orientation.frame(active), base.frame(active));
        assert_orthonormal(&orientation);
        for kind in KINDS {
            let plane = orientation.plane(&volume, point, kind).expect("plane");
            assert_plane_through(&plane, point);
            if kind == active {
                assert_eq!(plane, base.plane(&volume, point, kind).expect("base plane"));
            }
        }
        // 12000 * 0.03 degrees = 360 degrees: non-active frames return to base
        // within floating tolerance and reset restores them bit-exactly.
        for kind in KINDS {
            let frame = orientation.frame(kind);
            let expected = base.frame(kind);
            for axis in 0..3 {
                assert!((frame.column[axis] - expected.column[axis]).abs() <= 1e-9);
                assert!((frame.row[axis] - expected.row[axis]).abs() <= 1e-9);
                assert!((frame.normal[axis] - expected.normal[axis]).abs() <= 1e-9);
            }
        }
        orientation.reset();
        assert!(orientation.is_series_basis());
        for kind in KINDS {
            assert_eq!(orientation.frame(kind), base.frame(kind));
        }
        assert!(!orientation.reset());
    }

    #[test]
    fn grid_extent_covers_all_projected_pixel_centres_and_steps_are_not_coarsened() {
        let volume = standard_volume();
        let point = center_point(&volume);
        let mut orientation = MprOrientation::from_volume(&volume).expect("orientation");
        assert!(orientation.rotate(PlaneKind::Axial, 37.0));
        assert!(orientation.rotate(PlaneKind::Sagittal, 23.0));
        let geometry = &volume.geometry;
        let [columns, rows, slices] = geometry.dimensions;
        let [spacing_x, spacing_y, _] = geometry.spacing_mm;
        for kind in KINDS {
            let plane = orientation.plane(&volume, point, kind).expect("plane");
            for (axis, spacing) in [geometry.axis_x, geometry.axis_y, geometry.axis_z]
                .iter()
                .zip(geometry.spacing_mm.iter())
            {
                assert!(
                    plane.column_spacing_mm * dot(plane.column_dir, *axis).abs() <= spacing + 1e-9
                );
                assert!(plane.row_spacing_mm * dot(plane.row_dir, *axis).abs() <= spacing + 1e-9);
            }
            for slice in 0..slices {
                let base_position = MprOrientation::source_position(&volume, slice);
                for (cx, cy) in [
                    (0.0_f64, 0.0_f64),
                    ((columns - 1) as f64, 0.0),
                    (0.0, (rows - 1) as f64),
                    ((columns - 1) as f64, (rows - 1) as f64),
                ] {
                    let corner = add(
                        add(base_position, scale(geometry.axis_x, cx * spacing_x)),
                        scale(geometry.axis_y, cy * spacing_y),
                    );
                    let local = plane.patient_to_pixel(corner);
                    assert!(local[0] >= -1e-6, "{kind:?} column {local:?}");
                    assert!(
                        local[0] <= (plane.columns - 1) as f64 + 1e-6,
                        "{kind:?} column {local:?} columns {}",
                        plane.columns
                    );
                    assert!(local[1] >= -1e-6, "{kind:?} row {local:?}");
                    assert!(
                        local[1] <= (plane.rows - 1) as f64 + 1e-6,
                        "{kind:?} row {local:?} rows {}",
                        plane.rows
                    );
                }
            }
        }
        // Rotated sagittal column mixes the anisotropic reference axes, so its
        // step equals 1 / sum(|component| / spacing), not the coarsest spacing.
        let sagittal = orientation.frame(PlaneKind::Sagittal);
        let step = MprOrientation::physical_step(&volume, sagittal.column).expect("step");
        let mut density = 0.0;
        for (axis, spacing) in [geometry.axis_x, geometry.axis_y, geometry.axis_z]
            .iter()
            .zip(geometry.spacing_mm.iter())
        {
            density += dot(sagittal.column, *axis).abs() / *spacing;
        }
        assert!((step - 1.0 / density).abs() <= 1e-12);
    }

    #[test]
    fn linear_phantom_hu_roundtrips_on_oblique_planes_with_mask_and_direct_paths() {
        let volume = standard_volume();
        let point = center_point(&volume);
        let mut orientation = MprOrientation::from_volume(&volume).expect("orientation");
        // Direct base axial path on a source frame: exact source bits.
        let axial = orientation
            .plane(&volume, point, PlaneKind::Axial)
            .expect("axial");
        assert!(matches!(axial.path, PlanePath::SourceFrame(_)));
        assert!(!axial.interpolated);
        let cancel = CancelFlag::new();
        let direct_image = axial.sample_image(&volume, &cancel).expect("direct image");
        let direct_hu = volume
            .plane_pixels(
                PlaneKind::Axial,
                match axial.path {
                    PlanePath::SourceFrame(index) => index,
                    _ => unreachable!(),
                },
            )
            .expect("direct pixels");
        assert!(direct_image.coverage().is_none());
        assert_eq!(direct_image.hu().len(), direct_hu.len());
        for (actual, expected) in direct_image.hu().iter().zip(direct_hu.iter()) {
            assert_eq!(actual.to_bits(), expected.to_bits());
        }
        // Zero rotation on sagittal/coronal uses the direct series grid too.
        for kind in [PlaneKind::Sagittal, PlaneKind::Coronal] {
            let plane = orientation.plane(&volume, point, kind).expect("base plane");
            assert!(matches!(plane.path, PlanePath::SeriesPlane { .. }));
            assert!(!plane.interpolated);
            let image = plane.sample_image(&volume, &cancel).expect("image");
            assert!(image.coverage().is_none());
            check_linear_samples(&plane, &image, image.coverage());
        }
        // Rotated planes are sampled directly from source HU via N11h.
        assert!(orientation.rotate(PlaneKind::Axial, 28.0));
        assert!(orientation.rotate(PlaneKind::Sagittal, 41.0));
        for kind in KINDS {
            let plane = orientation.plane(&volume, point, kind).expect("oblique");
            assert_plane_through(&plane, point);
            let image = plane.sample_image(&volume, &cancel).expect("sampled image");
            if matches!(plane.path, PlanePath::Sampled) {
                assert!(plane.interpolated);
            }
            check_linear_samples(&plane, &image, image.coverage());
        }
    }

    #[test]
    fn reset_snaps_to_nearest_source_frame_with_ties_to_lower_index_and_keeps_basis() {
        let volume = standard_volume();
        let orientation = MprOrientation::from_volume(&volume).expect("orientation");
        let geometry = &volume.geometry;
        let base_point = geometry.voxel_to_patient([3.0, 2.0, 1.0]);
        let frame_one = geometry.source_positions[1];
        let frame_two = geometry.source_positions[2];
        let normal = orientation.base_frame(PlaneKind::Axial).normal;
        // Halfway between frame 1 and frame 2: tie must choose lower index 1.
        let midpoint = scale(add(frame_one, frame_two), 0.5);
        let tie_point = add(midpoint, sub(base_point, frame_one));
        let (snapped, index) = orientation
            .snap_to_series_plane(&volume, tie_point, PlaneKind::Axial)
            .expect("snap");
        assert_eq!(index, 1);
        let snapped_offset = dot(sub(snapped, frame_one), normal).abs();
        assert!(snapped_offset <= 1e-9);
        let in_plane_before = [
            dot(tie_point, orientation.base_frame(PlaneKind::Axial).column),
            dot(tie_point, orientation.base_frame(PlaneKind::Axial).row),
        ];
        let in_plane_after = [
            dot(snapped, orientation.base_frame(PlaneKind::Axial).column),
            dot(snapped, orientation.base_frame(PlaneKind::Axial).row),
        ];
        assert!((in_plane_before[0] - in_plane_after[0]).abs() <= 1e-9);
        assert!((in_plane_before[1] - in_plane_after[1]).abs() <= 1e-9);
        // Closer to frame 2.
        let near_two = add(
            midpoint,
            scale(normal, spacing_projection(&volume, normal) * 0.1),
        );
        let (_, closer_index) = orientation
            .snap_to_series_plane(&volume, near_two, PlaneKind::Axial)
            .expect("snap closer");
        assert_eq!(closer_index, 2);
    }

    fn spacing_projection(volume: &MprVolume, direction: [f64; 3]) -> f64 {
        MprOrientation::physical_step(volume, direction).expect("step")
    }

    #[test]
    fn plane_too_large_is_refused_instead_of_lowering_resolution() {
        let volume = synthetic_volume(
            [2, 2, 2],
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            [1e-6, 1e6, 1e6],
        );
        let point = center_point(&volume);
        let mut orientation = MprOrientation::from_volume(&volume).expect("orientation");
        assert!(orientation.rotate(PlaneKind::Axial, 45.0));
        let result = orientation.plane(&volume, point, PlaneKind::Sagittal);
        assert_eq!(result.err(), Some(SampleError::PlaneTooLarge));
    }

    #[test]
    fn intersections_are_perpendicular_lines_through_common_point() {
        let volume = rotated_standard_volume();
        let point = center_point(&volume);
        let mut orientation = MprOrientation::from_volume(&volume).expect("orientation");
        assert!(orientation.rotate(PlaneKind::Coronal, -33.0));
        let plane_axial = orientation
            .plane(&volume, point, PlaneKind::Axial)
            .expect("axial");
        let plane_sagittal = orientation
            .plane(&volume, point, PlaneKind::Sagittal)
            .expect("sagittal");
        assert_plane_through(&plane_axial, point);
        assert_plane_through(&plane_sagittal, point);
        let axial_sagittal = orientation
            .intersection_line(PlaneKind::Axial, PlaneKind::Sagittal, point)
            .expect("line");
        let axial_coronal = orientation
            .intersection_line(PlaneKind::Axial, PlaneKind::Coronal, point)
            .expect("line");
        assert_eq!(axial_sagittal.point, point);
        assert_eq!(axial_coronal.point, point);
        assert!(
            dot(
                axial_sagittal.direction,
                orientation.frame(PlaneKind::Axial).normal
            )
            .abs()
                <= 1e-12
        );
        assert!(
            dot(
                axial_sagittal.direction,
                orientation.frame(PlaneKind::Sagittal).normal
            )
            .abs()
                <= 1e-12
        );
        assert!(dot(axial_sagittal.direction, axial_coronal.direction).abs() <= 1e-12);
        assert!(orientation
            .intersection_direction(PlaneKind::Axial, PlaneKind::Axial)
            .is_none());
        let pixel = plane_axial
            .pixel_line_from_direction(axial_sagittal.point, axial_sagittal.direction)
            .expect("pixel line");
        assert!((pixel.point[0] - plane_axial.point_pixel[0]).abs() <= 1e-12);
        assert!((pixel.point[1] - plane_axial.point_pixel[1]).abs() <= 1e-12);
    }

    #[test]
    fn navigation_moves_in_physical_local_coordinates_without_voxel_rounding_and_clamps() {
        let volume = rotated_standard_volume();
        let point = center_point(&volume);
        let mut orientation = MprOrientation::from_volume(&volume).expect("orientation");
        assert!(orientation.rotate(PlaneKind::Axial, 25.0));
        let axial = orientation.frame(PlaneKind::Axial);
        let step_column =
            MprOrientation::physical_step(&volume, axial.column).expect("column step");
        let step_normal =
            MprOrientation::physical_step(&volume, axial.normal).expect("normal step");
        let moved_column = MprOrientation::moved_point(&volume, point, axial.column, step_column)
            .expect("column move");
        let delta = sub(moved_column, point);
        assert!((dot(delta, axial.column) - step_column).abs() <= 1e-9);
        assert!(dot(delta, axial.row).abs() <= 1e-9);
        assert!(dot(delta, axial.normal).abs() <= 1e-9);
        let moved_normal = MprOrientation::moved_point(&volume, point, axial.normal, step_normal)
            .expect("normal move");
        let delta = sub(moved_normal, point);
        assert!((dot(delta, axial.normal) - step_normal).abs() <= 1e-9);
        let ranges = orientation
            .local_movement_ranges(&volume, point, PlaneKind::Axial)
            .expect("ranges");
        assert!(ranges.column.0 <= 0.0 && ranges.column.1 >= 0.0);
        assert!(ranges.row.0 <= 0.0 && ranges.row.1 >= 0.0);
        assert!(ranges.normal.0 <= 0.0 && ranges.normal.1 >= 0.0);
        let (lower, upper) =
            MprOrientation::movement_range(&volume, point, axial.column).expect("range");
        assert!(lower < 0.0 && upper > 0.0);
        let boundary =
            MprOrientation::moved_point(&volume, point, axial.column, upper).expect("to boundary");
        let clamped = MprOrientation::moved_point(&volume, point, axial.column, upper + 10.0)
            .expect("clamped boundary");
        assert_eq!(clamped, boundary);
        // Moving to a boundary then trying again produces no change.
        assert!(MprOrientation::moved_point(&volume, boundary, axial.column, 1.0).is_none());
    }

    #[test]
    fn geometry_keys_are_stable_for_active_plane_and_change_for_other_planes() {
        let volume = standard_volume();
        let point = center_point(&volume);
        let mut orientation = MprOrientation::from_volume(&volume).expect("orientation");
        let initial = [
            orientation
                .plane(&volume, point, PlaneKind::Axial)
                .expect("a")
                .identity(),
            orientation
                .plane(&volume, point, PlaneKind::Sagittal)
                .expect("s")
                .identity(),
            orientation
                .plane(&volume, point, PlaneKind::Coronal)
                .expect("c")
                .identity(),
        ];
        assert!(orientation.rotate(PlaneKind::Axial, 31.0));
        let after = [
            orientation
                .plane(&volume, point, PlaneKind::Axial)
                .expect("a")
                .identity(),
            orientation
                .plane(&volume, point, PlaneKind::Sagittal)
                .expect("s")
                .identity(),
            orientation
                .plane(&volume, point, PlaneKind::Coronal)
                .expect("c")
                .identity(),
        ];
        assert_eq!(initial[0], after[0]);
        assert_ne!(initial[1], after[1]);
        assert_ne!(initial[2], after[2]);
        assert!(orientation.reset());
        let reset = [
            orientation
                .plane(&volume, point, PlaneKind::Axial)
                .expect("a")
                .identity(),
            orientation
                .plane(&volume, point, PlaneKind::Sagittal)
                .expect("s")
                .identity(),
            orientation
                .plane(&volume, point, PlaneKind::Coronal)
                .expect("c")
                .identity(),
        ];
        assert_eq!(initial, reset);
    }

    const ROUNDED_OBLIQUE_IOP: [f64; 6] =
        [0.999391, -0.034369, 0.00606, 0.034899, 0.984208, -0.173542];

    fn rounded_iop_frames(
        depths: &[f64],
        step_mm: f64,
        lateral_per_depth: [f64; 3],
    ) -> Vec<FrameRef> {
        let (_, _, normal) = crate::series::frame_axes(ROUNDED_OBLIQUE_IOP).expect("axes");
        depths
            .iter()
            .enumerate()
            .map(|(index, &depth)| {
                let axis = |slot: usize| normal[slot] * depth + lateral_per_depth[slot] * depth;
                FrameRef {
                    path: PathBuf::from(format!("oblique{index}.dcm")),
                    source: FrameSource::File(PathBuf::from(format!("oblique{index}.dcm"))),
                    sop_instance_uid: format!("sop.oblique{index}"),
                    instance_number: Some(index as i64 + 1),
                    projection_mm: depth,
                    position: [axis(0), axis(1), axis(2)],
                    orientation: ROUNDED_OBLIQUE_IOP,
                    pixel_spacing: [step_mm, step_mm],
                    rows: 3,
                    columns: 4,
                }
            })
            .collect()
    }

    #[test]
    fn rounded_double_oblique_iop_opens_all_mpr_planes() {
        let raw_cosines = [
            [
                ROUNDED_OBLIQUE_IOP[0],
                ROUNDED_OBLIQUE_IOP[1],
                ROUNDED_OBLIQUE_IOP[2],
            ],
            [
                ROUNDED_OBLIQUE_IOP[3],
                ROUNDED_OBLIQUE_IOP[4],
                ROUNDED_OBLIQUE_IOP[5],
            ],
        ];
        assert!(dot(raw_cosines[0], raw_cosines[1]).abs() > AXIS_TOLERANCE);
        let depths = [0.0_f64, 1.5, 3.0, 4.5];
        let series = Series {
            study_instance_uid: "study".into(),
            series_instance_uid: "series".into(),
            series_number: Some(1),
            frames: rounded_iop_frames(&depths, 1.0, [0.0; 3]),
            ..Series::default()
        };
        let geometry = VolumeGeometry::from_series(&series).expect("geometry");
        assert!(dot(geometry.axis_x, geometry.axis_y).abs() <= 1e-15);
        let mut hu = Vec::with_capacity(4 * 3 * 4);
        for slice in 0..4 {
            for row in 0..3 {
                for column in 0..4 {
                    hu.push(100.0 * column as f64 - 10.0 * row as f64 + 7.0 * slice as f64 + 0.25);
                }
            }
        }
        let volume = Arc::new(MprVolume::new(geometry, hu).expect("volume"));
        let mut orientation = MprOrientation::from_volume(&volume).expect("orientation");
        assert_orthonormal(&orientation);
        let point = center_point(&volume);
        for kind in KINDS {
            let plane = orientation.plane(&volume, point, kind).expect("base plane");
            assert!(matches!(
                plane.path,
                PlanePath::SourceFrame(_) | PlanePath::SeriesPlane { .. }
            ));
        }
        assert!(orientation.rotate(PlaneKind::Axial, 25.0));
        let rotated = orientation
            .plane(&volume, point, PlaneKind::Sagittal)
            .expect("rotated plane");
        assert!(matches!(rotated.path, PlanePath::Sampled));
        let cancel = CancelFlag::new();
        let image = rotated
            .sample_image(&volume, &cancel)
            .expect("sampled image");
        assert!(image.coverage().is_some_and(|mask| mask.valid_count() > 0));
    }

    #[test]
    fn rounded_double_oblique_sampled_stack_opens_all_mpr_planes() {
        let depths = [0.0_f64, 1.5, 3.0, 4.5];
        let (_, row_axis, _) = crate::series::frame_axes(ROUNDED_OBLIQUE_IOP).expect("axes");
        let lateral = [row_axis[0] * 0.25, row_axis[1] * 0.25, row_axis[2] * 0.25];
        let series = Series {
            study_instance_uid: "study".into(),
            series_instance_uid: "series".into(),
            series_number: Some(1),
            frames: rounded_iop_frames(&depths, 1.0, lateral),
            ..Series::default()
        };
        let stack = SliceStack::from_series(&series).expect("stack");
        assert_eq!(
            stack.class,
            crate::slice_geometry::SliceStackClass::RegularLateralShift
        );
        let sampled = crate::mpr::SampledGeometry::from_stack(stack).expect("sampled");
        let mut builder = HuStoreBuilder::new([4, 3, 4]).expect("store");
        for slice in 0..4 {
            let mut values = Vec::with_capacity(12);
            for row in 0..3 {
                for column in 0..4 {
                    values.push(
                        100.0 * column as f64 - 10.0 * row as f64 + 7.0 * slice as f64 + 0.25,
                    );
                }
            }
            builder.push_frame(&values).expect("frame");
        }
        let volume =
            Arc::new(MprVolume::from_sampled_store(sampled, builder.finish()).expect("volume"));
        let orientation = MprOrientation::from_volume(&volume).expect("orientation");
        assert_orthonormal(&orientation);
        let point = volume
            .sampled_geometry()
            .and_then(|sampled| {
                sampled
                    .stack()
                    .frames
                    .first()
                    .and_then(|frame| frame.pixel_to_patient(1.0, 1.0))
            })
            .expect("point");
        let cancel = CancelFlag::new();
        for kind in KINDS {
            let plane = orientation.plane(&volume, point, kind).expect("plane");
            let image = plane.sample_image(&volume, &cancel).expect("image");
            assert!(image.columns() > 0 && image.rows() > 0);
        }
    }

    #[test]
    fn sampled_shifted_series_keeps_mask_and_direct_axial_frame() {
        let depths = [0.0_f64, 1.0, 3.0, 5.0];
        let frames: Vec<FrameRef> = depths
            .iter()
            .enumerate()
            .map(|(index, &depth)| FrameRef {
                path: PathBuf::from(format!("s{index}.dcm")),
                source: FrameSource::File(PathBuf::from(format!("s{index}.dcm"))),
                sop_instance_uid: format!("sop.s{index}"),
                instance_number: Some(index as i64 + 1),
                projection_mm: depth,
                position: [0.0, 0.0, depth],
                orientation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
                pixel_spacing: [1.0, 1.0],
                rows: 3,
                columns: 4,
            })
            .collect();
        let series = Series {
            study_instance_uid: "study".into(),
            series_instance_uid: "series".into(),
            series_number: Some(1),
            frames: frames.clone(),
            ..Series::default()
        };
        let stack = SliceStack::from_series(&series).expect("stack");
        let sampled = crate::mpr::SampledGeometry::from_stack(stack).expect("sampled");
        let mut builder = HuStoreBuilder::new([4, 3, 4]).expect("store");
        for slice in 0..4 {
            let mut values = Vec::with_capacity(12);
            for row in 0..3 {
                for column in 0..4 {
                    values
                        .push(2.0 * column as f64 - 3.0 * row as f64 + 5.0 * depths[slice] + 17.0);
                }
            }
            builder.push_frame(&values).expect("frame");
        }
        let volume =
            Arc::new(MprVolume::from_sampled_store(sampled, builder.finish()).expect("volume"));
        let point = [1.0, 1.0, 1.0];
        let mut orientation = MprOrientation::from_volume(&volume).expect("orientation");
        let axial = orientation
            .plane(&volume, point, PlaneKind::Axial)
            .expect("axial");
        assert!(matches!(axial.path, PlanePath::SourceFrame(1)));
        assert!(!axial.interpolated);
        let cancel = CancelFlag::new();
        let image = axial.sample_image(&volume, &cancel).expect("image");
        assert!(image.coverage().is_none());
        let direct = volume
            .plane_pixels(PlaneKind::Axial, 1)
            .expect("direct pixels");
        for (actual, expected) in image.hu().iter().zip(direct.iter()) {
            assert_eq!(actual.to_bits(), expected.to_bits());
        }
        // Sagittal/coronal base reconstructions are marked interpolated and
        // carry a coverage mask from N11h.
        let sagittal = orientation
            .plane(&volume, point, PlaneKind::Sagittal)
            .expect("sagittal");
        assert!(matches!(sagittal.path, PlanePath::SeriesPlane { .. }));
        assert!(sagittal.interpolated);
        assert!(orientation.rotate(PlaneKind::Axial, 20.0));
        let rotated = orientation
            .plane(&volume, point, PlaneKind::Sagittal)
            .expect("rotated");
        assert!(matches!(rotated.path, PlanePath::Sampled));
        assert!(rotated.interpolated);
    }
}
