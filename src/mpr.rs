//! Pure MPR geometry and integer-index sampling for CT series, independent of
//! egui and the GPU. One dense volume is described by its source frames in N04
//! order: `x` along the first IOP triplet with `PixelSpacing[1]`, `y` along
//! the second with `PixelSpacing[0]`, `z` along the slice normal in projection
//! order. No rescale or window is applied to HU. The N10/N11b direct path
//! samples orthogonal planes at integer voxel indices; N11h adds patient-LPS
//! interpolation over a validated `SliceStack` and plane sampling with an
//! explicit coverage mask and cooperative cancellation. Parallel-frame
//! classification and per-frame position mapping live in `slice_geometry`.

use crate::cancel::CancelFlag;
use crate::frame::{CoverageMask, Image};
use crate::hu_store::{HuFormat, HuStore, HuStoreBuilder};
use crate::series::{frame_axes, Series};
use crate::slice_geometry::{SlicePlane, SliceStack, SliceStackClass, MAX_SLICE_GAP_MM};

pub use crate::slice_geometry::{
    ORIENTATION_TOLERANCE, PIXEL_SPACING_TOLERANCE_MM, POSITION_TOLERANCE_MM,
    SLICE_STEP_ABS_TOLERANCE_MM, SLICE_STEP_REL_TOLERANCE,
};
/// Grid axes within this angle of patient axes count as axis-aligned; beyond
/// it the sections are reported as oblique (oriented along the series).
pub const GRID_ALIGNMENT_TOLERANCE_DEG: f64 = 0.1;
/// Upper bound for pixels in any resulting 2D MPR plane. The planes are
/// displayed one at a time and must remain practical 2D textures/buffers.
pub const MPR_MAX_PLANE_PIXELS: usize = 16_000_000;
/// Physical tolerance in millimetres for recognising an exact source node,
/// frame depth or pixel-centre edge after inverse patient mapping. DICOM LPS
/// coordinates are O(10^3-10^4) mm, so an `f64` dot/sub roundtrip loses well
/// below 1e-10 mm; 1e-7 mm keeps four orders of margin while staying far below
/// the 1e-3 mm geometry position tolerance and any practical pixel spacing.
/// Points farther away are interpolated, never rounded to a voxel.
pub const SAMPLE_EXACT_TOLERANCE_MM: f64 = 1e-7;
const MASK_WORD_BITS: usize = u64::BITS as usize;
const CANCEL_CHECK_MASK: usize = 0x0FFF;
const PARALLEL_MIN_PIXELS: usize = 128 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MprError {
    TooFewFrames,
    NonFinite,
    IncompatibleGeometry,
    AmbiguousOrientation,
    DuplicatePosition,
    DuplicateDepth,
    WrongOrder,
    LateralShift,
    IrregularStep,
    NoOverlap,
    GapTooLarge,
    OutOfRange,
}

impl MprError {
    pub fn message(self) -> &'static str {
        match self {
            Self::TooFewFrames => "Для MPR нужно не меньше двух срезов.",
            Self::NonFinite => "Нечисловые координаты, шаг или размеры снимка.",
            Self::IncompatibleGeometry => {
                "Срезы серии различаются размерами, шагом или ориентацией."
            }
            Self::AmbiguousOrientation => {
                "Неоднозначная ориентация: оси снимка не ортонормированы."
            }
            Self::DuplicatePosition => "Повторяющиеся положения срезов.",
            Self::DuplicateDepth => "Срезы имеют одинаковую глубину вдоль нормали.",
            Self::WrongOrder => "Нарушен порядок срезов вдоль нормали.",
            Self::LateralShift => "Срезы смещены вбок относительно общей оси серии.",
            Self::IrregularStep => "Неравномерный шаг или разрыв между срезами.",
            Self::NoOverlap => "Соседние срезы не перекрываются в плоскости изображения.",
            Self::GapTooLarge => "Слишком большой пропуск между соседними срезами.",
            Self::OutOfRange => "Индекс плоскости вне диапазона.",
        }
    }
}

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

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn finite3(a: [f64; 3]) -> bool {
    a.iter().all(|value| value.is_finite())
}

fn orientation_vectors(orientation: [f64; 6]) -> Option<([f64; 3], [f64; 3], [f64; 3])> {
    if !orientation.iter().all(|value| value.is_finite()) {
        return None;
    }
    frame_axes(orientation)
}

fn axis_tilt_deg(axis: [f64; 3]) -> f64 {
    let largest = axis
        .iter()
        .map(|component| component.abs())
        .fold(0.0_f64, f64::max)
        .clamp(0.0, 1.0);
    largest.acos().to_degrees()
}

fn dominant_patient_axis(axis: [f64; 3]) -> Option<usize> {
    let mut index = 0usize;
    for candidate in 1..3 {
        if axis[candidate].abs() > axis[index].abs() {
            index = candidate;
        }
    }
    if axis_tilt_deg(axis) <= GRID_ALIGNMENT_TOLERANCE_DEG {
        Some(index)
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlaneKind {
    /// Original 2D plane: exact source slice order and dimensions.
    Axial,
    /// Grid section perpendicular to the anatomical left-right axis when the
    /// grid is a signed permutation of patient axes, otherwise perpendicular
    /// to the grid's x axis (oriented along the series).
    Sagittal,
    /// Grid section perpendicular to the anatomical front-back axis when
    /// possible, otherwise perpendicular to the grid's y axis.
    Coronal,
}

impl PlaneKind {
    pub const ALL: [Self; 3] = [Self::Axial, Self::Sagittal, Self::Coronal];

    pub fn label(self) -> &'static str {
        match self {
            Self::Axial => "Исходная",
            Self::Sagittal => "Сагиттальная",
            Self::Coronal => "Корональная",
        }
    }
}

/// Validated grid geometry shared by all planes of one series.
#[derive(Clone, Debug, PartialEq)]
pub struct VolumeGeometry {
    /// Patient position of voxel `(0,0,0)`: IPP of the first frame in N04 order.
    pub origin: [f64; 3],
    /// Unit axes of increasing voxel index x (column), y (row), z (slice).
    pub axis_x: [f64; 3],
    pub axis_y: [f64; 3],
    pub axis_z: [f64; 3],
    /// Physical step along x (PixelSpacing[1]), y (PixelSpacing[0]) and z.
    pub spacing_mm: [f64; 3],
    /// `[columns, rows, slices]`.
    pub dimensions: [usize; 3],
    /// First frame IOP, preserved verbatim for the source plane.
    pub source_orientation: [f64; 6],
    /// Actual IPP of each source frame in N04 order (for exact source position
    /// and nearest-frame lookup).
    pub source_positions: Vec<[f64; 3]>,
    /// True when the grid is not an axis-aligned signed permutation of patient
    /// axes; sections are then oriented along the series, not strictly
    /// anatomical.
    pub oblique: bool,
    /// Largest angle between a grid axis and its nearest patient axis, degrees.
    pub tilt_deg: f64,
}

/// Mapping of an orthogonal grid section onto volume voxel axes.
#[derive(Clone, Copy, Debug)]
struct PlaneLayout {
    fixed_axis: usize,
    col_axis: usize,
    row_axis: usize,
    col_sign: i8,
    row_sign: i8,
}

fn sign_toward(axis: [f64; 3], desired: [f64; 3]) -> i8 {
    if dot(axis, desired) >= 0.0 {
        1
    } else {
        -1
    }
}

impl VolumeGeometry {
    /// Validate a series in N04 order and derive its single orthogonal grid
    /// geometry. Shifted and variable-step parallel stacks are classified in
    /// `slice_geometry`; they are not routed through this legacy volume model
    /// until N11i. Never repairs bad data: unsuitable geometry returns a short
    /// reason.
    pub fn from_series(series: &Series) -> Result<Self, MprError> {
        let stack = SliceStack::from_series(series)?;
        match stack.class {
            SliceStackClass::OrthogonalGrid => {}
            SliceStackClass::RegularLateralShift => return Err(MprError::LateralShift),
            SliceStackClass::ParallelVariable => {
                return Err(if stack.uniform_depth {
                    MprError::LateralShift
                } else {
                    MprError::IrregularStep
                });
            }
        }

        let frames = &series.frames;
        let first = &frames[0];
        let (axis_x, axis_y, axis_z) =
            orientation_vectors(first.orientation).ok_or(MprError::AmbiguousOrientation)?;
        let spacing_mm = [
            first.pixel_spacing[1],
            first.pixel_spacing[0],
            stack.mean_step_mm,
        ];
        let dimensions = [first.columns, first.rows, frames.len()];
        let tilt_deg = [axis_x, axis_y, axis_z]
            .into_iter()
            .map(axis_tilt_deg)
            .fold(0.0_f64, f64::max);
        let patient_x = dominant_patient_axis(axis_x);
        let patient_y = dominant_patient_axis(axis_y);
        let patient_z = dominant_patient_axis(axis_z);
        let anatomical_axial = patient_z == Some(2)
            && matches!(
                (patient_x, patient_y),
                (Some(0), Some(1)) | (Some(1), Some(0))
            );
        let oblique = tilt_deg > GRID_ALIGNMENT_TOLERANCE_DEG || !anatomical_axial;

        Ok(Self {
            origin: first.position,
            axis_x,
            axis_y,
            axis_z,
            spacing_mm,
            dimensions,
            source_orientation: first.orientation,
            source_positions: frames.iter().map(|frame| frame.position).collect(),
            oblique,
            tilt_deg,
        })
    }

    pub fn columns(&self) -> usize {
        self.dimensions[0]
    }

    pub fn rows(&self) -> usize {
        self.dimensions[1]
    }

    pub fn slices(&self) -> usize {
        self.dimensions[2]
    }

    pub fn axis(&self, index: usize) -> [f64; 3] {
        match index {
            0 => self.axis_x,
            1 => self.axis_y,
            _ => self.axis_z,
        }
    }

    /// Patient coordinates of a (possibly fractional) voxel-centre index.
    pub fn voxel_to_patient(&self, voxel: [f64; 3]) -> [f64; 3] {
        let mut point = self.origin;
        for row in 0..3 {
            point[row] += self.axis_x[row] * voxel[0] * self.spacing_mm[0]
                + self.axis_y[row] * voxel[1] * self.spacing_mm[1]
                + self.axis_z[row] * voxel[2] * self.spacing_mm[2];
        }
        point
    }

    /// Exact inverse of `voxel_to_patient` (continuous voxel indices).
    pub fn patient_to_voxel(&self, patient: [f64; 3]) -> [f64; 3] {
        let local = sub(patient, self.origin);
        [
            dot(local, self.axis_x) / self.spacing_mm[0],
            dot(local, self.axis_y) / self.spacing_mm[1],
            dot(local, self.axis_z) / self.spacing_mm[2],
        ]
    }

    /// Nearest voxel centre, rounded and clamped to the volume bounds.
    pub fn nearest_voxel_index(&self, patient: [f64; 3]) -> Option<[usize; 3]> {
        if !finite3(patient) {
            return None;
        }
        let voxel = self.patient_to_voxel(patient);
        if !finite3(voxel) {
            return None;
        }
        let mut result = [0usize; 3];
        for axis in 0..3 {
            let rounded = voxel[axis].round();
            let limit = (self.dimensions[axis] - 1) as f64;
            result[axis] = rounded.clamp(0.0, limit) as usize;
        }
        Some(result)
    }

    /// Actual projection of a source frame along the slice normal.
    pub fn source_projection(&self, frame_index: usize) -> Option<f64> {
        let position = *self.source_positions.get(frame_index)?;
        let projection = dot(position, self.axis_z);
        projection.is_finite().then_some(projection)
    }

    /// Source frame whose actual projection along the normal is closest to a
    /// patient point; exact ties choose the smaller frame index.
    pub fn nearest_source_frame_index(&self, patient: [f64; 3]) -> Option<usize> {
        if !finite3(patient) || self.source_positions.is_empty() {
            return None;
        }
        let projection = dot(patient, self.axis_z);
        if !projection.is_finite() {
            return None;
        }
        let mut best: Option<(usize, f64)> = None;
        for (index, position) in self.source_positions.iter().enumerate() {
            let frame_projection = dot(*position, self.axis_z);
            if !frame_projection.is_finite() {
                continue;
            }
            let distance = (frame_projection - projection).abs();
            if best.is_none_or(|(_, previous)| distance < previous) {
                best = Some((index, distance));
            }
        }
        best.map(|(index, _)| index)
    }

    fn anatomical_plane_axes(&self) -> ((usize, usize), (usize, usize)) {
        // Returns (sagittal fixed axis, sagittal column axis) and
        // (coronal fixed axis, coronal column axis).
        let px = dominant_patient_axis(self.axis_x);
        let py = dominant_patient_axis(self.axis_y);
        let pz = dominant_patient_axis(self.axis_z);
        if pz == Some(2) {
            match (px, py) {
                (Some(0), Some(1)) => ((0, 1), (1, 0)),
                (Some(1), Some(0)) => ((1, 0), (0, 1)),
                _ => ((0, 1), (1, 0)),
            }
        } else {
            ((0, 1), (1, 0))
        }
    }

    fn layout(&self, kind: PlaneKind) -> PlaneLayout {
        match kind {
            PlaneKind::Axial => PlaneLayout {
                fixed_axis: 2,
                col_axis: 0,
                row_axis: 1,
                col_sign: 1,
                row_sign: 1,
            },
            PlaneKind::Sagittal => {
                let ((fixed, col), _) = self.anatomical_plane_axes();
                PlaneLayout {
                    fixed_axis: fixed,
                    col_axis: col,
                    row_axis: 2,
                    col_sign: sign_toward(self.axis(col), [0.0, 1.0, 0.0]),
                    row_sign: sign_toward(self.axis_z, [0.0, 0.0, -1.0]),
                }
            }
            PlaneKind::Coronal => {
                let (_, (fixed, col)) = self.anatomical_plane_axes();
                PlaneLayout {
                    fixed_axis: fixed,
                    col_axis: col,
                    row_axis: 2,
                    col_sign: sign_toward(self.axis(col), [1.0, 0.0, 0.0]),
                    row_sign: sign_toward(self.axis_z, [0.0, 0.0, -1.0]),
                }
            }
        }
    }

    pub fn plane_dimension(&self, kind: PlaneKind) -> usize {
        match kind {
            PlaneKind::Axial => self.dimensions[2],
            _ => self.dimensions[self.layout(kind).fixed_axis],
        }
    }

    /// `(fixed_axis, column_axis, column_sign, row_axis, row_sign)` in volume
    /// voxel coordinates for a projection. Signs map increasing image column/
    /// row to increasing or decreasing voxel index of the corresponding axis.
    pub fn plane_voxel_axes(&self, kind: PlaneKind) -> (usize, usize, i8, usize, i8) {
        let layout = self.layout(kind);
        (
            layout.fixed_axis,
            layout.col_axis,
            layout.col_sign,
            layout.row_axis,
            layout.row_sign,
        )
    }

    /// Volume axis whose index selects the slice of an orthogonal section.
    /// Axial sections are indexed along z; sagittal/coronal use the layout's
    /// fixed axis (x/y, possibly swapped for permuted IOP).
    pub fn plane_fixed_axis(&self, kind: PlaneKind) -> usize {
        self.layout(kind).fixed_axis
    }

    pub fn plane_geometry(&self, kind: PlaneKind, index: usize) -> Option<PlaneGeometry> {
        if index >= self.plane_dimension(kind) {
            return None;
        }
        let layout = self.layout(kind);
        let columns = self.dimensions[layout.col_axis];
        let rows = self.dimensions[layout.row_axis];
        if columns == 0 || rows == 0 || self.dimensions[layout.fixed_axis] == 0 {
            return None;
        }
        let mut origin_voxel = [0i64; 3];
        origin_voxel[layout.fixed_axis] = index as i64;
        origin_voxel[layout.col_axis] = if layout.col_sign > 0 {
            0
        } else {
            (columns - 1) as i64
        };
        origin_voxel[layout.row_axis] = if layout.row_sign > 0 {
            0
        } else {
            (rows - 1) as i64
        };
        let position = if kind == PlaneKind::Axial {
            self.source_positions
                .get(index)
                .copied()
                .unwrap_or_else(|| self.voxel_to_patient([0.0, 0.0, index as f64]))
        } else {
            self.voxel_to_patient([
                origin_voxel[0] as f64,
                origin_voxel[1] as f64,
                origin_voxel[2] as f64,
            ])
        };
        let (orientation, normal) = if kind == PlaneKind::Axial {
            (self.source_orientation, self.axis_z)
        } else {
            let col_axis = self.axis(layout.col_axis);
            let row_axis = self.axis(layout.row_axis);
            let column_dir = [
                col_axis[0] * f64::from(layout.col_sign),
                col_axis[1] * f64::from(layout.col_sign),
                col_axis[2] * f64::from(layout.col_sign),
            ];
            let row_dir = [
                row_axis[0] * f64::from(layout.row_sign),
                row_axis[1] * f64::from(layout.row_sign),
                row_axis[2] * f64::from(layout.row_sign),
            ];
            let orientation = [
                column_dir[0],
                column_dir[1],
                column_dir[2],
                row_dir[0],
                row_dir[1],
                row_dir[2],
            ];
            (orientation, cross(column_dir, row_dir))
        };
        Some(PlaneGeometry {
            kind,
            index,
            columns,
            rows,
            column_spacing_mm: self.spacing_mm[layout.col_axis],
            row_spacing_mm: self.spacing_mm[layout.row_axis],
            position,
            orientation,
            normal,
            oblique: self.oblique,
            tilt_deg: self.tilt_deg,
            interpolated: false,
        })
    }

    /// Plane index containing a voxel index (used for common-point selection).
    pub fn plane_index_for_voxel(&self, kind: PlaneKind, voxel: [usize; 3]) -> Option<usize> {
        if (0..3).any(|axis| voxel[axis] >= self.dimensions[axis]) {
            return None;
        }
        let layout = self.layout(kind);
        Some(voxel[layout.fixed_axis])
    }

    fn voxel_mapping(
        &self,
        kind: PlaneKind,
        index: usize,
    ) -> Option<([i64; 3], [i8; 3], [i8; 3], usize, usize)> {
        if index >= self.plane_dimension(kind) {
            return None;
        }
        let layout = self.layout(kind);
        let columns = self.dimensions[layout.col_axis];
        let rows = self.dimensions[layout.row_axis];
        let mut origin = [0i64; 3];
        origin[layout.fixed_axis] = index as i64;
        origin[layout.col_axis] = if layout.col_sign > 0 {
            0
        } else {
            (columns - 1) as i64
        };
        origin[layout.row_axis] = if layout.row_sign > 0 {
            0
        } else {
            (rows - 1) as i64
        };
        let mut col_step = [0i8; 3];
        col_step[layout.col_axis] = layout.col_sign;
        let mut row_step = [0i8; 3];
        row_step[layout.row_axis] = layout.row_sign;
        Some((origin, col_step, row_step, columns, rows))
    }
}

/// Geometry of one plane through the volume at a fixed index.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlaneGeometry {
    pub kind: PlaneKind,
    pub index: usize,
    pub columns: usize,
    pub rows: usize,
    /// Physical step between columns (along `orientation[0..3]`).
    pub column_spacing_mm: f64,
    /// Physical step between rows (along `orientation[3..6]`).
    pub row_spacing_mm: f64,
    /// IPP of plane pixel `(0,0)` (top-left voxel centre).
    pub position: [f64; 3],
    /// DICOM-like IOP: column direction then row direction.
    pub orientation: [f64; 6],
    /// Plane normal `column_dir x row_dir`.
    pub normal: [f64; 3],
    /// True if this grid section is oblique (series-oriented, not strictly
    /// anatomical).
    pub oblique: bool,
    pub tilt_deg: f64,
    /// True for a reconstructed section whose values are interpolated in
    /// patient coordinates (N11i). Source frames and the exact regular N10
    /// grid are false. Coverage is carried by the image mask.
    pub interpolated: bool,
}

impl PlaneGeometry {
    pub fn column_dir(&self) -> [f64; 3] {
        [
            self.orientation[0],
            self.orientation[1],
            self.orientation[2],
        ]
    }

    pub fn row_dir(&self) -> [f64; 3] {
        [
            self.orientation[3],
            self.orientation[4],
            self.orientation[5],
        ]
    }

    /// Patient coordinates of a (possibly fractional) plane pixel centre.
    pub fn pixel_patient_position(&self, column: f64, row: f64) -> [f64; 3] {
        let col = self.column_dir();
        let row_dir = self.row_dir();
        let mut point = self.position;
        for axis in 0..3 {
            point[axis] += col[axis] * column * self.column_spacing_mm
                + row_dir[axis] * row * self.row_spacing_mm;
        }
        point
    }

    /// Inverse of `pixel_patient_position` in continuous pixel coordinates.
    pub fn patient_to_pixel(&self, patient: [f64; 3]) -> [f64; 2] {
        let local = sub(patient, self.position);
        [
            dot(local, self.column_dir()) / self.column_spacing_mm,
            dot(local, self.row_dir()) / self.row_spacing_mm,
        ]
    }
}

fn valid_volume_geometry(geometry: &VolumeGeometry) -> bool {
    finite3(geometry.origin)
        && [geometry.axis_x, geometry.axis_y, geometry.axis_z]
            .iter()
            .all(|axis| finite3(*axis))
        && geometry
            .spacing_mm
            .iter()
            .all(|spacing| spacing.is_finite() && *spacing > 0.0)
}

/// Build the N11h frame model for an exact regular N10 grid. The stored HU
/// slices are the original frames; no resampling or second volume is created.
/// Only the sampler borrows this geometry, so the stack is rebuilt on demand.
fn sampling_stack_for_geometry(geometry: &VolumeGeometry) -> Option<SliceStack> {
    if !valid_volume_geometry(geometry) {
        return None;
    }
    let [columns, rows, slices] = geometry.dimensions;
    if columns == 0 || rows == 0 || slices == 0 {
        return None;
    }
    let axis_x = normalize3(geometry.axis_x)?;
    let axis_y = normalize3(geometry.axis_y)?;
    let normal = normalize3(geometry.axis_z)?;
    let mut frames = Vec::with_capacity(slices);
    for index in 0..slices {
        let position = geometry
            .source_positions
            .get(index)
            .copied()
            .unwrap_or_else(|| geometry.voxel_to_patient([0.0, 0.0, index as f64]));
        let delta = sub(position, geometry.origin);
        let depth_mm = dot(delta, normal);
        let lateral_mm = [dot(delta, axis_x), dot(delta, axis_y)];
        if !depth_mm.is_finite() || !lateral_mm[0].is_finite() || !lateral_mm[1].is_finite() {
            return None;
        }
        frames.push(SlicePlane {
            position,
            orientation: geometry.source_orientation,
            column_dir: axis_x,
            row_dir: axis_y,
            normal,
            pixel_spacing: [geometry.spacing_mm[1], geometry.spacing_mm[0]],
            columns,
            rows,
            depth_mm,
            lateral_mm,
            bounds_mm: [
                [-0.5 * geometry.spacing_mm[0], -0.5 * geometry.spacing_mm[1]],
                [
                    (columns as f64 - 0.5) * geometry.spacing_mm[0],
                    (rows as f64 - 0.5) * geometry.spacing_mm[1],
                ],
            ],
        });
    }
    Some(SliceStack {
        class: SliceStackClass::OrthogonalGrid,
        origin: geometry.origin,
        axis_column: axis_x,
        axis_row: axis_y,
        normal,
        frames,
        mean_step_mm: geometry.spacing_mm[2],
        lateral_shift_per_depth: [0.0, 0.0],
        uniform_depth: true,
    })
}

fn normalize3(vector: [f64; 3]) -> Option<[f64; 3]> {
    if !finite3(vector) {
        return None;
    }
    let length = dot(vector, vector).sqrt();
    if !length.is_finite() || !(length > 0.0) {
        return None;
    }
    Some([vector[0] / length, vector[1] / length, vector[2] / length])
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct SampledPlaneLayout {
    /// Reference axis selecting the plane: 0 = column/lateral u, 1 = row/lateral v.
    fixed_ref: usize,
    /// Reference axis of increasing image column within the plane.
    col_ref: usize,
    col_sign: i8,
    row_sign: i8,
    columns: usize,
    rows: usize,
    fixed_origin_center: f64,
    fixed_step: f64,
    fixed_count: usize,
    col_start: f64,
    col_step: f64,
    row_start: f64,
    row_step: f64,
}

fn grid_from_border_bounds(
    min_border: f64,
    max_border: f64,
    spacing: f64,
) -> Result<(f64, usize), MprError> {
    if !min_border.is_finite()
        || !max_border.is_finite()
        || !spacing.is_finite()
        || !(spacing > 0.0)
    {
        return Err(MprError::NonFinite);
    }
    let width = max_border - min_border;
    if !width.is_finite() || width < 0.0 {
        return Err(MprError::NonFinite);
    }
    let ratio = width / spacing;
    if !ratio.is_finite() {
        return Err(MprError::IncompatibleGeometry);
    }
    let count_f = (ratio - 1e-9).ceil().max(1.0);
    if !count_f.is_finite() || count_f > (usize::MAX as f64) {
        return Err(MprError::IncompatibleGeometry);
    }
    let count = count_f as usize;
    if count == 0 {
        return Err(MprError::IncompatibleGeometry);
    }
    Ok((min_border + spacing * 0.5, count))
}

fn scale3(axis: [f64; 3], factor: f64) -> [f64; 3] {
    [axis[0] * factor, axis[1] * factor, axis[2] * factor]
}

fn sampled_anatomical_axes(axes: &[[f64; 3]; 3]) -> ((usize, usize), (usize, usize)) {
    let px = dominant_patient_axis(axes[0]);
    let py = dominant_patient_axis(axes[1]);
    let pz = dominant_patient_axis(axes[2]);
    if pz == Some(2) {
        match (px, py) {
            (Some(0), Some(1)) => ((0, 1), (1, 0)),
            (Some(1), Some(0)) => ((1, 0), (0, 1)),
            _ => ((0, 1), (1, 0)),
        }
    } else {
        ((0, 1), (1, 0))
    }
}

fn make_sampled_layout(
    axes: &[[f64; 3]; 3],
    fixed_ref: usize,
    col_ref: usize,
    col_target: [f64; 3],
    fixed: (f64, f64, usize),
    col: (f64, f64, usize),
    depth: (f64, f64, usize),
) -> SampledPlaneLayout {
    let col_sign = sign_toward(axes[col_ref], col_target);
    let row_sign = sign_toward(axes[2], [0.0, 0.0, -1.0]);
    let col_start = if col_sign > 0 {
        col.0
    } else {
        col.0 + (col.2.saturating_sub(1)) as f64 * col.1
    };
    let row_start = if row_sign > 0 {
        depth.0
    } else {
        depth.0 + (depth.2.saturating_sub(1)) as f64 * depth.1
    };
    SampledPlaneLayout {
        fixed_ref,
        col_ref,
        col_sign,
        row_sign,
        columns: col.2,
        rows: depth.2,
        fixed_origin_center: fixed.0,
        fixed_step: fixed.1,
        fixed_count: fixed.2,
        col_start,
        col_step: col.1,
        row_start,
        row_step: depth.1,
    }
}

/// Reconstruction description for supported shifted and/or variable-step
/// parallel stacks (N11i). Source frames stay exact, unmodified images; the
/// two orthogonal sections are sampled in patient LPS on grids covering the
/// physical projection bounds of all source frames. Their steps come from the
/// source pixel spacing and mean depth step, never from a lowered resolution.
/// Every reconstructed section is marked as interpolated and carries the
/// coverage mask from N11h.
#[derive(Clone, Debug, PartialEq)]
pub struct SampledGeometry {
    stack: SliceStack,
    oblique: bool,
    tilt_deg: f64,
    u_origin_center: f64,
    u_step: f64,
    u_count: usize,
    v_origin_center: f64,
    v_step: f64,
    v_count: usize,
    depth_origin_center: f64,
    depth_step: f64,
    depth_count: usize,
    sagittal: SampledPlaneLayout,
    coronal: SampledPlaneLayout,
}

impl SampledGeometry {
    pub fn from_stack(stack: SliceStack) -> Result<Self, MprError> {
        if stack.frames.len() < 2 {
            return Err(MprError::TooFewFrames);
        }
        let first = stack.frames.first().ok_or(MprError::IncompatibleGeometry)?;
        let last = stack.frames.last().ok_or(MprError::IncompatibleGeometry)?;
        let axes = [stack.axis_column, stack.axis_row, stack.normal];
        if !axes.iter().all(|axis| finite3(*axis)) || !finite3(stack.origin) {
            return Err(MprError::NonFinite);
        }
        let u_step = first.column_spacing_mm();
        let v_step = first.row_spacing_mm();
        let depth_step = stack.mean_step_mm;
        if !u_step.is_finite()
            || !v_step.is_finite()
            || !depth_step.is_finite()
            || !(u_step > 0.0)
            || !(v_step > 0.0)
            || !(depth_step > 0.0)
        {
            return Err(MprError::IncompatibleGeometry);
        }
        let mut u_min = f64::INFINITY;
        let mut u_max = f64::NEG_INFINITY;
        let mut v_min = f64::INFINITY;
        let mut v_max = f64::NEG_INFINITY;
        for plane in &stack.frames {
            let bounds = plane.bounds_mm;
            if !bounds
                .iter()
                .all(|pair| pair[0].is_finite() && pair[1].is_finite())
            {
                return Err(MprError::NonFinite);
            }
            u_min = u_min.min(bounds[0][0]);
            u_max = u_max.max(bounds[1][0]);
            v_min = v_min.min(bounds[0][1]);
            v_max = v_max.max(bounds[1][1]);
        }
        let (u_origin_center, u_count) = grid_from_border_bounds(u_min, u_max, u_step)?;
        let (v_origin_center, v_count) = grid_from_border_bounds(v_min, v_max, v_step)?;
        let depth_min = first.depth_mm;
        let depth_max = last.depth_mm;
        if !depth_min.is_finite() || !depth_max.is_finite() {
            return Err(MprError::NonFinite);
        }
        let span = depth_max - depth_min;
        if !span.is_finite() || !(span > 0.0) {
            return Err(MprError::IncompatibleGeometry);
        }
        let depth_ratio = span / depth_step;
        if !depth_ratio.is_finite() {
            return Err(MprError::IncompatibleGeometry);
        }
        let depth_count_f = (depth_ratio - 1e-9).ceil().max(0.0) + 1.0;
        if !depth_count_f.is_finite() || depth_count_f > (usize::MAX as f64) {
            return Err(MprError::IncompatibleGeometry);
        }
        let depth_count = depth_count_f as usize;
        if depth_count == 0 || depth_count < stack.frames.len() {
            return Err(MprError::IncompatibleGeometry);
        }
        let depth_origin_center = depth_min;
        let tilt_deg = axes.into_iter().map(axis_tilt_deg).fold(0.0_f64, f64::max);
        let px = dominant_patient_axis(axes[0]);
        let py = dominant_patient_axis(axes[1]);
        let pz = dominant_patient_axis(axes[2]);
        let anatomical_axial =
            pz == Some(2) && matches!((px, py), (Some(0), Some(1)) | (Some(1), Some(0)));
        let oblique = tilt_deg > GRID_ALIGNMENT_TOLERANCE_DEG || !anatomical_axial;
        let ((sag_fixed, sag_col), (cor_fixed, cor_col)) = sampled_anatomical_axes(&axes);
        let u_grid = (u_origin_center, u_step, u_count);
        let v_grid = (v_origin_center, v_step, v_count);
        let depth_grid = (depth_origin_center, depth_step, depth_count);
        let axis_grid = |index: usize| match index {
            0 => u_grid,
            1 => v_grid,
            _ => depth_grid,
        };
        let sagittal = make_sampled_layout(
            &axes,
            sag_fixed,
            sag_col,
            [0.0, 1.0, 0.0],
            axis_grid(sag_fixed),
            axis_grid(sag_col),
            depth_grid,
        );
        let coronal = make_sampled_layout(
            &axes,
            cor_fixed,
            cor_col,
            [1.0, 0.0, 0.0],
            axis_grid(cor_fixed),
            axis_grid(cor_col),
            depth_grid,
        );
        Ok(Self {
            stack,
            oblique,
            tilt_deg,
            u_origin_center,
            u_step,
            u_count,
            v_origin_center,
            v_step,
            v_count,
            depth_origin_center,
            depth_step,
            depth_count,
            sagittal,
            coronal,
        })
    }

    pub fn stack(&self) -> &SliceStack {
        &self.stack
    }

    pub fn source_dimensions(&self) -> [usize; 3] {
        let first = &self.stack.frames[0];
        [first.columns, first.rows, self.stack.frames.len()]
    }

    pub fn oblique(&self) -> bool {
        self.oblique
    }

    pub fn tilt_deg(&self) -> f64 {
        self.tilt_deg
    }

    fn layout(&self, kind: PlaneKind) -> Option<&SampledPlaneLayout> {
        match kind {
            PlaneKind::Axial => None,
            PlaneKind::Sagittal => Some(&self.sagittal),
            PlaneKind::Coronal => Some(&self.coronal),
        }
    }

    fn reference_axis(&self, axis: usize) -> Option<[f64; 3]> {
        match axis {
            0 => Some(self.stack.axis_column),
            1 => Some(self.stack.axis_row),
            2 => Some(self.stack.normal),
            _ => None,
        }
    }

    pub fn patient_to_reference(&self, patient: [f64; 3]) -> Option<[f64; 3]> {
        if !finite3(patient) {
            return None;
        }
        let delta = sub(patient, self.stack.origin);
        let reference = [
            dot(delta, self.stack.axis_column),
            dot(delta, self.stack.axis_row),
            dot(delta, self.stack.normal),
        ];
        finite3(reference).then_some(reference)
    }

    pub fn reference_to_patient(&self, reference: [f64; 3]) -> Option<[f64; 3]> {
        if !finite3(reference) {
            return None;
        }
        let mut point = self.stack.origin;
        for axis in 0..3 {
            point[axis] += self.stack.axis_column[axis] * reference[0]
                + self.stack.axis_row[axis] * reference[1]
                + self.stack.normal[axis] * reference[2];
        }
        finite3(point).then_some(point)
    }

    pub fn plane_dimension(&self, kind: PlaneKind) -> usize {
        match kind {
            PlaneKind::Axial => self.stack.frames.len(),
            _ => self
                .layout(kind)
                .map(|layout| layout.fixed_count)
                .unwrap_or(0),
        }
    }

    pub fn plane_geometry(&self, kind: PlaneKind, index: usize) -> Option<PlaneGeometry> {
        if kind == PlaneKind::Axial {
            let frame = self.stack.frames.get(index)?;
            return Some(PlaneGeometry {
                kind,
                index,
                columns: frame.columns,
                rows: frame.rows,
                column_spacing_mm: frame.column_spacing_mm(),
                row_spacing_mm: frame.row_spacing_mm(),
                position: frame.position,
                orientation: frame.orientation,
                normal: frame.normal,
                oblique: self.oblique,
                tilt_deg: self.tilt_deg,
                interpolated: false,
            });
        }
        let layout = self.layout(kind)?;
        if index >= layout.fixed_count {
            return None;
        }
        let fixed_coord = layout.fixed_origin_center + index as f64 * layout.fixed_step;
        let mut reference = [0.0; 3];
        reference[layout.fixed_ref] = fixed_coord;
        reference[layout.col_ref] = layout.col_start;
        reference[2] = layout.row_start;
        let position = self.reference_to_patient(reference)?;
        let col_axis = self.reference_axis(layout.col_ref)?;
        let column_dir = scale3(col_axis, f64::from(layout.col_sign));
        let row_dir = scale3(self.stack.normal, f64::from(layout.row_sign));
        let orientation = [
            column_dir[0],
            column_dir[1],
            column_dir[2],
            row_dir[0],
            row_dir[1],
            row_dir[2],
        ];
        let normal = cross(column_dir, row_dir);
        Some(PlaneGeometry {
            kind,
            index,
            columns: layout.columns,
            rows: layout.rows,
            column_spacing_mm: layout.col_step,
            row_spacing_mm: layout.row_step,
            position,
            orientation,
            normal,
            oblique: self.oblique,
            tilt_deg: self.tilt_deg,
            interpolated: true,
        })
    }

    pub fn plane_index_for_patient(&self, kind: PlaneKind, patient: [f64; 3]) -> Option<usize> {
        if kind == PlaneKind::Axial {
            return self.stack.nearest_frame_index_for_patient(patient);
        }
        let layout = self.layout(kind)?;
        let reference = self.patient_to_reference(patient)?;
        let coordinate = reference[layout.fixed_ref];
        if !coordinate.is_finite() || !(layout.fixed_step > 0.0) || layout.fixed_count == 0 {
            return None;
        }
        let raw = ((coordinate - layout.fixed_origin_center) / layout.fixed_step).round();
        if !raw.is_finite() {
            return None;
        }
        Some(raw.clamp(0.0, (layout.fixed_count - 1) as f64) as usize)
    }

    /// Reference axis selecting the plane: 0/1 are lateral axes, 2 is depth.
    pub fn fixed_reference_axis(&self, kind: PlaneKind) -> Option<usize> {
        match kind {
            PlaneKind::Axial => Some(2),
            _ => self.layout(kind).map(|layout| layout.fixed_ref),
        }
    }

    /// Coordinate of a plane centre along its fixed reference axis.
    pub fn plane_fixed_coordinate(&self, kind: PlaneKind, index: usize) -> Option<f64> {
        match kind {
            PlaneKind::Axial => self.stack.frames.get(index).map(|frame| frame.depth_mm),
            _ => {
                let layout = self.layout(kind)?;
                if index >= layout.fixed_count {
                    return None;
                }
                Some(layout.fixed_origin_center + index as f64 * layout.fixed_step)
            }
        }
    }

    pub fn reference_axis_limits(&self, axis: usize) -> Option<(f64, f64)> {
        match axis {
            0 => Some((
                self.u_origin_center,
                self.u_origin_center + (self.u_count - 1) as f64 * self.u_step,
            )),
            1 => Some((
                self.v_origin_center,
                self.v_origin_center + (self.v_count - 1) as f64 * self.v_step,
            )),
            2 => Some((
                self.depth_origin_center,
                self.depth_origin_center + (self.depth_count - 1) as f64 * self.depth_step,
            )),
            _ => None,
        }
    }

    pub fn reference_axis_step(&self, axis: usize) -> Option<f64> {
        match axis {
            0 => Some(self.u_step),
            1 => Some(self.v_step),
            2 => Some(self.depth_step),
            _ => None,
        }
    }

    fn base_volume_geometry(&self) -> Option<VolumeGeometry> {
        let first = self.stack.frames.first()?;
        let geometry = VolumeGeometry {
            origin: self.stack.origin,
            axis_x: self.stack.axis_column,
            axis_y: self.stack.axis_row,
            axis_z: self.stack.normal,
            spacing_mm: [
                first.column_spacing_mm(),
                first.row_spacing_mm(),
                self.stack.mean_step_mm,
            ],
            dimensions: self.source_dimensions(),
            source_orientation: first.orientation,
            source_positions: self
                .stack
                .frames
                .iter()
                .map(|frame| frame.position)
                .collect(),
            oblique: self.oblique,
            tilt_deg: self.tilt_deg,
        };
        valid_volume_geometry(&geometry).then_some(geometry)
    }
}

/// One source volume plus its validated geometry. Source slices are stored
/// independently in the smallest exact `i16`/`f32`/`f64` representation;
/// access restores the original `f64` bits. The regular N10 grid keeps exact
/// integer voxel plane sampling; shifted/variable stacks carry a
/// `SampledGeometry` and reconstruct orthogonal sections through N11h
/// patient-LPS sampling with a coverage mask. Source frames stay exact in both
/// paths.
#[derive(Clone, Debug, PartialEq)]
pub struct MprVolume {
    pub geometry: VolumeGeometry,
    hu: HuStore,
    sampled: Option<SampledGeometry>,
}

impl MprVolume {
    /// Build a volume from row-major frame slices. Values are stored per
    /// source slice in the smallest exact representation (`hu_store`).
    pub fn new(geometry: VolumeGeometry, hu: Vec<f64>) -> Option<Self> {
        let [columns, rows, slices] = geometry.dimensions;
        let frame_pixels = columns.checked_mul(rows)?;
        let expected = frame_pixels.checked_mul(slices)?;
        if expected == 0 || hu.len() != expected || !valid_volume_geometry(&geometry) {
            return None;
        }
        let mut builder = HuStoreBuilder::new(geometry.dimensions).ok()?;
        for slice in hu.chunks(frame_pixels) {
            builder.push_frame(slice).ok()?;
        }
        Self::from_store(geometry, builder.finish())
    }

    /// Wrap an already compactly built store after validating dimensions and
    /// geometry. No second dense copy is created.
    pub fn from_store(geometry: VolumeGeometry, hu: HuStore) -> Option<Self> {
        let [columns, rows, slices] = geometry.dimensions;
        let expected = columns.checked_mul(rows)?.checked_mul(slices)?;
        if expected == 0
            || hu.dimensions() != geometry.dimensions
            || hu.frame_count() != slices
            || hu.voxel_count()? != expected
            || !valid_volume_geometry(&geometry)
        {
            return None;
        }
        Some(Self {
            geometry,
            hu,
            sampled: None,
        })
    }

    /// Wrap a compact store built from N11g frames classified as a shifted or
    /// variable-step parallel stack. The source frames are not resampled or
    /// copied; sample transforms are validated once and new sections use N11h.
    pub fn from_sampled_store(sampled: SampledGeometry, hu: HuStore) -> Option<Self> {
        let dimensions = sampled.source_dimensions();
        let [columns, rows, slices] = dimensions;
        let expected = columns.checked_mul(rows)?.checked_mul(slices)?;
        if expected == 0
            || hu.dimensions() != dimensions
            || hu.frame_count() != slices
            || hu.voxel_count()? != expected
        {
            return None;
        }
        let geometry = sampled.base_volume_geometry()?;
        StackSampler::new(&sampled.stack, &hu).ok()?;
        Some(Self {
            geometry,
            hu,
            sampled: Some(sampled),
        })
    }

    pub fn is_sampled(&self) -> bool {
        self.sampled.is_some()
    }

    /// Validated parallel-frame model for N17h slab calculations. A regular
    /// grid builds its frame model on demand; shifted stacks borrow a clone of
    /// their stored stack. The compact HU store is never copied.
    pub(crate) fn slab_stack(&self) -> Option<SliceStack> {
        match &self.sampled {
            Some(sampled) => Some(sampled.stack.clone()),
            None => sampling_stack_for_geometry(&self.geometry),
        }
    }

    pub(crate) fn hu_store(&self) -> &HuStore {
        &self.hu
    }

    pub fn sampled_geometry(&self) -> Option<&SampledGeometry> {
        self.sampled.as_ref()
    }

    pub fn nearest_source_frame_index(&self, patient: [f64; 3]) -> Option<usize> {
        if let Some(sampled) = &self.sampled {
            sampled.stack.nearest_frame_index_for_patient(patient)
        } else {
            self.geometry.nearest_source_frame_index(patient)
        }
    }

    /// Dimensions and image spacing of one exact source frame (N04 order).
    pub fn source_frame_layout(&self, index: usize) -> Option<(usize, usize, [f64; 2])> {
        if let Some(sampled) = &self.sampled {
            let frame = sampled.stack.frames.get(index)?;
            Some((frame.columns, frame.rows, frame.pixel_spacing))
        } else {
            let [columns, rows, slices] = self.geometry.dimensions;
            if index >= slices {
                return None;
            }
            Some((
                columns,
                rows,
                [self.geometry.spacing_mm[1], self.geometry.spacing_mm[0]],
            ))
        }
    }

    pub fn frame_format(&self, slice: usize) -> Option<HuFormat> {
        self.hu.frame_format(slice)
    }

    pub fn voxel_count(&self) -> Option<usize> {
        self.hu.voxel_count()
    }

    /// Actual allocated bytes of the compact HU data buffers.
    pub fn data_bytes(&self) -> usize {
        self.hu.data_bytes()
    }

    /// Actual allocated bytes of the per-slice metadata vector.
    pub fn metadata_bytes(&self) -> usize {
        self.hu.metadata_bytes()
    }

    /// Actual allocated bytes of the HU storage including metadata.
    pub fn bytes_used(&self) -> usize {
        self.hu.bytes_used()
    }

    pub fn linear_index(&self, index: [usize; 3]) -> Option<usize> {
        let [x, y, z] = index;
        if x >= self.geometry.dimensions[0]
            || y >= self.geometry.dimensions[1]
            || z >= self.geometry.dimensions[2]
        {
            return None;
        }
        let [columns, rows, _] = self.geometry.dimensions;
        Some(
            z.checked_mul(columns)?
                .checked_mul(rows)?
                .checked_add(y.checked_mul(columns)?)?
                .checked_add(x)?,
        )
    }

    pub fn hu_at_index(&self, index: [usize; 3]) -> Option<f64> {
        self.hu.hu_at_index(index)
    }

    pub fn plane_dimension(&self, kind: PlaneKind) -> usize {
        match &self.sampled {
            Some(sampled) => sampled.plane_dimension(kind),
            None => self.geometry.plane_dimension(kind),
        }
    }

    pub fn plane_geometry(&self, kind: PlaneKind, index: usize) -> Option<PlaneGeometry> {
        match &self.sampled {
            Some(sampled) => sampled.plane_geometry(kind, index),
            None => self.geometry.plane_geometry(kind, index),
        }
    }

    /// Nearest plane index of an orthogonal section for a patient point.
    /// Axial uses the actual source-frame depth; reconstructed sections round
    /// their fixed reference coordinate.
    pub fn plane_index_for_patient(&self, kind: PlaneKind, patient: [f64; 3]) -> Option<usize> {
        if !finite3(patient) {
            return None;
        }
        if let Some(sampled) = &self.sampled {
            return sampled.plane_index_for_patient(kind, patient);
        }
        if kind == PlaneKind::Axial {
            return self.geometry.nearest_source_frame_index(patient);
        }
        let voxel = self.geometry.nearest_voxel_index(patient)?;
        self.geometry.plane_index_for_voxel(kind, voxel)
    }

    /// Sample an arbitrary physical plane specification directly from source
    /// HU through N11h. Regular N10 volumes build their frame model on demand;
    /// shifted/variable stacks use their stored `SliceStack`. No second volume
    /// or previous reconstruction is used.
    pub fn sample_plane_spec(
        &self,
        spec: &PlaneSampleSpec,
        cancel: &CancelFlag,
    ) -> Result<SampledPlane, SampleError> {
        if cancel.is_cancelled() {
            return Err(SampleError::Cancelled);
        }
        if let Some(sampled) = &self.sampled {
            let sampler = StackSampler::new(&sampled.stack, &self.hu)?;
            return sampler.sample_plane(spec, cancel);
        }
        let stack = sampling_stack_for_geometry(&self.geometry).ok_or(SampleError::Geometry)?;
        let sampler = StackSampler::new(&stack, &self.hu)?;
        sampler.sample_plane(spec, cancel)
    }

    /// Sample one patient LPS point in millimetres through the same N11h
    /// coverage rules as plane sampling. `None` means outside source coverage
    /// and is never replaced by the nearest slice or zero HU.
    pub fn sample_patient(&self, patient: [f64; 3]) -> Option<f64> {
        if let Some(sampled) = &self.sampled {
            let sampler = StackSampler::new(&sampled.stack, &self.hu).ok()?;
            return sampler.sample_patient(patient);
        }
        let stack = sampling_stack_for_geometry(&self.geometry)?;
        let sampler = StackSampler::new(&stack, &self.hu).ok()?;
        sampler.sample_patient(patient)
    }

    /// Sample a plane of a shifted/variable stack through N11h patient-LPS
    /// sampling. Returns the explicit coverage mask; unavailable slots are not
    /// HU. Regular N10 volumes do not have a sampled path and return an error.
    pub fn sample_plane(
        &self,
        kind: PlaneKind,
        index: usize,
        cancel: &CancelFlag,
    ) -> Result<SampledPlane, SampleError> {
        let sampled = self.sampled.as_ref().ok_or(SampleError::Geometry)?;
        let geometry = sampled
            .plane_geometry(kind, index)
            .ok_or(SampleError::Geometry)?;
        let spec = PlaneSampleSpec {
            origin: geometry.position,
            column_dir: geometry.column_dir(),
            row_dir: geometry.row_dir(),
            column_step_mm: geometry.column_spacing_mm,
            row_step_mm: geometry.row_spacing_mm,
            columns: geometry.columns,
            rows: geometry.rows,
        };
        let sampler = StackSampler::new(&sampled.stack, &self.hu)?;
        sampler.sample_plane(&spec, cancel)
    }

    /// Build the display/measurement image for one plane. Source frames and
    /// the exact regular grid keep the direct path without a mask; new
    /// reconstructed sections carry coverage and cancellation from N11h.
    pub fn plane_image(
        &self,
        kind: PlaneKind,
        index: usize,
        cancel: &CancelFlag,
    ) -> Result<Option<Image>, SampleError> {
        if cancel.is_cancelled() {
            return Err(SampleError::Cancelled);
        }
        let Some(geometry) = self.plane_geometry(kind, index) else {
            return Ok(None);
        };
        if self.sampled.is_some() && kind != PlaneKind::Axial {
            let plane = self.sample_plane(kind, index, cancel)?;
            let image = plane.into_image().ok_or(SampleError::Geometry)?;
            return Ok(Some(image));
        }
        let pixels = self
            .plane_pixels(kind, index)
            .ok_or(SampleError::Geometry)?;
        let image = Image::new(
            geometry.columns,
            geometry.rows,
            [geometry.row_spacing_mm, geometry.column_spacing_mm],
            pixels,
        )
        .ok_or(SampleError::Geometry)?;
        Ok(Some(image))
    }

    pub fn plane_pixel_voxel(
        &self,
        kind: PlaneKind,
        index: usize,
        column: usize,
        row: usize,
    ) -> Option<[usize; 3]> {
        if let Some(sampled) = &self.sampled {
            if kind != PlaneKind::Axial {
                return None;
            }
            let frame = sampled.stack.frames.get(index)?;
            return (column < frame.columns && row < frame.rows).then_some([column, row, index]);
        }
        let (origin, col_step, row_step, columns, rows) =
            self.geometry.voxel_mapping(kind, index)?;
        if column >= columns || row >= rows {
            return None;
        }
        let mut voxel = [0usize; 3];
        for axis in 0..3 {
            let value = origin[axis]
                + i64::from(col_step[axis]) * column as i64
                + i64::from(row_step[axis]) * row as i64;
            if value < 0 || value as usize >= self.geometry.dimensions[axis] {
                return None;
            }
            voxel[axis] = value as usize;
        }
        Some(voxel)
    }

    pub fn plane_pixel_hu(
        &self,
        kind: PlaneKind,
        index: usize,
        column: usize,
        row: usize,
    ) -> Option<f64> {
        let voxel = self.plane_pixel_voxel(kind, index, column, row)?;
        self.hu.hu_at_index(voxel)
    }

    /// Extract one plane at integer voxel indices. The source plane returns
    /// the contiguous slice in original row-major order; the orthogonal planes
    /// are gathered without interpolation or rescale.
    pub fn plane_pixels(&self, kind: PlaneKind, index: usize) -> Option<Vec<f64>> {
        if let Some(sampled) = &self.sampled {
            if kind != PlaneKind::Axial {
                // Reconstructed sections require the coverage mask from
                // sample_plane/plane_image; returning bare values would lose it.
                return None;
            }
            let frame = sampled.stack.frames.get(index)?;
            let slice_size = frame.columns.checked_mul(frame.rows)?;
            let mut pixels = Vec::with_capacity(slice_size);
            if !self.hu.copy_frame_into(index, &mut pixels) {
                return None;
            }
            return Some(pixels);
        }
        let geometry = self.geometry.plane_geometry(kind, index)?;
        if kind == PlaneKind::Axial {
            let slice_size = geometry.columns.checked_mul(geometry.rows)?;
            let mut pixels = Vec::with_capacity(slice_size);
            if !self.hu.copy_frame_into(index, &mut pixels) {
                return None;
            }
            return Some(pixels);
        }
        let (origin, col_step, row_step, columns, rows) =
            self.geometry.voxel_mapping(kind, index)?;
        let dimensions = self.geometry.dimensions;
        let last_col = (columns - 1) as i64;
        let last_row = (rows - 1) as i64;
        let col_offset = [
            i64::from(col_step[0]) * last_col,
            i64::from(col_step[1]) * last_col,
            i64::from(col_step[2]) * last_col,
        ];
        let row_offset = [
            i64::from(row_step[0]) * last_row,
            i64::from(row_step[1]) * last_row,
            i64::from(row_step[2]) * last_row,
        ];
        let corners = [
            origin,
            [
                origin[0] + col_offset[0],
                origin[1] + col_offset[1],
                origin[2] + col_offset[2],
            ],
            [
                origin[0] + row_offset[0],
                origin[1] + row_offset[1],
                origin[2] + row_offset[2],
            ],
            [
                origin[0] + col_offset[0] + row_offset[0],
                origin[1] + col_offset[1] + row_offset[1],
                origin[2] + col_offset[2] + row_offset[2],
            ],
        ];
        let stride_y = dimensions[0] as i64;
        let stride_z = stride_y * dimensions[1] as i64;
        let linear = |voxel: [i64; 3]| voxel[0] + voxel[1] * stride_y + voxel[2] * stride_z;
        let mut min_linear = i64::MAX;
        let mut max_linear = i64::MIN;
        for corner in corners {
            for axis in 0..3 {
                if corner[axis] < 0 || corner[axis] as usize >= dimensions[axis] {
                    return None;
                }
            }
            let at = linear(corner);
            min_linear = min_linear.min(at);
            max_linear = max_linear.max(at);
        }
        let volume_len = self.hu.voxel_count()?;
        if min_linear < 0 || max_linear >= i64::try_from(volume_len).ok()? {
            return None;
        }
        let start = linear(origin);
        let col_linear = i64::from(col_step[0])
            + i64::from(col_step[1]) * stride_y
            + i64::from(col_step[2]) * stride_z;
        let row_linear = i64::from(row_step[0])
            + i64::from(row_step[1]) * stride_y
            + i64::from(row_step[2]) * stride_z;
        let mut pixels = Vec::with_capacity(columns.checked_mul(rows)?);
        if col_linear == 1 {
            for row in 0..rows {
                let row_start = start + row_linear * row as i64;
                let slice = row_start / stride_z;
                let local = row_start % stride_z;
                if slice < 0 || local < 0 {
                    return None;
                }
                if !self.hu.copy_frame_range_into(
                    slice as usize,
                    local as usize,
                    columns,
                    false,
                    &mut pixels,
                ) {
                    return None;
                }
            }
        } else if col_linear == -1 {
            for row in 0..rows {
                let row_end = start + row_linear * row as i64;
                let row_begin = row_end + 1 - columns as i64;
                let slice = row_begin / stride_z;
                let local = row_begin % stride_z;
                if slice < 0 || local < 0 {
                    return None;
                }
                if !self.hu.copy_frame_range_into(
                    slice as usize,
                    local as usize,
                    columns,
                    true,
                    &mut pixels,
                ) {
                    return None;
                }
            }
        } else {
            for row in 0..rows {
                let row_start = start + row_linear * row as i64;
                for column in 0..columns {
                    let at = row_start + col_linear * column as i64;
                    let linear = usize::try_from(at).ok()?;
                    pixels.push(self.hu.hu_at_linear(linear)?);
                }
            }
        }
        Some(pixels)
    }
}

/// Errors of patient-plane sampling (N11h). They are separate from load
/// errors because sampling never creates a second full volume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleError {
    Geometry,
    InvalidPlane,
    PlaneTooLarge,
    Overflow,
    AllocationFailed,
    Cancelled,
}

impl SampleError {
    pub fn message(self) -> &'static str {
        match self {
            Self::Geometry => "Геометрия серии несовместима с выборкой HU.",
            Self::InvalidPlane => "Неверные параметры плоскости выборки.",
            Self::PlaneTooLarge => "Слишком большой размер плоскости выборки.",
            Self::Overflow => "Слишком большой размер выборки.",
            Self::AllocationFailed => "Не удалось выделить память для плоскости выборки.",
            Self::Cancelled => "Выборка отменена.",
        }
    }
}

/// Bit-packed coverage mask: one bit per row-major plane pixel, `1` means the
/// value is a valid HU sample at that pixel centre. `0` means the point is
/// outside the convex hull of source pixel centres, outside the source depth
/// range, or one positive-weight source frame does not cover it. The mask, not
/// any special HU value or NaN, is the contract for N11i0/N11i/N11j.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaneMask {
    bits: Vec<u64>,
    len: usize,
    valid_count: usize,
}

impl PlaneMask {
    pub(crate) fn empty(len: usize) -> Result<Self, SampleError> {
        if len == 0 {
            return Err(SampleError::InvalidPlane);
        }
        let words = len
            .checked_add(MASK_WORD_BITS - 1)
            .ok_or(SampleError::Overflow)?
            / MASK_WORD_BITS;
        let mut bits: Vec<u64> = Vec::new();
        bits.try_reserve_exact(words)
            .map_err(|_| SampleError::AllocationFailed)?;
        bits.resize(words, 0);
        Ok(Self {
            bits,
            len,
            valid_count: 0,
        })
    }

    pub(crate) fn mark_valid(&mut self, index: usize) {
        let Some(word) = self.bits.get_mut(index / MASK_WORD_BITS) else {
            return;
        };
        let bit = 1u64 << (index % MASK_WORD_BITS);
        if *word & bit == 0 {
            *word |= bit;
            self.valid_count += 1;
        }
    }

    fn or_words(&mut self, first_word: usize, words: &[u64]) {
        for (offset, &word) in words.iter().enumerate() {
            if let Some(slot) = self.bits.get_mut(first_word + offset) {
                *slot |= word;
            }
        }
    }

    fn recount_valid(&mut self) {
        self.valid_count = self
            .bits
            .iter()
            .map(|word| word.count_ones() as usize)
            .sum();
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn is_valid(&self, index: usize) -> bool {
        if index >= self.len {
            return false;
        }
        self.bits
            .get(index / MASK_WORD_BITS)
            .is_some_and(|word| word & (1u64 << (index % MASK_WORD_BITS)) != 0)
    }

    pub fn valid_count(&self) -> usize {
        self.valid_count
    }

    pub fn invalid_count(&self) -> usize {
        self.len - self.valid_count
    }

    pub fn all_valid(&self) -> bool {
        self.valid_count == self.len
    }

    pub fn bytes_used(&self) -> usize {
        self.bits
            .capacity()
            .saturating_mul(std::mem::size_of::<u64>())
    }
}

/// Physical plane request in patient LPS millimetres. `origin` is pixel `(0,0)`
/// centre, `column_dir` and `row_dir` are unit orthogonal directions of
/// increasing column/row, and both steps are positive millimetres between
/// adjacent pixel centres. Pixel `(c,r)` centre is
/// `origin + c*column_dir*column_step_mm + r*row_dir*row_step_mm`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlaneSampleSpec {
    pub origin: [f64; 3],
    pub column_dir: [f64; 3],
    pub row_dir: [f64; 3],
    pub column_step_mm: f64,
    pub row_step_mm: f64,
    pub columns: usize,
    pub rows: usize,
}

impl PlaneSampleSpec {
    pub(crate) fn validate(&self) -> Result<(), SampleError> {
        if self.columns == 0 || self.rows == 0 {
            return Err(SampleError::InvalidPlane);
        }
        if !finite3(self.origin) || !finite3(self.column_dir) || !finite3(self.row_dir) {
            return Err(SampleError::InvalidPlane);
        }
        let column_length = dot(self.column_dir, self.column_dir).sqrt();
        let row_length = dot(self.row_dir, self.row_dir).sqrt();
        if !column_length.is_finite()
            || !row_length.is_finite()
            || (column_length - 1.0).abs() > ORIENTATION_TOLERANCE
            || (row_length - 1.0).abs() > ORIENTATION_TOLERANCE
            || dot(self.column_dir, self.row_dir).abs() > ORIENTATION_TOLERANCE
        {
            return Err(SampleError::InvalidPlane);
        }
        if !self.column_step_mm.is_finite()
            || !self.row_step_mm.is_finite()
            || !(self.column_step_mm > 0.0)
            || !(self.row_step_mm > 0.0)
        {
            return Err(SampleError::InvalidPlane);
        }
        Ok(())
    }
}

/// Controlled allocation size for a sampled plane's `f64` values and bit mask.
/// This is the value to include in the N11f/N11i0 budget before sampling.
pub fn plane_sample_bytes(columns: usize, rows: usize) -> Option<usize> {
    let pixels = columns.checked_mul(rows)?;
    let words = pixels
        .checked_add(MASK_WORD_BITS - 1)?
        .checked_div(MASK_WORD_BITS)?;
    pixels
        .checked_mul(std::mem::size_of::<f64>())?
        .checked_add(words.checked_mul(std::mem::size_of::<u64>())?)
}

/// One sampled physical plane. Only elements with `mask.is_valid(index) == true`
/// carry HU; invalid slots are not HU and must not be read (use `hu_at`).
#[derive(Clone, Debug, PartialEq)]
pub struct SampledPlane {
    pub spec: PlaneSampleSpec,
    pub values: Vec<f64>,
    pub mask: PlaneMask,
}

impl SampledPlane {
    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    fn index(&self, column: usize, row: usize) -> Option<usize> {
        if column >= self.spec.columns || row >= self.spec.rows {
            return None;
        }
        row.checked_mul(self.spec.columns)?.checked_add(column)
    }

    pub fn is_valid(&self, column: usize, row: usize) -> bool {
        self.index(column, row)
            .is_some_and(|index| self.mask.is_valid(index))
    }

    pub fn hu_at(&self, column: usize, row: usize) -> Option<f64> {
        let index = self.index(column, row)?;
        if !self.mask.is_valid(index) {
            return None;
        }
        self.values.get(index).copied()
    }

    pub fn bytes_used(&self) -> usize {
        self.values
            .capacity()
            .saturating_mul(std::mem::size_of::<f64>())
            .saturating_add(self.mask.bytes_used())
    }

    /// Convert a sampled plane into a display/measurement `Image`.
    /// Coverage travels with the image and uncovered slots are never read.
    /// An all-valid mask is dropped by `Image::with_coverage`; mismatched
    /// dimensions, spacing or mask values are rejected.
    pub fn into_image(self) -> Option<Image> {
        let Self { spec, values, mask } = self;
        let pixels = spec.columns.checked_mul(spec.rows)?;
        if mask.len != pixels {
            return None;
        }
        let image = Image::new(
            spec.columns,
            spec.rows,
            [spec.row_step_mm, spec.column_step_mm],
            values,
        )?;
        let coverage = CoverageMask::from_words(mask.len, mask.bits)?;
        image.with_coverage(coverage)
    }
}

/// Constant per-frame inverse transform from LPS millimetres to continuous
/// frame pixel coordinates, plus physical spacing and depth.
#[derive(Clone, Copy, Debug)]
struct FrameTransform {
    columns: usize,
    max_column: f64,
    max_row: f64,
    tol_column: f64,
    tol_row: f64,
    inv_column: [f64; 3],
    inv_row: [f64; 3],
    column_offset: f64,
    row_offset: f64,
}

impl FrameTransform {
    fn new(plane: &SlicePlane) -> Option<Self> {
        if plane.columns == 0 || plane.rows == 0 {
            return None;
        }
        if !finite3(plane.position)
            || !finite3(plane.column_dir)
            || !finite3(plane.row_dir)
            || !plane.depth_mm.is_finite()
        {
            return None;
        }
        let column_spacing_mm = plane.column_spacing_mm();
        let row_spacing_mm = plane.row_spacing_mm();
        if !column_spacing_mm.is_finite()
            || !row_spacing_mm.is_finite()
            || !(column_spacing_mm > 0.0)
            || !(row_spacing_mm > 0.0)
        {
            return None;
        }
        let inv_column = [
            plane.column_dir[0] / column_spacing_mm,
            plane.column_dir[1] / column_spacing_mm,
            plane.column_dir[2] / column_spacing_mm,
        ];
        let inv_row = [
            plane.row_dir[0] / row_spacing_mm,
            plane.row_dir[1] / row_spacing_mm,
            plane.row_dir[2] / row_spacing_mm,
        ];
        if !finite3(inv_column) || !finite3(inv_row) {
            return None;
        }
        let column_offset = dot(plane.position, inv_column);
        let row_offset = dot(plane.position, inv_row);
        if !column_offset.is_finite() || !row_offset.is_finite() {
            return None;
        }
        // Tolerances and node bounds only depend on the frame spacing and
        // size; precomputing the same expressions once per frame avoids two
        // divisions and size conversions inside every pixel's frame lookup.
        let tol_column = (SAMPLE_EXACT_TOLERANCE_MM / column_spacing_mm).min(1e-3);
        let tol_row = (SAMPLE_EXACT_TOLERANCE_MM / row_spacing_mm).min(1e-3);
        Some(Self {
            columns: plane.columns,
            max_column: (plane.columns - 1) as f64,
            max_row: (plane.rows - 1) as f64,
            tol_column,
            tol_row,
            inv_column,
            inv_row,
            column_offset,
            row_offset,
        })
    }

    fn patient_to_pixel(&self, patient: [f64; 3]) -> Option<[f64; 2]> {
        let column = dot(patient, self.inv_column) - self.column_offset;
        let row = dot(patient, self.inv_row) - self.row_offset;
        (column.is_finite() && row.is_finite()).then_some([column, row])
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum DepthBracket {
    Exact(usize),
    Between {
        lower: usize,
        upper: usize,
        upper_weight: f64,
    },
}

#[derive(Clone, Copy, Debug)]
struct PlaneFrameTransform {
    base_column: f64,
    plane_column_step_column: f64,
    plane_row_step_column: f64,
    base_row: f64,
    plane_column_step_row: f64,
    plane_row_step_row: f64,
}

#[derive(Clone, Debug)]
struct PlaneTransform {
    depth_base: f64,
    depth_column_step: f64,
    depth_row_step: f64,
    frames: Vec<PlaneFrameTransform>,
}

trait PlaneMaskSink {
    fn mark(&mut self, index: usize);
}

struct DirectMask<'a>(&'a mut PlaneMask);

impl PlaneMaskSink for DirectMask<'_> {
    #[inline]
    fn mark(&mut self, index: usize) {
        self.0.mark_valid(index);
    }
}

struct LocalMask {
    first_word: usize,
    words: Vec<u64>,
}

impl LocalMask {
    fn new(first_word: usize, word_count: usize) -> Result<Self, SampleError> {
        let mut words = Vec::new();
        words
            .try_reserve_exact(word_count)
            .map_err(|_| SampleError::AllocationFailed)?;
        words.resize(word_count, 0);
        Ok(Self { first_word, words })
    }
}

impl PlaneMaskSink for LocalMask {
    #[inline]
    fn mark(&mut self, index: usize) {
        let word = index / MASK_WORD_BITS - self.first_word;
        let bit = 1u64 << (index % MASK_WORD_BITS);
        if let Some(slot) = self.words.get_mut(word) {
            *slot |= bit;
        }
    }
}

trait SampleValue: Copy {
    fn to_f64(self) -> f64;
}

impl SampleValue for i16 {
    #[inline]
    fn to_f64(self) -> f64 {
        f64::from(self)
    }
}

impl SampleValue for f32 {
    #[inline]
    fn to_f64(self) -> f64 {
        f64::from(self)
    }
}

impl SampleValue for f64 {
    #[inline]
    fn to_f64(self) -> f64 {
        self
    }
}

#[inline]
fn sample_values<T: SampleValue>(
    values: &[T],
    columns: usize,
    top: usize,
    column_fraction: Option<f64>,
    row_fraction: Option<f64>,
) -> Option<f64> {
    let top_left = values[top].to_f64();
    match (column_fraction, row_fraction) {
        (None, None) => Some(top_left),
        (Some(wx), None) => {
            let top_right = values[top + 1].to_f64();
            Some(top_left + (top_right - top_left) * wx)
        }
        (None, Some(wy)) => {
            let bottom_left = values[top + columns].to_f64();
            Some(top_left + (bottom_left - top_left) * wy)
        }
        (Some(wx), Some(wy)) => {
            let top_right = values[top + 1].to_f64();
            let bottom_left = values[top + columns].to_f64();
            let bottom_right = values[top + columns + 1].to_f64();
            let top_value = top_left + (top_right - top_left) * wx;
            let bottom_value = bottom_left + (bottom_right - bottom_left) * wx;
            Some(top_value + (bottom_value - top_value) * wy)
        }
    }
}

fn snap_axis(value: f64, max_index: f64, tolerance: f64) -> (usize, Option<f64>) {
    let nearest = value.round();
    if (value - nearest).abs() <= tolerance {
        (nearest.clamp(0.0, max_index) as usize, None)
    } else {
        let base = value.floor();
        (base as usize, Some(value - base))
    }
}

/// Precomputed patient-LPS sampler over the validated N11g stack and compact
/// N11e store. Construction precomputes each frame's inverse plane transform;
/// plane sampling additionally precomputes its constant affine mapping, reuses
/// the monotone depth bracket along a row and reads typed frame slices without
/// per-neighbour linear-index division or a linear frame scan per pixel. The
/// sampler borrows the store and does not create a second full volume.
///
/// Depth is measured in millimetres along `SliceStack::normal` from the stack
/// origin. Adjacent frame weights come from physical depth distances, so an
/// irregular step never gets equal weights. Within a frame the point is
/// projected into that frame's own IPP/IOP/PixelSpacing and bilinearly
/// interpolated; exact source nodes return stored bits without arithmetic.
/// Edges never access zero-weight neighbours. Outside coverage, or when any
/// positive-weight frame lacks coverage, the result is `None`/mask `0`; no
/// zero HU is mixed in and gaps are not filled (N11g rejects gaps above
/// `MAX_SLICE_GAP_MM`).
pub struct StackSampler<'a> {
    stack: &'a SliceStack,
    store: &'a HuStore,
    frames: Vec<FrameTransform>,
    depths: Vec<f64>,
    normal: [f64; 3],
    normal_origin: f64,
}

impl<'a> StackSampler<'a> {
    pub fn new(stack: &'a SliceStack, store: &'a HuStore) -> Result<Self, SampleError> {
        let [columns, rows, slices] = store.dimensions();
        if columns == 0 || rows == 0 || slices == 0 {
            return Err(SampleError::Geometry);
        }
        if stack.frames.is_empty() || stack.frames.len() != slices || store.frame_count() != slices
        {
            return Err(SampleError::Geometry);
        }
        let expected_voxels = columns
            .checked_mul(rows)
            .and_then(|pixels| pixels.checked_mul(slices))
            .ok_or(SampleError::Overflow)?;
        if store.voxel_count() != Some(expected_voxels) {
            return Err(SampleError::Geometry);
        }
        if !finite3(stack.origin) || !finite3(stack.normal) {
            return Err(SampleError::Geometry);
        }
        let normal_origin = dot(stack.origin, stack.normal);
        if !normal_origin.is_finite() {
            return Err(SampleError::Geometry);
        }
        let mut frames = Vec::new();
        frames
            .try_reserve_exact(slices)
            .map_err(|_| SampleError::AllocationFailed)?;
        let mut depths = Vec::new();
        depths
            .try_reserve_exact(slices)
            .map_err(|_| SampleError::AllocationFailed)?;
        let mut previous_depth: Option<f64> = None;
        for plane in &stack.frames {
            if plane.columns != columns || plane.rows != rows {
                return Err(SampleError::Geometry);
            }
            let transform = FrameTransform::new(plane).ok_or(SampleError::Geometry)?;
            let depth = plane.depth_mm;
            if let Some(previous) = previous_depth {
                let gap: f64 = depth - previous;
                if !gap.is_finite() || gap <= POSITION_TOLERANCE_MM || gap > MAX_SLICE_GAP_MM {
                    return Err(SampleError::Geometry);
                }
            }
            previous_depth = Some(depth);
            frames.push(transform);
            depths.push(depth);
        }
        Ok(Self {
            stack,
            store,
            frames,
            depths,
            normal: stack.normal,
            normal_origin,
        })
    }

    pub fn frame_count(&self) -> usize {
        self.stack.frames.len()
    }

    fn bracket_from_upper(&self, upper: usize, depth: f64) -> Option<DepthBracket> {
        let depths = &self.depths;
        let lower = upper.checked_sub(1)?;
        let lower_depth = depths[lower];
        let upper_depth = depths[upper];
        if depth - lower_depth <= SAMPLE_EXACT_TOLERANCE_MM {
            return Some(DepthBracket::Exact(lower));
        }
        if upper_depth - depth <= SAMPLE_EXACT_TOLERANCE_MM {
            return Some(DepthBracket::Exact(upper));
        }
        let span = upper_depth - lower_depth;
        if !span.is_finite() || !(span > 0.0) {
            return None;
        }
        let upper_weight = (depth - lower_depth) / span;
        if !upper_weight.is_finite() || upper_weight <= 0.0 || upper_weight >= 1.0 {
            return None;
        }
        Some(DepthBracket::Between {
            lower,
            upper,
            upper_weight,
        })
    }

    fn bracket_depth(&self, depth: f64) -> Option<DepthBracket> {
        if !depth.is_finite() {
            return None;
        }
        let depths = &self.depths;
        let first = *depths.first()?;
        let last = *depths.last()?;
        if depth < first - SAMPLE_EXACT_TOLERANCE_MM || depth > last + SAMPLE_EXACT_TOLERANCE_MM {
            return None;
        }
        if depths.len() == 1 || depth <= first + SAMPLE_EXACT_TOLERANCE_MM {
            return Some(DepthBracket::Exact(0));
        }
        if depth >= last - SAMPLE_EXACT_TOLERANCE_MM {
            return Some(DepthBracket::Exact(depths.len() - 1));
        }
        let upper = depths.partition_point(|&frame_depth| frame_depth < depth);
        if upper >= depths.len() {
            return None;
        }
        self.bracket_from_upper(upper, depth)
    }

    /// Same bracket as `bracket_depth`, but reuses the previous column's
    /// partition point while depth moves monotonically along a row. Early
    /// range exits and exact-node tests are unchanged; the search never keeps
    /// accumulated coordinates, only the frame index bracket.
    fn bracket_depth_with_cursor(
        &self,
        depth: f64,
        cursor: &mut usize,
        forward: bool,
    ) -> Option<DepthBracket> {
        if !depth.is_finite() {
            return None;
        }
        let depths = &self.depths;
        let first = *depths.first()?;
        let last = *depths.last()?;
        if depth < first - SAMPLE_EXACT_TOLERANCE_MM || depth > last + SAMPLE_EXACT_TOLERANCE_MM {
            return None;
        }
        if depths.len() == 1 || depth <= first + SAMPLE_EXACT_TOLERANCE_MM {
            return Some(DepthBracket::Exact(0));
        }
        if depth >= last - SAMPLE_EXACT_TOLERANCE_MM {
            return Some(DepthBracket::Exact(depths.len() - 1));
        }
        let mut upper = (*cursor).clamp(1, depths.len() - 1);
        if forward {
            while upper < depths.len() && depths[upper] < depth {
                upper += 1;
            }
        } else {
            while upper > 0 && depths[upper - 1] >= depth {
                upper -= 1;
            }
        }
        if upper >= depths.len() {
            return None;
        }
        *cursor = upper;
        self.bracket_from_upper(upper, depth)
    }

    fn sample_frame(&self, frame_index: usize, coordinates: [f64; 2]) -> Option<f64> {
        let frame = self.frames.get(frame_index)?;
        let [column, row] = coordinates;
        if !column.is_finite() || !row.is_finite() {
            return None;
        }
        if column < -frame.tol_column
            || column > frame.max_column + frame.tol_column
            || row < -frame.tol_row
            || row > frame.max_row + frame.tol_row
        {
            return None;
        }
        let column = column.clamp(0.0, frame.max_column);
        let row = row.clamp(0.0, frame.max_row);
        let (column_index, column_fraction) = snap_axis(column, frame.max_column, frame.tol_column);
        let (row_index, row_fraction) = snap_axis(row, frame.max_row, frame.tol_row);
        let top = row_index
            .checked_mul(frame.columns)?
            .checked_add(column_index)?;
        let values = self.store.frame_values(frame_index)?;
        match values {
            crate::hu_store::FrameValues::I16(slice) => {
                sample_values(slice, frame.columns, top, column_fraction, row_fraction)
            }
            crate::hu_store::FrameValues::F32(slice) => {
                sample_values(slice, frame.columns, top, column_fraction, row_fraction)
            }
            crate::hu_store::FrameValues::F64(slice) => {
                sample_values(slice, frame.columns, top, column_fraction, row_fraction)
            }
        }
    }

    #[inline]
    fn plane_coordinates(map: &PlaneFrameTransform, column_f: f64, row_f: f64) -> Option<[f64; 2]> {
        let column_coord = map.base_column
            + map.plane_column_step_column * column_f
            + map.plane_row_step_column * row_f;
        let row_coord =
            map.base_row + map.plane_column_step_row * column_f + map.plane_row_step_row * row_f;
        (column_coord.is_finite() && row_coord.is_finite()).then_some([column_coord, row_coord])
    }

    #[inline]
    fn sample_plane_point(
        &self,
        transform: &PlaneTransform,
        bracket: DepthBracket,
        column_f: f64,
        row_f: f64,
    ) -> Option<f64> {
        match bracket {
            DepthBracket::Exact(index) => {
                let map = transform.frames.get(index)?;
                let point = Self::plane_coordinates(map, column_f, row_f)?;
                self.sample_frame(index, point)
            }
            DepthBracket::Between {
                lower,
                upper,
                upper_weight,
            } => {
                let lower_map = transform.frames.get(lower)?;
                let lower_point = Self::plane_coordinates(lower_map, column_f, row_f)?;
                let lower_value = self.sample_frame(lower, lower_point)?;
                let upper_map = transform.frames.get(upper)?;
                let upper_point = Self::plane_coordinates(upper_map, column_f, row_f)?;
                let upper_value = self.sample_frame(upper, upper_point)?;
                Some(lower_value + (upper_value - lower_value) * upper_weight)
            }
        }
    }

    fn sample_bracket<F>(&self, bracket: DepthBracket, mut coordinates: F) -> Option<f64>
    where
        F: FnMut(usize) -> Option<[f64; 2]>,
    {
        match bracket {
            DepthBracket::Exact(index) => {
                let point = coordinates(index)?;
                self.sample_frame(index, point)
            }
            DepthBracket::Between {
                lower,
                upper,
                upper_weight,
            } => {
                let lower_point = coordinates(lower)?;
                let lower_value = self.sample_frame(lower, lower_point)?;
                let upper_point = coordinates(upper)?;
                let upper_value = self.sample_frame(upper, upper_point)?;
                Some(lower_value + (upper_value - lower_value) * upper_weight)
            }
        }
    }

    /// Sample one patient LPS point in millimetres. `None` means outside source
    /// coverage; it is never replaced with zero HU. Stored non-finite values
    /// are returned as data at covered points and are not used as a mask.
    pub fn sample_patient(&self, patient: [f64; 3]) -> Option<f64> {
        if !finite3(patient) {
            return None;
        }
        let depth = dot(patient, self.normal) - self.normal_origin;
        if !depth.is_finite() {
            return None;
        }
        let bracket = self.bracket_depth(depth)?;
        self.sample_bracket(bracket, |frame_index| {
            self.frames.get(frame_index)?.patient_to_pixel(patient)
        })
    }

    fn build_plane_transform(&self, spec: &PlaneSampleSpec) -> Result<PlaneTransform, SampleError> {
        let column_step = [
            spec.column_dir[0] * spec.column_step_mm,
            spec.column_dir[1] * spec.column_step_mm,
            spec.column_dir[2] * spec.column_step_mm,
        ];
        let row_step = [
            spec.row_dir[0] * spec.row_step_mm,
            spec.row_dir[1] * spec.row_step_mm,
            spec.row_dir[2] * spec.row_step_mm,
        ];
        let depth_base = dot(spec.origin, self.normal) - self.normal_origin;
        let depth_column_step = dot(column_step, self.normal);
        let depth_row_step = dot(row_step, self.normal);
        if ![depth_base, depth_column_step, depth_row_step]
            .iter()
            .all(|value| value.is_finite())
        {
            return Err(SampleError::InvalidPlane);
        }
        let mut frames = Vec::new();
        frames
            .try_reserve_exact(self.frames.len())
            .map_err(|_| SampleError::AllocationFailed)?;
        for frame in &self.frames {
            let map = PlaneFrameTransform {
                base_column: dot(spec.origin, frame.inv_column) - frame.column_offset,
                plane_column_step_column: dot(column_step, frame.inv_column),
                plane_row_step_column: dot(row_step, frame.inv_column),
                base_row: dot(spec.origin, frame.inv_row) - frame.row_offset,
                plane_column_step_row: dot(column_step, frame.inv_row),
                plane_row_step_row: dot(row_step, frame.inv_row),
            };
            if ![
                map.base_column,
                map.plane_column_step_column,
                map.plane_row_step_column,
                map.base_row,
                map.plane_column_step_row,
                map.plane_row_step_row,
            ]
            .iter()
            .all(|value| value.is_finite())
            {
                return Err(SampleError::InvalidPlane);
            }
            frames.push(map);
        }
        Ok(PlaneTransform {
            depth_base,
            depth_column_step,
            depth_row_step,
            frames,
        })
    }

    /// Sample a physical plane through the source stack. Values are raw HU in
    /// patient units; no W/C is involved. Pixels without coverage keep mask
    /// bit `0` and `hu_at` returns `None`; no extrapolation, edge stretching or
    /// zero-HU substitution is performed. Size shares `MPR_MAX_PLANE_PIXELS`
    /// with N11f and cancellation is polled before allocation, per row and
    /// every 4096 pixels. Large planes split independent rows across available
    /// threads; results are bit-identical to the sequential path.
    pub fn sample_plane(
        &self,
        spec: &PlaneSampleSpec,
        cancel: &CancelFlag,
    ) -> Result<SampledPlane, SampleError> {
        let threads = std::thread::available_parallelism()
            .map(|parallelism| parallelism.get())
            .unwrap_or(1);
        self.sample_plane_with_threads(spec, cancel, threads)
    }

    fn sample_plane_with_threads(
        &self,
        spec: &PlaneSampleSpec,
        cancel: &CancelFlag,
        max_threads: usize,
    ) -> Result<SampledPlane, SampleError> {
        if cancel.is_cancelled() {
            return Err(SampleError::Cancelled);
        }
        spec.validate()?;
        let pixels = spec
            .columns
            .checked_mul(spec.rows)
            .ok_or(SampleError::Overflow)?;
        if pixels > MPR_MAX_PLANE_PIXELS {
            return Err(SampleError::PlaneTooLarge);
        }
        let transform = self.build_plane_transform(spec)?;
        let mut mask = PlaneMask::empty(pixels)?;
        let mut values: Vec<f64> = Vec::new();
        values
            .try_reserve_exact(pixels)
            .map_err(|_| SampleError::AllocationFailed)?;
        // Invalid slots are not HU; the mask is authoritative. NaN only poisons
        // accidental direct reads and is never a coverage marker.
        values.resize(pixels, f64::NAN);
        let threads = max_threads.max(1).min(spec.rows);
        if threads <= 1 || pixels < PARALLEL_MIN_PIXELS {
            let mut sink = DirectMask(&mut mask);
            self.sample_rows(
                &transform,
                spec,
                0,
                spec.rows,
                &mut values,
                cancel,
                &mut sink,
            )?;
            return Ok(SampledPlane {
                spec: *spec,
                values,
                mask,
            });
        }
        let rows_per_band = (spec.rows + threads - 1) / threads;
        let band_pixels = rows_per_band
            .checked_mul(spec.columns)
            .ok_or(SampleError::Overflow)?;
        let transform_ref = &transform;
        let results = std::thread::scope(|scope| {
            let handles: Vec<_> = values
                .chunks_mut(band_pixels)
                .enumerate()
                .map(|(band, chunk)| {
                    let start_row = band * rows_per_band;
                    let band_rows = chunk.len() / spec.columns;
                    let first_pixel = start_row * spec.columns;
                    let end_pixel = (start_row + band_rows) * spec.columns;
                    let first_word = first_pixel / MASK_WORD_BITS;
                    let word_count = (end_pixel + MASK_WORD_BITS - 1) / MASK_WORD_BITS - first_word;
                    scope.spawn(move || -> Result<LocalMask, SampleError> {
                        let mut sink = LocalMask::new(first_word, word_count)?;
                        self.sample_rows(
                            transform_ref,
                            spec,
                            start_row,
                            band_rows,
                            chunk,
                            cancel,
                            &mut sink,
                        )?;
                        Ok(sink)
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| match handle.join() {
                    Ok(result) => result,
                    Err(payload) => std::panic::resume_unwind(payload),
                })
                .collect::<Vec<Result<LocalMask, SampleError>>>()
        });
        let mut sinks = Vec::with_capacity(results.len());
        for result in results {
            sinks.push(result?);
        }
        for sink in sinks {
            mask.or_words(sink.first_word, &sink.words);
        }
        mask.recount_valid();
        Ok(SampledPlane {
            spec: *spec,
            values,
            mask,
        })
    }

    fn sample_rows<S: PlaneMaskSink>(
        &self,
        transform: &PlaneTransform,
        spec: &PlaneSampleSpec,
        start_row: usize,
        band_rows: usize,
        values: &mut [f64],
        cancel: &CancelFlag,
        sink: &mut S,
    ) -> Result<(), SampleError> {
        debug_assert_eq!(values.len(), band_rows * spec.columns);
        let forward = transform.depth_column_step >= 0.0;
        let initial_cursor = if forward {
            1usize.min(self.depths.len().saturating_sub(1))
        } else {
            self.depths.len().saturating_sub(1)
        };
        for local_row in 0..band_rows {
            let row = start_row + local_row;
            if cancel.is_cancelled() {
                return Err(SampleError::Cancelled);
            }
            let row_f = row as f64;
            let depth_row = transform.depth_base + transform.depth_row_step * row_f;
            let local_base = local_row
                .checked_mul(spec.columns)
                .ok_or(SampleError::Overflow)?;
            let global_base = row.checked_mul(spec.columns).ok_or(SampleError::Overflow)?;
            let mut cursor = initial_cursor;
            for column in 0..spec.columns {
                if (column & CANCEL_CHECK_MASK) == 0 && cancel.is_cancelled() {
                    return Err(SampleError::Cancelled);
                }
                let column_f = column as f64;
                let depth = depth_row + transform.depth_column_step * column_f;
                let Some(bracket) = self.bracket_depth_with_cursor(depth, &mut cursor, forward)
                else {
                    continue;
                };
                let sampled = self.sample_plane_point(transform, bracket, column_f, row_f);
                if let Some(value) = sampled {
                    values[local_base + column] = value;
                    sink.mark(global_base + column);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::series::{FrameRef, Series};
    use crate::source::FrameSource;
    use std::path::PathBuf;

    fn frame_with_geometry(
        sop: &str,
        position: [f64; 3],
        orientation: [f64; 6],
        pixel_spacing: [f64; 2],
        rows: usize,
        columns: usize,
        instance_number: Option<i64>,
        projection: f64,
    ) -> FrameRef {
        FrameRef {
            path: PathBuf::from(format!("{sop}.dcm")),
            source: FrameSource::File(PathBuf::from(format!("{sop}.dcm"))),
            sop_instance_uid: sop.to_string(),
            instance_number,
            projection_mm: projection,
            position,
            orientation,
            pixel_spacing,
            rows,
            columns,
        }
    }

    fn series_with(frames: Vec<FrameRef>) -> Series {
        Series {
            study_instance_uid: "study".to_string(),
            series_instance_uid: "series".to_string(),
            series_number: Some(1),
            frames,
            ..Series::default()
        }
    }

    fn synthetic_series(
        dimensions: [usize; 3],
        spacing_mm: [f64; 3],
        origin: [f64; 3],
        orientation: [f64; 6],
    ) -> Series {
        let [columns, rows, slices] = dimensions;
        let (axis_x, axis_y, axis_z) = orientation_vectors(orientation).unwrap();
        let pixel_spacing = [spacing_mm[1], spacing_mm[0]];
        let frames = (0..slices)
            .map(|z| {
                let position = [
                    origin[0] + axis_z[0] * z as f64 * spacing_mm[2],
                    origin[1] + axis_z[1] * z as f64 * spacing_mm[2],
                    origin[2] + axis_z[2] * z as f64 * spacing_mm[2],
                ];
                frame_with_geometry(
                    &format!("s{z}"),
                    position,
                    orientation,
                    pixel_spacing,
                    rows,
                    columns,
                    Some(100 - z as i64),
                    dot(position, axis_z),
                )
            })
            .collect();
        // Reference unused axes to catch accidental transposition in helpers.
        assert_eq!(axis_vectors(orientation), (axis_x, axis_y, axis_z));
        series_with(frames)
    }

    fn axis_vectors(o: [f64; 6]) -> ([f64; 3], [f64; 3], [f64; 3]) {
        orientation_vectors(o).unwrap()
    }

    fn synthetic_volume(
        dimensions: [usize; 3],
        spacing_mm: [f64; 3],
        origin: [f64; 3],
        orientation: [f64; 6],
    ) -> (MprVolume, impl Fn([usize; 3]) -> f64) {
        let series = synthetic_series(dimensions, spacing_mm, origin, orientation);
        let geometry = VolumeGeometry::from_series(&series).unwrap();
        let [columns, rows, slices] = dimensions;
        let mut hu = Vec::with_capacity(columns * rows * slices);
        let value = |index: [usize; 3]| -> f64 {
            1000.0 + 100.0 * index[0] as f64 + 10.0 * index[1] as f64 + index[2] as f64 + 0.25
        };
        for z in 0..slices {
            for y in 0..rows {
                for x in 0..columns {
                    hu.push(value([x, y, z]));
                }
            }
        }
        (MprVolume::new(geometry, hu).unwrap(), value)
    }

    fn reference_plane_pixels(volume: &MprVolume, kind: PlaneKind, index: usize) -> Vec<f64> {
        let plane = volume.plane_geometry(kind, index).expect("plane geometry");
        let mut pixels = Vec::with_capacity(plane.columns * plane.rows);
        for row in 0..plane.rows {
            for column in 0..plane.columns {
                let patient = plane.pixel_patient_position(column as f64, row as f64);
                let voxel = volume.geometry.patient_to_voxel(patient);
                let rounded = [voxel[0].round(), voxel[1].round(), voxel[2].round()];
                for axis in 0..3 {
                    assert!(
                        (voxel[axis] - rounded[axis]).abs() < 1e-6,
                        "{kind:?} {index} pixel {column},{row} axis {axis}: {voxel:?}"
                    );
                }
                let voxel = [
                    rounded[0] as usize,
                    rounded[1] as usize,
                    rounded[2] as usize,
                ];
                pixels.push(volume.hu_at_index(voxel).expect("reference voxel"));
            }
        }
        pixels
    }

    #[test]
    fn plane_pixels_match_independent_reference_bitwise() {
        let dimensions = [7usize, 4, 5];
        let spacing = [0.6_f64, 0.8, 1.25];
        let origin = [10.0_f64, 20.0, 30.0];
        let angle = 17.0_f64.to_radians();
        let (sin, cos) = angle.sin_cos();
        let orientations = [
            [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            [-1.0, 0.0, 0.0, 0.0, -1.0, 0.0],
            [0.0, 1.0, 0.0, 1.0, 0.0, 0.0],
            [0.0, -1.0, 0.0, 1.0, 0.0, 0.0],
            [cos, sin, 0.0, -sin, cos, 0.0],
            [1.0, 0.0, 0.0, 0.0, cos, sin],
        ];
        for orientation in orientations {
            let series = synthetic_series(dimensions, spacing, origin, orientation);
            let geometry = VolumeGeometry::from_series(&series).unwrap();
            let total = dimensions[0] * dimensions[1] * dimensions[2];
            let mut hu = Vec::with_capacity(total);
            for index in 0..total {
                let value = match index % 13 {
                    0 => -0.0,
                    1 => 0.0,
                    _ => ((index as f64) * 0.3125 - 41.7) / 7.0 + ((index % 7) as f64) * 0.125,
                };
                hu.push(value);
            }
            let volume = MprVolume::new(geometry, hu).unwrap();
            for kind in PlaneKind::ALL {
                for index in 0..volume.plane_dimension(kind) {
                    let actual = volume.plane_pixels(kind, index).unwrap();
                    let expected = reference_plane_pixels(&volume, kind, index);
                    assert_eq!(
                        actual.len(),
                        expected.len(),
                        "{orientation:?} {kind:?} {index}"
                    );
                    for (pixel, (got, want)) in actual.iter().zip(expected.iter()).enumerate() {
                        assert_eq!(
                            got.to_bits(),
                            want.to_bits(),
                            "{orientation:?} {kind:?} {index} pixel {pixel}: {got} vs {want}"
                        );
                    }
                    let plane = volume.plane_geometry(kind, index).unwrap();
                    let spacing = [plane.row_spacing_mm, plane.column_spacing_mm];
                    let actual_image =
                        crate::frame::Image::new(plane.columns, plane.rows, spacing, actual)
                            .unwrap();
                    let expected_image =
                        crate::frame::Image::new(plane.columns, plane.rows, spacing, expected)
                            .unwrap();
                    for (width, center) in [(12.0, -1.0), (80.0, 0.0)] {
                        let window = crate::LinearWindow::new(width, center).unwrap();
                        assert_eq!(
                            actual_image.render(window),
                            expected_image.render(window),
                            "{orientation:?} {kind:?} {index} W/C {width}/{center}"
                        );
                    }
                }
            }
            // Индекс за пределами проекции даёт None. Границу берём по самой
            // проекции: при переставленном IOP сагиттальная и коронарная
            // плоскости меняются осями, и dimensions[] для них не годится.
            for kind in PlaneKind::ALL {
                let past_end = volume.plane_dimension(kind);
                assert!(
                    volume.plane_pixels(kind, past_end).is_none(),
                    "{orientation:?} {kind:?}"
                );
            }
        }
    }

    #[test]
    fn n11e_compact_mixed_storage_matches_f64_reference_all_planes_wc_and_ellipse_stats() {
        let dimensions = [5usize, 4, 5];
        let spacing = [0.6_f64, 0.8, 1.25];
        let origin = [3.0_f64, -7.0, 11.0];
        let orientation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let series = synthetic_series(dimensions, spacing, origin, orientation);
        let geometry = VolumeGeometry::from_series(&series).unwrap();
        let [columns, rows, slices] = dimensions;
        let frame_pixels = columns * rows;
        let formats = [
            HuFormat::I16,
            HuFormat::F32,
            HuFormat::F64,
            HuFormat::I16,
            HuFormat::F64,
        ];
        let mut reference = Vec::with_capacity(columns * rows * slices);
        for z in 0..slices {
            for y in 0..rows {
                for x in 0..columns {
                    let local = y * columns + x;
                    let value = match formats[z] {
                        HuFormat::I16 => match (x, y, z) {
                            (0, 0, 0) => -32768.0,
                            (1, 0, 0) => 32767.0,
                            _ => (local as f64 - 7.0) * 100.0 + z as f64,
                        },
                        HuFormat::F32 => match (x + y + z) % 4 {
                            0 => -0.0,
                            1 => 0.5,
                            2 => -999.5,
                            _ => 32768.0,
                        },
                        HuFormat::F64 => match (x + y + z) % 3 {
                            0 => 0.1,
                            1 => f64::from_bits(1.0_f64.to_bits() + 1),
                            _ => 16777217.0,
                        },
                    };
                    reference.push(value);
                }
            }
        }
        let volume = MprVolume::new(geometry.clone(), reference.clone()).unwrap();
        for z in 0..slices {
            assert_eq!(volume.frame_format(z), Some(formats[z]), "z={z}");
        }
        for z in 0..slices {
            for y in 0..rows {
                for x in 0..columns {
                    let expected = reference[z * frame_pixels + y * columns + x];
                    let actual = volume.hu_at_index([x, y, z]).unwrap();
                    assert_eq!(
                        actual.to_bits(),
                        expected.to_bits(),
                        "HU {x}/{y}/{z}: {actual} vs {expected}"
                    );
                }
            }
        }
        let expected_data: usize = formats
            .iter()
            .map(|format| format.encoded_bytes(frame_pixels).unwrap())
            .sum();
        assert_eq!(volume.data_bytes(), expected_data);
        let metadata = crate::hu_store::metadata_bytes(slices).unwrap();
        assert_eq!(volume.metadata_bytes(), metadata);
        assert_eq!(volume.bytes_used(), expected_data + metadata);

        let reference_plane = |kind: PlaneKind, index: usize| -> Vec<f64> {
            let plane = geometry.plane_geometry(kind, index).unwrap();
            let mut pixels = Vec::with_capacity(plane.columns * plane.rows);
            for row in 0..plane.rows {
                for column in 0..plane.columns {
                    let patient = plane.pixel_patient_position(column as f64, row as f64);
                    let voxel = geometry.patient_to_voxel(patient);
                    let rounded = [voxel[0].round(), voxel[1].round(), voxel[2].round()];
                    for axis in 0..3 {
                        assert!(
                            (voxel[axis] - rounded[axis]).abs() < 1e-6,
                            "{kind:?} {index} pixel {column},{row} axis {axis}: {voxel:?}"
                        );
                    }
                    let x = rounded[0] as usize;
                    let y = rounded[1] as usize;
                    let z = rounded[2] as usize;
                    pixels.push(reference[z * frame_pixels + y * columns + x]);
                }
            }
            pixels
        };
        for kind in PlaneKind::ALL {
            for index in 0..volume.plane_dimension(kind) {
                let actual = volume.plane_pixels(kind, index).unwrap();
                let expected = reference_plane(kind, index);
                assert_eq!(actual.len(), expected.len(), "{kind:?} {index}");
                for (pixel, (got, want)) in actual.iter().zip(&expected).enumerate() {
                    assert_eq!(
                        got.to_bits(),
                        want.to_bits(),
                        "{kind:?} {index} pixel {pixel}: {got} vs {want}"
                    );
                }
                let plane = volume.plane_geometry(kind, index).unwrap();
                let plane_spacing = [plane.row_spacing_mm, plane.column_spacing_mm];
                let actual_image =
                    crate::frame::Image::new(plane.columns, plane.rows, plane_spacing, actual)
                        .unwrap();
                let expected_image =
                    crate::frame::Image::new(plane.columns, plane.rows, plane_spacing, expected)
                        .unwrap();
                for (width, center) in [(12.0, -1.0), (80.0, 0.0), (400.0, 40.0)] {
                    let window = crate::LinearWindow::new(width, center).unwrap();
                    assert_eq!(
                        actual_image.render(window),
                        expected_image.render(window),
                        "{kind:?} {index} W/C {width}/{center}"
                    );
                }
                let ellipse = crate::measure::EllipseMeasurement::centered(
                    [
                        plane.columns as f64 * 0.5 - 0.5,
                        plane.rows as f64 * 0.5 - 0.5,
                    ],
                    plane_spacing,
                    plane.columns,
                    plane.rows,
                )
                .unwrap();
                let actual_stats = crate::measure::ellipse_stats(&actual_image, &ellipse);
                let expected_stats = crate::measure::ellipse_stats(&expected_image, &ellipse);
                assert_eq!(actual_stats.count, expected_stats.count);
                assert_eq!(
                    actual_stats.area_mm2.to_bits(),
                    expected_stats.area_mm2.to_bits()
                );
                for (name, got, want) in [
                    ("mean", actual_stats.mean, expected_stats.mean),
                    ("min", actual_stats.min, expected_stats.min),
                    ("max", actual_stats.max, expected_stats.max),
                    ("sd", actual_stats.sd, expected_stats.sd),
                ] {
                    match (got, want) {
                        (Some(got), Some(want)) => assert_eq!(
                            got.to_bits(),
                            want.to_bits(),
                            "{kind:?} {index} ellipse {name}: {got} vs {want}"
                        ),
                        (None, None) => {}
                        _ => panic!("{kind:?} {index} ellipse {name}: {got:?} vs {want:?}"),
                    }
                }
            }
        }
    }

    #[test]
    fn rejects_bad_frame_count_orientation_and_non_finite_values() {
        let base_orientation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let single = series_with(vec![frame_with_geometry(
            "a",
            [0.0, 0.0, 0.0],
            base_orientation,
            [1.0, 1.0],
            2,
            2,
            None,
            0.0,
        )]);
        assert_eq!(
            VolumeGeometry::from_series(&single),
            Err(MprError::TooFewFrames)
        );

        let two = |second_pos: [f64; 3], second_orientation: [f64; 6], second_spacing: [f64; 2]| {
            series_with(vec![
                frame_with_geometry(
                    "a",
                    [0.0, 0.0, 0.0],
                    base_orientation,
                    [1.0, 1.0],
                    2,
                    2,
                    None,
                    0.0,
                ),
                frame_with_geometry(
                    "b",
                    second_pos,
                    second_orientation,
                    second_spacing,
                    2,
                    2,
                    None,
                    1.0,
                ),
            ])
        };
        // Non-finite position / orientation.
        assert_eq!(
            VolumeGeometry::from_series(&two([f64::NAN, 0.0, 1.0], base_orientation, [1.0, 1.0])),
            Err(MprError::NonFinite)
        );
        assert_eq!(
            VolumeGeometry::from_series(&two(
                [0.0, 0.0, 1.0],
                [1.0, 0.0, 0.0, 0.0, f64::INFINITY, 0.0],
                [1.0, 1.0]
            )),
            Err(MprError::NonFinite)
        );
        // Parallel or non-orthogonal axes are ambiguous; both frames carry
        // the same invalid orientation so compatibility checks do not mask it.
        for bad_orientation in [
            [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            [0.6, 0.8, 0.0, 0.8, 0.0, 0.6],
        ] {
            let frames = vec![
                frame_with_geometry(
                    "a",
                    [0.0, 0.0, 0.0],
                    bad_orientation,
                    [1.0, 1.0],
                    2,
                    2,
                    None,
                    0.0,
                ),
                frame_with_geometry(
                    "b",
                    [0.0, 0.0, 1.0],
                    bad_orientation,
                    [1.0, 1.0],
                    2,
                    2,
                    None,
                    1.0,
                ),
            ];
            assert_eq!(
                VolumeGeometry::from_series(&series_with(frames)),
                Err(MprError::AmbiguousOrientation)
            );
        }
        // Non-positive spacing or size mismatch.
        assert_eq!(
            VolumeGeometry::from_series(&two([0.0, 0.0, 1.0], base_orientation, [0.0, 1.0])),
            Err(MprError::IncompatibleGeometry)
        );
        let different_size = {
            let mut series = two([0.0, 0.0, 1.0], base_orientation, [1.0, 1.0]);
            series.frames[1].rows = 3;
            series
        };
        assert_eq!(
            VolumeGeometry::from_series(&different_size),
            Err(MprError::IncompatibleGeometry)
        );
    }

    #[test]
    fn tolerances_accept_just_inside_and_reject_just_outside() {
        let base_orientation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let make = |spacing: [f64; 2], orientation: [f64; 6]| {
            series_with(vec![
                frame_with_geometry(
                    "a",
                    [0.0, 0.0, 0.0],
                    base_orientation,
                    [1.0, 1.0],
                    2,
                    2,
                    None,
                    0.0,
                ),
                frame_with_geometry("b", [0.0, 0.0, 1.0], orientation, spacing, 2, 2, None, 1.0),
            ])
        };
        let inside_spacing = [1.0 + PIXEL_SPACING_TOLERANCE_MM * 0.5, 1.0];
        let outside_spacing = [1.0 + PIXEL_SPACING_TOLERANCE_MM * 2.0, 1.0];
        assert!(VolumeGeometry::from_series(&make(inside_spacing, base_orientation)).is_ok());
        assert_eq!(
            VolumeGeometry::from_series(&make(outside_spacing, base_orientation)),
            Err(MprError::IncompatibleGeometry)
        );
        let inside_orientation = [
            1.0,
            ORIENTATION_TOLERANCE * 0.5,
            0.0,
            -ORIENTATION_TOLERANCE * 0.5,
            1.0,
            0.0,
        ];
        let outside_orientation = [
            1.0,
            ORIENTATION_TOLERANCE * 2.0,
            0.0,
            -ORIENTATION_TOLERANCE * 2.0,
            1.0,
            0.0,
        ];
        assert!(VolumeGeometry::from_series(&make([1.0, 1.0], inside_orientation)).is_ok());
        assert_eq!(
            VolumeGeometry::from_series(&make([1.0, 1.0], outside_orientation)),
            Err(MprError::IncompatibleGeometry)
        );

        let positions = |second: [f64; 3], third: [f64; 3]| {
            series_with(vec![
                frame_with_geometry(
                    "a",
                    [0.0, 0.0, 0.0],
                    base_orientation,
                    [1.0, 1.0],
                    2,
                    2,
                    None,
                    0.0,
                ),
                frame_with_geometry("b", second, base_orientation, [1.0, 1.0], 2, 2, None, 1.0),
                frame_with_geometry("c", third, base_orientation, [1.0, 1.0], 2, 2, None, 2.0),
            ])
        };
        // Duplicate positions at and below the tolerance.
        assert_eq!(
            VolumeGeometry::from_series(&positions(
                [0.0, 0.0, POSITION_TOLERANCE_MM * 0.5],
                [0.0, 0.0, 2.0]
            )),
            Err(MprError::DuplicatePosition)
        );
        assert!(VolumeGeometry::from_series(&positions(
            [0.0, 0.0, POSITION_TOLERANCE_MM * 2.0],
            [0.0, 0.0, POSITION_TOLERANCE_MM * 4.0]
        ))
        .is_ok());
        // Lateral shift inside/outside tolerance.
        assert!(VolumeGeometry::from_series(&positions(
            [POSITION_TOLERANCE_MM * 0.5, 0.0, 1.0],
            [POSITION_TOLERANCE_MM * 0.5, 0.0, 2.0]
        ))
        .is_ok());
        assert_eq!(
            VolumeGeometry::from_series(&positions(
                [POSITION_TOLERANCE_MM * 2.0, 0.0, 1.0],
                [POSITION_TOLERANCE_MM * 2.0, 0.0, 2.0]
            )),
            Err(MprError::LateralShift)
        );
        // Reversed order.
        assert_eq!(
            VolumeGeometry::from_series(&positions([0.0, 0.0, -1.0], [0.0, 0.0, -2.0])),
            Err(MprError::WrongOrder)
        );
        // Irregular step: compare against mean step tolerance.
        let step = 1.0;
        let tolerance = SLICE_STEP_ABS_TOLERANCE_MM + SLICE_STEP_REL_TOLERANCE * step;
        assert!(VolumeGeometry::from_series(&positions(
            [0.0, 0.0, step],
            [0.0, 0.0, 2.0 * step + tolerance * 0.5]
        ))
        .is_ok());
        assert_eq!(
            VolumeGeometry::from_series(&positions(
                [0.0, 0.0, step],
                [0.0, 0.0, 2.0 * step + tolerance * 3.0]
            )),
            Err(MprError::IrregularStep)
        );
    }

    #[test]
    fn transforms_roundtrip_corners_center_and_reversed_or_permuted_axes() {
        let orientations = [
            [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            [-1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            [0.0, 1.0, 0.0, 1.0, 0.0, 0.0],
            [0.0, -1.0, 0.0, -1.0, 0.0, 0.0],
        ];
        let dimensions = [5usize, 4, 3];
        let spacing = [0.6_f64, 0.8, 1.5];
        let origin = [10.0_f64, 20.0, 30.0];
        for orientation in orientations {
            let series = synthetic_series(dimensions, spacing, origin, orientation);
            let geometry = VolumeGeometry::from_series(&series).unwrap();
            assert_eq!(geometry.dimensions, dimensions);
            assert_eq!(geometry.origin, origin);
            assert_eq!(geometry.spacing_mm, spacing);

            // Origin, far corner and center follow the actual IOP axes.
            assert_eq!(geometry.voxel_to_patient([0.0, 0.0, 0.0]), origin);
            let corner = geometry.voxel_to_patient([
                (dimensions[0] - 1) as f64,
                (dimensions[1] - 1) as f64,
                (dimensions[2] - 1) as f64,
            ]);
            let expected_corner = [
                origin[0]
                    + geometry.axis_x[0] * 4.0 * spacing[0]
                    + geometry.axis_y[0] * 3.0 * spacing[1]
                    + geometry.axis_z[0] * 2.0 * spacing[2],
                origin[1]
                    + geometry.axis_x[1] * 4.0 * spacing[0]
                    + geometry.axis_y[1] * 3.0 * spacing[1]
                    + geometry.axis_z[1] * 2.0 * spacing[2],
                origin[2]
                    + geometry.axis_x[2] * 4.0 * spacing[0]
                    + geometry.axis_y[2] * 3.0 * spacing[1]
                    + geometry.axis_z[2] * 2.0 * spacing[2],
            ];
            for axis in 0..3 {
                assert!((corner[axis] - expected_corner[axis]).abs() < 1e-9);
            }
            for voxel in [
                [0.0, 0.0, 0.0],
                [2.25, 1.5, 0.75],
                [4.0, 3.0, 2.0],
                [1.0, 2.0, 1.0],
            ] {
                let patient = geometry.voxel_to_patient(voxel);
                let back = geometry.patient_to_voxel(patient);
                for axis in 0..3 {
                    assert!((back[axis] - voxel[axis]).abs() < 1e-9);
                }
            }
            assert_eq!(geometry.nearest_voxel_index(origin), Some([0, 0, 0]));
            assert_eq!(
                geometry.nearest_voxel_index(geometry.voxel_to_patient([2.4, 1.6, 0.9])),
                Some([2, 2, 1])
            );

            // Plane axes and spacing adapt to swapped/reversed IOP.
            let sagittal = geometry.plane_geometry(PlaneKind::Sagittal, 0).unwrap();
            let coronal = geometry.plane_geometry(PlaneKind::Coronal, 0).unwrap();
            let axial = geometry.plane_geometry(PlaneKind::Axial, 0).unwrap();
            assert!((sagittal.column_dir()[2]).abs() < 1e-9);
            assert!(sagittal.row_dir()[2] < -0.99);
            assert!(coronal.row_dir()[2] < -0.99);
            assert_eq!(axial.columns, dimensions[0]);
            assert_eq!(axial.rows, dimensions[1]);
            assert_eq!(axial.row_spacing_mm, spacing[1]);
            assert_eq!(axial.column_spacing_mm, spacing[0]);
            assert_eq!(sagittal.rows, dimensions[2]);
            assert_eq!(sagittal.row_spacing_mm, spacing[2]);
            assert_eq!(coronal.rows, dimensions[2]);
            assert_eq!(coronal.row_spacing_mm, spacing[2]);
            // Columns of a grid section follow whichever in-plane volume axis
            // it was given; spacing comes from that same axis.
            let spacing_for_direction = |dir: [f64; 3]| -> f64 {
                if dot(dir, geometry.axis_x).abs() > dot(dir, geometry.axis_y).abs() {
                    spacing[0]
                } else {
                    spacing[1]
                }
            };
            assert!(
                (sagittal.column_spacing_mm - spacing_for_direction(sagittal.column_dir())).abs()
                    < 1e-12
            );
            assert!(
                (coronal.column_spacing_mm - spacing_for_direction(coronal.column_dir())).abs()
                    < 1e-12
            );
            assert_eq!(sagittal.oblique, false);
            assert_eq!(coronal.oblique, false);
            assert_eq!(axial.orientation, orientation);
        }
    }

    #[test]
    fn swapped_axes_map_sagittal_to_patient_x_and_coronal_to_patient_y() {
        // Grid x = patient +Y, grid y = patient +X, grid z = patient -Z.
        let orientation = [0.0, 1.0, 0.0, 1.0, 0.0, 0.0];
        let series = synthetic_series([4, 5, 3], [0.6, 0.8, 1.5], [10.0, 20.0, 30.0], orientation);
        let geometry = VolumeGeometry::from_series(&series).unwrap();
        assert!(!geometry.oblique);
        // Sagittal normal is patient X (grid y), columns along patient Y.
        let sagittal = geometry.plane_geometry(PlaneKind::Sagittal, 0).unwrap();
        assert_eq!(geometry.plane_dimension(PlaneKind::Sagittal), 5);
        assert!((sagittal.column_dir()[1] - 1.0).abs() < 1e-9);
        assert!(sagittal.row_dir()[2] < -0.99);
        assert!((sagittal.normal[0].abs() - 1.0).abs() < 1e-9);
        assert_eq!(sagittal.columns, 4);
        assert_eq!(sagittal.rows, 3);
        // Coronal normal is patient Y (grid x), columns along patient X.
        let coronal = geometry.plane_geometry(PlaneKind::Coronal, 0).unwrap();
        assert_eq!(geometry.plane_dimension(PlaneKind::Coronal), 4);
        assert!((coronal.column_dir()[0] - 1.0).abs() < 1e-9);
        assert_eq!(coronal.columns, 5);
        assert_eq!(coronal.rows, 3);
        // Voxel→patient uses the swapped IOP, not the grid index order.
        let origin = geometry.voxel_to_patient([0.0, 0.0, 0.0]);
        let x_step = geometry.voxel_to_patient([1.0, 0.0, 0.0]);
        let y_step = geometry.voxel_to_patient([0.0, 1.0, 0.0]);
        assert!((x_step[1] - origin[1] - 0.6).abs() < 1e-9);
        assert!((y_step[0] - origin[0] - 0.8).abs() < 1e-9);
    }

    #[test]
    fn oblique_grid_is_flagged_and_tilt_tolerance_has_two_sides() {
        let rotate_z = |deg: f64| -> [f64; 6] {
            let angle = deg.to_radians();
            let (s, c) = angle.sin_cos();
            [c, s, 0.0, -s, c, 0.0]
        };
        let build =
            |deg: f64| synthetic_series([3, 3, 2], [1.0, 1.0, 1.0], [0.0, 0.0, 0.0], rotate_z(deg));
        let inside =
            VolumeGeometry::from_series(&build(GRID_ALIGNMENT_TOLERANCE_DEG * 0.5)).unwrap();
        assert!(!inside.oblique);
        assert!((inside.tilt_deg - GRID_ALIGNMENT_TOLERANCE_DEG * 0.5).abs() < 1e-6);
        let outside =
            VolumeGeometry::from_series(&build(GRID_ALIGNMENT_TOLERANCE_DEG * 2.0)).unwrap();
        assert!(outside.oblique);
        assert!((outside.tilt_deg - GRID_ALIGNMENT_TOLERANCE_DEG * 2.0).abs() < 1e-6);
        let plane = outside.plane_geometry(PlaneKind::Sagittal, 0).unwrap();
        assert!(plane.oblique);
        assert_eq!(plane.tilt_deg, outside.tilt_deg);
    }

    #[test]
    fn planes_sample_integer_hu_and_intersect_in_one_voxel() {
        let dimensions = [5usize, 4, 3];
        let spacing = [0.6_f64, 0.8, 1.5];
        let origin = [10.0_f64, 20.0, 30.0];
        let orientation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let (volume, value) = synthetic_volume(dimensions, spacing, origin, orientation);
        for z in 0..dimensions[2] {
            let pixels = volume.plane_pixels(PlaneKind::Axial, z).unwrap();
            assert_eq!(pixels.len(), dimensions[0] * dimensions[1]);
            for y in 0..dimensions[1] {
                for x in 0..dimensions[0] {
                    let expected = value([x, y, z]);
                    assert_eq!(pixels[y * dimensions[0] + x], expected);
                    assert_eq!(volume.hu_at_index([x, y, z]), Some(expected));
                }
            }
        }
        for kind in [PlaneKind::Sagittal, PlaneKind::Coronal] {
            for index in 0..volume.plane_dimension(kind) {
                let plane = volume.plane_geometry(kind, index).unwrap();
                let pixels = volume.plane_pixels(kind, index).unwrap();
                assert_eq!(pixels.len(), plane.columns * plane.rows);
                for row in 0..plane.rows {
                    for column in 0..plane.columns {
                        let patient = plane.pixel_patient_position(column as f64, row as f64);
                        let voxel = volume.geometry.patient_to_voxel(patient);
                        let rounded = [
                            voxel[0].round() as usize,
                            voxel[1].round() as usize,
                            voxel[2].round() as usize,
                        ];
                        for axis in 0..3 {
                            assert!((voxel[axis] - rounded[axis] as f64).abs() < 1e-9);
                        }
                        assert_eq!(pixels[row * plane.columns + column], value(rounded));
                        assert_eq!(
                            volume.plane_pixel_hu(kind, index, column, row),
                            Some(value(rounded))
                        );
                    }
                }
            }
        }
        // Three orthogonal planes intersect in one voxel with the same HU.
        for voxel in [[0, 0, 0], [2, 1, 1], [4, 3, 2], [1, 2, 0]] {
            let world = volume.geometry.voxel_to_patient([
                voxel[0] as f64,
                voxel[1] as f64,
                voxel[2] as f64,
            ]);
            let expected = value(voxel);
            for kind in PlaneKind::ALL {
                let index = volume.geometry.plane_index_for_voxel(kind, voxel).unwrap();
                let plane = volume.plane_geometry(kind, index).unwrap();
                let pixel = plane.patient_to_pixel(world);
                let column = pixel[0].round() as usize;
                let row = pixel[1].round() as usize;
                assert!((pixel[0] - column as f64).abs() < 1e-9);
                assert!((pixel[1] - row as f64).abs() < 1e-9);
                let at_pixel = plane.pixel_patient_position(column as f64, row as f64);
                for axis in 0..3 {
                    assert!((at_pixel[axis] - world[axis]).abs() < 1e-9);
                }
                assert_eq!(
                    volume.plane_pixel_hu(kind, index, column, row),
                    Some(expected)
                );
            }
        }
        assert!(volume.plane_geometry(PlaneKind::Axial, 3).is_none());
        assert!(volume.plane_geometry(PlaneKind::Sagittal, 5).is_none());
        assert!(volume.plane_geometry(PlaneKind::Coronal, 4).is_none());
        assert_eq!(volume.geometry.plane_geometry(PlaneKind::Axial, 99), None);
    }

    #[test]
    fn nearest_source_frame_uses_actual_projection_and_smaller_index_on_tie() {
        let orientation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        // Slightly irregular within tolerance moves projections off the grid.
        let frames = vec![
            frame_with_geometry(
                "a",
                [0.0, 0.0, 0.0],
                orientation,
                [1.0, 1.0],
                2,
                2,
                Some(10),
                0.0,
            ),
            frame_with_geometry(
                "b",
                [0.0002, 0.0, 1.0],
                orientation,
                [1.0, 1.0],
                2,
                2,
                Some(20),
                1.0,
            ),
            frame_with_geometry(
                "c",
                [0.0004, 0.0, 2.0],
                orientation,
                [1.0, 1.0],
                2,
                2,
                Some(30),
                2.0,
            ),
        ];
        let geometry = VolumeGeometry::from_series(&series_with(frames)).unwrap();
        // Raw z=0.4 is closer to actual projection 0.0002 than 1.0002.
        assert_eq!(
            geometry.nearest_source_frame_index([0.0, 0.0, 0.4]),
            Some(0)
        );
        assert_eq!(
            geometry.nearest_source_frame_index([0.0, 0.0, 0.8]),
            Some(1)
        );
        // Exact tie between frames 0 and 1 chooses the smaller index.
        let p0 = geometry.source_projection(0).unwrap();
        let p1 = geometry.source_projection(1).unwrap();
        assert_eq!(
            geometry.nearest_source_frame_index([0.0, 0.0, (p0 + p1) * 0.5]),
            Some(0)
        );
        assert_eq!(
            geometry.nearest_source_frame_index([f64::NAN, 0.0, 0.0]),
            None
        );
        assert_eq!(geometry.source_positions.len(), 3);
    }

    #[test]
    #[ignore = "release timing probe for the 512x512x341 synthetic volume"]
    fn n11b_large_plane_sampling_timing() {
        let dimensions = [512usize, 512, 341];
        let spacing = [0.6_f64, 0.8, 1.25];
        let origin = [0.0_f64; 3];
        let orientation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let series = synthetic_series(dimensions, spacing, origin, orientation);
        let geometry = VolumeGeometry::from_series(&series).unwrap();
        let [columns, rows, slices] = dimensions;
        let mut hu = Vec::with_capacity(columns * rows * slices);
        for z in 0..slices {
            for y in 0..rows {
                for x in 0..columns {
                    hu.push(1000.0 + 100.0 * x as f64 + 10.0 * y as f64 + z as f64 + 0.25);
                }
            }
        }
        let volume = MprVolume::new(geometry, hu).unwrap();
        for (kind, index) in [
            (PlaneKind::Axial, 170),
            (PlaneKind::Sagittal, 256),
            (PlaneKind::Coronal, 256),
        ] {
            let plane = volume.plane_geometry(kind, index).unwrap();
            let mut times = Vec::new();
            for _ in 0..crate::timing::RUNS {
                let started = std::time::Instant::now();
                let pixels = volume.plane_pixels(kind, index).unwrap();
                times.push(started.elapsed().as_micros());
                assert_eq!(pixels.len(), plane.columns * plane.rows);
            }
            println!(
                "N11B_LARGE kind={kind:?} index={index} pixels={} {}",
                plane.columns * plane.rows,
                crate::timing::summary(&times)
            );
        }
    }

    #[test]
    #[ignore = "release timing and storage probe for the 512x512x341 synthetic volume"]
    fn n11e_large_storage_and_plane_sampling_timing() {
        let dimensions = [512usize, 512, 341];
        let spacing = [0.6_f64, 0.8, 1.25];
        let origin = [0.0_f64; 3];
        let orientation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let series = synthetic_series(dimensions, spacing, origin, orientation);
        let geometry = VolumeGeometry::from_series(&series).unwrap();
        let [columns, rows, slices] = dimensions;
        let mut builder = HuStoreBuilder::new(dimensions).unwrap();
        for z in 0..slices {
            let mut frame = Vec::with_capacity(columns * rows);
            for y in 0..rows {
                for x in 0..columns {
                    frame.push(1000.0 + 100.0 * x as f64 + 10.0 * y as f64 + z as f64 + 0.25);
                }
            }
            builder.push_frame(&frame).unwrap();
        }
        let volume = MprVolume::from_store(geometry, builder.finish()).unwrap();
        println!(
            "N11E_STORAGE voxels={} data_bytes={} metadata_bytes={} total_bytes={} format0={:?}",
            volume.voxel_count().unwrap(),
            volume.data_bytes(),
            volume.metadata_bytes(),
            volume.bytes_used(),
            volume.frame_format(0)
        );
        for (kind, index) in [
            (PlaneKind::Axial, 170),
            (PlaneKind::Sagittal, 256),
            (PlaneKind::Coronal, 256),
        ] {
            let plane = volume.plane_geometry(kind, index).unwrap();
            let mut times = Vec::new();
            for _ in 0..crate::timing::RUNS {
                let started = std::time::Instant::now();
                let pixels = volume.plane_pixels(kind, index).unwrap();
                times.push(started.elapsed().as_micros());
                assert_eq!(pixels.len(), plane.columns * plane.rows);
            }
            println!(
                "N11E_LARGE kind={kind:?} index={index} pixels={} {}",
                plane.columns * plane.rows,
                crate::timing::summary(&times)
            );
        }
    }

    #[test]
    #[ignore = "needs synthetic fixtures: set KDDV_N04_FIXTURES to the fixture root"]
    fn external_synthetic_mpr_geometry_direction_step_im_and_hu() {
        use crate::dicom::load_path;
        use crate::series::index_directory;
        let root = std::env::var_os("KDDV_N04_FIXTURES").expect("KDDV_N04_FIXTURES is not set");
        let root = PathBuf::from(root);
        for (name, reversed) in [("mpr-superior", false), ("mpr-inferior", true)] {
            let catalog = index_directory(&root.join(name)).expect("index fixture");
            assert_eq!(catalog.skipped, 0);
            assert_eq!(catalog.series.len(), 1);
            let series = &catalog.series[0];
            let geometry = VolumeGeometry::from_series(series).expect("mpr geometry");
            assert_eq!(geometry.dimensions, [64, 64, 64]);
            assert!((geometry.spacing_mm[2] - 1.25).abs() < 1e-9);
            assert_eq!(
                geometry.oblique, reversed,
                "{name} orientation={:?} tilt={}",
                geometry.source_orientation, geometry.tilt_deg
            );
            if reversed {
                assert!(geometry.tilt_deg > 30.0);
            } else {
                assert_eq!(geometry.tilt_deg, 0.0);
            }
            let mut hu = Vec::with_capacity(64 * 64 * 64);
            for frame in &series.frames {
                let image = load_path(&frame.path).expect("decode frame");
                assert_eq!(image.columns(), frame.columns);
                assert_eq!(image.rows(), frame.rows);
                assert_eq!(image.pixel_spacing(), frame.pixel_spacing);
                hu.extend_from_slice(image.hu());
            }
            let volume = MprVolume::new(geometry, hu).expect("volume length");
            let geometry = &volume.geometry;

            // Generator formula: HU = 920 + 5*instance + x/8 + y/8 - 1024.
            for frame_index in [0usize, 1, 31, 62, 63] {
                let frame = &series.frames[frame_index];
                let instance = frame.instance_number.expect("generator Im");
                assert_eq!(
                    instance,
                    if reversed {
                        64 - frame_index
                    } else {
                        frame_index + 1
                    } as i64
                );
                for (x, y) in [(0usize, 0usize), (7, 0), (8, 15), (63, 63)] {
                    let expected =
                        920.0 + 5.0 * instance as f64 + (x / 8) as f64 + (y / 8) as f64 - 1024.0;
                    let got = volume.hu_at_index([x, y, frame_index]).expect("voxel");
                    assert!(
                        (got - expected).abs() < 1e-9,
                        "{name} {x}/{y}/{frame_index}"
                    );
                }
            }

            // Source plane exactly preserves frame order, orientation and IPP.
            for z in [0usize, 1, 63] {
                let plane = volume.plane_geometry(PlaneKind::Axial, z).unwrap();
                assert_eq!(plane.position, series.frames[z].position);
                assert_eq!(plane.orientation, series.frames[z].orientation);
                assert_eq!(plane.column_spacing_mm, series.frames[z].pixel_spacing[1]);
                assert_eq!(plane.row_spacing_mm, series.frames[z].pixel_spacing[0]);
                let instance = series.frames[z].instance_number.unwrap();
                let pixels = volume.plane_pixels(PlaneKind::Axial, z).unwrap();
                assert_eq!(pixels[0], 920.0 + 5.0 * instance as f64 - 1024.0);
            }

            // Orthogonal planes: 1.25 mm slice spacing, head at top, no
            // mirroring, and nearest source frame gives Im from FrameRef.
            for kind in [PlaneKind::Sagittal, PlaneKind::Coronal] {
                let plane = volume.plane_geometry(kind, 0).unwrap();
                assert!((plane.row_spacing_mm - 1.25).abs() < 1e-9);
                assert_eq!(plane.rows, 64);
                assert_eq!(plane.columns, 64);
                // Row direction points downward toward the feet (patient -Z).
                assert!(plane.row_dir()[2] < -0.1, "{name} {kind:?}");
                let pixels = volume.plane_pixels(kind, 0).unwrap();
                let top = pixels[0];
                let bottom = pixels[63 * plane.columns];
                assert!(top > bottom + 200.0, "{name} {kind:?}: {top} vs {bottom}");
                let top_point = plane.pixel_patient_position(0.0, 0.0);
                let bottom_point = plane.pixel_patient_position(0.0, 63.0);
                let top_frame = geometry
                    .nearest_source_frame_index(top_point)
                    .expect("top frame");
                let bottom_frame = geometry
                    .nearest_source_frame_index(bottom_point)
                    .expect("bottom frame");
                assert_eq!(series.frames[top_frame].instance_number, Some(64));
                assert_eq!(series.frames[bottom_frame].instance_number, Some(1));
                // The top row is the brightest (instance 64), the bottom is
                // instance 1: HU matches the generator formula at the center.
                let top_expected = 920.0 + 5.0 * 64.0 - 1024.0;
                assert!((top - top_expected).abs() < 1e-9, "{name} {kind:?}");
                let bottom_expected = 920.0 + 5.0 * 1.0 - 1024.0;
                assert!((bottom - bottom_expected).abs() < 1e-9, "{name} {kind:?}");
            }
        }
    }

    fn affine_hu(patient: [f64; 3], coeff: [f64; 3], base: f64) -> f64 {
        base + coeff[0] * patient[0] + coeff[1] * patient[1] + coeff[2] * patient[2]
    }

    fn variable_shifted_frames(orientation: [f64; 6]) -> Vec<FrameRef> {
        let columns = 4usize;
        let rows = 3usize;
        let pixel_spacing = [0.7_f64, 0.9];
        let origin = [10.0_f64, 20.0, 30.0];
        let column = [orientation[0], orientation[1], orientation[2]];
        let row = [orientation[3], orientation[4], orientation[5]];
        let normal = orientation_vectors(orientation).expect("orientation").2;
        let depths = [0.0_f64, 1.25, 3.75, 5.0];
        let laterals = [[0.0_f64, 0.0], [0.35, -0.15], [0.7, -0.3], [1.05, -0.45]];
        let mut frames = Vec::new();
        for (index, (&depth, lateral)) in depths.iter().zip(laterals.iter()).enumerate() {
            let lateral = *lateral;
            let mut position = origin;
            for axis in 0..3 {
                position[axis] +=
                    normal[axis] * depth + column[axis] * lateral[0] + row[axis] * lateral[1];
            }
            frames.push(frame_with_geometry(
                &format!("shift-{index}"),
                position,
                orientation,
                pixel_spacing,
                rows,
                columns,
                Some(100 + index as i64),
                depth,
            ));
        }
        frames
    }

    fn stack_with_linear_store(
        frames: Vec<FrameRef>,
        coeff: [f64; 3],
        base: f64,
    ) -> (SliceStack, HuStore) {
        let stack = SliceStack::from_series(&series_with(frames)).expect("stack");
        let columns = stack.frames[0].columns;
        let rows = stack.frames[0].rows;
        let mut builder = HuStoreBuilder::new([columns, rows, stack.len()]).unwrap();
        for frame in &stack.frames {
            let mut values = Vec::with_capacity(columns * rows);
            for row in 0..rows {
                for column in 0..columns {
                    let patient = frame
                        .pixel_to_patient(column as f64, row as f64)
                        .expect("pixel patient");
                    values.push(affine_hu(patient, coeff, base));
                }
            }
            builder.push_frame(&values).unwrap();
        }
        (stack, builder.finish())
    }

    fn plane_point(spec: &PlaneSampleSpec, column: usize, row: usize) -> [f64; 3] {
        let mut point = spec.origin;
        for axis in 0..3 {
            point[axis] += spec.column_dir[axis] * column as f64 * spec.column_step_mm
                + spec.row_dir[axis] * row as f64 * spec.row_step_mm;
        }
        point
    }

    #[test]
    fn n11h_patient_sampling_matches_linear_constant_and_bright_voxel_phantoms() {
        let coeff = [0.75_f64, -0.5, 0.125];
        let base = 17.25_f64;
        for orientation in [
            [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            [1.0, 0.0, 0.0, 0.0, -1.0, 0.0],
        ] {
            let frames = variable_shifted_frames(orientation);
            let (stack, store) = stack_with_linear_store(frames, coeff, base);
            let sampler = StackSampler::new(&stack, &store).expect("sampler");
            let columns = stack.frames[0].columns;
            let rows = stack.frames[0].rows;

            for z in 0..stack.len() {
                for y in 0..rows {
                    for x in 0..columns {
                        let patient = stack.pixel_to_patient(z, x as f64, y as f64).unwrap();
                        let expected = store.hu_at_index([x, y, z]).unwrap();
                        let actual = sampler.sample_patient(patient).expect("exact node");
                        assert_eq!(
                            actual.to_bits(),
                            expected.to_bits(),
                            "{orientation:?} node {x}/{y}/{z}"
                        );
                    }
                }
            }

            let frame0 = &stack.frames[0];
            let depth = 1.25 + 0.6;
            let column = 1.2;
            let row = 1.2;
            let mut patient = stack.origin;
            for axis in 0..3 {
                patient[axis] += stack.normal[axis] * depth
                    + frame0.column_dir[axis] * column * frame0.column_spacing_mm()
                    + frame0.row_dir[axis] * row * frame0.row_spacing_mm();
            }
            let actual = sampler.sample_patient(patient).expect("interpolated point");
            let expected = affine_hu(patient, coeff, base);
            assert!(
                (actual - expected).abs() <= 1e-9,
                "{orientation:?} linear interpolation: {actual} vs {expected}"
            );
            let mut midpoint_patient = patient;
            for axis in 0..3 {
                midpoint_patient[axis] += stack.normal[axis] * (2.5 - depth);
            }
            let equal_weight_value = affine_hu(midpoint_patient, coeff, base);
            assert!(
                (actual - equal_weight_value).abs() > 0.01,
                "{orientation:?} equal weights must not be used for unequal steps"
            );

            let first_corner = stack.pixel_to_patient(0, 0.0, 0.0).unwrap();
            assert_eq!(
                sampler
                    .sample_patient(first_corner)
                    .expect("first corner")
                    .to_bits(),
                store.hu_at_index([0, 0, 0]).unwrap().to_bits()
            );
            let last = stack.len() - 1;
            let last_corner = stack
                .pixel_to_patient(last, (columns - 1) as f64, (rows - 1) as f64)
                .unwrap();
            assert_eq!(
                sampler
                    .sample_patient(last_corner)
                    .expect("last corner")
                    .to_bits(),
                store
                    .hu_at_index([columns - 1, rows - 1, last])
                    .unwrap()
                    .to_bits()
            );

            let local_column = columns as f64 - 1.0;
            let mut edge_patient = frame0.pixel_to_patient(local_column, 0.0).unwrap();
            for axis in 0..3 {
                edge_patient[axis] += stack.normal[axis] * 0.5;
            }
            let edge_actual = sampler
                .sample_patient(edge_patient)
                .expect("edge between frames");
            let edge_expected = affine_hu(edge_patient, coeff, base);
            assert!(
                (edge_actual - edge_expected).abs() <= 1e-9,
                "{orientation:?} edge interpolation: {edge_actual} vs {edge_expected}"
            );
            let frame_edge = frame0.pixel_to_patient(local_column, 0.5).unwrap();
            let frame_edge_actual = sampler
                .sample_patient(frame_edge)
                .expect("fractional row on max column edge");
            let frame_edge_expected = affine_hu(frame_edge, coeff, base);
            assert!(
                (frame_edge_actual - frame_edge_expected).abs() <= 1e-9,
                "{orientation:?} frame edge: {frame_edge_actual} vs {frame_edge_expected}"
            );

            let outside_column = frame0.pixel_to_patient(-0.01, 1.0).unwrap();
            assert_eq!(sampler.sample_patient(outside_column), None);
            let outside_row = frame0.pixel_to_patient(1.0, rows as f64 + 0.01).unwrap();
            assert_eq!(sampler.sample_patient(outside_row), None);
            let mut before_depth = first_corner;
            let mut after_depth = last_corner;
            for axis in 0..3 {
                before_depth[axis] -= stack.normal[axis] * 0.01;
                after_depth[axis] += stack.normal[axis] * 0.01;
            }
            assert_eq!(sampler.sample_patient(before_depth), None);
            assert_eq!(sampler.sample_patient(after_depth), None);
            assert_eq!(sampler.sample_patient([f64::NAN, 0.0, 0.0]), None);

            let node_patient = stack.pixel_to_patient(1, 1.0, 1.0).unwrap();
            let frame1 = &stack.frames[1];
            let mut near_patient = node_patient;
            for axis in 0..3 {
                near_patient[axis] += frame1.column_dir[axis] * 0.02 * frame1.column_spacing_mm();
            }
            let near_actual = sampler.sample_patient(near_patient).expect("near node");
            let near_expected = affine_hu(near_patient, coeff, base);
            let node_actual = sampler.sample_patient(node_patient).expect("node");
            assert!((near_actual - near_expected).abs() <= 1e-9);
            assert!(
                (near_actual - node_actual).abs() > 1e-6,
                "{orientation:?} arbitrary point must not be rounded to a node"
            );
        }

        for value in [-1023.5_f64, 0.0_f64] {
            let frames = variable_shifted_frames([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
            let (stack, store) = stack_with_linear_store(frames, [0.0; 3], value);
            let sampler = StackSampler::new(&stack, &store).expect("constant sampler");
            let patient = stack.pixel_to_patient(1, 1.2, 1.2).unwrap();
            let actual = sampler.sample_patient(patient).expect("constant point");
            assert!((actual - value).abs() <= 1e-9, "constant {value}: {actual}");
            let node = stack.pixel_to_patient(2, 2.0, 1.0).unwrap();
            assert_eq!(
                sampler
                    .sample_patient(node)
                    .expect("constant node")
                    .to_bits(),
                store.hu_at_index([2, 1, 2]).unwrap().to_bits()
            );
        }

        let frames = variable_shifted_frames([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        let stack = SliceStack::from_series(&series_with(frames)).expect("bright stack");
        let columns = stack.frames[0].columns;
        let rows = stack.frames[0].rows;
        let mut frame_values = vec![vec![-1000.0_f64; columns * rows]; stack.len()];
        frame_values[1][columns + 2] = 23_456.5;
        let mut builder = HuStoreBuilder::new([columns, rows, stack.len()]).unwrap();
        for values in &frame_values {
            builder.push_frame(values).unwrap();
        }
        let store = builder.finish();
        let sampler = StackSampler::new(&stack, &store).expect("bright sampler");
        let bright_patient = stack.pixel_to_patient(1, 2.0, 1.0).unwrap();
        assert_eq!(
            sampler
                .sample_patient(bright_patient)
                .expect("bright node")
                .to_bits(),
            23_456.5_f64.to_bits()
        );
        let baseline_patient = stack.pixel_to_patient(1, 3.0, 1.0).unwrap();
        assert_eq!(
            sampler
                .sample_patient(baseline_patient)
                .expect("baseline node")
                .to_bits(),
            (-1000.0_f64).to_bits()
        );
        let mut midpoint = [0.0_f64; 3];
        for axis in 0..3 {
            midpoint[axis] = (bright_patient[axis] + baseline_patient[axis]) * 0.5;
        }
        let midpoint_actual = sampler.sample_patient(midpoint).expect("bright midpoint");
        let midpoint_expected = -1000.0 + (23_456.5 + 1000.0) * 0.5;
        assert!(
            (midpoint_actual - midpoint_expected).abs() <= 1e-9,
            "bright midpoint: {midpoint_actual} vs {midpoint_expected}"
        );
    }

    #[test]
    fn n11h_shifted_stack_exact_frame_and_missing_neighbor_are_not_zero_mixed() {
        let frames = variable_shifted_frames([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        let (stack, store) = stack_with_linear_store(frames, [0.0; 3], -500.0);
        let sampler = StackSampler::new(&stack, &store).expect("sampler");
        assert_eq!(sampler.frame_count(), 4);

        let first_edge = stack.pixel_to_patient(0, 0.0, 1.0).unwrap();
        assert_eq!(
            sampler
                .sample_patient(first_edge)
                .expect("exact first frame without neighbor")
                .to_bits(),
            (-500.0_f64).to_bits()
        );
        let mut halfway = first_edge;
        for axis in 0..3 {
            halfway[axis] += stack.normal[axis] * 0.625;
        }
        assert_eq!(sampler.sample_patient(halfway), None);

        let last_edge = stack.pixel_to_patient(3, 0.0, 1.0).unwrap();
        assert_eq!(
            sampler
                .sample_patient(last_edge)
                .expect("exact last frame")
                .to_bits(),
            (-500.0_f64).to_bits()
        );
        let mut uncovered_last = last_edge;
        for axis in 0..3 {
            uncovered_last[axis] = stack.origin[axis]
                + stack.normal[axis] * 5.0
                + stack.frames[0].column_dir[axis] * 1.0
                + stack.frames[0].row_dir[axis] * 0.5;
        }
        assert_eq!(sampler.sample_patient(uncovered_last), None);
        let mut between = uncovered_last;
        for axis in 0..3 {
            between[axis] -= stack.normal[axis] * 0.75;
        }
        assert_eq!(sampler.sample_patient(between), None);
        let mut outside = last_edge;
        for axis in 0..3 {
            outside[axis] += stack.normal[axis] * 0.01;
        }
        assert_eq!(sampler.sample_patient(outside), None);
    }

    #[test]
    fn n11h_plane_sampling_analytic_mask_partial_full_empty_and_wc_independent() {
        let coeff = [0.75_f64, -0.5, 0.125];
        let base = 17.25_f64;
        let frames = variable_shifted_frames([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        let (stack, store) = stack_with_linear_store(frames, coeff, base);
        let store_bytes = store.bytes_used();
        let sampler = StackSampler::new(&stack, &store).expect("sampler");
        let cancel = CancelFlag::new();
        let spec = PlaneSampleSpec {
            origin: [11.0, 20.0, 29.5],
            column_dir: [0.0, 0.0, 1.0],
            row_dir: [0.0, 1.0, 0.0],
            column_step_mm: 0.5,
            row_step_mm: 0.35,
            columns: 12,
            rows: 6,
        };
        let plane = sampler.sample_plane(&spec, &cancel).expect("partial plane");
        assert_eq!(plane.len(), 12 * 6);
        assert_eq!(plane.mask.len(), 72);
        assert_eq!(plane.mask.valid_count() + plane.mask.invalid_count(), 72);
        assert!(plane.mask.valid_count() > 0);
        assert!(plane.mask.invalid_count() > 0);
        assert!(!plane.is_valid(0, 0));
        assert_eq!(plane.hu_at(0, 0), None);
        assert_eq!(plane.hu_at(11, 0), None);
        assert!(!plane.mask.is_valid(72));
        assert_eq!(plane.hu_at(12, 0), None);
        assert_eq!(plane.hu_at(0, 6), None);
        for row in 0..spec.rows {
            for column in 0..spec.columns {
                let index = row * spec.columns + column;
                let patient = plane_point(&spec, column, row);
                let point = sampler.sample_patient(patient);
                assert_eq!(
                    plane.mask.is_valid(index),
                    point.is_some(),
                    "mask mismatch at {column}/{row}"
                );
                match point {
                    Some(point_value) => {
                        let value = plane.hu_at(column, row).expect("valid HU");
                        let analytic = affine_hu(patient, coeff, base);
                        assert!(
                            (value - analytic).abs() <= 1e-8,
                            "plane HU at {column}/{row}: {value} vs {analytic}"
                        );
                        assert!(
                            (point_value - analytic).abs() <= 1e-8,
                            "point HU at {column}/{row}: {point_value} vs {analytic}"
                        );
                    }
                    None => assert_eq!(plane.hu_at(column, row), None),
                }
            }
        }

        let full_spec = PlaneSampleSpec {
            origin: [11.5, 20.5, 30.2],
            column_dir: [0.0, 0.0, 1.0],
            row_dir: [0.0, 1.0, 0.0],
            column_step_mm: 0.5,
            row_step_mm: 0.1,
            columns: 9,
            rows: 1,
        };
        let full = sampler
            .sample_plane(&full_spec, &cancel)
            .expect("full plane");
        assert!(full.mask.all_valid());
        assert_eq!(full.mask.invalid_count(), 0);
        for column in 0..full_spec.columns {
            let patient = plane_point(&full_spec, column, 0);
            let value = full.hu_at(column, 0).expect("full HU");
            let analytic = affine_hu(patient, coeff, base);
            assert!((value - analytic).abs() <= 1e-8);
        }

        let empty_spec = PlaneSampleSpec {
            origin: [100.0, 100.0, 100.0],
            column_dir: [0.0, 0.0, 1.0],
            row_dir: [0.0, 1.0, 0.0],
            column_step_mm: 0.5,
            row_step_mm: 0.35,
            columns: 4,
            rows: 2,
        };
        let empty = sampler
            .sample_plane(&empty_spec, &cancel)
            .expect("empty plane");
        assert_eq!(empty.mask.valid_count(), 0);
        assert_eq!(empty.mask.invalid_count(), 8);
        for row in 0..empty_spec.rows {
            for column in 0..empty_spec.columns {
                assert_eq!(empty.hu_at(column, row), None);
            }
        }

        let before_values = plane.values.clone();
        let before_mask = plane.mask.clone();
        let window_a = crate::LinearWindow::new(400.0, 40.0).unwrap();
        let window_b = crate::LinearWindow::new(1.0, -1000.0).unwrap();
        let mut gray_a = Vec::new();
        let mut gray_b = Vec::new();
        for index in 0..plane.len() {
            if plane.mask.is_valid(index) {
                let value = plane.values[index];
                gray_a.push(window_a.gray(value));
                gray_b.push(window_b.gray(value));
            } else {
                gray_a.push(0);
                gray_b.push(0);
            }
        }
        assert_eq!(gray_a.len(), plane.len());
        assert_eq!(gray_b.len(), plane.len());
        assert_ne!(gray_a, gray_b);
        assert_eq!(plane.mask, before_mask);
        for (after, before) in plane.values.iter().zip(&before_values) {
            assert_eq!(after.to_bits(), before.to_bits());
        }
        let repeat = sampler.sample_plane(&spec, &cancel).expect("repeat plane");
        assert_eq!(repeat.mask, plane.mask);
        for (after, before) in repeat.values.iter().zip(&plane.values) {
            assert_eq!(after.to_bits(), before.to_bits());
        }
        assert_eq!(store.bytes_used(), store_bytes);

        let zero_frames = variable_shifted_frames([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        let (zero_stack, zero_store) = stack_with_linear_store(zero_frames, [0.0; 3], 0.0);
        let zero_sampler = StackSampler::new(&zero_stack, &zero_store).expect("zero sampler");
        let zero_plane = zero_sampler
            .sample_plane(&spec, &cancel)
            .expect("zero plane");
        assert_eq!(zero_plane.mask, plane.mask);
        assert!(zero_plane.mask.valid_count() > 0);
        for row in 0..spec.rows {
            for column in 0..spec.columns {
                match zero_plane.hu_at(column, row) {
                    Some(value) => assert_eq!(value.to_bits(), 0.0_f64.to_bits()),
                    None => assert!(!zero_plane.mask.is_valid(row * spec.columns + column)),
                }
            }
        }
    }

    #[test]
    fn n11h_mixed_store_all_nodes_bitwise_and_source_planes() {
        let frames = variable_shifted_frames([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        let stack = SliceStack::from_frames(&frames).expect("stack");
        let columns = stack.frames[0].columns;
        let rows = stack.frames[0].rows;
        let slices = stack.len();
        let values_by_frame = [
            vec![
                -32768.0, 32767.0, -1000.0, 0.0, 40.0, -1.0, 100.0, -20.0, 3.0, 0.0, 32767.0,
                -32768.0,
            ],
            vec![
                -0.0, 0.5, 32768.0, -1.5, 1024.25, 0.0, -999.5, 0.25, 1.0, -0.0, 0.5, 32767.0,
            ],
            vec![
                0.1,
                1.0,
                f64::from_bits(1.0_f64.to_bits() + 1),
                16777217.0,
                -999.5,
                40.0,
                -0.0,
                0.3,
                2.0e-7,
                123456.789,
                -0.1,
                1.0,
            ],
            vec![
                f64::from_bits(0x7ff8_0000_0000_0001),
                f64::INFINITY,
                f64::NEG_INFINITY,
                0.1,
                16777217.0,
                -32768.0,
                0.5,
                -0.0,
                1.0,
                2.0,
                -3.0,
                4.0,
            ],
        ];
        let formats = [HuFormat::I16, HuFormat::F32, HuFormat::F64, HuFormat::F64];
        let mut builder = HuStoreBuilder::new([columns, rows, slices]).unwrap();
        for (values, expected) in values_by_frame.iter().zip(formats) {
            assert_eq!(values.len(), columns * rows);
            assert_eq!(builder.push_frame(values).unwrap(), expected);
        }
        let store = builder.finish();
        let sampler = StackSampler::new(&stack, &store).expect("mixed sampler");
        let mut nodes = 0usize;
        for z in 0..slices {
            for y in 0..rows {
                for x in 0..columns {
                    let patient = stack.pixel_to_patient(z, x as f64, y as f64).unwrap();
                    let expected = store.hu_at_index([x, y, z]).unwrap();
                    let actual = sampler.sample_patient(patient).expect("mixed node");
                    assert_eq!(
                        actual.to_bits(),
                        expected.to_bits(),
                        "mixed point node {x}/{y}/{z}"
                    );
                    nodes += 1;
                }
            }
        }
        assert_eq!(nodes, columns * rows * slices);
        let cancel = CancelFlag::new();
        for z in 0..slices {
            let frame = &stack.frames[z];
            let spec = PlaneSampleSpec {
                origin: frame.position,
                column_dir: frame.column_dir,
                row_dir: frame.row_dir,
                column_step_mm: frame.column_spacing_mm(),
                row_step_mm: frame.row_spacing_mm(),
                columns,
                rows,
            };
            let plane = sampler
                .sample_plane(&spec, &cancel)
                .expect("source frame plane");
            assert!(plane.mask.all_valid(), "source plane {z} mask");
            for y in 0..rows {
                for x in 0..columns {
                    let expected = store.hu_at_index([x, y, z]).unwrap();
                    let actual = plane.hu_at(x, y).expect("source plane HU");
                    assert_eq!(
                        actual.to_bits(),
                        expected.to_bits(),
                        "mixed plane node {x}/{y}/{z}"
                    );
                }
            }
        }
    }

    #[test]
    fn n11h_plane_limits_validation_cancel_and_mask_budget() {
        let frames = variable_shifted_frames([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        let stack = SliceStack::from_frames(&frames).expect("stack");
        let columns = stack.frames[0].columns;
        let rows = stack.frames[0].rows;
        let slices = stack.len();
        let mut builder = HuStoreBuilder::new([columns, rows, slices]).unwrap();
        for _ in 0..slices {
            builder.push_frame(&vec![0.0; columns * rows]).unwrap();
        }
        let store = builder.finish();
        let sampler = StackSampler::new(&stack, &store).expect("sampler");
        let valid_spec = PlaneSampleSpec {
            origin: stack.frames[0].position,
            column_dir: stack.frames[0].column_dir,
            row_dir: stack.frames[0].row_dir,
            column_step_mm: stack.frames[0].column_spacing_mm(),
            row_step_mm: stack.frames[0].row_spacing_mm(),
            columns,
            rows,
        };
        let cancel = CancelFlag::new();
        let plane = sampler
            .sample_plane(&valid_spec, &cancel)
            .expect("valid plane");
        assert!(plane.mask.all_valid());
        assert_eq!(plane.len(), columns * rows);
        let planned = plane_sample_bytes(columns, rows).expect("budget size");
        assert_eq!(
            planned,
            (columns * rows) * std::mem::size_of::<f64>() + std::mem::size_of::<u64>()
        );
        assert!(plane.bytes_used() >= planned);
        assert!(plane.mask.bytes_used() >= std::mem::size_of::<u64>());
        assert_eq!(plane_sample_bytes(usize::MAX, 2), None);

        let mut bad = valid_spec;
        bad.column_dir = [2.0, 0.0, 0.0];
        assert_eq!(
            sampler.sample_plane(&bad, &cancel).unwrap_err(),
            SampleError::InvalidPlane
        );
        bad = valid_spec;
        bad.row_dir = [1.0, 0.0, 0.0];
        assert_eq!(
            sampler.sample_plane(&bad, &cancel).unwrap_err(),
            SampleError::InvalidPlane
        );
        bad = valid_spec;
        bad.column_step_mm = 0.0;
        assert_eq!(
            sampler.sample_plane(&bad, &cancel).unwrap_err(),
            SampleError::InvalidPlane
        );
        bad = valid_spec;
        bad.row_step_mm = -1.0;
        assert_eq!(
            sampler.sample_plane(&bad, &cancel).unwrap_err(),
            SampleError::InvalidPlane
        );
        bad = valid_spec;
        bad.columns = 0;
        assert_eq!(
            sampler.sample_plane(&bad, &cancel).unwrap_err(),
            SampleError::InvalidPlane
        );
        bad = valid_spec;
        bad.origin = [f64::NAN, 0.0, 0.0];
        assert_eq!(
            sampler.sample_plane(&bad, &cancel).unwrap_err(),
            SampleError::InvalidPlane
        );

        let mut too_large = valid_spec;
        too_large.columns = MPR_MAX_PLANE_PIXELS + 1;
        too_large.rows = 1;
        assert_eq!(
            sampler.sample_plane(&too_large, &cancel).unwrap_err(),
            SampleError::PlaneTooLarge
        );
        let mut overflow = valid_spec;
        overflow.columns = usize::MAX;
        overflow.rows = 2;
        assert_eq!(
            sampler.sample_plane(&overflow, &cancel).unwrap_err(),
            SampleError::Overflow
        );
        let cancelled = CancelFlag::new();
        cancelled.cancel();
        assert_eq!(
            sampler.sample_plane(&valid_spec, &cancelled).unwrap_err(),
            SampleError::Cancelled
        );

        let mut wrong_builder = HuStoreBuilder::new([columns, rows, slices - 1]).unwrap();
        for _ in 0..(slices - 1) {
            wrong_builder
                .push_frame(&vec![0.0; columns * rows])
                .unwrap();
        }
        let wrong_store = wrong_builder.finish();
        assert_eq!(
            StackSampler::new(&stack, &wrong_store).err(),
            Some(SampleError::Geometry)
        );
    }

    #[test]
    fn n11i0_sampled_plane_into_image_preserves_mask_spacing_and_bytes() {
        let coeff = [0.75_f64, -0.5, 0.125];
        let base = 17.25_f64;
        let frames = variable_shifted_frames([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        let (stack, store) = stack_with_linear_store(frames, coeff, base);
        let sampler = StackSampler::new(&stack, &store).expect("sampler");
        let cancel = CancelFlag::new();
        let spec = PlaneSampleSpec {
            origin: [11.0, 20.0, 29.5],
            column_dir: [0.0, 0.0, 1.0],
            row_dir: [0.0, 1.0, 0.0],
            column_step_mm: 0.5,
            row_step_mm: 0.35,
            columns: 12,
            rows: 6,
        };
        let plane = sampler.sample_plane(&spec, &cancel).expect("partial plane");
        assert!(plane.mask.valid_count() > 0);
        assert!(plane.mask.invalid_count() > 0);
        let expected: Vec<Option<u64>> = (0..plane.len())
            .map(|index| {
                plane
                    .hu_at(index % spec.columns, index / spec.columns)
                    .map(f64::to_bits)
            })
            .collect();
        let bytes = plane.bytes_used();
        let image = plane.into_image().expect("image");
        assert_eq!(image.columns(), spec.columns);
        assert_eq!(image.rows(), spec.rows);
        assert_eq!(
            image.pixel_spacing(),
            [spec.row_step_mm, spec.column_step_mm]
        );
        assert!(image.coverage().is_some());
        assert_eq!(image.bytes_used(), bytes);
        for row in 0..spec.rows {
            for column in 0..spec.columns {
                let index = row * spec.columns + column;
                assert_eq!(
                    image.hu_at(column, row).map(f64::to_bits),
                    expected[index],
                    "HU mismatch at {column}/{row}"
                );
            }
        }

        // A fully covered sampled plane drops the mask entirely.
        let full_spec = PlaneSampleSpec {
            origin: stack.frames[0].position,
            column_dir: stack.frames[0].column_dir,
            row_dir: stack.frames[0].row_dir,
            column_step_mm: stack.frames[0].column_spacing_mm(),
            row_step_mm: stack.frames[0].row_spacing_mm(),
            columns: stack.frames[0].columns,
            rows: stack.frames[0].rows,
        };
        let full = sampler
            .sample_plane(&full_spec, &cancel)
            .expect("full plane");
        assert!(full.mask.all_valid());
        let full_image = full.into_image().expect("full image");
        assert!(full_image.coverage().is_none());
        for row in 0..full_spec.rows {
            for column in 0..full_spec.columns {
                let patient = plane_point(&full_spec, column, row);
                let expected = affine_hu(patient, coeff, base);
                let actual = full_image.hu_at(column, row).expect("covered HU");
                assert!((actual - expected).abs() <= 1e-8);
            }
        }

        // Invalid mask/value lengths and spacing are rejected by conversion.
        let bad_spec = PlaneSampleSpec {
            origin: [0.0; 3],
            column_dir: [1.0, 0.0, 0.0],
            row_dir: [0.0, 1.0, 0.0],
            column_step_mm: 1.0,
            row_step_mm: 1.0,
            columns: 2,
            rows: 2,
        };
        let bad_mask = PlaneMask::empty(3).expect("mask");
        let bad_plane = SampledPlane {
            spec: bad_spec,
            values: vec![0.0; 4],
            mask: bad_mask,
        };
        assert!(bad_plane.into_image().is_none());
        let wrong_values = SampledPlane {
            spec: bad_spec,
            values: vec![0.0; 3],
            mask: PlaneMask::empty(4).expect("mask"),
        };
        assert!(wrong_values.into_image().is_none());
        let zero_spacing = SampledPlane {
            spec: PlaneSampleSpec {
                row_step_mm: 0.0,
                ..bad_spec
            },
            values: vec![0.0; 4],
            mask: PlaneMask::empty(4).expect("mask"),
        };
        assert!(zero_spacing.into_image().is_none());
    }

    #[test]
    fn n11i_sampled_volume_keeps_source_frames_and_masks_interpolated_sections() {
        let coeff = [0.75_f64, -0.5, 0.125];
        let base = 17.25_f64;
        let frames = variable_shifted_frames([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        let (stack, store) = stack_with_linear_store(frames, coeff, base);
        let expected_mean = stack.mean_step_mm;
        let expected_depths: Vec<f64> = stack.frames.iter().map(|frame| frame.depth_mm).collect();
        let sampled = SampledGeometry::from_stack(stack.clone()).expect("sampled geometry");
        assert_eq!(sampled.source_dimensions(), [4, 3, 4]);
        let volume = MprVolume::from_sampled_store(sampled, store).expect("sampled volume");
        assert!(volume.is_sampled());
        assert_eq!(volume.plane_dimension(PlaneKind::Axial), 4);

        let cancel = CancelFlag::new();
        for z in 0..4 {
            let plane = volume.plane_geometry(PlaneKind::Axial, z).unwrap();
            assert_eq!(plane.position, stack.frames[z].position);
            assert_eq!(plane.orientation, stack.frames[z].orientation);
            assert_eq!(plane.column_spacing_mm, stack.frames[z].column_spacing_mm());
            assert_eq!(plane.row_spacing_mm, stack.frames[z].row_spacing_mm());
            assert!(!plane.interpolated);
            assert_eq!(plane.index, z);
            let image = volume
                .plane_image(PlaneKind::Axial, z, &cancel)
                .expect("source image")
                .expect("source plane");
            assert!(image.coverage().is_none());
            for row in 0..plane.rows {
                for column in 0..plane.columns {
                    let expected = volume.hu_at_index([column, row, z]).unwrap();
                    assert_eq!(
                        image.hu_at(column, row).expect("source pixel").to_bits(),
                        expected.to_bits(),
                        "source frame {z} pixel {column}/{row}"
                    );
                }
            }
        }

        for kind in [PlaneKind::Sagittal, PlaneKind::Coronal] {
            let dimension = volume.plane_dimension(kind);
            assert!(dimension > 0);
            for index in [0, dimension / 2] {
                let plane = volume.plane_geometry(kind, index).unwrap();
                assert!(plane.interpolated, "{kind:?} must be marked interpolated");
                assert_eq!(plane.rows, 4);
                assert!((plane.row_spacing_mm - expected_mean).abs() < 1e-12);
                let image = volume
                    .plane_image(kind, index, &cancel)
                    .expect("sampled image")
                    .expect("sampled plane");
                assert_eq!(image.columns(), plane.columns);
                assert_eq!(image.rows(), plane.rows);
                assert_eq!(
                    image.pixel_spacing(),
                    [plane.row_spacing_mm, plane.column_spacing_mm]
                );
                let mut covered = 0usize;
                let mut uncovered = 0usize;
                for row in 0..plane.rows {
                    for column in 0..plane.columns {
                        let patient = plane.pixel_patient_position(column as f64, row as f64);
                        let expected = affine_hu(patient, coeff, base);
                        match image.hu_at(column, row) {
                            Some(actual) => {
                                covered += 1;
                                assert!(
                                    (actual - expected).abs() <= 1e-7,
                                    "{kind:?} {index} {column}/{row}: {actual} vs {expected}"
                                );
                            }
                            None => uncovered += 1,
                        }
                    }
                }
                assert!(covered > 0, "{kind:?} {index} has no covered pixels");
                if kind == PlaneKind::Sagittal && index == 0 {
                    assert!(
                        uncovered > 0,
                        "shifted edge must be masked instead of zero-filled"
                    );
                }
            }
            // Row positions follow the physical depth bounds with the mean
            // step, not a stretched frame index.
            let edge = volume.plane_geometry(kind, 0).unwrap();
            let top = edge.pixel_patient_position(0.0, 0.0);
            let bottom = edge.pixel_patient_position(0.0, (edge.rows - 1) as f64);
            let top_depth = dot(sub(top, stack.origin), stack.normal);
            let bottom_depth = dot(sub(bottom, stack.origin), stack.normal);
            let first = expected_depths[0];
            let last = expected_depths[expected_depths.len() - 1];
            assert!((top_depth.min(bottom_depth) - first).abs() < 1e-9);
            assert!((top_depth.max(bottom_depth) - last).abs() < 1e-9);
        }
        // Sampled planes expose their explicit coverage mask.
        let first = volume
            .sample_plane(PlaneKind::Sagittal, 0, &cancel)
            .expect("sampled mask");
        assert_eq!(
            first.len(),
            volume
                .plane_geometry(PlaneKind::Sagittal, 0)
                .unwrap()
                .columns
                * volume.plane_geometry(PlaneKind::Sagittal, 0).unwrap().rows
        );
        assert!(first.mask.invalid_count() > 0);
        assert!(volume.plane_pixels(PlaneKind::Sagittal, 0).is_none());
    }

    fn n12b_add3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
        [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
    }

    fn n12b_sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
        [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
    }

    fn n12b_rotated_basis(
        axes: ([f64; 3], [f64; 3], [f64; 3]),
        first_deg: f64,
        second_deg: f64,
    ) -> ([f64; 3], [f64; 3], [f64; 3]) {
        let (column, row, normal) = axes;
        let (sin_a, cos_a) = first_deg.to_radians().sin_cos();
        let row_tilted = n12b_add3(scale3(row, cos_a), scale3(normal, sin_a));
        let normal_tilted = n12b_add3(scale3(row, -sin_a), scale3(normal, cos_a));
        let (sin_b, cos_b) = second_deg.to_radians().sin_cos();
        let column_tilted = n12b_add3(scale3(column, cos_b), scale3(normal_tilted, -sin_b));
        let normal_double = n12b_add3(scale3(column, sin_b), scale3(normal_tilted, cos_b));
        (
            normalize3(column_tilted).expect("tilted column"),
            normalize3(row_tilted).expect("tilted row"),
            normalize3(normal_double).expect("tilted normal"),
        )
    }

    fn n12b_check_plane(
        store: &HuStore,
        sampler: &StackSampler,
        spec: &PlaneSampleSpec,
        coeff: [f64; 3],
        base: f64,
        exact_frame: Option<usize>,
    ) {
        let cancel = CancelFlag::new();
        let plane = sampler
            .sample_plane(spec, &cancel)
            .unwrap_or_else(|error| panic!("plane failed: {error:?}"));
        assert_eq!(plane.len(), spec.columns * spec.rows);
        let window = crate::LinearWindow::new(400.0, 40.0).unwrap();
        let image = plane.clone().into_image().expect("plane image");
        let rendered = image.render(window);
        assert_eq!(rendered.len(), plane.len());
        let mut valid = 0usize;
        let mut invalid = 0usize;
        for row in 0..spec.rows {
            for column in 0..spec.columns {
                let index = row * spec.columns + column;
                let patient = plane_point(spec, column, row);
                let reference = sampler.sample_patient(patient);
                assert_eq!(
                    plane.mask.is_valid(index),
                    reference.is_some(),
                    "coverage mismatch at {column}/{row}"
                );
                let analytic = affine_hu(patient, coeff, base);
                match reference {
                    Some(reference_value) => {
                        valid += 1;
                        let actual = plane.hu_at(column, row).expect("valid HU");
                        assert!(
                            (actual - analytic).abs() <= 1e-7,
                            "analytic HU mismatch at {column}/{row}: {actual} vs {analytic}"
                        );
                        assert!(
                            (actual - reference_value).abs() <= 1e-7,
                            "point/plane HU mismatch at {column}/{row}: {actual} vs {reference_value}"
                        );
                        if let Some(frame_index) = exact_frame {
                            let stored = store
                                .hu_at_index([column, row, frame_index])
                                .expect("stored node");
                            assert_eq!(
                                actual.to_bits(),
                                stored.to_bits(),
                                "exact node bits at {column}/{row}/{frame_index}"
                            );
                        }
                        assert_eq!(
                            image.hu_at(column, row).map(f64::to_bits),
                            Some(actual.to_bits())
                        );
                        assert_eq!(rendered[index], window.gray(actual));
                    }
                    None => {
                        invalid += 1;
                        assert_eq!(plane.hu_at(column, row), None);
                        assert_eq!(image.hu_at(column, row), None);
                        assert_eq!(rendered[index], 0);
                    }
                }
            }
        }
        assert_eq!(plane.mask.valid_count(), valid);
        assert_eq!(plane.mask.invalid_count(), invalid);
        if invalid == 0 {
            assert!(image.coverage().is_none());
        } else {
            assert!(image.coverage().is_some());
        }
    }

    #[test]
    fn n12b_plane_sampling_zero_orthogonal_double_tilt_and_reversed_match_reference() {
        let coeff = [0.75_f64, -0.5, 0.125];
        let base = 17.25_f64;
        for orientation in [
            [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            [1.0, 0.0, 0.0, 0.0, -1.0, 0.0],
        ] {
            let frames = variable_shifted_frames(orientation);
            let (stack, store) = stack_with_linear_store(frames, coeff, base);
            let sampler = StackSampler::new(&stack, &store).expect("sampler");
            let column = stack.axis_column;
            let row = stack.axis_row;
            let normal = stack.normal;

            let frame = &stack.frames[0];
            let zero_spec = PlaneSampleSpec {
                origin: frame.position,
                column_dir: frame.column_dir,
                row_dir: frame.row_dir,
                column_step_mm: frame.column_spacing_mm(),
                row_step_mm: frame.row_spacing_mm(),
                columns: frame.columns,
                rows: frame.rows,
            };
            n12b_check_plane(&store, &sampler, &zero_spec, coeff, base, Some(0));

            let plus_origin = stack.origin;
            let plus_spec = PlaneSampleSpec {
                origin: plus_origin,
                column_dir: normal,
                row_dir: row,
                column_step_mm: 0.8,
                row_step_mm: 0.7,
                columns: 8,
                rows: 4,
            };
            n12b_check_plane(&store, &sampler, &plus_spec, coeff, base, None);

            let minus_origin = n12b_add3(
                n12b_add3(stack.origin, scale3(normal, 4.8)),
                scale3(row, 0.7),
            );
            let minus_spec = PlaneSampleSpec {
                origin: minus_origin,
                column_dir: scale3(normal, -1.0),
                row_dir: row,
                column_step_mm: 0.8,
                row_step_mm: 0.7,
                columns: 8,
                rows: 4,
            };
            n12b_check_plane(&store, &sampler, &minus_spec, coeff, base, None);

            let (tilt_column, tilt_row, _tilt_normal) =
                n12b_rotated_basis((column, row, normal), 23.0, -31.0);
            let center = n12b_add3(
                n12b_add3(
                    n12b_add3(stack.origin, scale3(normal, 2.5)),
                    scale3(column, 1.35),
                ),
                scale3(row, 0.7),
            );
            let tilt_origin = n12b_sub3(
                n12b_sub3(center, scale3(tilt_column, 2.4)),
                scale3(tilt_row, 1.5),
            );
            let tilt_spec = PlaneSampleSpec {
                origin: tilt_origin,
                column_dir: tilt_column,
                row_dir: tilt_row,
                column_step_mm: 0.6,
                row_step_mm: 0.5,
                columns: 9,
                rows: 7,
            };
            n12b_check_plane(&store, &sampler, &tilt_spec, coeff, base, None);
        }
    }

    #[test]
    fn n12b_plane_sampling_preserves_negative_zero_nodes_cancel_and_budget() {
        let frames = variable_shifted_frames([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        let stack = SliceStack::from_frames(&frames).expect("stack");
        let columns = stack.frames[0].columns;
        let rows = stack.frames[0].rows;
        let mut builder = HuStoreBuilder::new([columns, rows, stack.len()]).unwrap();
        for z in 0..stack.len() {
            let mut values = Vec::with_capacity(columns * rows);
            for y in 0..rows {
                for x in 0..columns {
                    values.push((z * 100 + y * 10 + x) as f64 + 0.5);
                }
            }
            if z == 1 {
                values[columns + 1] = -0.0;
            }
            builder.push_frame(&values).unwrap();
        }
        let store = builder.finish();
        let sampler = StackSampler::new(&stack, &store).expect("sampler");
        let frame = &stack.frames[1];
        let spec = PlaneSampleSpec {
            origin: frame.position,
            column_dir: frame.column_dir,
            row_dir: frame.row_dir,
            column_step_mm: frame.column_spacing_mm(),
            row_step_mm: frame.row_spacing_mm(),
            columns,
            rows,
        };
        let cancel = CancelFlag::new();
        let plane = sampler.sample_plane(&spec, &cancel).expect("source plane");
        assert!(plane.mask.all_valid());
        for y in 0..rows {
            for x in 0..columns {
                let expected = store.hu_at_index([x, y, 1]).expect("stored node");
                let actual = plane.hu_at(x, y).expect("plane node");
                assert_eq!(
                    actual.to_bits(),
                    expected.to_bits(),
                    "node bit mismatch at {x}/{y}"
                );
            }
        }
        assert_eq!(
            plane.hu_at(1, 1).expect("negative zero node").to_bits(),
            (-0.0_f64).to_bits()
        );

        // A plane shifted within the exact-node tolerance still snaps to the
        // same coincident source nodes without changing any bits.
        let pixel_tolerance = (SAMPLE_EXACT_TOLERANCE_MM / frame.column_spacing_mm()).min(1e-3);
        let offset_mm = 0.25 * pixel_tolerance * frame.column_spacing_mm();
        let mut near_spec = spec;
        for axis in 0..3 {
            near_spec.origin[axis] += frame.column_dir[axis] * offset_mm;
        }
        let near = sampler
            .sample_plane(&near_spec, &cancel)
            .expect("near plane");
        assert!(near.mask.all_valid());
        for y in 0..rows {
            for x in 0..columns {
                assert_eq!(
                    near.hu_at(x, y).map(f64::to_bits),
                    plane.hu_at(x, y).map(f64::to_bits),
                    "near node changed at {x}/{y}"
                );
            }
        }

        let cancelled = CancelFlag::new();
        cancelled.cancel();
        assert_eq!(
            sampler.sample_plane(&spec, &cancelled).unwrap_err(),
            SampleError::Cancelled
        );
        assert_eq!(plane_sample_bytes(usize::MAX, 2), None);
        let mut too_large = spec;
        too_large.columns = MPR_MAX_PLANE_PIXELS + 1;
        too_large.rows = 1;
        assert_eq!(
            sampler.sample_plane(&too_large, &cancel).unwrap_err(),
            SampleError::PlaneTooLarge
        );
    }

    #[test]
    fn n12b_parallel_plane_sampling_matches_sequential_bits_and_mask() {
        let coeff = [0.75_f64, -0.5, 0.125];
        let base = 17.25_f64;
        let frames = variable_shifted_frames([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        let (stack, store) = stack_with_linear_store(frames, coeff, base);
        let sampler = StackSampler::new(&stack, &store).expect("sampler");
        let origin = n12b_add3(stack.origin, scale3(stack.axis_column, 0.5));
        let spec = PlaneSampleSpec {
            origin,
            column_dir: stack.normal,
            row_dir: stack.axis_row,
            column_step_mm: 0.01,
            row_step_mm: 0.005,
            columns: 512,
            rows: 300,
        };
        assert!(spec.columns * spec.rows >= PARALLEL_MIN_PIXELS);
        let cancel = CancelFlag::new();
        let sequential = sampler
            .sample_plane_with_threads(&spec, &cancel, 1)
            .expect("sequential plane");
        let parallel = sampler
            .sample_plane_with_threads(&spec, &cancel, 4)
            .expect("parallel plane");
        let default = sampler.sample_plane(&spec, &cancel).expect("default plane");
        assert!(sequential.mask.valid_count() > 0);
        assert!(sequential.mask.invalid_count() > 0);
        for other in [&parallel, &default] {
            assert_eq!(other.mask, sequential.mask);
            for (expected, actual) in sequential.values.iter().zip(&other.values) {
                assert_eq!(expected.to_bits(), actual.to_bits());
            }
        }
        let cancelled = CancelFlag::new();
        cancelled.cancel();
        assert_eq!(
            sampler
                .sample_plane_with_threads(&spec, &cancelled, 4)
                .unwrap_err(),
            SampleError::Cancelled
        );
    }

    #[test]
    fn n12b_reset_restores_base_plane_direct_bits() {
        use crate::mpr_load::MprSeriesKey;
        use crate::mpr_view::{MprProjection, MprView};
        use std::sync::Arc;
        let (volume, _value) = synthetic_volume(
            [6, 5, 4],
            [0.6_f64, 0.8, 1.25],
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        );
        let volume = Arc::new(volume);
        let key = MprSeriesKey {
            generation: 1,
            series: 0,
        };
        let mut view = MprView::from_voxel(Arc::clone(&volume), key, [2, 2, 2]);
        let cancel = CancelFlag::new();
        for projection in MprProjection::ALL {
            view.set_active_projection(projection);
            assert!(view.rotate_active(27.0));
            let plane = view.oblique_plane(projection).expect("oblique plane");
            let image = view
                .sample_oblique_plane(&plane, &cancel)
                .expect("oblique image");
            assert!(!image.hu().is_empty());
            assert!(view.reset_orientation());
            assert!(!view.is_oblique());
            for check in MprProjection::ALL {
                let base_plane = view.oblique_plane(check).expect("base plane");
                let image = view
                    .sample_oblique_plane(&base_plane, &cancel)
                    .expect("base image");
                let index = view.plane_index(check);
                let expected = volume
                    .plane_pixels(check.kind(), index)
                    .expect("direct pixels");
                assert_eq!(image.hu().len(), expected.len());
                for (actual, expected) in image.hu().iter().zip(expected.iter()) {
                    assert_eq!(
                        actual.to_bits(),
                        expected.to_bits(),
                        "{projection:?} reset {check:?}"
                    );
                }
            }
        }
    }
}
