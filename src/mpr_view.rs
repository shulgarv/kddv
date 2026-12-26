//! Pure MPR projection state, common patient point and navigation, without
//! egui or rendering. One patient point is shared by all projections; changing
//! the active projection or scrolling never starts a new decode.

use std::sync::Arc;

use crate::cancel::CancelFlag;
use crate::frame::Image;
use crate::mpr::{MprVolume, PlaneGeometry, PlaneKind, SampleError};
use crate::mpr_load::MprSeriesKey;
use crate::mpr_orientation::{MovementRanges, MprOrientation, ObliquePlane, PixelLine, PlaneAxes};
use crate::mpr_slab::{SlabError, SlabProjection, SlabSpec, MAX_SLAB_THICKNESS_MM};
use crate::series::FrameRef;

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale3(a: [f64; 3], factor: f64) -> [f64; 3] {
    [a[0] * factor, a[1] * factor, a[2] * factor]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MprProjection {
    Axial,
    Sagittal,
    Coronal,
}

impl MprProjection {
    pub const ALL: [Self; 3] = [Self::Axial, Self::Sagittal, Self::Coronal];

    pub fn kind(self) -> PlaneKind {
        match self {
            Self::Axial => PlaneKind::Axial,
            Self::Sagittal => PlaneKind::Sagittal,
            Self::Coronal => PlaneKind::Coronal,
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Axial => 0,
            Self::Sagittal => 1,
            Self::Coronal => 2,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Axial => "Аксиал",
            Self::Sagittal => "Сагиттал",
            Self::Coronal => "Коронал",
        }
    }
}

impl From<PlaneKind> for MprProjection {
    fn from(kind: PlaneKind) -> Self {
        match kind {
            PlaneKind::Axial => Self::Axial,
            PlaneKind::Sagittal => Self::Sagittal,
            PlaneKind::Coronal => Self::Coronal,
        }
    }
}

impl From<MprProjection> for PlaneKind {
    fn from(projection: MprProjection) -> Self {
        projection.kind()
    }
}

/// Panel layout inside the MPR viewport. `M` toggles between them without
/// changing the common point, active projection or per-projection cameras.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MprLayout {
    Single,
    Triptych,
}

impl MprLayout {
    pub fn toggle(self) -> Self {
        match self {
            Self::Single => Self::Triptych,
            Self::Triptych => Self::Single,
        }
    }

    pub fn is_triptych(self) -> bool {
        self == Self::Triptych
    }
}

/// Neighbouring active panel for `H` (-1) / `L` (+1) in column order.
/// Boundaries stop instead of wrapping.
pub fn adjacent_projection(projection: MprProjection, delta: i32) -> Option<MprProjection> {
    if delta == 0 {
        return None;
    }
    let index = projection.index() as i32 + delta;
    if !(0..3).contains(&index) || index as usize == projection.index() {
        return None;
    }
    Some(MprProjection::ALL[index as usize])
}

/// Projection cycling order for `Tab`: axial -> sagittal -> coronal -> axial.
pub fn next_projection(projection: MprProjection) -> MprProjection {
    match projection {
        MprProjection::Axial => MprProjection::Sagittal,
        MprProjection::Sagittal => MprProjection::Coronal,
        MprProjection::Coronal => MprProjection::Axial,
    }
}

pub fn previous_projection(projection: MprProjection) -> MprProjection {
    match projection {
        MprProjection::Axial => MprProjection::Coronal,
        MprProjection::Sagittal => MprProjection::Axial,
        MprProjection::Coronal => MprProjection::Sagittal,
    }
}

/// One selection of the single-MPR thick-slab mode. The ordinary plane path
/// stays the default; thickness is kept separately from the mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MprSlabMode {
    Normal,
    Average,
    Mip,
}

impl MprSlabMode {
    pub const ALL: [Self; 3] = [Self::Normal, Self::Average, Self::Mip];

    pub fn title(self) -> &'static str {
        match self {
            Self::Normal => "Обычный срез",
            Self::Average => "Среднее",
            Self::Mip => "MIP",
        }
    }

    pub fn ray_value_name(self) -> &'static str {
        match self {
            Self::Normal => "значение исходного среза",
            Self::Average => "среднее по лучу",
            Self::Mip => "максимум по лучу",
        }
    }

    pub fn projection(self) -> Option<SlabProjection> {
        match self {
            Self::Normal => None,
            Self::Average => Some(SlabProjection::Average),
            Self::Mip => Some(SlabProjection::Mip),
        }
    }

    pub fn is_slab(self) -> bool {
        self.projection().is_some()
    }
}

/// Quick thickness presets offered by the single-MPR slab selector, in mm.
pub const SLAB_THICKNESS_PRESETS_MM: [f64; 7] = [3.0, 5.0, 10.0, 20.0, 30.0, 50.0, 100.0];
/// Default thickness kept separately from the mode.
pub const DEFAULT_SLAB_THICKNESS_MM: f64 = 10.0;
/// Exact adjustment step in the slab menu and mouse buttons, in mm.
pub const SLAB_THICKNESS_EXACT_STEP_MM: f64 = 0.5;

/// Format a thickness for the visible result label without trailing zeros.
pub fn slab_thickness_label(thickness_mm: f64) -> String {
    let rounded = (thickness_mm * 1000.0).round() / 1000.0;
    if !rounded.is_finite() {
        return "— мм".to_string();
    }
    if (rounded - rounded.round()).abs() < 1e-9 {
        format!("{} мм", rounded.round() as i64)
    } else {
        let mut text = format!("{rounded:.3}");
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
        format!("{text} мм")
    }
}

/// Visible result suffix, for example `MIP · 10 мм` or `Среднее · 7.5 мм`.
pub fn slab_spec_label(spec: SlabSpec) -> String {
    let mode = match spec.projection {
        SlabProjection::Average => "Среднее",
        SlabProjection::Mip => "MIP",
    };
    format!("{mode} · {}", slab_thickness_label(spec.thickness_mm))
}

/// Next/previous quick preset strictly above/below `current`. Unknown custom
/// values move to the nearest preset in that direction; boundaries clamp.
pub fn stepped_slab_thickness_preset(current: f64, direction: i32) -> f64 {
    if direction > 0 {
        for preset in SLAB_THICKNESS_PRESETS_MM {
            if preset > current + 1e-9 {
                return preset;
            }
        }
        SLAB_THICKNESS_PRESETS_MM[SLAB_THICKNESS_PRESETS_MM.len() - 1]
    } else if direction < 0 {
        for preset in SLAB_THICKNESS_PRESETS_MM.iter().rev() {
            if *preset < current - 1e-9 {
                return *preset;
            }
        }
        SLAB_THICKNESS_PRESETS_MM[0]
    } else {
        current
    }
}

/// Exact thickness adjusted by whole 0.5 mm steps, clamped to the supported
/// positive range up to 100 mm inclusive.
pub fn adjusted_slab_thickness(current: f64, direction: i32, steps: u32) -> f64 {
    if direction == 0 || steps == 0 || !current.is_finite() {
        return current;
    }
    let delta = f64::from(direction) * f64::from(steps) * SLAB_THICKNESS_EXACT_STEP_MM;
    let next = ((current + delta) * 1000.0).round() / 1000.0;
    let minimum = current
        .min(SLAB_THICKNESS_EXACT_STEP_MM)
        .max(f64::MIN_POSITIVE);
    next.clamp(minimum, MAX_SLAB_THICKNESS_MM)
}

/// One MPR session: one volume, one common patient point and one active
/// projection. The point is derived from a voxel centre so orthogonal planes
/// intersect at whole integer indices without interpolation.
#[derive(Clone, Debug, PartialEq)]
pub struct MprView {
    pub key: MprSeriesKey,
    pub volume: Arc<MprVolume>,
    point_patient: [f64; 3],
    active: MprProjection,
    orientation: Option<MprOrientation>,
    slab_mode: MprSlabMode,
    slab_thickness_mm: f64,
}

impl MprView {
    /// Compare display state without walking the HU buffers on every flush.
    /// A separately loaded volume is a replacement even if its voxels match.
    pub fn same_display_state(&self, other: &Self) -> bool {
        self.key == other.key
            && Arc::ptr_eq(&self.volume, &other.volume)
            && self.point_patient == other.point_patient
            && self.active == other.active
            && self.orientation == other.orientation
            && self.slab_spec() == other.slab_spec()
    }

    /// Create from the nearest voxel to the chosen source position. The
    /// point is clamped to the volume and stored in patient coordinates.
    pub fn from_voxel(volume: Arc<MprVolume>, key: MprSeriesKey, voxel: [usize; 3]) -> Self {
        let mut clamped = [0usize; 3];
        for axis in 0..3 {
            let limit = volume.geometry.dimensions[axis].saturating_sub(1);
            clamped[axis] = voxel[axis].min(limit);
        }
        let point_patient = if let Some(sampled) = volume.sampled_geometry() {
            sampled
                .stack()
                .frames
                .get(clamped[2])
                .and_then(|frame| frame.pixel_to_patient(clamped[0] as f64, clamped[1] as f64))
                .unwrap_or(sampled.stack().origin)
        } else {
            volume.geometry.voxel_to_patient([
                clamped[0] as f64,
                clamped[1] as f64,
                clamped[2] as f64,
            ])
        };
        let orientation = MprOrientation::from_volume(&volume);
        Self {
            key,
            volume,
            point_patient,
            active: MprProjection::Axial,
            orientation,
            slab_mode: MprSlabMode::Normal,
            slab_thickness_mm: DEFAULT_SLAB_THICKNESS_MM,
        }
    }

    /// First entry from the shown source slice and the visible image centre
    /// in pixel-centre coordinates: choose the nearest integer voxel.
    pub fn from_source_pixel(
        volume: Arc<MprVolume>,
        key: MprSeriesKey,
        source_slice: usize,
        center_pixel: [f64; 2],
    ) -> Self {
        let columns = volume.geometry.dimensions[0];
        let rows = volume.geometry.dimensions[1];
        let slices = volume.geometry.dimensions[2];
        let x = if center_pixel[0].is_finite() {
            center_pixel[0].round().clamp(0.0, (columns - 1) as f64) as usize
        } else {
            columns / 2
        };
        let y = if center_pixel[1].is_finite() {
            center_pixel[1].round().clamp(0.0, (rows - 1) as f64) as usize
        } else {
            rows / 2
        };
        let z = source_slice.min(slices - 1);
        Self::from_voxel(volume, key, [x, y, z])
    }

    /// Build a view at an exact physical patient target through a corrected
    /// Axial/Sagittal/Coronal frame triad. The target is never clamped or
    /// rounded; a target outside source coverage stays exact and is reported
    /// later by coverage-aware sampling as an explicit empty state.
    pub fn from_patient_target(
        volume: Arc<MprVolume>,
        key: MprSeriesKey,
        point_patient: [f64; 3],
        active_projection: MprProjection,
        frames: Option<[PlaneAxes; 3]>,
    ) -> Option<Self> {
        if !point_patient.iter().all(|value| value.is_finite()) {
            return None;
        }
        let orientation = match frames {
            Some(frames) => MprOrientation::from_frames(&volume, frames)?,
            None => MprOrientation::from_volume(&volume)?,
        };
        Some(Self {
            key,
            volume,
            point_patient,
            active: active_projection,
            orientation: Some(orientation),
            slab_mode: MprSlabMode::Normal,
            slab_thickness_mm: DEFAULT_SLAB_THICKNESS_MM,
        })
    }

    pub fn active_projection(&self) -> MprProjection {
        self.active
    }

    pub fn slab_mode(&self) -> MprSlabMode {
        self.slab_mode
    }

    pub fn slab_thickness_mm(&self) -> f64 {
        self.slab_thickness_mm
    }

    /// Requested slab calculation; `None` means the unchanged ordinary path.
    pub fn slab_spec(&self) -> Option<SlabSpec> {
        self.slab_mode.projection().map(|projection| SlabSpec {
            projection,
            thickness_mm: self.slab_thickness_mm,
        })
    }

    /// Change only the slab mode; the common point, cameras, W/C and the
    /// navigation step stay untouched.
    pub fn set_slab_mode(&mut self, mode: MprSlabMode) -> bool {
        if self.slab_mode == mode {
            return false;
        }
        self.slab_mode = mode;
        true
    }

    /// Store a separate thickness used by Average/MIP. Ordinary mode keeps it
    /// for the next slab selection without changing the ordinary plane path.
    pub fn set_slab_thickness_mm(&mut self, thickness_mm: f64) -> Result<bool, SlabError> {
        if !thickness_mm.is_finite() || !(thickness_mm > 0.0) {
            return Err(SlabError::InvalidThickness);
        }
        if thickness_mm > MAX_SLAB_THICKNESS_MM {
            return Err(SlabError::ThicknessTooLarge);
        }
        if self.slab_thickness_mm == thickness_mm {
            return Ok(false);
        }
        self.slab_thickness_mm = thickness_mm;
        Ok(true)
    }

    pub fn step_slab_thickness_preset(&mut self, direction: i32) -> bool {
        let next = stepped_slab_thickness_preset(self.slab_thickness_mm, direction);
        if next == self.slab_thickness_mm {
            return false;
        }
        self.slab_thickness_mm = next;
        true
    }

    pub fn set_active_projection(&mut self, projection: MprProjection) {
        self.active = projection;
    }

    pub fn cycle_projection(&mut self) {
        self.active = next_projection(self.active);
    }

    pub fn point_patient(&self) -> [f64; 3] {
        self.point_patient
    }

    pub fn point_voxel_continuous(&self) -> [f64; 3] {
        if let Some(sampled) = self.volume.sampled_geometry() {
            let slice = sampled
                .stack()
                .nearest_frame_index_for_patient(self.point_patient)
                .unwrap_or(0);
            let pixel = sampled
                .stack()
                .frames
                .get(slice)
                .and_then(|frame| frame.patient_to_pixel(self.point_patient))
                .unwrap_or([0.0, 0.0]);
            return [pixel[0], pixel[1], slice as f64];
        }
        self.volume.geometry.patient_to_voxel(self.point_patient)
    }

    pub fn nearest_voxel(&self) -> [usize; 3] {
        if let Some(sampled) = self.volume.sampled_geometry() {
            let continuous = self.point_voxel_continuous();
            let frame = sampled.stack().frames.get(continuous[2] as usize);
            let columns = frame.map(|frame| frame.columns).unwrap_or(1);
            let rows = frame.map(|frame| frame.rows).unwrap_or(1);
            let column = if continuous[0].is_finite() {
                continuous[0].round().clamp(0.0, (columns - 1) as f64) as usize
            } else {
                0
            };
            let row = if continuous[1].is_finite() {
                continuous[1].round().clamp(0.0, (rows - 1) as f64) as usize
            } else {
                0
            };
            return [column, row, continuous[2] as usize];
        }
        self.volume
            .geometry
            .nearest_voxel_index(self.point_patient)
            .unwrap_or([0, 0, 0])
    }

    pub fn plane_index(&self, projection: MprProjection) -> usize {
        if let Some(sampled) = self.volume.sampled_geometry() {
            return sampled
                .plane_index_for_patient(projection.kind(), self.point_patient)
                .unwrap_or(0);
        }
        let voxel = self.nearest_voxel();
        self.volume
            .geometry
            .plane_index_for_voxel(projection.kind(), voxel)
            .unwrap_or(0)
    }

    pub fn active_plane_index(&self) -> usize {
        self.plane_index(self.active)
    }

    pub fn plane_dimension(&self, projection: MprProjection) -> usize {
        self.volume.plane_dimension(projection.kind())
    }

    pub fn plane_geometry(&self, projection: MprProjection) -> Option<PlaneGeometry> {
        self.volume
            .plane_geometry(projection.kind(), self.plane_index(projection))
    }

    /// Move the common point to a sampled reconstruction/source plane along
    /// its fixed reference coordinate while keeping the other two physical
    /// coordinates unchanged. No roundtrip through reconstruction row indices.
    fn move_sampled_to_plane(&mut self, target: usize) -> bool {
        let Some(sampled) = self.volume.sampled_geometry() else {
            return false;
        };
        let kind = self.active.kind();
        let Some(fixed_axis) = sampled.fixed_reference_axis(kind) else {
            return false;
        };
        let Some(coordinate) = sampled.plane_fixed_coordinate(kind, target) else {
            return false;
        };
        let Some(mut reference) = sampled.patient_to_reference(self.point_patient) else {
            return false;
        };
        reference[fixed_axis] = coordinate;
        let Some(point) = sampled.reference_to_patient(reference) else {
            return false;
        };
        if point == self.point_patient {
            return false;
        }
        self.point_patient = point;
        true
    }

    /// Move the common point along the normal of the active plane by whole
    /// voxels (regular N10 grid) or whole physical planes (sampled stacks),
    /// keeping the other coordinates. Returns true only if the shown plane and
    /// point changed.
    pub fn scroll_active(&mut self, delta: i32, steps: u32) -> bool {
        if delta == 0 || steps == 0 {
            return false;
        }
        if self.is_oblique() {
            let Some(orientation) = self.orientation.as_ref() else {
                return false;
            };
            let normal = orientation.frame(self.active.kind()).normal;
            let Some(step) = MprOrientation::physical_step(&self.volume, normal) else {
                return false;
            };
            let distance = f64::from(delta) * f64::from(steps) * step;
            return self.shift_active_axis(2, distance);
        }
        if self.volume.is_sampled() {
            let current = self.plane_index(self.active);
            let dimension = self.plane_dimension(self.active);
            if dimension == 0 {
                return false;
            }
            let requested = current as i64 + i64::from(delta) * i64::from(steps);
            let clamped = requested.clamp(0, (dimension - 1) as i64) as usize;
            if clamped == current {
                return false;
            }
            return self.move_sampled_to_plane(clamped);
        }
        let axis = self.volume.geometry.plane_fixed_axis(self.active.kind());
        let mut voxel = self.nearest_voxel();
        let limit = self.volume.geometry.dimensions[axis].saturating_sub(1) as i64;
        let requested = voxel[axis] as i64 + i64::from(delta) * i64::from(steps);
        let clamped = requested.clamp(0, limit);
        if clamped == voxel[axis] as i64 {
            return false;
        }
        voxel[axis] = clamped as usize;
        self.point_patient = self.volume.geometry.voxel_to_patient([
            voxel[0] as f64,
            voxel[1] as f64,
            voxel[2] as f64,
        ]);
        true
    }

    /// Jump to the first/last plane of the active projection along its normal,
    /// preserving the other physical/voxel coordinates.
    pub fn jump_active_boundary(&mut self, last: bool) -> bool {
        if self.is_oblique() {
            let Some(orientation) = self.orientation.as_ref() else {
                return false;
            };
            let normal = orientation.frame(self.active.kind()).normal;
            let Some((lower, upper)) =
                MprOrientation::movement_range(&self.volume, self.point_patient, normal)
            else {
                return false;
            };
            let distance = if last { upper } else { lower };
            if distance.abs() <= 1e-12 {
                return false;
            }
            let moved = [
                self.point_patient[0] + normal[0] * distance,
                self.point_patient[1] + normal[1] * distance,
                self.point_patient[2] + normal[2] * distance,
            ];
            if !moved.iter().all(|value| value.is_finite()) || moved == self.point_patient {
                return false;
            }
            self.point_patient = moved;
            return true;
        }
        if self.volume.is_sampled() {
            let current = self.plane_index(self.active);
            let dimension = self.plane_dimension(self.active);
            if dimension == 0 {
                return false;
            }
            let target = if last { dimension - 1 } else { 0 };
            if current == target {
                return false;
            }
            return self.move_sampled_to_plane(target);
        }
        let axis = self.volume.geometry.plane_fixed_axis(self.active.kind());
        let mut voxel = self.nearest_voxel();
        let target = if last {
            self.volume.geometry.dimensions[axis].saturating_sub(1)
        } else {
            0
        };
        if voxel[axis] == target {
            return false;
        }
        voxel[axis] = target;
        self.point_patient = self.volume.geometry.voxel_to_patient([
            voxel[0] as f64,
            voxel[1] as f64,
            voxel[2] as f64,
        ]);
        true
    }

    /// Continuous pixel coordinates of the common point on a projection,
    /// clipped nowhere: callers decide whether it is inside the visible image.
    pub fn plane_pixel_for_point(&self, projection: MprProjection) -> Option<[f64; 2]> {
        let plane = self.plane_geometry(projection)?;
        Some(plane.patient_to_pixel(self.point_patient))
    }

    /// Move the common point by whole pixels in the active image plane:
    /// `column_delta` right/left, `row_delta` down/up in screen/image pixels.
    /// Bounds clamp on each image axis without wrapping; the active plane and
    /// the normal offset of the point are preserved.
    pub fn move_in_plane_pixels(&mut self, column_delta: i32, row_delta: i32) -> bool {
        if column_delta == 0 && row_delta == 0 {
            return false;
        }
        if self.is_oblique() {
            let mut changed = false;
            if column_delta != 0 {
                changed |= self.move_local_axis(0, column_delta);
            }
            if row_delta != 0 {
                changed |= self.move_local_axis(1, row_delta);
            }
            return changed;
        }
        if self.volume.is_sampled() {
            let Some(geometry) = self.plane_geometry(self.active) else {
                return false;
            };
            let pixel = geometry.patient_to_pixel(self.point_patient);
            if !pixel[0].is_finite() || !pixel[1].is_finite() {
                return false;
            }
            let max_column = geometry.columns.max(1).saturating_sub(1) as f64;
            let max_row = geometry.rows.max(1).saturating_sub(1) as f64;
            let target_column = (pixel[0] + f64::from(column_delta)).clamp(0.0, max_column);
            let target_row = (pixel[1] + f64::from(row_delta)).clamp(0.0, max_row);
            if target_column == pixel[0] && target_row == pixel[1] {
                return false;
            }
            let old = self.point_patient;
            let base = geometry.pixel_patient_position(target_column, target_row);
            let offset = dot3(sub3(old, geometry.position), geometry.normal);
            let point = [
                base[0] + geometry.normal[0] * offset,
                base[1] + geometry.normal[1] * offset,
                base[2] + geometry.normal[2] * offset,
            ];
            if !point.iter().all(|value| value.is_finite()) || point == old {
                return false;
            }
            self.point_patient = point;
            return true;
        }
        let (_, col_axis, col_sign, row_axis, row_sign) =
            self.volume.geometry.plane_voxel_axes(self.active.kind());
        let mut voxel = self.nearest_voxel();
        let mut delta = [0i64; 3];
        delta[col_axis] += i64::from(column_delta) * i64::from(col_sign);
        delta[row_axis] += i64::from(row_delta) * i64::from(row_sign);
        let mut changed = false;
        for axis in 0..3 {
            let limit = self.volume.geometry.dimensions[axis].saturating_sub(1) as i64;
            let requested = voxel[axis] as i64 + delta[axis];
            let clamped = requested.clamp(0, limit);
            if clamped != voxel[axis] as i64 {
                voxel[axis] = clamped as usize;
                changed = true;
            }
        }
        if changed {
            self.point_patient = self.volume.geometry.voxel_to_patient([
                voxel[0] as f64,
                voxel[1] as f64,
                voxel[2] as f64,
            ]);
        }
        changed
    }

    /// Move the common point by one voxel/step along a volume/reference axis
    /// (used for in-plane crosshair movement; bounds clamp without wrapping).
    pub fn move_voxel_axis(&mut self, axis: usize, delta: i32) -> bool {
        if axis >= 3 || delta == 0 {
            return false;
        }
        if let Some(sampled) = self.volume.sampled_geometry() {
            let Some((minimum, maximum)) = sampled.reference_axis_limits(axis) else {
                return false;
            };
            let Some(step) = sampled.reference_axis_step(axis) else {
                return false;
            };
            let Some(mut reference) = sampled.patient_to_reference(self.point_patient) else {
                return false;
            };
            let target = (reference[axis] + f64::from(delta) * step).clamp(minimum, maximum);
            if target == reference[axis] {
                return false;
            }
            reference[axis] = target;
            let Some(point) = sampled.reference_to_patient(reference) else {
                return false;
            };
            if point == self.point_patient {
                return false;
            }
            self.point_patient = point;
            return true;
        }
        let mut voxel = self.nearest_voxel();
        let limit = self.volume.geometry.dimensions[axis].saturating_sub(1) as i64;
        let requested = voxel[axis] as i64 + i64::from(delta);
        let clamped = requested.clamp(0, limit);
        if clamped == voxel[axis] as i64 {
            return false;
        }
        voxel[axis] = clamped as usize;
        self.point_patient = self.volume.geometry.voxel_to_patient([
            voxel[0] as f64,
            voxel[1] as f64,
            voxel[2] as f64,
        ]);
        true
    }

    /// Source frame whose actual IPP projection along the series normal is
    /// closest to the common point; ties choose the smaller index.
    pub fn source_frame_index(&self, frames: &[FrameRef]) -> Option<usize> {
        let index = self.volume.nearest_source_frame_index(self.point_patient)?;
        (index < frames.len()).then_some(index)
    }

    pub fn source_slice_label(&self, frames: &[FrameRef]) -> String {
        let total = frames.len();
        match self.source_frame_index(frames) {
            Some(index) => {
                let im = match frames.get(index).and_then(|frame| frame.instance_number) {
                    Some(number) => format!("Im {number}"),
                    None => "Im —".to_string(),
                };
                format!("Исх. срез {}/{} · {}", index + 1, total, im)
            }
            None => format!("Исх. срез — /{} · Im —", total),
        }
    }

    pub fn projection_label(&self, projection: MprProjection) -> String {
        let index = self.plane_index(projection);
        let mut label = format!(
            "{} {}/{}",
            projection.name(),
            index + 1,
            self.plane_dimension(projection)
        );
        match self.oblique_plane(projection) {
            Ok(plane) => {
                if plane.tilt_from_base_deg > 1e-6 {
                    label.push_str(&format!(" · косая {:.1}°", plane.tilt_from_base_deg));
                }
                if plane.interpolated {
                    label.push_str(" · интерп.");
                }
            }
            Err(_) => {
                let interpolated = self
                    .volume
                    .plane_geometry(projection.kind(), index)
                    .is_some_and(|geometry| geometry.interpolated);
                if interpolated {
                    label.push_str(" · интерп.");
                }
            }
        }
        label
    }

    pub fn active_projection_label(&self) -> String {
        self.projection_label(self.active)
    }

    /// Info prefix for the shown MPR projection: projection name/position and
    /// separately the source slice/Im at the common point.
    pub fn info_prefix(&self, frames: &[FrameRef]) -> String {
        format!(
            "{} · {}",
            self.active_projection_label(),
            self.source_slice_label(frames)
        )
    }

    /// Current orthonormal plane basis; `None` only if the volume geometry
    /// could not provide a valid series basis.
    pub fn orientation(&self) -> Option<&MprOrientation> {
        self.orientation.as_ref()
    }

    /// True after a non-zero rotation from the series basis.
    pub fn is_oblique(&self) -> bool {
        self.orientation
            .as_ref()
            .is_some_and(|orientation| !orientation.is_series_basis())
    }

    /// Rotate the two other planes around the active plane normal through the
    /// common point. A positive angle is clockwise on the active image; the
    /// active plane frame and image stay bit-exact.
    pub fn rotate_active(&mut self, angle_deg: f64) -> bool {
        let Some(orientation) = self.orientation.as_mut() else {
            return false;
        };
        orientation.rotate(self.active.kind(), angle_deg)
    }

    /// Restore the exact series basis and snap the common point along the
    /// active base normal to the nearest base plane (nearest actual source
    /// frame for axial; ties choose the smaller index), preserving the two
    /// in-plane physical coordinates.
    pub fn reset_orientation(&mut self) -> bool {
        let Some(orientation) = self.orientation.as_mut() else {
            return false;
        };
        let changed_orientation = orientation.reset();
        let snapped =
            orientation.snap_to_series_plane(&self.volume, self.point_patient, self.active.kind());
        let mut changed_point = false;
        if let Some((point, _)) = snapped {
            if point != self.point_patient {
                self.point_patient = point;
                changed_point = true;
            }
        }
        changed_orientation || changed_point
    }

    fn base_plane_matching_key(
        &self,
        key: &crate::mpr_orientation::PlaneGeometryKey,
        frame: &crate::mpr_orientation::PlaneAxes,
    ) -> Option<([f64; 3], [f64; 3])> {
        let kind = key.kind();
        let dimension = self.volume.plane_dimension(kind);
        if dimension == 0 {
            return None;
        }
        let position = key.position();
        let nearest = self
            .volume
            .plane_index_for_patient(kind, position)
            .unwrap_or(0)
            .min(dimension - 1);
        let mut candidates = [None; 5];
        candidates[0] = Some(nearest);
        for offset in 1..=2usize {
            if let Some(index) = nearest.checked_sub(offset) {
                candidates[offset * 2 - 1] = Some(index);
            }
            if nearest + offset < dimension {
                candidates[offset * 2] = Some(nearest + offset);
            }
        }
        let target_offset = dot3(frame.normal, position);
        for index in candidates.into_iter().flatten() {
            let Some(geometry) = self.volume.plane_geometry(kind, index) else {
                continue;
            };
            if geometry.columns != key.columns()
                || geometry.rows != key.rows()
                || (geometry.column_spacing_mm - key.column_spacing_mm()).abs() > 1e-4
                || (geometry.row_spacing_mm - key.row_spacing_mm()).abs() > 1e-4
                || geometry.interpolated != key.is_interpolated()
            {
                continue;
            }
            let Some(axes) = crate::mpr_orientation::PlaneAxes::from_geometry(&geometry) else {
                continue;
            };
            let close = |left: [f64; 3], right: [f64; 3]| {
                (0..3).all(|axis| (left[axis] - right[axis]).abs() <= 1e-4)
            };
            if !close(axes.column, frame.column) || !close(axes.row, frame.row) {
                continue;
            }
            let geometry_offset = dot3(axes.normal, geometry.position);
            if !geometry_offset.is_finite() || (geometry_offset - target_offset).abs() > 1e-3 {
                continue;
            }
            return Some((axes.normal, geometry.position));
        }
        None
    }

    /// Return to the physical plane identified by a saved measurement key.
    /// Direct base planes restore the exact series basis; sampled/oblique
    /// planes reuse the saved exact frames when available and otherwise
    /// reconstruct the triad from the saved plane frame. The common point
    /// keeps its in-plane position when that point stays in coverage,
    /// otherwise it moves to the centre of the saved plane grid.
    pub fn jump_to_plane_key(
        &mut self,
        key: crate::mpr_orientation::PlaneGeometryKey,
        exact: Option<([PlaneAxes; 3], [f64; 3])>,
    ) -> bool {
        let kind = key.kind();
        let exact = exact.and_then(|(frames, position)| {
            let orientation = MprOrientation::from_frames(&self.volume, frames)?;
            let frame = orientation.frame(kind);
            let offset = dot3(frame.normal, position);
            Some((orientation, frame, offset))
        });
        let frame = match &exact {
            Some((_, frame, _)) => *frame,
            None => match key.plane_frame() {
                Some(frame) => frame,
                None => return false,
            },
        };
        let projection: MprProjection = kind.into();
        let base_plane = if key.is_interpolated() || exact.is_some() {
            None
        } else {
            self.base_plane_matching_key(&key, &frame)
        };
        let (orientation, target_normal, target_offset) = if let Some((_, position)) = base_plane {
            let Some(orientation) = MprOrientation::from_volume(&self.volume) else {
                return false;
            };
            let normal = orientation.frame(kind).normal;
            (orientation, normal, dot3(normal, position))
        } else if let Some((orientation, frame, offset)) = exact {
            (orientation, frame.normal, offset)
        } else {
            let Some(orientation) = MprOrientation::from_plane_frame(&self.volume, kind, frame)
            else {
                return false;
            };
            let normal = orientation.frame(kind).normal;
            (orientation, normal, dot3(normal, key.position()))
        };
        let current = self.point_patient;
        let delta = target_offset - dot3(current, target_normal);
        let projected = add3(current, scale3(target_normal, delta));
        let keep_in_plane = delta.is_finite()
            && MprOrientation::movement_range(&self.volume, current, target_normal)
                .is_some_and(|(lower, upper)| delta >= lower - 1e-9 && delta <= upper + 1e-9);
        let new_point = if keep_in_plane {
            projected
        } else {
            let column_offset =
                (key.columns().saturating_sub(1) as f64 * 0.5) * key.column_spacing_mm();
            let row_offset = (key.rows().saturating_sub(1) as f64 * 0.5) * key.row_spacing_mm();
            let center = add3(
                key.position(),
                add3(
                    scale3(frame.column, column_offset),
                    scale3(frame.row, row_offset),
                ),
            );
            add3(
                center,
                scale3(target_normal, target_offset - dot3(center, target_normal)),
            )
        };
        if !new_point.iter().all(|value| value.is_finite()) {
            return false;
        }
        let changed = self.active != projection
            || self.orientation.as_ref() != Some(&orientation)
            || self.point_patient != new_point;
        if changed {
            self.active = projection;
            self.orientation = Some(orientation);
            self.point_patient = new_point;
        }
        changed
    }

    /// Physical plane through the common point for one projection, with
    /// direct/sampled path selection, coverage-aware dimensions and cache key.
    pub fn oblique_plane(&self, projection: MprProjection) -> Result<ObliquePlane, SampleError> {
        self.oblique_plane_for_kind(projection.kind())
    }

    pub fn oblique_plane_for_kind(&self, kind: PlaneKind) -> Result<ObliquePlane, SampleError> {
        let orientation = self.orientation.as_ref().ok_or(SampleError::Geometry)?;
        orientation.plane(&self.volume, self.point_patient, kind)
    }

    /// Build the image for a physical plane (direct path when grids coincide,
    /// N11h patient sampling with coverage mask otherwise).
    pub fn sample_oblique_plane(
        &self,
        plane: &ObliquePlane,
        cancel: &CancelFlag,
    ) -> Result<Image, SampleError> {
        plane.sample_image(&self.volume, cancel)
    }

    pub fn oblique_plane_image(
        &self,
        projection: MprProjection,
        cancel: &CancelFlag,
    ) -> Result<Image, SampleError> {
        let plane = self.oblique_plane(projection)?;
        self.sample_oblique_plane(&plane, cancel)
    }

    /// Physical intersections of the requested plane with the other two
    /// planes, in its continuous `[column, row]` pixel coordinates for drawing.
    pub fn intersection_pixel_lines(
        &self,
        projection: MprProjection,
    ) -> Option<[(MprProjection, PixelLine); 2]> {
        let orientation = self.orientation.as_ref()?;
        let plane = self.oblique_plane(projection).ok()?;
        let mut lines = Vec::with_capacity(2);
        for other in MprProjection::ALL {
            if other == projection {
                continue;
            }
            let direction = orientation.intersection_direction(projection.kind(), other.kind())?;
            let line = plane.pixel_line_from_direction(self.point_patient, direction)?;
            lines.push((other, line));
        }
        let first = *lines.first()?;
        let second = *lines.get(1)?;
        Some([first, second])
    }

    /// Physical displacement ranges from the current common point along the
    /// active plane's local column, row and normal axes.
    pub fn active_movement_ranges(&self) -> Option<MovementRanges> {
        let orientation = self.orientation.as_ref()?;
        orientation.local_movement_ranges(&self.volume, self.point_patient, self.active.kind())
    }

    /// Physical local step in millimetres for axis 0=column, 1=row, 2=normal.
    pub fn active_local_step(&self, axis: usize) -> Option<f64> {
        let orientation = self.orientation.as_ref()?;
        let frame = orientation.frame(self.active.kind());
        let direction = match axis {
            0 => frame.column,
            1 => frame.row,
            2 => frame.normal,
            _ => return None,
        };
        MprOrientation::physical_step(&self.volume, direction)
    }

    /// Move the common point in the active plane's local system by an exact
    /// physical distance in millimetres, clamped to the source coverage box.
    pub fn shift_active_axis(&mut self, axis: usize, distance_mm: f64) -> bool {
        let Some(orientation) = self.orientation.as_ref() else {
            return false;
        };
        let frame = orientation.frame(self.active.kind());
        let direction = match axis {
            0 => frame.column,
            1 => frame.row,
            2 => frame.normal,
            _ => return false,
        };
        let Some(moved) =
            MprOrientation::moved_point(&self.volume, self.point_patient, direction, distance_mm)
        else {
            return false;
        };
        self.point_patient = moved;
        true
    }

    /// Move the common point by whole local steps (axis 0=column, 1=row,
    /// 2=normal) in physical coordinates without rounding to a source voxel.
    pub fn move_local_axis(&mut self, axis: usize, delta: i32) -> bool {
        if delta == 0 {
            return false;
        }
        let Some(step) = self.active_local_step(axis) else {
            return false;
        };
        self.shift_active_axis(axis, f64::from(delta) * step)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mpr::VolumeGeometry;
    use crate::source::FrameSource;
    use std::path::PathBuf;

    fn geometry(dimensions: [usize; 3]) -> VolumeGeometry {
        VolumeGeometry {
            origin: [0.0, 0.0, 0.0],
            axis_x: [1.0, 0.0, 0.0],
            axis_y: [0.0, 1.0, 0.0],
            axis_z: [0.0, 0.0, 1.0],
            spacing_mm: [1.0, 1.0, 1.25],
            dimensions,
            source_orientation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            source_positions: (0..dimensions[2])
                .map(|z| [0.0, 0.0, z as f64 * 1.25])
                .collect(),
            oblique: false,
            tilt_deg: 0.0,
        }
    }

    fn volume(dimensions: [usize; 3]) -> Arc<MprVolume> {
        let geometry = geometry(dimensions);
        let [c, r, s] = dimensions;
        let mut hu = Vec::with_capacity(c * r * s);
        for z in 0..s {
            for y in 0..r {
                for x in 0..c {
                    hu.push(1000.0 * x as f64 + 10.0 * y as f64 + z as f64);
                }
            }
        }
        Arc::new(MprVolume::new(geometry, hu).unwrap())
    }

    #[test]
    fn display_state_uses_volume_identity_and_tracks_view_changes() {
        let key = MprSeriesKey {
            generation: 1,
            series: 0,
        };
        let view = MprView::from_voxel(volume([3; 3]), key, [1; 3]);
        assert!(view.same_display_state(&view.clone()));

        let mut replacement = view.clone();
        replacement.volume = volume([3; 3]);
        assert_eq!(view, replacement);
        assert!(!view.same_display_state(&replacement));

        let mut changed = view.clone();
        changed.key.generation += 1;
        assert!(!view.same_display_state(&changed));
        let mut changed = view.clone();
        changed.point_patient[0] += 1.0;
        assert!(!view.same_display_state(&changed));
        let mut changed = view.clone();
        changed.cycle_projection();
        assert!(!view.same_display_state(&changed));
        let mut changed = view.clone();
        assert!(changed.rotate_active(1.0));
        assert!(!view.same_display_state(&changed));
    }

    fn frames(count: usize, reverse_instance: bool) -> Vec<FrameRef> {
        (0..count)
            .map(|index| FrameRef {
                path: PathBuf::from(format!("f{index}.dcm")),
                source: FrameSource::File(PathBuf::from(format!("f{index}.dcm"))),
                sop_instance_uid: format!("sop.{index}"),
                instance_number: Some(if reverse_instance {
                    (count - index) as i64
                } else {
                    index as i64 + 1
                }),
                projection_mm: index as f64 * 1.25,
                position: [0.0, 0.0, index as f64 * 1.25],
                orientation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
                pixel_spacing: [1.0, 1.0],
                rows: 4,
                columns: 5,
            })
            .collect()
    }

    #[test]
    fn tab_cycle_orders_three_projections_and_preserves_point() {
        assert_eq!(
            next_projection(MprProjection::Axial),
            MprProjection::Sagittal
        );
        assert_eq!(
            next_projection(MprProjection::Sagittal),
            MprProjection::Coronal
        );
        assert_eq!(
            next_projection(MprProjection::Coronal),
            MprProjection::Axial
        );
        assert_eq!(
            previous_projection(MprProjection::Axial),
            MprProjection::Coronal
        );
        let key = MprSeriesKey {
            generation: 1,
            series: 2,
        };
        let mut view = MprView::from_voxel(volume([5, 4, 3]), key, [2, 1, 1]);
        let point = view.point_patient();
        for expected in [
            MprProjection::Sagittal,
            MprProjection::Coronal,
            MprProjection::Axial,
        ] {
            view.cycle_projection();
            assert_eq!(view.active_projection(), expected);
            assert_eq!(view.point_patient(), point);
            assert_eq!(view.nearest_voxel(), [2, 1, 1]);
        }
        assert_eq!(view.plane_index(MprProjection::Axial), 1);
        assert_eq!(view.plane_index(MprProjection::Sagittal), 2);
        assert_eq!(view.plane_index(MprProjection::Coronal), 1);
        assert_eq!(view.plane_dimension(MprProjection::Axial), 3);
        assert_eq!(view.plane_dimension(MprProjection::Sagittal), 5);
        assert_eq!(view.plane_dimension(MprProjection::Coronal), 4);
    }

    #[test]
    fn first_entry_uses_nearest_voxel_to_visible_center_on_shown_slice() {
        let key = MprSeriesKey {
            generation: 1,
            series: 0,
        };
        let view = MprView::from_source_pixel(volume([5, 4, 3]), key, 1, [2.4, 1.6]);
        assert_eq!(view.nearest_voxel(), [2, 2, 1]);
        assert_eq!(view.point_patient(), [2.0, 2.0, 1.25]);
        // Out-of-range centre and slice clamp; non-finite centre uses middle.
        let clamped = MprView::from_source_pixel(volume([5, 4, 3]), key, 99, [-10.0, 99.0]);
        assert_eq!(clamped.nearest_voxel(), [0, 3, 2]);
        let fallback = MprView::from_source_pixel(volume([5, 4, 3]), key, 0, [f64::NAN, f64::NAN]);
        assert_eq!(fallback.nearest_voxel(), [2, 2, 0]);
    }

    #[test]
    fn scrolling_each_projection_moves_only_its_normal_and_clamps() {
        let key = MprSeriesKey {
            generation: 1,
            series: 0,
        };
        let mut view = MprView::from_voxel(volume([5, 4, 3]), key, [2, 1, 1]);
        // Axial: z changes, x/y preserved.
        view.set_active_projection(MprProjection::Axial);
        assert!(view.scroll_active(1, 1));
        assert_eq!(view.nearest_voxel(), [2, 1, 2]);
        assert!(!view.scroll_active(1, 1));
        assert_eq!(view.nearest_voxel(), [2, 1, 2]);
        assert!(view.scroll_active(-1, 2));
        assert_eq!(view.nearest_voxel(), [2, 1, 0]);
        assert!(!view.scroll_active(-1, 1));
        // Sagittal: x changes, y/z preserved.
        view.set_active_projection(MprProjection::Sagittal);
        assert!(view.scroll_active(1, 1));
        assert_eq!(view.nearest_voxel(), [3, 1, 0]);
        assert!(view.scroll_active(-1, 5));
        assert_eq!(view.nearest_voxel(), [0, 1, 0]);
        // Coronal: y changes, x/z preserved.
        view.set_active_projection(MprProjection::Coronal);
        assert!(view.scroll_active(1, 5));
        assert_eq!(view.nearest_voxel(), [0, 3, 0]);
        assert!(!view.scroll_active(1, 1));
        // Boundary jumps preserve the other two coordinates.
        assert!(view.jump_active_boundary(false));
        assert_eq!(view.nearest_voxel(), [0, 0, 0]);
        assert!(view.jump_active_boundary(true));
        assert_eq!(view.nearest_voxel(), [0, 3, 0]);
        assert!(!view.jump_active_boundary(true));
    }

    #[test]
    fn info_prefix_shows_projection_position_and_source_im_both_orientations() {
        let key = MprSeriesKey {
            generation: 2,
            series: 0,
        };
        let superior_frames = frames(4, false);
        let mut view = MprView::from_voxel(volume([5, 4, 4]), key, [2, 1, 0]);
        assert_eq!(
            view.info_prefix(&superior_frames),
            "Аксиал 1/4 · Исх. срез 1/4 · Im 1"
        );
        view.set_active_projection(MprProjection::Sagittal);
        assert!(view
            .info_prefix(&superior_frames)
            .starts_with("Сагиттал 3/5 · Исх. срез 1/4 · Im 1"));
        view.set_active_projection(MprProjection::Coronal);
        assert!(view
            .info_prefix(&superior_frames)
            .starts_with("Коронал 2/4 · Исх. срез 1/4 · Im 1"));

        // Reversed instance numbers like mpr-inferior: frame 0 is Im 64, last Im 1.
        let inferior_frames = frames(64, true);
        let mut inferior = MprView::from_voxel(volume([64, 64, 64]), key, [0, 0, 0]);
        assert_eq!(
            inferior.info_prefix(&inferior_frames),
            "Аксиал 1/64 · Исх. срез 1/64 · Im 64"
        );
        assert!(inferior.jump_active_boundary(true));
        assert_eq!(
            inferior.info_prefix(&inferior_frames),
            "Аксиал 64/64 · Исх. срез 64/64 · Im 1"
        );
        // Missing Im shows a dash.
        let mut no_im = inferior_frames.clone();
        no_im[0].instance_number = None;
        let begin = MprView::from_voxel(volume([64, 64, 64]), key, [0, 0, 0]);
        assert!(begin.info_prefix(&no_im).ends_with("Исх. срез 1/64 · Im —"));
    }

    #[test]
    fn moving_in_plane_voxel_axes_clamps_without_wrapping() {
        let key = MprSeriesKey {
            generation: 1,
            series: 0,
        };
        let mut view = MprView::from_voxel(volume([3, 3, 3]), key, [1, 1, 1]);
        assert!(view.move_voxel_axis(0, -1));
        assert_eq!(view.nearest_voxel(), [0, 1, 1]);
        assert!(!view.move_voxel_axis(0, -1));
        assert!(view.move_voxel_axis(1, 1));
        assert_eq!(view.nearest_voxel(), [0, 2, 1]);
        assert!(view.move_voxel_axis(2, 1));
        assert_eq!(view.nearest_voxel(), [0, 2, 2]);
        assert!(!view.move_voxel_axis(3, 1));
    }
    #[test]
    fn layout_toggle_and_neighbour_selection_keep_order_and_clamp_edges() {
        assert_eq!(MprLayout::Single.toggle(), MprLayout::Triptych);
        assert_eq!(MprLayout::Triptych.toggle(), MprLayout::Single);
        assert!(!MprLayout::Single.is_triptych());
        assert!(MprLayout::Triptych.is_triptych());
        assert_eq!(
            adjacent_projection(MprProjection::Axial, 1),
            Some(MprProjection::Sagittal)
        );
        assert_eq!(
            adjacent_projection(MprProjection::Sagittal, 1),
            Some(MprProjection::Coronal)
        );
        assert_eq!(adjacent_projection(MprProjection::Coronal, 1), None);
        assert_eq!(adjacent_projection(MprProjection::Axial, -1), None);
        assert_eq!(
            adjacent_projection(MprProjection::Coronal, -1),
            Some(MprProjection::Sagittal)
        );
        assert_eq!(
            adjacent_projection(MprProjection::Sagittal, -1),
            Some(MprProjection::Axial)
        );
        assert_eq!(adjacent_projection(MprProjection::Sagittal, 0), None);
    }
    fn oriented_volume(dimensions: [usize; 3], orientation: [f64; 6]) -> Arc<MprVolume> {
        let normal = crate::series::normal_from_orientation(orientation).unwrap();
        let spacing_mm = [0.6, 0.8, 1.25];
        let positions: Vec<[f64; 3]> = (0..dimensions[2])
            .map(|z| {
                let z_mm = z as f64 * spacing_mm[2];
                [normal[0] * z_mm, normal[1] * z_mm, normal[2] * z_mm]
            })
            .collect();
        let geometry = VolumeGeometry {
            origin: [0.0, 0.0, 0.0],
            axis_x: [orientation[0], orientation[1], orientation[2]],
            axis_y: [orientation[3], orientation[4], orientation[5]],
            axis_z: normal,
            spacing_mm,
            dimensions,
            source_orientation: orientation,
            source_positions: positions,
            oblique: false,
            tilt_deg: 0.0,
        };
        let [c, r, s] = dimensions;
        let mut hu = Vec::with_capacity(c * r * s);
        for z in 0..s {
            for y in 0..r {
                for x in 0..c {
                    hu.push(1000.0 * x as f64 + 10.0 * y as f64 + z as f64 + 0.5);
                }
            }
        }
        Arc::new(MprVolume::new(geometry, hu).unwrap())
    }

    #[test]
    fn in_plane_shift_moves_exactly_one_image_pixel_on_both_normal_signs() {
        let key = MprSeriesKey {
            generation: 1,
            series: 0,
        };
        for orientation in [
            [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            [-1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            [0.0, 1.0, 0.0, 1.0, 0.0, 0.0],
        ] {
            let volume = oriented_volume([5, 6, 4], orientation);
            for projection in MprProjection::ALL {
                let mut view = MprView::from_voxel(Arc::clone(&volume), key, [2, 3, 2]);
                view.set_active_projection(projection);
                let start_voxel = view.nearest_voxel();
                for (dc, dr) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    let before_pixel = view.plane_pixel_for_point(projection).expect("pixel");
                    let before = view.nearest_voxel();
                    assert!(view.move_in_plane_pixels(dc, dr));
                    let after = view.nearest_voxel();
                    let after_pixel = view.plane_pixel_for_point(projection).expect("pixel");
                    if dc != 0 {
                        assert!((after_pixel[0] - before_pixel[0] - f64::from(dc)).abs() < 1e-9);
                        assert!((after_pixel[1] - before_pixel[1]).abs() < 1e-9);
                        assert_eq!(
                            after[projection_fixed(projection, &volume.geometry)],
                            before[projection_fixed(projection, &volume.geometry)]
                        );
                    } else {
                        assert!((after_pixel[1] - before_pixel[1] - f64::from(dr)).abs() < 1e-9);
                        assert!((after_pixel[0] - before_pixel[0]).abs() < 1e-9);
                    }
                    // Only the mapped voxel axis changes; the image pixel of
                    // the other axis is untouched.
                    let changed_axes: Vec<usize> = (0..3)
                        .filter(|axis| after[*axis] != before[*axis])
                        .collect();
                    assert_eq!(changed_axes.len(), 1, "{orientation:?} {projection:?}");
                    // Return to the original point for the next direction.
                    assert!(view.move_in_plane_pixels(-dc, -dr));
                    assert_eq!(view.nearest_voxel(), start_voxel);
                }
            }
        }
    }

    fn projection_fixed(projection: MprProjection, geometry: &VolumeGeometry) -> usize {
        geometry.plane_fixed_axis(projection.kind())
    }

    #[test]
    fn in_plane_movement_clamps_boundaries_without_wrapping() {
        let key = MprSeriesKey {
            generation: 1,
            series: 0,
        };
        let volume = oriented_volume([3, 3, 3], [1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        let mut view = MprView::from_voxel(volume, key, [1, 1, 1]);
        // Axial: right/left x, down/up y; z remains 1.
        assert!(view.move_in_plane_pixels(-1, 0));
        assert!(!view.move_in_plane_pixels(-1, 0));
        assert_eq!(view.nearest_voxel(), [0, 1, 1]);
        assert!(view.move_in_plane_pixels(1, 0));
        assert!(view.move_in_plane_pixels(1, 0));
        assert!(!view.move_in_plane_pixels(1, 0));
        assert_eq!(view.nearest_voxel(), [2, 1, 1]);
        assert!(view.move_in_plane_pixels(0, 1));
        assert!(!view.move_in_plane_pixels(0, 1));
        assert_eq!(view.nearest_voxel(), [2, 2, 1]);
        // Sagittal: right/left y, down/up z (reversed by row_sign).
        view.set_active_projection(MprProjection::Sagittal);
        let before = view.nearest_voxel();
        assert!(view.move_in_plane_pixels(0, 1));
        assert!(!view.move_in_plane_pixels(0, 1));
        let after = view.nearest_voxel();
        assert_eq!(after[0], before[0]);
        assert_eq!(after[1], before[1]);
        assert_eq!(after[2], 0);
    }

    fn sampled_view_fixture() -> (Arc<MprVolume>, Vec<FrameRef>) {
        use crate::hu_store::HuStoreBuilder;
        use crate::mpr::SampledGeometry;
        use crate::series::Series;
        use crate::slice_geometry::SliceStack;
        let depths = [0.0_f64, 1.0, 3.0, 5.0];
        let instances = [41_i64, 32, 23, 14];
        let frames: Vec<FrameRef> = depths
            .iter()
            .enumerate()
            .map(|(index, &depth)| FrameRef {
                path: PathBuf::from(format!("s{index}.dcm")),
                source: FrameSource::File(PathBuf::from(format!("s{index}.dcm"))),
                sop_instance_uid: format!("sop.s{index}"),
                instance_number: Some(instances[index]),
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
        let stack = SliceStack::from_series(&series).expect("sampled stack");
        let sampled = SampledGeometry::from_stack(stack).expect("sampled geometry");
        let mut builder = HuStoreBuilder::new([4, 3, 4]).expect("store");
        for frame_index in 0..4 {
            let mut values = Vec::with_capacity(12);
            for row in 0..3 {
                for column in 0..4 {
                    values.push(frame_index as f64 * 100.0 + row as f64 * 10.0 + column as f64);
                }
            }
            builder.push_frame(&values).expect("frame");
        }
        let volume = MprVolume::from_sampled_store(sampled, builder.finish()).expect("volume");
        (Arc::new(volume), frames)
    }

    #[test]
    fn n11i_sampled_navigation_preserves_patient_point_and_uses_actual_depth() {
        let (volume, frames) = sampled_view_fixture();
        let key = MprSeriesKey {
            generation: 1,
            series: 0,
        };
        let mut view = MprView::from_source_pixel(Arc::clone(&volume), key, 1, [1.4, 0.6]);
        let start = view.point_patient();
        assert!((start[0] - 1.0).abs() < 1e-12);
        assert!((start[1] - 1.0).abs() < 1e-12);
        assert!((start[2] - 1.0).abs() < 1e-12);
        assert_eq!(view.source_frame_index(&frames), Some(1));
        assert_eq!(view.source_slice_label(&frames), "Исх. срез 2/4 · Im 32");
        assert_eq!(view.projection_label(MprProjection::Axial), "Аксиал 2/4");

        // Cycling projections and returning never changes or rounds the point.
        for projection in [
            MprProjection::Sagittal,
            MprProjection::Coronal,
            MprProjection::Axial,
            MprProjection::Sagittal,
            MprProjection::Coronal,
            MprProjection::Axial,
        ] {
            view.cycle_projection();
            assert_eq!(view.active_projection(), projection);
            assert_eq!(view.point_patient(), start);
        }
        assert!(!view
            .projection_label(MprProjection::Axial)
            .contains("интерп"));
        for projection in [MprProjection::Sagittal, MprProjection::Coronal] {
            view.set_active_projection(projection);
            assert!(view.projection_label(projection).contains("· интерп."));
            assert!(view
                .info_prefix(&frames)
                .contains(&format!("{}", view.projection_label(projection))));
            assert_eq!(view.source_frame_index(&frames), Some(1));
        }

        // Axial scrolling selects adjacent real source frames by actual depth,
        // not by the mean reconstruction row index.
        view.set_active_projection(MprProjection::Axial);
        assert!(view.scroll_active(1, 1));
        assert_eq!(view.active_plane_index(), 2);
        let at_third = view.point_patient();
        assert!((at_third[0] - 1.0).abs() < 1e-12);
        assert!((at_third[1] - 1.0).abs() < 1e-12);
        assert!((at_third[2] - 3.0).abs() < 1e-12);
        assert_eq!(view.source_slice_label(&frames), "Исх. срез 3/4 · Im 23");
        assert!(view.scroll_active(-1, 2));
        assert_eq!(view.active_plane_index(), 0);
        assert!((view.point_patient()[2] - 0.0).abs() < 1e-12);
        assert_eq!(view.source_slice_label(&frames), "Исх. срез 1/4 · Im 41");
        assert!(view.jump_active_boundary(true));
        assert_eq!(view.active_plane_index(), 3);
        assert_eq!(view.source_slice_label(&frames), "Исх. срез 4/4 · Im 14");
        assert!(!view.jump_active_boundary(true));
        assert!(view.jump_active_boundary(false));
        assert_eq!(view.active_plane_index(), 0);

        // Sagittal/coronal planes move by physical reconstruction steps and
        // keep the other physical coordinates exactly.
        view.set_active_projection(MprProjection::Sagittal);
        let before = view.point_patient();
        let sagittal_index = view.active_plane_index();
        assert!(view.scroll_active(1, 1));
        assert_eq!(view.active_plane_index(), sagittal_index + 1);
        let after = view.point_patient();
        assert!((after[0] - before[0] - 1.0).abs() < 1e-12);
        assert_eq!(after[1], before[1]);
        assert_eq!(after[2], before[2]);

        view.set_active_projection(MprProjection::Coronal);
        let before = view.point_patient();
        let coronal_index = view.active_plane_index();
        assert!(view.scroll_active(1, 1));
        assert_eq!(view.active_plane_index(), coronal_index + 1);
        let after = view.point_patient();
        assert_eq!(after[0], before[0]);
        assert!((after[1] - before[1] - 1.0).abs() < 1e-12);
        assert_eq!(after[2], before[2]);

        // In-plane pixel movement changes one image step and clamps at edge.
        view.set_active_projection(MprProjection::Axial);
        let before = view.point_patient();
        assert!(view.move_in_plane_pixels(1, 0));
        let after = view.point_patient();
        assert!((after[0] - before[0] - 1.0).abs() < 1e-12);
        assert_eq!(after[1], before[1]);
        assert_eq!(after[2], before[2]);
        assert!(view.move_voxel_axis(0, -1));
        assert!(!view.move_voxel_axis(3, 1));
    }

    #[test]
    fn n11j_oblique_movement_keeps_active_plane_and_uses_physical_steps() {
        let key = MprSeriesKey {
            generation: 1,
            series: 0,
        };
        let volume = oriented_volume([5, 6, 4], [1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        let mut view = MprView::from_voxel(volume, key, [2, 3, 2]);
        assert!(!view.is_oblique());
        assert!(view.rotate_active(30.0));
        assert!(view.is_oblique());
        let active_before = view.oblique_plane(MprProjection::Axial).expect("plane");
        let point_before = view.point_patient();
        let step = view.active_local_step(0).expect("column step");
        assert!((step - 0.6).abs() < 1e-12);
        assert!(view.move_in_plane_pixels(1, 0));
        let point_after = view.point_patient();
        assert_ne!(point_after, point_before);
        let plane_after = view.oblique_plane(MprProjection::Axial).expect("plane");
        assert_eq!(plane_after.position, active_before.position);
        assert_eq!(plane_after.column_dir, active_before.column_dir);
        assert_eq!(plane_after.row_dir, active_before.row_dir);
        assert_eq!(plane_after.normal, active_before.normal);
        assert_eq!(plane_after.columns, active_before.columns);
        assert_eq!(plane_after.rows, active_before.rows);
        assert_eq!(
            plane_after.column_spacing_mm,
            active_before.column_spacing_mm
        );
        assert_eq!(plane_after.row_spacing_mm, active_before.row_spacing_mm);
        assert_eq!(plane_after.path, active_before.path);
        assert_ne!(plane_after.point_pixel, active_before.point_pixel);
        let delta = [
            point_after[0] - point_before[0],
            point_after[1] - point_before[1],
            point_after[2] - point_before[2],
        ];
        assert!((dot3(delta, active_before.column_dir) - step).abs() <= 1e-9);
        assert!(dot3(delta, active_before.row_dir).abs() <= 1e-9);
        assert!(dot3(delta, active_before.normal).abs() <= 1e-9);
        let lines = view
            .intersection_pixel_lines(MprProjection::Axial)
            .expect("lines");
        for (_, line) in lines {
            assert!((line.point[0] - plane_after.point_pixel[0]).abs() <= 1e-9);
            assert!((line.point[1] - plane_after.point_pixel[1]).abs() <= 1e-9);
        }
        let ranges = view.active_movement_ranges().expect("ranges");
        assert!(ranges.normal.0 <= 0.0 && ranges.normal.1 >= 0.0);
        let before_scroll = view.point_patient();
        let normal = active_before.normal;
        assert!(view.scroll_active(1, 1));
        let after_scroll = view.point_patient();
        let scroll = [
            after_scroll[0] - before_scroll[0],
            after_scroll[1] - before_scroll[1],
            after_scroll[2] - before_scroll[2],
        ];
        let normal_step = MprOrientation::physical_step(&view.volume, normal).expect("normal step");
        assert!((dot3(scroll, normal) - normal_step).abs() <= 1e-9);
        let scrolled_plane = view.oblique_plane(MprProjection::Axial).expect("scrolled");
        assert_ne!(scrolled_plane, active_before);
    }

    #[test]
    fn n11j_reset_snaps_between_frames_and_restores_direct_axial_bits() {
        let key = MprSeriesKey {
            generation: 1,
            series: 0,
        };
        let mut view = MprView::from_voxel(volume([5, 4, 3]), key, [2, 1, 1]);
        let before = view.point_patient();
        assert!((before[2] - 1.25).abs() <= 1e-12);
        assert!(view.rotate_active(25.0));
        assert!(view.shift_active_axis(2, 0.625));
        let between = view.point_patient();
        assert!((between[2] - 1.875).abs() <= 1e-12);
        assert!(view.reset_orientation());
        assert!(!view.is_oblique());
        let after = view.point_patient();
        assert!((after[0] - before[0]).abs() <= 1e-12);
        assert!((after[1] - before[1]).abs() <= 1e-12);
        assert!((after[2] - 1.25).abs() <= 1e-12);
        let plane = view.oblique_plane(MprProjection::Axial).expect("plane");
        assert!(matches!(
            plane.path,
            crate::mpr_orientation::PlanePath::SourceFrame(1)
        ));
        let cancel = CancelFlag::new();
        let image = view
            .oblique_plane_image(MprProjection::Axial, &cancel)
            .expect("image");
        let direct = view
            .volume
            .plane_pixels(PlaneKind::Axial, 1)
            .expect("direct");
        assert_eq!(image.hu().len(), direct.len());
        for (actual, expected) in image.hu().iter().zip(direct.iter()) {
            assert_eq!(actual.to_bits(), expected.to_bits());
        }
        assert!(!view.reset_orientation());
    }
}
