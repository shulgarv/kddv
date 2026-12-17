//! Pure MPR geometry and integer-index sampling for CT series, independent of
//! egui and the GPU. One dense volume is described by its source frames in N04
//! order: `x` along the first IOP triplet with `PixelSpacing[1]`, `y` along
//! the second with `PixelSpacing[0]`, `z` along the slice normal in projection
//! order. No rescale, window or interpolation is applied when sampling the
//! orthogonal planes at integer voxel indices.

use crate::hu_store::{HuFormat, HuStore, HuStoreBuilder};
use crate::series::{normal_from_orientation, Series};

/// Orientation unit length and orthogonality tolerance (same as the catalog).
pub const ORIENTATION_TOLERANCE: f64 = 1e-4;
/// Pixel spacing compatibility between frames in millimetres.
pub const PIXEL_SPACING_TOLERANCE_MM: f64 = 1e-4;
/// Duplicate/lateral position tolerance in millimetres.
pub const POSITION_TOLERANCE_MM: f64 = 1e-3;
/// Slice step uniformity: absolute + relative tolerance against the mean step.
pub const SLICE_STEP_REL_TOLERANCE: f64 = 1e-3;
pub const SLICE_STEP_ABS_TOLERANCE_MM: f64 = 1e-4;
/// Grid axes within this angle of patient axes count as axis-aligned; beyond
/// it the sections are reported as oblique (oriented along the series).
pub const GRID_ALIGNMENT_TOLERANCE_DEG: f64 = 0.1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MprError {
    TooFewFrames,
    NonFinite,
    IncompatibleGeometry,
    AmbiguousOrientation,
    DuplicatePosition,
    WrongOrder,
    LateralShift,
    IrregularStep,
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
            Self::WrongOrder => "Нарушен порядок срезов вдоль нормали.",
            Self::LateralShift => "Срезы смещены вбок относительно общей оси серии.",
            Self::IrregularStep => "Неравномерный шаг или разрыв между срезами.",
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

fn norm(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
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
    let x = [orientation[0], orientation[1], orientation[2]];
    let y = [orientation[3], orientation[4], orientation[5]];
    let normal = normal_from_orientation(orientation)?;
    Some((x, y, normal))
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
    /// Validate a series in N04 order and derive its single grid geometry.
    /// Never repairs bad data: unsuitable geometry returns a short reason.
    pub fn from_series(series: &Series) -> Result<Self, MprError> {
        let frames = &series.frames;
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
        let (axis_x, axis_y, axis_z) =
            orientation_vectors(first.orientation).ok_or(MprError::AmbiguousOrientation)?;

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
                || (frame.pixel_spacing[0] - first.pixel_spacing[0]).abs()
                    > PIXEL_SPACING_TOLERANCE_MM
                || (frame.pixel_spacing[1] - first.pixel_spacing[1]).abs()
                    > PIXEL_SPACING_TOLERANCE_MM
            {
                return Err(MprError::IncompatibleGeometry);
            }
            if frame
                .orientation
                .iter()
                .zip(first.orientation.iter())
                .any(|(a, b)| (a - b).abs() > ORIENTATION_TOLERANCE)
            {
                return Err(MprError::IncompatibleGeometry);
            }
            orientation_vectors(frame.orientation).ok_or(MprError::AmbiguousOrientation)?;
        }

        let mut projections = Vec::with_capacity(frames.len());
        for frame in frames {
            let projection = dot(frame.position, axis_z);
            if !projection.is_finite() {
                return Err(MprError::NonFinite);
            }
            projections.push(projection);
        }
        let mut deltas = Vec::with_capacity(frames.len() - 1);
        for index in 1..frames.len() {
            let delta_projection = projections[index] - projections[index - 1];
            let delta_position = sub(frames[index].position, frames[index - 1].position);
            if !delta_projection.is_finite() || !finite3(delta_position) {
                return Err(MprError::NonFinite);
            }
            let distance = norm(delta_position);
            if !distance.is_finite() {
                return Err(MprError::NonFinite);
            }
            if delta_projection.abs() <= POSITION_TOLERANCE_MM {
                if distance <= POSITION_TOLERANCE_MM {
                    return Err(MprError::DuplicatePosition);
                }
                return Err(MprError::LateralShift);
            }
            if delta_projection < 0.0 {
                return Err(MprError::WrongOrder);
            }
            let axial = [
                axis_z[0] * delta_projection,
                axis_z[1] * delta_projection,
                axis_z[2] * delta_projection,
            ];
            let residual = norm(sub(delta_position, axial));
            if !residual.is_finite() {
                return Err(MprError::NonFinite);
            }
            if residual > POSITION_TOLERANCE_MM {
                return Err(MprError::LateralShift);
            }
            deltas.push(delta_projection);
        }
        let slices = frames.len();
        let slice_spacing = (projections[slices - 1] - projections[0]) / (slices - 1) as f64;
        if !slice_spacing.is_finite() || !(slice_spacing > 0.0) {
            return Err(MprError::IncompatibleGeometry);
        }
        let step_tolerance = SLICE_STEP_ABS_TOLERANCE_MM + SLICE_STEP_REL_TOLERANCE * slice_spacing;
        if deltas
            .iter()
            .any(|delta| (delta - slice_spacing).abs() > step_tolerance)
        {
            return Err(MprError::IrregularStep);
        }

        let spacing_mm = [
            first.pixel_spacing[1],
            first.pixel_spacing[0],
            slice_spacing,
        ];
        let dimensions = [first.columns, first.rows, slices];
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

/// One source volume plus its validated geometry. Source slices are stored
/// independently in the smallest exact `i16`/`f32`/`f64` representation;
/// access restores the original `f64` bits and all plane samples are exact
/// integer voxels.
#[derive(Clone, Debug, PartialEq)]
pub struct MprVolume {
    pub geometry: VolumeGeometry,
    hu: HuStore,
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
        Some(Self { geometry, hu })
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
        self.geometry.plane_dimension(kind)
    }

    pub fn plane_geometry(&self, kind: PlaneKind, index: usize) -> Option<PlaneGeometry> {
        self.geometry.plane_geometry(kind, index)
    }

    pub fn plane_pixel_voxel(
        &self,
        kind: PlaneKind,
        index: usize,
        column: usize,
        row: usize,
    ) -> Option<[usize; 3]> {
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
            for _ in 0..5 {
                let started = std::time::Instant::now();
                let pixels = volume.plane_pixels(kind, index).unwrap();
                times.push(started.elapsed().as_micros());
                assert_eq!(pixels.len(), plane.columns * plane.rows);
            }
            let mut sorted = times.clone();
            sorted.sort_unstable();
            let median = sorted[sorted.len() / 2];
            let p95 = sorted[(sorted.len() * 95 / 100).min(sorted.len() - 1)];
            println!(
                "N11B_LARGE kind={kind:?} index={index} pixels={} samples_us={times:?} median_us={median} p95_us={p95}",
                plane.columns * plane.rows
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
            for _ in 0..5 {
                let started = std::time::Instant::now();
                let pixels = volume.plane_pixels(kind, index).unwrap();
                times.push(started.elapsed().as_micros());
                assert_eq!(pixels.len(), plane.columns * plane.rows);
            }
            let mut sorted = times.clone();
            sorted.sort_unstable();
            let median = sorted[sorted.len() / 2];
            let p95 = sorted[(sorted.len() * 95 / 100).min(sorted.len() - 1)];
            println!(
                "N11E_LARGE kind={kind:?} index={index} pixels={} samples_us={times:?} median_us={median} p95_us={p95}",
                plane.columns * plane.rows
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
}
