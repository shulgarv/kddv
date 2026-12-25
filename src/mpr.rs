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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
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
        anatomical_plane_axes(&[self.axis_x, self.axis_y, self.axis_z])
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

/// (fixed axis, column axis) for sagittal and coronal views, respectively.
/// Only a confidently swapped axial acquisition changes the default order.
pub(crate) fn anatomical_plane_axes(axes: &[[f64; 3]; 3]) -> ((usize, usize), (usize, usize)) {
    match axes.map(dominant_patient_axis) {
        [Some(1), Some(0), Some(2)] => ((1, 0), (0, 1)),
        _ => ((0, 1), (1, 0)),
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
        let ((sag_fixed, sag_col), (cor_fixed, cor_col)) = anatomical_plane_axes(&axes);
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

mod sampling;

pub use sampling::{
    plane_sample_bytes, PlaneMask, PlaneSampleSpec, SampleError, SampledPlane, StackSampler,
};

#[cfg(test)]
mod tests;
