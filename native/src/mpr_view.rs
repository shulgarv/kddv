//! Pure MPR projection state, common patient point and navigation, without
//! egui or rendering. One patient point is shared by all projections; changing
//! the active projection or scrolling never starts a new decode.

use std::sync::Arc;

use crate::mpr::{MprVolume, PlaneGeometry, PlaneKind};
use crate::mpr_load::MprSeriesKey;
use crate::series::FrameRef;

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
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

/// One MPR session: one volume, one common patient point and one active
/// projection. The point is derived from a voxel centre so orthogonal planes
/// intersect at whole integer indices without interpolation.
#[derive(Clone, Debug, PartialEq)]
pub struct MprView {
    pub key: MprSeriesKey,
    pub volume: Arc<MprVolume>,
    point_patient: [f64; 3],
    active: MprProjection,
}

impl MprView {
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
        Self {
            key,
            volume,
            point_patient,
            active: MprProjection::Axial,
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

    pub fn active_projection(&self) -> MprProjection {
        self.active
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

    pub fn active_plane_geometry(&self) -> Option<PlaneGeometry> {
        self.plane_geometry(self.active)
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
        let interpolated = self
            .volume
            .plane_geometry(projection.kind(), index)
            .is_some_and(|geometry| geometry.interpolated);
        let base = format!(
            "{} {}/{}",
            projection.name(),
            index + 1,
            self.plane_dimension(projection)
        );
        if interpolated {
            format!("{base} · интерп.")
        } else {
            base
        }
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
        let positions: Vec<[f64; 3]> = (0..dimensions[2])
            .map(|z| {
                [
                    normal[0] * z as f64,
                    normal[1] * z as f64,
                    normal[2] * z as f64,
                ]
            })
            .collect();
        let geometry = VolumeGeometry {
            origin: [0.0, 0.0, 0.0],
            axis_x: [orientation[0], orientation[1], orientation[2]],
            axis_y: [orientation[3], orientation[4], orientation[5]],
            axis_z: normal,
            spacing_mm: [0.6, 0.8, 1.25],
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
}
