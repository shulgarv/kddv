//! Binary integration of the CPU MPR: projection cycling, per-projection
//! cameras, lazy plane textures and synchronization with the 2D session.
//! Pure geometry, loading and navigation live in the library modules.

use super::*;
use kddv_native::cancel::CancelFlag;
use kddv_native::mpr::PlaneKind;
use kddv_native::mpr_load::{BudgetStage, MprLoadError};
use kddv_native::mpr_orientation::{ObliquePlane, PlaneAxes, PlaneGeometryKey, PlanePath};
use kddv_native::mpr_slab::{SlabError, SlabProjection, SlabSpec};
use kddv_native::mpr_view::{
    adjacent_projection, adjusted_slab_thickness, slab_spec_label, MprLayout, MprSlabMode,
};
use kddv_native::pool::LatestPool;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct MprPending {
    pub(super) key: MprSeriesKey,
    pub(super) request_id: u64,
    pub(super) initial_projection: MprProjection,
    pub(super) initial_layout: MprLayout,
    /// Owner, layout and expansion returned by `V`/2D or a fallback.
    pub(super) origin: MprOrigin,
    /// Exact 2D source context for the slab entry; `None` for ordinary MPR.
    pub(super) slab_entry: Option<MprSourceEntry>,
}

/// Exact 2D view context captured before entering a thick-slab MPR.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct MprSourceEntry {
    pub(super) source_slice: usize,
    pub(super) center_pixel: [f64; 2],
    pub(super) center_patient: [f64; 3],
    pub(super) columns: usize,
    pub(super) rows: usize,
    pub(super) column_spacing_mm: f64,
    pub(super) row_spacing_mm: f64,
    pub(super) position: [f64; 3],
    pub(super) column_dir: [f64; 3],
    pub(super) row_dir: [f64; 3],
    pub(super) mode: MprSlabMode,
    pub(super) thickness_mm: f64,
    pub(super) camera: Camera,
    pub(super) points_per_mm: f64,
    pub(super) single_window: bool,
}

/// Grid context remembered while a single-series MPR temporarily owns the
/// viewer. For the 1×1 path `layout` stays `Single` and `expanded` false, so
/// the old single-window commands remain in effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MprOrigin {
    pub(super) place: PlaceId,
    pub(super) layout: Layout,
    pub(super) expanded: bool,
}

pub(super) struct MprPane {
    pub(super) projection: MprProjection,
    pub(super) index: usize,
    #[allow(dead_code)]
    pub(super) geometry: kddv_native::mpr::PlaneGeometry,
    /// Physical oblique/direct plane actually sampled for this pane. Legacy
    /// direct construction in tests may leave it empty.
    pub(super) plane: Option<ObliquePlane>,
    /// Quantized real geometry identity used instead of a bare plane index.
    pub(super) geometry_key: Option<PlaneGeometryKey>,
    /// Shown slab result identity; `None` for the unchanged ordinary plane.
    /// The visible label reads this result, never only the requested view.
    pub(super) slab: Option<SlabSpec>,
    pub(super) frame: FrameState,
    pub(super) texture: Option<egui::TextureHandle>,
    native: Option<NativeSlabTexture>,
    pub(super) texture_dirty: bool,
}

pub(super) struct MprSyncFailure {
    pub(super) message: String,
    pub(super) preserved: bool,
}

struct MprDisplayBackup {
    view: MprView,
    layout: MprLayout,
    plane_keys: [Option<PlaneGeometryKey>; 3],
    valid_state: bool,
    panes: [Option<Option<MprPane>>; 3],
}

/// Stable identity of a thick-slab calculation: shown projections with their
/// actual quantized geometry plus the projection kind and thickness. A late
/// answer with another key can never publish into the current view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MprSlabRequestKey {
    pub(super) visible: [Option<(MprProjection, PlaneGeometryKey)>; 3],
    pub(super) projection: SlabProjection,
    pub(super) thickness_bits: u64,
}

#[derive(Clone)]
pub(super) struct MprSlabPlaneRequest {
    pub(super) projection: MprProjection,
    pub(super) index: usize,
    pub(super) geometry: kddv_native::mpr::PlaneGeometry,
    pub(super) plane: ObliquePlane,
}

#[derive(Clone)]
pub(super) struct MprSlabRequest {
    pub(super) key: MprSlabRequestKey,
    pub(super) volume: Arc<kddv_native::mpr::MprVolume>,
    pub(super) slab: SlabSpec,
    pub(super) planes: Vec<MprSlabPlaneRequest>,
    pub(super) budget_bytes: usize,
    #[cfg(test)]
    pub(super) delay_ms: u64,
    #[cfg(test)]
    pub(super) fail: bool,
}

pub(super) struct MprSlabPlaneResponse {
    pub(super) projection: MprProjection,
    pub(super) index: usize,
    pub(super) geometry: kddv_native::mpr::PlaneGeometry,
    pub(super) plane: ObliquePlane,
    pub(super) image: frame::Image,
}

pub(super) struct MprSlabResponse {
    pub(super) key: MprSlabRequestKey,
    pub(super) slab: SlabSpec,
    pub(super) result: Result<Vec<MprSlabPlaneResponse>, SlabError>,
}

struct MprSlabPending {
    id: u64,
    key: MprSlabRequestKey,
    view: MprView,
    ahead: Option<MprView>,
}

impl MprSlabPending {
    fn follows(&self, view: &MprView, layout: MprLayout) -> bool {
        layout == MprLayout::Single
            && self
                .ahead
                .as_ref()
                .is_some_and(|next| next.same_display_state(view))
    }
}

/// Temporary thick-slab selector dialog. Values are a draft until Enter or
/// the Apply button commits them as the requested mode and thickness.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct MprSlabDialog {
    pub(super) mode: MprSlabMode,
    pub(super) thickness_text: String,
    pub(super) error: Option<&'static str>,
}

pub(super) fn format_slab_input(value: f64) -> String {
    let rounded = (value * 1000.0).round() / 1000.0;
    if !rounded.is_finite() {
        return String::new();
    }
    if (rounded - rounded.round()).abs() < 1e-9 {
        format!("{}", rounded.round() as i64)
    } else {
        let mut text = format!("{rounded:.3}");
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
        text
    }
}

impl MprSlabDialog {
    pub(super) fn from_view(view: &MprView) -> Self {
        Self {
            mode: view.slab_mode(),
            thickness_text: format_slab_input(view.slab_thickness_mm()),
            error: None,
        }
    }

    /// Default draft for entering a thick slab directly from 2D: only
    /// Average/MIP are meaningful and the ordinary thickness is 10 mm.
    pub(super) fn for_source_slab() -> Self {
        Self {
            mode: MprSlabMode::Average,
            thickness_text: format_slab_input(kddv_native::mpr_view::DEFAULT_SLAB_THICKNESS_MM),
            error: None,
        }
    }

    pub(super) fn thickness_mm(&self) -> Option<f64> {
        let value = kddv_native::settings::parse_decimal(&self.thickness_text)?;
        (value > 0.0 && value <= kddv_native::mpr_slab::MAX_SLAB_THICKNESS_MM).then_some(value)
    }

    pub(super) fn set_thickness(&mut self, value: f64) {
        self.thickness_text = format_slab_input(value);
        self.error = None;
    }
}

fn mib_ceil(bytes: usize) -> usize {
    const MIB: usize = 1024 * 1024;
    bytes.div_ceil(MIB)
}

fn mib_floor(bytes: usize) -> usize {
    const MIB: usize = 1024 * 1024;
    bytes / MIB
}

fn slab_failure_message(error: SlabError) -> String {
    match error {
        SlabError::BudgetExceeded {
            required_bytes,
            budget_bytes,
        } => format!(
            "Толстый слой: нужно не менее {} МиБ, бюджет {} МиБ.",
            mib_ceil(required_bytes),
            mib_floor(budget_bytes)
        ),
        other => format!("Толстый слой: {}", other.message()),
    }
}

fn close3(left: [f64; 3], right: [f64; 3], tolerance: f64) -> bool {
    (0..3).all(|axis| (left[axis] - right[axis]).abs() <= tolerance)
}

/// Check that the loaded volume really contains the exact source frame chosen
/// in 2D, without replacing its (possibly oblique) plane by an anatomical one.
/// Returns the exact physical centre on that source plane.
fn validate_slab_source_volume(
    volume: &kddv_native::mpr::MprVolume,
    entry: &MprSourceEntry,
) -> Result<[f64; 3], String> {
    let Some(geometry) = volume.plane_geometry(PlaneKind::Axial, entry.source_slice) else {
        return Err("геометрия исходного среза недоступна.".to_string());
    };
    if geometry.columns != entry.columns || geometry.rows != entry.rows {
        return Err("размеры исходного среза не совпадают с объёмом.".to_string());
    }
    if (geometry.column_spacing_mm - entry.column_spacing_mm).abs() > 1e-6
        || (geometry.row_spacing_mm - entry.row_spacing_mm).abs() > 1e-6
        || !close3(geometry.position, entry.position, 1e-6)
    {
        return Err("положение или шаг исходного среза не совпадают с объёмом.".to_string());
    }
    let Some(axes) = PlaneAxes::from_geometry(&geometry) else {
        return Err("точная ориентация исходного среза недоступна.".to_string());
    };
    if !close3(axes.column, entry.column_dir, 1e-9) || !close3(axes.row, entry.row_dir, 1e-9) {
        return Err("ориентация исходного среза не совпадает с объёмом.".to_string());
    }
    let point = [
        geometry.position[0]
            + axes.column[0] * entry.center_pixel[0] * entry.column_spacing_mm
            + axes.row[0] * entry.center_pixel[1] * entry.row_spacing_mm,
        geometry.position[1]
            + axes.column[1] * entry.center_pixel[0] * entry.column_spacing_mm
            + axes.row[1] * entry.center_pixel[1] * entry.row_spacing_mm,
        geometry.position[2]
            + axes.column[2] * entry.center_pixel[0] * entry.column_spacing_mm
            + axes.row[2] * entry.center_pixel[1] * entry.row_spacing_mm,
    ];
    if !point.iter().all(|value| value.is_finite()) {
        return Err("физический центр исходного среза недоступен.".to_string());
    }
    if !close3(point, entry.center_patient, 1e-3) {
        return Err("физический центр исходного среза не совпадает с объёмом.".to_string());
    }
    Ok(point)
}

fn source_entry_plane_matches(view: &MprView, entry: &MprSourceEntry) -> bool {
    let Ok(plane) = view.oblique_plane(MprProjection::Axial) else {
        return false;
    };
    matches!(plane.path, PlanePath::SourceFrame(index) if index == entry.source_slice)
        && (plane.point_pixel[0] - entry.center_pixel[0]).abs() <= 1e-4
        && (plane.point_pixel[1] - entry.center_pixel[1]).abs() <= 1e-4
}

type SlabDevice = eframe::egui_wgpu::RenderState;

// User texture registrations are not owned by an egui TextureHandle.
// Keep the registration with its pane, including during display rollback.
struct NativeSlabTexture {
    state: SlabDevice,
    id: egui::TextureId,
}

impl NativeSlabTexture {
    fn new(ctx: &egui::Context, frame: &FrameState) -> Option<Self> {
        let gpu = frame.image().gpu_plane()?;
        let state = ctx.data(|data| data.get_temp::<SlabDevice>(egui::Id::unique("slab-wgpu")))?;
        let texture = gpu
            .render(
                frame.values(),
                [BACKGROUND.r(), BACKGROUND.g(), BACKGROUND.b()],
            )
            .ok()?;
        let view = texture.create_view(&Default::default());
        let id = state.renderer.write().register_native_texture(
            &state.device,
            &view,
            eframe::wgpu::FilterMode::Linear,
        );
        Some(Self { state, id })
    }
}
impl Drop for NativeSlabTexture {
    fn drop(&mut self) {
        self.state.renderer.write().free_texture(&self.id);
    }
}
type SlabGpu = std::sync::Mutex<kddv_native::mpr_slab::gpu::GpuSlab>;

pub(super) fn install_slab_device(cc: &eframe::CreationContext<'_>) {
    if let Some(state) = &cc.wgpu_render_state {
        cc.egui_ctx
            .data_mut(|data| data.insert_temp(egui::Id::unique("slab-wgpu"), state.clone()));
    }
}

fn run_slab_request(
    request: &MprSlabRequest,
    cancel: &CancelFlag,
    probe: Option<&slab_stats::JobProbe>,
    gpu: Option<&SlabGpu>,
) -> Option<MprSlabResponse> {
    #[cfg(test)]
    if request.delay_ms > 0 {
        std::thread::sleep(std::time::Duration::from_millis(request.delay_ms));
    }
    if cancel.is_cancelled() {
        return None;
    }
    #[cfg(test)]
    if request.fail {
        return Some(MprSlabResponse {
            key: request.key,
            slab: request.slab,
            result: Err(SlabError::AllocationFailed),
        });
    }
    let mut results = Vec::with_capacity(request.planes.len());
    for plane in &request.planes {
        if cancel.is_cancelled() {
            return None;
        }
        let spec = plane.plane.spec();
        let accelerated = if request.planes.len() == 1 {
            gpu.ok_or("off").and_then(|gpu| {
                gpu.lock().map_err(|_| "worker")?.sample(
                    &request.volume,
                    &spec,
                    request.slab,
                    request.budget_bytes,
                    cancel,
                )
            })
        } else {
            Err("layout")
        };
        if cancel.is_cancelled() {
            return None;
        }
        if let Some(p) = probe {
            p.gpu(accelerated.as_ref().err().copied());
        }
        let image = match accelerated.map(|plane| plane.into_image()).or_else(|_| {
            request
                .volume
                .sample_slab_observed(
                    &spec,
                    request.slab,
                    request.budget_bytes,
                    cancel,
                    |aligned| {
                        if let Some(p) = probe {
                            p.path(aligned);
                        }
                    },
                )
                .and_then(|plane| plane.into_image().ok_or(SlabError::InvalidPlane))
        }) {
            Ok(image) => image,
            Err(SlabError::Cancelled) => return None,
            Err(error) => {
                return Some(MprSlabResponse {
                    key: request.key,
                    slab: request.slab,
                    result: Err(error),
                })
            }
        };
        results.push(MprSlabPlaneResponse {
            projection: plane.projection,
            index: plane.index,
            geometry: plane.geometry,
            plane: plane.plane.clone(),
            image,
        });
    }
    Some(MprSlabResponse {
        key: request.key,
        slab: request.slab,
        result: Ok(results),
    })
}

pub(super) struct MprUi {
    pub(super) view: MprView,
    pub(super) panes: [Option<MprPane>; 3],
    pub(super) plane_keys: [Option<PlaneGeometryKey>; 3],
    pub(super) cameras: [Camera; 3],
    pub(super) layout: MprLayout,
    /// Grid context remembered while this MPR owns the viewer.
    pub(super) origin: Option<MprOrigin>,
    /// 2D camera saved at slab entry and restored when returning to 2D.
    pub(super) source_entry_camera: Option<Camera>,
    pub(super) panel_geometries: [Option<ViewGeometry>; 3],
    pub(super) pointer_panel: Option<MprProjection>,
    pub(super) crosshair_visible: bool,
    /// Last fully prepared view: on a failed oblique resample the view rolls
    /// back to this state and the old panes stay visible.
    last_valid_view: MprView,
    last_valid_layout: MprLayout,
    pub(super) budget_bytes: usize,
    /// Controlled bytes owned outside this view that share the session budget
    /// (for example the stationary date and retained pair panes).
    reserved_bytes: usize,
    valid_state: bool,
    texture_limit: usize,
    display_backup: Option<MprDisplayBackup>,
    pub(super) stats: Option<slab_stats::Probe>,
    slab_ctx: Option<egui::Context>,
    slab_pool: Option<LatestPool<MprSlabRequest, MprSlabResponse>>,
    slab_pending: Option<MprSlabPending>,
    slab_next_id: u64,
    pub(super) slab_dialog: Option<MprSlabDialog>,
    #[cfg(test)]
    pub(super) plane_builds: [u64; 3],
    #[cfg(test)]
    pub(super) texture_loads: [u64; 3],
    #[cfg(test)]
    pub(super) fail_sample_projection: Option<MprProjection>,
    #[cfg(test)]
    pub(super) slab_jobs_submitted: u64,
    #[cfg(test)]
    pub(super) slab_jobs_cancelled: u64,
    #[cfg(test)]
    pub(super) slab_delay_ms: u64,
    #[cfg(test)]
    pub(super) slab_fail_next: bool,
}

fn plane_display_size(geometry: &kddv_native::mpr::PlaneGeometry) -> (f64, f64) {
    (
        geometry.columns as f64 * geometry.column_spacing_mm,
        geometry.rows as f64 * geometry.row_spacing_mm,
    )
}

impl MprPane {
    fn texture_id(&self) -> Option<egui::TextureId> {
        if self.texture_dirty {
            return None;
        }
        self.native
            .as_ref()
            .map(|t| t.id)
            .or_else(|| self.texture.as_ref().map(|t| t.id()))
    }
    /// Build one display pane from an image with optional coverage mask.
    /// Reused for direct N10/N11b planes and sampled N11h/N11i planes; an
    /// existing texture handle is kept when dimensions match and marked dirty
    /// so masked background pixels are uploaded before display.
    pub(super) fn from_image(
        projection: MprProjection,
        index: usize,
        geometry: kddv_native::mpr::PlaneGeometry,
        image: frame::Image,
        slot: WindowSlot,
        values: WindowValues,
        previous_texture: Option<egui::TextureHandle>,
    ) -> Self {
        Self {
            projection,
            index,
            geometry,
            plane: None,
            geometry_key: None,
            slab: None,
            native: None,
            frame: FrameState::from_image_with_window(image, slot, values),
            texture: previous_texture,
            texture_dirty: true,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn from_plane(
        projection: MprProjection,
        index: usize,
        geometry: kddv_native::mpr::PlaneGeometry,
        plane: ObliquePlane,
        slab: Option<SlabSpec>,
        image: frame::Image,
        slot: WindowSlot,
        values: WindowValues,
        previous_texture: Option<egui::TextureHandle>,
    ) -> Self {
        let geometry_key = Some(plane.identity());
        Self {
            projection,
            index,
            geometry,
            plane: Some(plane),
            geometry_key,
            slab,
            native: None,
            frame: FrameState::from_image_with_window(image, slot, values),
            texture: previous_texture,
            texture_dirty: true,
        }
    }
}

impl MprUi {
    pub(super) fn new(
        volume: std::sync::Arc<kddv_native::mpr::MprVolume>,
        key: MprSeriesKey,
        source_slice: usize,
        center_pixel: [f64; 2],
        initial_projection: MprProjection,
        initial_layout: MprLayout,
        budget_bytes: usize,
    ) -> Self {
        let mut view = MprView::from_source_pixel(volume, key, source_slice, center_pixel);
        view.set_active_projection(initial_projection);
        Self::from_view(view, initial_layout, budget_bytes)
    }

    /// Temporary view over an already prepared physical target and basis (for
    /// example the active date of a linked pair correction triptych).
    pub(super) fn from_view(view: MprView, initial_layout: MprLayout, budget_bytes: usize) -> Self {
        let mut cameras = [Camera::default(); 3];
        for projection in MprProjection::ALL {
            if let Some(geometry) = view.plane_geometry(projection) {
                let (width, height) = plane_display_size(&geometry);
                cameras[projection.index()] = Camera::fit(width, height);
            }
        }
        let last_valid_view = view.clone();
        Self {
            view,
            panes: [None, None, None],
            plane_keys: [None; 3],
            cameras,
            layout: initial_layout,
            origin: None,
            source_entry_camera: None,
            panel_geometries: [None, None, None],
            pointer_panel: None,
            crosshair_visible: false,
            last_valid_view,
            last_valid_layout: initial_layout,
            budget_bytes,
            reserved_bytes: 0,
            valid_state: false,
            texture_limit: usize::MAX,
            display_backup: None,
            stats: slab_stats::Probe::enabled(),
            slab_ctx: None,
            slab_pool: None,
            slab_pending: None,
            slab_next_id: 0,
            slab_dialog: None,
            #[cfg(test)]
            plane_builds: [0; 3],
            #[cfg(test)]
            texture_loads: [0; 3],
            #[cfg(test)]
            fail_sample_projection: None,
            #[cfg(test)]
            slab_jobs_submitted: 0,
            #[cfg(test)]
            slab_jobs_cancelled: 0,
            #[cfg(test)]
            slab_delay_ms: 0,
            #[cfg(test)]
            slab_fail_next: false,
        }
    }

    pub(super) fn set_reserved_bytes(&mut self, bytes: usize) {
        self.reserved_bytes = bytes;
    }

    pub(super) fn set_texture_limit(&mut self, max_texture_side: usize) {
        self.texture_limit = max_texture_side;
    }

    pub(super) fn valid_state(&self) -> bool {
        self.valid_state
    }

    pub(super) fn commit_display(&mut self) {
        self.display_backup = None;
    }

    /// Restore the last committed CPU panes and view after a refused texture
    /// publication. The replacement panes are dropped together with their
    /// not-yet-uploaded images; old texture handles stay valid.
    pub(super) fn rollback_display(&mut self) -> bool {
        let Some(backup) = self.display_backup.take() else {
            return false;
        };
        for (index, pane) in backup.panes.into_iter().enumerate() {
            if let Some(old) = pane {
                self.panes[index] = old;
            }
        }
        self.view = backup.view;
        self.layout = backup.layout;
        self.plane_keys = backup.plane_keys;
        self.valid_state = backup.valid_state;
        self.last_valid_view = self.view.clone();
        self.last_valid_layout = self.layout;
        true
    }

    /// Controlled bytes of only the currently shown panes.
    pub(super) fn pane_bytes(&self) -> Option<usize> {
        let mut total = 0usize;
        for pane in self.panes.iter().flatten() {
            total = total.checked_add(pane.frame.image().bytes_used())?;
        }
        Some(total)
    }

    pub(super) fn visible_projections(&self) -> Vec<MprProjection> {
        match self.layout {
            MprLayout::Single => vec![self.active_projection()],
            MprLayout::Triptych => MprProjection::ALL.to_vec(),
        }
    }

    fn pane_matches(&self, projection: MprProjection, pane: &MprPane) -> bool {
        if pane.projection != projection {
            return false;
        }
        match pane.geometry_key {
            Some(key) => self.plane_keys[projection.index()] == Some(key),
            None => pane.index == self.view.plane_index(projection),
        }
    }

    pub(super) fn pane_for(&self, projection: MprProjection) -> Option<&MprPane> {
        let pane = self.panes[projection.index()].as_ref()?;
        self.pane_matches(projection, pane).then_some(pane)
    }

    pub(super) fn active_projection(&self) -> MprProjection {
        self.view.active_projection()
    }

    pub(super) fn active_pane(&self) -> Option<&MprPane> {
        self.pane_for(self.active_projection())
    }

    pub(super) fn crosshair_overlay(&self, projection: MprProjection) -> Option<CrosshairOverlay> {
        let pane = self.pane_for(projection)?;
        mpr_crosshair_overlay(self, pane, projection)
    }

    pub(super) fn shown_slab_spec(&self) -> Option<SlabSpec> {
        self.active_pane().and_then(|pane| pane.slab)
    }

    pub(super) fn info_prefix(&self, frames: &[kddv_native::series::FrameRef]) -> String {
        let displayed = if self.slab_pending() && self.valid_state {
            &self.last_valid_view
        } else {
            &self.view
        };
        displayed.info_prefix(frames)
    }

    pub(super) fn slab_measurement_refusal(&self) -> Option<String> {
        let slab = self.shown_slab_spec()?;
        let mode = match slab.projection {
            SlabProjection::Average => MprSlabMode::Average,
            SlabProjection::Mip => MprSlabMode::Mip,
        };
        Some(format!(
            "Измерения недоступны на слое {} ({}); вернитесь к обычному срезу (N).",
            slab_spec_label(slab),
            mode.ray_value_name()
        ))
    }

    /// Stable measurement key of one actually shown plane: study generation,
    /// series, quantized `PlaneGeometryKey` and, for a slab result, its mode
    /// and thickness. A pending request never changes this key.
    pub(super) fn frame_key_for(&self, projection: MprProjection) -> Option<FrameKey> {
        let pane = self.pane_for(projection);
        let geometry = pane
            .and_then(|pane| {
                pane.geometry_key
                    .or_else(|| pane.plane.as_ref().map(ObliquePlane::identity))
            })
            .or_else(|| {
                self.view
                    .oblique_plane(projection)
                    .ok()
                    .map(|plane| plane.identity())
            })?;
        let slab = pane.map_or_else(|| self.view.slab_spec(), |pane| pane.slab);
        let generation = self.view.key.generation;
        let series = self.view.key.series;
        Some(match slab {
            Some(slab) => FrameKey::MprSlab {
                generation,
                series,
                geometry,
                projection: slab.projection,
                thickness_bits: slab.thickness_mm.to_bits(),
            },
            None => FrameKey::Mpr {
                generation,
                series,
                geometry,
            },
        })
    }

    pub(super) fn slab_pending(&self) -> bool {
        self.slab_pending.is_some()
    }

    fn sync_failure(&mut self, message: String) -> MprSyncFailure {
        let preserved = self.valid_state;
        if preserved {
            self.view = self.last_valid_view.clone();
            self.layout = self.last_valid_layout;
        }
        MprSyncFailure { message, preserved }
    }

    fn cancel_slab_pending(&mut self) {
        if self.slab_pending.take().is_some() {
            if let Some(s) = &mut self.stats {
                s.revoked += 1;
            }
            #[cfg(test)]
            {
                self.slab_jobs_cancelled += 1;
            }
            self.slab_next_id = self.slab_next_id.wrapping_add(1).max(1);
            if let Some(pool) = self.slab_pool.as_ref() {
                pool.reset(self.slab_next_id);
            }
        }
    }

    fn planned_slab_planes(
        &self,
        slab: SlabSpec,
    ) -> Result<(MprSlabRequestKey, Vec<MprSlabPlaneRequest>), String> {
        let mut visible = [None; 3];
        let mut planes = Vec::new();
        for projection in self.visible_projections() {
            let plane = self
                .view
                .oblique_plane(projection)
                .map_err(|error| format!("Плоскость MPR: {}", error.message()))?;
            let geometry_key = plane.identity();
            let Some(geometry) = self.view.plane_geometry(projection) else {
                return Err("Плоскость MPR вне объёма".to_string());
            };
            let index = self.view.plane_index(projection);
            visible[projection.index()] = Some((projection, geometry_key));
            planes.push(MprSlabPlaneRequest {
                projection,
                index,
                geometry,
                plane,
            });
        }
        let key = MprSlabRequestKey {
            visible,
            projection: slab.projection,
            thickness_bits: slab.thickness_mm.to_bits(),
        };
        Ok((key, planes))
    }

    fn sync_slab_frames(&mut self, slab: SlabSpec) -> Result<(), MprSyncFailure> {
        let (key, planes) = match self.planned_slab_planes(slab) {
            Ok(planned) => planned,
            Err(message) => return Err(self.sync_failure(message)),
        };
        let all_shown = planes.iter().all(|plane| {
            let Some(pane) = self.panes[plane.projection.index()].as_ref() else {
                return false;
            };
            pane.projection == plane.projection
                && pane.geometry_key == Some(plane.plane.identity())
                && pane.slab == Some(slab)
        });
        if all_shown {
            self.cancel_slab_pending();
            for plane in &planes {
                self.plane_keys[plane.projection.index()] = Some(plane.plane.identity());
            }
            self.last_valid_view = self.view.clone();
            self.last_valid_layout = self.layout;
            self.valid_state = true;
            return Ok(());
        }
        if self
            .slab_pending
            .as_ref()
            .is_some_and(|pending| pending.key == key || pending.follows(&self.view, self.layout))
        {
            return Ok(());
        }
        for plane in &planes {
            if !fits_texture(
                plane.geometry.columns,
                plane.geometry.rows,
                self.texture_limit,
            ) {
                return Err(
                    self.sync_failure("Размер плоскости MPR превышает лимит GPU".to_string())
                );
            }
        }
        let peak = self
            .view
            .volume
            .bytes_used()
            .checked_add(self.reserved_bytes);
        let mut peak = peak.and_then(|base| {
            self.panes.iter().flatten().try_fold(base, |sum, pane| {
                sum.checked_add(pane.frame.image().bytes_used())
            })
        });
        for plane in &planes {
            peak = peak.and_then(|sum| sum.checked_add(plane.plane.sample_bytes()?));
        }
        let Some(required_bytes) = peak else {
            return Err(self.sync_failure(MprLoadError::Overflow.message()));
        };
        if required_bytes > self.budget_bytes {
            let error = MprLoadError::BudgetExceeded {
                stage: BudgetStage::PlaneUpdate,
                required_bytes,
                budget_bytes: self.budget_bytes,
            };
            return Err(self.sync_failure(error.message()));
        }
        if self.slab_pool.is_none() {
            let gpu = self
                .slab_ctx
                .as_ref()
                .and_then(|ctx| {
                    ctx.data(|data| data.get_temp::<SlabDevice>(egui::Id::unique("slab-wgpu")))
                })
                .map(|state| {
                    SlabGpu::new(kddv_native::mpr_slab::gpu::GpuSlab::new(
                        state.device,
                        state.queue,
                    ))
                });
            let probe = self.stats.as_ref().map(slab_stats::Probe::job);
            let job: kddv_native::pool::JobFn<MprSlabRequest, MprSlabResponse> =
                Arc::new(move |request, cancel| {
                    if let Some(p) = &probe {
                        p.start();
                    }
                    let result = run_slab_request(request, cancel, probe.as_ref(), gpu.as_ref());
                    if let Some(p) = &probe {
                        p.finish(result.as_ref().map(|r| r.result.is_ok()));
                    }
                    result
                });
            let ctx = self.slab_ctx.clone();
            self.slab_pool = LatestPool::spawn(
                "kddv-mpr-slab",
                1,
                move || {
                    if let Some(ctx) = &ctx {
                        ctx.request_repaint();
                    }
                },
                job,
            );
        }
        let Some(pool) = self.slab_pool.as_ref() else {
            return Err(self.sync_failure("Не удалось запустить расчёт толстого слоя.".to_string()));
        };
        self.slab_next_id = self.slab_next_id.wrapping_add(1).max(1);
        let id = self.slab_next_id;
        let request = MprSlabRequest {
            key,
            volume: Arc::clone(&self.view.volume),
            slab,
            planes,
            budget_bytes: self.budget_bytes,
            #[cfg(test)]
            delay_ms: self.slab_delay_ms,
            #[cfg(test)]
            fail: std::mem::replace(&mut self.slab_fail_next, false),
        };
        #[cfg(test)]
        {
            self.slab_jobs_submitted += 1;
            // LatestPool invalidates even a completed but uncollected reply.
            self.slab_jobs_cancelled += u64::from(self.slab_pending.is_some());
        }
        if let Some(s) = &mut self.stats {
            s.submitted += 1;
            s.revoked += u64::from(self.slab_pending.is_some());
        }
        pool.submit(id, request);
        self.slab_pending = Some(MprSlabPending {
            id,
            key,
            view: self.view.clone(),
            ahead: None,
        });
        Ok(())
    }

    fn publish_slab_panes(
        &mut self,
        responses: Vec<MprSlabPlaneResponse>,
        slab: SlabSpec,
        slot: WindowSlot,
        values: WindowValues,
    ) -> Option<MprSyncFailure> {
        let visible = self.visible_projections();
        if responses.len() != visible.len() {
            return Some(
                self.sync_failure("Толстый слой: не все плоскости подготовлены.".to_string()),
            );
        }
        for response in &responses {
            if !fits_texture(
                response.geometry.columns,
                response.geometry.rows,
                self.texture_limit,
            ) {
                return Some(
                    self.sync_failure("Размер плоскости MPR превышает лимит GPU".to_string()),
                );
            }
        }
        let peak = self
            .view
            .volume
            .bytes_used()
            .checked_add(self.reserved_bytes);
        let mut peak = peak.and_then(|base| {
            self.panes.iter().flatten().try_fold(base, |sum, pane| {
                sum.checked_add(pane.frame.image().bytes_used())
            })
        });
        for response in &responses {
            peak = peak.and_then(|sum| sum.checked_add(response.image.bytes_used()));
        }
        let Some(required_bytes) = peak else {
            return Some(self.sync_failure(MprLoadError::Overflow.message()));
        };
        if required_bytes > self.budget_bytes {
            let error = MprLoadError::BudgetExceeded {
                stage: BudgetStage::PlaneUpdate,
                required_bytes,
                budget_bytes: self.budget_bytes,
            };
            return Some(self.sync_failure(error.message()));
        }
        let mut updates: [Option<MprPane>; 3] = [None, None, None];
        for response in responses {
            let index = response.projection.index();
            if !visible.contains(&response.projection) || updates[index].is_some() {
                return Some(
                    self.sync_failure("Толстый слой: неожиданный набор плоскостей.".to_string()),
                );
            }
            let previous_texture = self.panes[index].as_ref().and_then(|old| {
                if old.projection == response.projection
                    && old.frame.image().columns() == response.image.columns()
                    && old.frame.image().rows() == response.image.rows()
                {
                    old.texture.clone()
                } else {
                    None
                }
            });
            updates[index] = Some(MprPane::from_plane(
                response.projection,
                response.index,
                response.geometry,
                response.plane,
                Some(slab),
                response.image,
                slot,
                values,
                previous_texture,
            ));
        }
        if visible
            .iter()
            .any(|projection| updates[projection.index()].is_none())
        {
            return Some(
                self.sync_failure("Толстый слой: не все плоскости подготовлены.".to_string()),
            );
        }
        let previous_view = self.last_valid_view.clone();
        let previous_layout = self.last_valid_layout;
        let previous_keys = self.plane_keys;
        let previous_valid = self.valid_state;
        let mut old_panes: [Option<Option<MprPane>>; 3] = [None, None, None];
        let mut updated_keys = self.plane_keys;
        for projection in &visible {
            let index = projection.index();
            old_panes[index] = Some(self.panes[index].take());
            updated_keys[index] = updates[index].as_ref().and_then(|pane| pane.geometry_key);
        }
        self.display_backup = Some(MprDisplayBackup {
            view: previous_view,
            layout: previous_layout,
            plane_keys: previous_keys,
            valid_state: previous_valid,
            panes: old_panes,
        });
        for projection in &visible {
            let index = projection.index();
            if let Some(pane) = updates[index].take() {
                #[cfg(test)]
                {
                    self.plane_builds[index] += 1;
                }
                self.panes[index] = Some(pane);
            }
        }
        if let Some(s) = &mut self.stats {
            s.published += 1;
        }
        self.plane_keys = updated_keys;
        self.last_valid_view = self.view.clone();
        self.last_valid_layout = self.layout;
        self.valid_state = true;
        None
    }

    /// Apply a completed slab request. A late or mismatched answer is ignored;
    /// a failure rolls the requested view back to the last accepted one.
    pub(super) fn poll_slab(
        &mut self,
        slot: WindowSlot,
        values: WindowValues,
    ) -> Option<MprSyncFailure> {
        let (id, response) = self.slab_pool.as_ref()?.take_result()?;
        if response.result.is_ok() {
            if let Some(s) = &mut self.stats {
                s.received();
            }
        }
        let pending = self.slab_pending.as_ref()?;
        if pending.id != id || pending.key != response.key {
            return None;
        }
        let Some(slab) = self.view.slab_spec() else {
            self.slab_pending = None;
            return None;
        };
        if slab != response.slab {
            self.slab_pending = None;
            return None;
        }
        // Publish the in-flight step under its own geometry, then immediately
        // schedule only the furthest requested step. Never replay a queue.
        if pending.follows(&self.view, self.layout) {
            let pending = self.slab_pending.take()?;
            let next = std::mem::replace(&mut self.view, pending.view);
            match response.result {
                Ok(planes) => {
                    if let Some(error) = self.publish_slab_panes(planes, slab, slot, values) {
                        return Some(error);
                    }
                }
                Err(error) => return Some(self.sync_failure(slab_failure_message(error))),
            }
            self.view = next;
            return self.sync_slab_frames(slab).err();
        }
        let current_key = match self.planned_slab_planes(slab) {
            Ok((key, _)) => key,
            Err(message) => {
                self.slab_pending = None;
                return Some(self.sync_failure(message));
            }
        };
        if current_key != pending.key {
            self.slab_pending = None;
            return None;
        }
        self.slab_pending = None;
        match response.result {
            Ok(planes) => self.publish_slab_panes(planes, slab, slot, values),
            Err(error) => Some(self.sync_failure(slab_failure_message(error))),
        }
    }

    /// Bring visible panes to the last requested MPR state. The update is
    /// transactional: if any plane cannot be built, no pane changes and a
    /// previously valid view is rolled back to its last consistent geometry.
    pub(super) fn sync_frames(
        &mut self,
        slot: WindowSlot,
        values: WindowValues,
    ) -> Result<(), MprSyncFailure> {
        if let Some(slab) = self.view.slab_spec() {
            return self.sync_slab_frames(slab);
        }
        self.cancel_slab_pending();
        let mut updated_keys = self.plane_keys;
        // Old panes (even hidden ones) stay alive until the entire batch commits.
        let peak = self
            .view
            .volume
            .bytes_used()
            .checked_add(self.reserved_bytes);
        let mut peak = peak.and_then(|base| {
            self.panes.iter().flatten().try_fold(base, |sum, pane| {
                sum.checked_add(pane.frame.image().bytes_used())
            })
        });
        let mut planned = Vec::new();
        for projection in self.visible_projections() {
            let slot_index = projection.index();
            let plane = match self.view.oblique_plane(projection) {
                Ok(plane) => plane,
                Err(error) => {
                    return Err(self.sync_failure(format!("Плоскость MPR: {}", error.message())))
                }
            };
            let key = plane.identity();
            updated_keys[slot_index] = Some(key);
            let needs = match &self.panes[slot_index] {
                Some(pane) => {
                    pane.projection != projection
                        || pane.geometry_key != Some(key)
                        || pane.slab.is_some()
                }
                None => true,
            };
            if !needs {
                continue;
            }
            peak = peak.and_then(|sum| sum.checked_add(plane.sample_bytes()?));
            planned.push((projection, plane));
        }
        let Some(required_bytes) = peak else {
            return Err(self.sync_failure(MprLoadError::Overflow.message()));
        };
        if required_bytes > self.budget_bytes {
            let error = MprLoadError::BudgetExceeded {
                stage: BudgetStage::PlaneUpdate,
                required_bytes,
                budget_bytes: self.budget_bytes,
            };
            return Err(self.sync_failure(error.message()));
        }
        let mut updates = Vec::with_capacity(planned.len());
        for (projection, plane) in planned {
            #[cfg(test)]
            if self.fail_sample_projection == Some(projection) {
                return Err(self.sync_failure(format!(
                    "Плоскость MPR: тестовый отказ {}",
                    projection.name()
                )));
            }
            let slot_index = projection.index();
            let index = self.view.plane_index(projection);
            let Some(geometry) = self.view.plane_geometry(projection) else {
                return Err(self.sync_failure("Плоскость MPR вне объёма".to_string()));
            };
            let cancel = kddv_native::cancel::CancelFlag::new();
            let image = match self.view.sample_oblique_plane(&plane, &cancel) {
                Ok(image) => image,
                Err(error) => {
                    return Err(self.sync_failure(format!("Плоскость MPR: {}", error.message())))
                }
            };
            let previous_texture = self.panes[slot_index].as_ref().and_then(|old| {
                if old.projection == projection
                    && old.frame.image().columns() == image.columns()
                    && old.frame.image().rows() == image.rows()
                {
                    old.texture.clone()
                } else {
                    None
                }
            });
            let frame = MprPane::from_plane(
                projection,
                index,
                geometry,
                plane,
                None,
                image,
                slot,
                values,
                previous_texture,
            );
            updates.push((slot_index, frame));
        }
        let mut exceeds_limit = false;
        for projection in self.visible_projections() {
            let slot_index = projection.index();
            let dimensions = updates
                .iter()
                .find(|(index, _)| *index == slot_index)
                .map(|(_, frame)| {
                    let image = frame.frame.image();
                    (image.columns(), image.rows())
                })
                .or_else(|| {
                    self.panes[slot_index].as_ref().map(|pane| {
                        let image = pane.frame.image();
                        (image.columns(), image.rows())
                    })
                });
            let Some((columns, rows)) = dimensions else {
                return Err(self.sync_failure("Плоскость MPR не подготовлена".to_string()));
            };
            if !fits_texture(columns, rows, self.texture_limit) {
                exceeds_limit = true;
                break;
            }
        }
        if exceeds_limit {
            return Err(self.sync_failure("Размер плоскости MPR превышает лимит GPU".to_string()));
        }
        let changed = !updates.is_empty()
            || self.layout != self.last_valid_layout
            || !self.view.same_display_state(&self.last_valid_view)
            || updated_keys != self.plane_keys;
        if changed {
            let previous_view = self.last_valid_view.clone();
            let previous_layout = self.last_valid_layout;
            let previous_keys = self.plane_keys;
            let previous_valid = self.valid_state;
            let mut old_panes: [Option<Option<MprPane>>; 3] = [None, None, None];
            for (slot_index, _) in &updates {
                old_panes[*slot_index] = Some(self.panes[*slot_index].take());
            }
            self.display_backup = Some(MprDisplayBackup {
                view: previous_view,
                layout: previous_layout,
                plane_keys: previous_keys,
                valid_state: previous_valid,
                panes: old_panes,
            });
        }
        for (slot_index, frame) in updates {
            #[cfg(test)]
            {
                self.plane_builds[slot_index] += 1;
            }
            self.panes[slot_index] = Some(frame);
        }
        self.plane_keys = updated_keys;
        self.last_valid_view = self.view.clone();
        self.last_valid_layout = self.layout;
        self.valid_state = true;
        Ok(())
    }

    pub(super) fn ensure_textures(
        &mut self,
        ctx: &egui::Context,
        max_texture_side: usize,
    ) -> Result<(), &'static str> {
        let mut needs_upload = false;
        let timing = self.stats.as_ref().map(|_| Instant::now());
        let mut exceeds_limit = false;
        for projection in self.visible_projections() {
            let slot_index = projection.index();
            let index = self.view.plane_index(projection);
            let expected_key = self.plane_keys[slot_index];
            let Some(pane) = self.panes[slot_index].as_ref() else {
                self.rollback_display();
                return Err("Плоскость MPR не подготовлена");
            };
            let matches = pane.projection == projection
                && match pane.geometry_key {
                    Some(key) => expected_key == Some(key),
                    None => pane.index == index,
                };
            if !matches {
                self.rollback_display();
                return Err("Плоскость MPR не соответствует точке");
            }
            if pane.texture_id().is_none() {
                needs_upload = true;
            }
            let image = pane.frame.image();
            if !fits_texture(image.columns(), image.rows(), max_texture_side) {
                exceeds_limit = true;
            }
        }
        if needs_upload && exceeds_limit {
            self.rollback_display();
            return Err("Размер плоскости MPR превышает лимит GPU");
        }
        for projection in self.visible_projections() {
            let slot_index = projection.index();
            let index = self.view.plane_index(projection);
            let expected_key = self.plane_keys[slot_index];
            #[cfg(test)]
            let mut uploaded = false;
            if let Some(pane) = self.panes[slot_index].as_mut() {
                let matches = pane.projection == projection
                    && match pane.geometry_key {
                        Some(key) => expected_key == Some(key),
                        None => pane.index == index,
                    };
                if matches && pane.texture_id().is_none() {
                    pane.native = NativeSlabTexture::new(ctx, &pane.frame);
                    if pane.native.is_some() {
                        pane.texture = None;
                        if let Some(stats) = &mut self.stats {
                            stats.direct += 1;
                        }
                    } else {
                        let (columns, rows) = {
                            let image = pane.frame.image();
                            (image.columns(), image.rows())
                        };
                        let gray = gray_image(&pane.frame);
                        if let Some(texture) = &mut pane.texture {
                            texture.set(gray, egui::TextureOptions::LINEAR);
                        } else {
                            pane.texture = Some(ctx.load_texture(
                                format!("mpr-{}-{}x{}", projection.index(), columns, rows),
                                gray,
                                egui::TextureOptions::LINEAR,
                            ));
                        }
                    }
                    pane.texture_dirty = false;
                    #[cfg(test)]
                    {
                        uploaded = true;
                    }
                }
            }
            #[cfg(test)]
            if uploaded {
                self.texture_loads[projection.index()] += 1;
            }
        }
        if needs_upload && self.shown_slab_spec().is_some() {
            if let (Some(s), Some(start)) = (&mut self.stats, timing) {
                s.uploads += 1;
                s.texture = start.elapsed();
            }
        }
        self.commit_display();
        Ok(())
    }

    pub(super) fn apply_window(&mut self, slot: WindowSlot, values: WindowValues) -> bool {
        let mut changed = false;
        for pane in self.panes.iter_mut().flatten() {
            if pane.frame.set_preset(slot, values) {
                pane.texture_dirty = true;
                changed = true;
            }
        }
        changed
    }
}

pub(super) fn plain_key_pressed_once(events: &[egui::Event], wanted: egui::Key) -> bool {
    events.iter().any(|event| {
        matches!(
            event,
            egui::Event::Key {
                key,
                physical_key,
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } if modifiers.is_none() && physical_key.unwrap_or(*key) == wanted
        )
    })
}

impl KddvApp {
    /// Persist the active panel camera after a direct camera change (Space
    /// fit) so switching focus restores the fitted camera, while the other
    /// panels keep their own cameras untouched.
    pub(super) fn mpr_store_active_camera(&mut self) {
        let camera = self.camera();
        if let Some(mpr) = self.mpr.as_mut() {
            let index = mpr.active_projection().index();
            mpr.cameras[index] = camera;
        }
    }

    pub(super) fn reset_mpr(&mut self) {
        if let Some(loader) = &self.mpr_loader {
            loader.cancel();
            loader.clear_cache();
        }
        self.mpr_pending = None;
        self.mpr_prepared_ui = None;
        // A deferred target lives only in `mpr.view`; dropping the MPR state
        // cancels it together with the series/generation it belongs to.
        self.mpr = None;
        self.slab_entry_dialog = None;
        self.mpr_notice = None;
        self.reset_pair_mode();
        self.gestures.set_mpr_plane_mode(false);
    }

    /// Return context of a pending or active single-series MPR.
    pub(super) fn mpr_origin(&self) -> Option<MprOrigin> {
        self.mpr
            .as_ref()
            .and_then(|mpr| mpr.origin)
            .or_else(|| self.mpr_pending.as_ref().map(|pending| pending.origin))
    }

    pub(super) fn mpr_owner_place(&self) -> Option<PlaceId> {
        if let Some(origin) = self.mpr_origin() {
            return Some(origin.place);
        }
        match &self.state {
            ViewState::Directory(directory) => Some(directory.workspace.active()),
            _ => None,
        }
    }

    /// True when MPR temporarily replaced a multi-place grid/expanded view,
    /// rather than the historical 1×1 single-window path.
    pub(super) fn mpr_from_grid(&self) -> bool {
        self.mpr
            .as_ref()
            .and_then(|mpr| mpr.origin)
            .is_some_and(|origin| origin.layout != Layout::Single || origin.expanded)
    }

    pub(super) fn mpr_frame_key(&self) -> Option<FrameKey> {
        let mpr = self.mpr.as_ref()?;
        mpr.frame_key_for(mpr.active_projection())
    }

    pub(super) fn mpr_image_meta(&self) -> Option<(FrameKey, [f64; 2], usize, usize)> {
        let key = self.mpr_frame_key()?;
        let image = self.mpr.as_ref()?.active_pane()?.frame.image();
        Some((key, image.pixel_spacing(), image.columns(), image.rows()))
    }

    pub(super) fn mpr_image_ref(&self) -> Option<&frame::Image> {
        Some(self.mpr.as_ref()?.active_pane()?.frame.image())
    }

    pub(super) fn mpr_info_prefix(&self, include_layer: bool) -> Option<String> {
        let mpr = self.mpr.as_ref()?;
        let ViewState::Directory(directory) = &self.state else {
            return None;
        };
        let owner = self.mpr_owner_place()?;
        let series = directory
            .workspace
            .place(owner)
            .session()
            .catalog()
            .series
            .get(mpr.view.key.series)?;
        let mut info = mpr.info_prefix(&series.frames);
        if include_layer {
            if let Some(spec) = mpr.shown_slab_spec() {
                info.push_str(" · ");
                info.push_str(&slab_spec_label(spec));
            }
        }
        Some(series.with_info(info))
    }

    fn clear_2d_after_mpr_fallback(&mut self, owner: PlaceId) {
        if let ViewState::Directory(directory) = &mut self.state {
            *directory.view_mut(owner) = None;
            directory
                .workspace
                .place_mut(owner)
                .session_mut()
                .invalidate_shown_frame();
        }
    }

    /// Atomically replace the cached 2D frame with the exact source slice of
    /// the MPR volume for the session's logical shown position. Returns false
    /// after dropping any stale 2D frame when that slice cannot be restored.
    pub(super) fn restore_2d_from_mpr(&mut self) -> bool {
        let Some(owner) = self.mpr_owner_place() else {
            return false;
        };
        let Some(mpr) = self.mpr.as_ref() else {
            return false;
        };
        let key = mpr.view.key;
        let saved_camera = mpr.source_entry_camera;
        let restored = if let ViewState::Directory(directory) = &mut self.state {
            let (slot, values) = {
                let place = directory.workspace.place(owner);
                let choice = place.window_choice();
                (choice.preset(), choice.values(&self.window_levels))
            };
            let session = directory.workspace.place(owner).session();
            if session.generation() != key.generation {
                None
            } else if let Some(shown) = session.shown().map(|shown| shown.position) {
                if shown.series != key.series {
                    None
                } else {
                    let instance_number = session
                        .catalog()
                        .series
                        .get(shown.series)
                        .and_then(|series| series.frames.get(shown.slice))
                        .map(|frame| frame.instance_number);
                    let image = instance_number.and_then(|instance_number| {
                        let pixels = mpr
                            .view
                            .volume
                            .plane_pixels(PlaneKind::Axial, shown.slice)?;
                        let (columns, rows, spacing) =
                            mpr.view.volume.source_frame_layout(shown.slice)?;
                        let image = frame::Image::new(columns, rows, spacing, pixels)?
                            .with_instance_number(instance_number);
                        Some(image)
                    });
                    image.and_then(|image| {
                        let frame = FrameState::from_image_with_window(image, slot, values);
                        let colors = gray_image(&frame);
                        let view = directory.view_mut(owner).as_mut()?;
                        view.frame = frame;
                        view.texture.set(colors, egui::TextureOptions::LINEAR);
                        let image = view.frame.image();
                        Some((image.display_width(), image.display_height()))
                    })
                }
            } else {
                None
            }
        } else {
            None
        };
        let Some((width, height)) = restored else {
            self.clear_2d_after_mpr_fallback(owner);
            return false;
        };
        if let ViewState::Directory(directory) = &mut self.state {
            let place = directory.workspace.place_mut(owner);
            if let Some(camera) = saved_camera {
                *place.camera_mut() = camera;
            } else {
                place.camera_mut().reset_fit(width, height);
            }
            place.set_camera_key(Some(CameraKey::Series {
                generation: key.generation,
                series: key.series,
            }));
        } else if let Some(camera) = saved_camera {
            self.single_camera = camera;
            self.single_camera_key = Some(CameraKey::Series {
                generation: key.generation,
                series: key.series,
            });
        } else {
            self.camera_mut().reset_fit(width, height);
            self.set_camera_key(Some(CameraKey::Series {
                generation: key.generation,
                series: key.series,
            }));
        }
        true
    }

    /// Leave MPR after a plane or texture failure: restore a consistent 2D
    /// frame (or drop stale pixels and request decoding), cancel captures and
    /// MPR input mode, and keep the failure notice.
    pub(super) fn fail_mpr_to_2d(&mut self, message: String) {
        let origin = self.mpr.as_ref().and_then(|mpr| mpr.origin);
        self.mpr_notice = Some(message);
        let restored = self.restore_2d_from_mpr();
        self.mpr = None;
        if let (Some(origin), ViewState::Directory(directory)) = (origin, &mut self.state) {
            directory
                .workspace
                .restore_context(origin.place, origin.layout, origin.expanded);
        }
        self.reset_view_geometry();
        self.reset_gestures();
        if let Some(loader) = &self.mpr_loader {
            loader.clear_cache();
        }
        if !restored {
            let now = self.animation_clock.elapsed();
            self.sync_directory_now(now, None);
        }
    }

    pub(super) fn sync_mpr_texture_limits(&mut self, max_texture_side: usize) {
        self.max_texture_side = max_texture_side;
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.set_texture_limit(max_texture_side);
        }
        if let Some(pair) = self.pair.as_mut() {
            pair.set_texture_limit(max_texture_side);
        }
    }

    /// Restore the active camera and panel geometry after a refused MPR view
    /// update so the previous visible projection stays exactly as it was.
    fn restore_mpr_view_controls(&mut self) {
        let Some(mpr) = self.mpr.as_ref() else {
            return;
        };
        let active = mpr.active_projection();
        let camera = mpr.cameras[active.index()];
        let geometry = mpr.panel_geometries[active.index()];
        self.set_camera(camera);
        if let Some(geometry) = geometry {
            self.view_geometry = Some(geometry);
        }
    }

    pub(super) fn sync_mpr_frames(&mut self) {
        let slot = self.window_slot();
        let values = self.current_window_values();
        let camera = self.camera();
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.set_texture_limit(self.max_texture_side);
        }
        let mut result = None;
        if let Some(mpr) = self.mpr.as_mut() {
            let active = mpr.active_projection();
            mpr.cameras[active.index()] = camera;
            result = Some(mpr.sync_frames(slot, values));
        }
        if let Some(Err(failure)) = result {
            if failure.preserved {
                self.mpr_notice = Some(failure.message);
                self.gestures.cancel_holds();
                self.restore_mpr_view_controls();
            } else {
                self.fail_mpr_to_2d(failure.message);
            }
        }
    }

    pub(super) fn ensure_mpr_textures(&mut self, ctx: &egui::Context) {
        let max_side = ctx.input(|input| input.max_texture_side);
        self.sync_mpr_texture_limits(max_side);
        let result = self
            .mpr
            .as_mut()
            .map(|mpr| mpr.ensure_textures(ctx, max_side));
        if let Some(Err(message)) = result {
            let valid = self.mpr.as_ref().is_some_and(|mpr| mpr.valid_state());
            if valid {
                self.mpr_notice = Some(message.to_string());
                self.gestures.cancel_holds();
                self.restore_mpr_view_controls();
                self.sync_mpr_session();
            } else {
                self.fail_mpr_to_2d(message.to_string());
            }
        }
    }

    pub(super) fn sync_mpr_session(&mut self) {
        let Some(owner) = self.mpr_owner_place() else {
            return;
        };
        let Some(mpr) = &self.mpr else {
            return;
        };
        let key = mpr.view.key;
        let source_index = match &self.state {
            ViewState::Directory(directory) => directory
                .workspace
                .place(owner)
                .session()
                .catalog()
                .series
                .get(key.series)
                .and_then(|series| mpr.view.source_frame_index(&series.frames)),
            _ => None,
        };
        let Some(source_index) = source_index else {
            return;
        };
        if let ViewState::Directory(directory) = &mut self.state {
            let session = directory.workspace.place_mut(owner).session_mut();
            if session.generation() == key.generation
                && session.assigned_series() == Some(key.series)
                && session.shown().is_some()
            {
                session.align_shown_source_slice(source_index);
            }
        }
    }

    /// Finish deferred MPR target changes: rebuild only the panes whose
    /// plane index differs from the shown one and align the 2D session once.
    /// Movement handlers update `MprView` only; commands that need shown
    /// pixels and the draw path call this explicitly.
    pub(super) fn flush_mpr_target(&mut self) {
        if self.mpr.is_none() {
            return;
        }
        let timing = self
            .mpr
            .as_ref()
            .and_then(|m| m.stats.as_ref())
            .map(|_| Instant::now());
        self.sync_mpr_frames();
        self.sync_mpr_session();
        if let Some(start) = timing {
            if let Some(s) = self.mpr.as_mut().and_then(|m| m.stats.as_mut()) {
                s.flushes += 1;
                s.flush_time += start.elapsed();
            }
        }
        // A draft belongs to one actual plane geometry. Keep it on the
        // unchanged active plane, cancel it when that plane changed.
        let draft_mismatch = self
            .active_tool
            .as_ref()
            .is_some_and(|tool| Some(tool.key) != self.current_frame_key());
        if draft_mismatch {
            self.reset_gestures();
        }
    }

    pub(super) fn mpr_progress_label(&self) -> Option<String> {
        let pending = self.mpr_pending.as_ref()?;
        if self.mpr_prepared_ui.is_some() {
            return Some("Подготовка толстого слоя…".to_string());
        }
        let progress = self.mpr_loader.as_ref()?.progress();
        if progress.generation == pending.key.generation
            && progress.series == pending.key.series
            && progress.request_id == pending.request_id
        {
            Some(format!(
                "Подготовка MPR: {}/{}",
                progress.done, progress.total
            ))
        } else {
            Some("Подготовка MPR…".to_string())
        }
    }

    pub(super) fn handle_mpr_shortcuts(&mut self, events: &[egui::Event]) {
        if self.pair.is_some() || self.pair_pending.is_some() {
            self.handle_pair_shortcuts(events);
            return;
        }
        if plain_key_pressed_once(events, egui::Key::Tab) {
            self.handle_mpr_tab();
        }
        if plain_key_pressed_once(events, egui::Key::M) {
            self.handle_mpr_layout_key();
        }
        if plain_key_pressed_once(events, egui::Key::C) {
            self.handle_mpr_crosshair_key();
        }
        // Outside the 1×1 path, V explicitly leaves the temporary MPR and
        // restores the saved grid context. In 1×1 the chooser owns V.
        if plain_key_pressed_once(events, egui::Key::V)
            && self.mpr.is_some()
            && self.mpr_from_grid()
        {
            self.return_from_mpr_to_grid();
        }
    }

    /// Explicit return (V or the compact mouse action) from an MPR opened
    /// from a grid to the original 2D place, layout and expansion. The MPR
    /// volume cache is released so hidden volumes do not linger in the grid.
    pub(super) fn return_from_mpr_to_grid(&mut self) -> bool {
        let Some(origin) = self.mpr.as_ref().and_then(|mpr| mpr.origin) else {
            return false;
        };
        self.flush_mpr_target();
        let restored = self.restore_2d_from_mpr();
        self.reset_mpr();
        if let ViewState::Directory(directory) = &mut self.state {
            directory
                .workspace
                .restore_context(origin.place, origin.layout, origin.expanded);
        }
        self.reset_view_geometry();
        self.reset_gestures();
        if !restored {
            let now = self.animation_clock.elapsed();
            self.sync_directory_now(now, None);
        }
        true
    }

    pub(super) fn handle_mpr_crosshair_key(&mut self) {
        // Only visibility of prepared MPR lines changes; C never starts a
        // volume load from ordinary 2D and does not touch point, cameras or W/C.
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.crosshair_visible = !mpr.crosshair_visible;
        }
    }

    /// Open the temporary single-MPR slab selector. Opening stops active
    /// gestures without changing the shown result until Apply/Enter.
    pub(super) fn open_mpr_slab_dialog(&mut self, now: Duration) -> bool {
        if self.mpr.is_none() || self.pair.is_some() || self.pair_pending.is_some() {
            return false;
        }
        let Some(dialog) = self
            .mpr
            .as_ref()
            .map(|mpr| MprSlabDialog::from_view(&mpr.view))
        else {
            return false;
        };
        self.stop_gestures_for_modal(now);
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.slab_dialog = Some(dialog);
        }
        true
    }

    pub(super) fn cancel_mpr_slab_dialog(&mut self, ctx: &egui::Context) {
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.slab_dialog = None;
        }
        ctx.memory_mut(|memory| memory.surrender_focus(mpr_slab_thickness_id()));
    }

    pub(super) fn draw_and_apply_mpr_slab_dialog(&mut self, ctx: &egui::Context) {
        let action = {
            let Some(mpr) = self.mpr.as_mut() else {
                return;
            };
            let Some(dialog) = mpr.slab_dialog.as_mut() else {
                return;
            };
            draw_mpr_slab_modal(ctx, dialog)
        };
        match action {
            MprSlabModalAction::None => {}
            MprSlabModalAction::Cancel => self.cancel_mpr_slab_dialog(ctx),
            MprSlabModalAction::Apply => {
                let _ = self.commit_mpr_slab_dialog();
            }
        }
    }

    /// Open the thick-slab selector directly from ordinary 2D. Nothing is
    /// loaded until the choice is applied with Average or MIP.
    pub(super) fn open_slab_entry_dialog(&mut self, now: Duration) -> bool {
        if self.mpr.is_some()
            || self.mpr_pending.is_some()
            || self.pair.is_some()
            || self.pair_pending.is_some()
            || self.sync_setup.is_some()
            || self.active_tool.is_some()
            || self.view_route.chooser_open()
            || self.sync_route.correction_latched().is_some()
        {
            return false;
        }
        let ViewState::Directory(directory) = &self.state else {
            self.mpr_notice =
                Some("Толстый слой из 2D недоступен: нужна открытая серия.".to_string());
            return false;
        };
        let owner = directory.workspace.active();
        if directory.view(owner).is_none()
            || directory.workspace.place(owner).session().shown().is_none()
        {
            self.mpr_notice =
                Some("Толстый слой из 2D недоступен: нет показанного кадра.".to_string());
            return false;
        }
        self.stop_gestures_for_modal(now);
        self.slab_entry_dialog = Some(MprSlabDialog::for_source_slab());
        true
    }

    pub(super) fn cancel_slab_entry_dialog(&mut self, ctx: &egui::Context) {
        self.slab_entry_dialog = None;
        ctx.memory_mut(|memory| memory.surrender_focus(mpr_slab_thickness_id()));
    }

    pub(super) fn draw_and_apply_slab_entry_dialog(&mut self, ctx: &egui::Context) {
        let action = {
            let Some(dialog) = self.slab_entry_dialog.as_mut() else {
                return;
            };
            draw_mpr_slab_modal(ctx, dialog)
        };
        match action {
            MprSlabModalAction::None => {}
            MprSlabModalAction::Cancel => self.cancel_slab_entry_dialog(ctx),
            MprSlabModalAction::Apply => {
                let _ = self.commit_slab_entry_dialog();
            }
        }
    }

    /// Commit the 2D slab draft. Average/MIP only; a valid choice starts the
    /// existing single-volume MPR loader at the exact source frame.
    pub(super) fn commit_slab_entry_dialog(&mut self) -> bool {
        let Some(dialog) = self.slab_entry_dialog.clone() else {
            return false;
        };
        let Some(thickness) = dialog.thickness_mm() else {
            if let Some(draft) = self.slab_entry_dialog.as_mut() {
                draft.error = Some("Толщина слоя: число больше 0 и не больше 100 мм.");
            }
            return false;
        };
        if dialog.mode == MprSlabMode::Normal {
            if let Some(draft) = self.slab_entry_dialog.as_mut() {
                draft.error = Some("Для входа из 2D выберите среднее или MIP.");
            }
            return false;
        }
        self.slab_entry_dialog = None;
        self.start_mpr_slab_from_2d(dialog.mode, thickness)
    }

    fn start_mpr_slab_from_2d(&mut self, mode: MprSlabMode, thickness_mm: f64) -> bool {
        if mode == MprSlabMode::Normal {
            self.mpr_notice =
                Some("Толстый слой из 2D недоступен: выберите среднее или MIP.".to_string());
            return false;
        }
        if self.mpr.is_some()
            || self.mpr_pending.is_some()
            || self.pair.is_some()
            || self.pair_pending.is_some()
        {
            self.mpr_notice = Some("Толстый слой из 2D недоступен: уже открыт MPR.".to_string());
            return false;
        }
        self.pair_notice = None;
        let linked_grid = matches!(&self.state, ViewState::Directory(directory) if directory.workspace.has_sync());
        let prepared = match &self.state {
            ViewState::Directory(directory) => {
                let owner = directory.workspace.active();
                let origin = MprOrigin {
                    place: owner,
                    layout: directory.workspace.layout(),
                    expanded: directory.workspace.expanded(),
                };
                let result: Result<
                    (MprSeriesKey, kddv_native::series::Series, MprSourceEntry),
                    String,
                > = (|| {
                    let session = directory.workspace.place(owner).session();
                    let shown = session
                        .shown()
                        .ok_or_else(|| "серия ещё не показана.".to_string())?;
                    let position = shown.position;
                    let view = directory
                        .view(owner)
                        .ok_or_else(|| "нет показанного кадра.".to_string())?;
                    let image = view.frame.image();
                    let series = session
                        .catalog()
                        .series
                        .get(position.series)
                        .cloned()
                        .ok_or_else(|| "серия не найдена.".to_string())?;
                    let geometry = self
                        .active_view_geometry()
                        .ok_or_else(|| "нет геометрии вида 2D.".to_string())?;
                    kddv_native::mpr_load::validate_mpr_series(&series)
                        .map_err(|error| error.message())?;
                    let stack = kddv_native::slice_geometry::SliceStack::from_series(&series)
                        .map_err(|error| MprLoadError::Geometry(error).message())?;
                    let plane = stack
                        .frames
                        .get(position.slice)
                        .cloned()
                        .ok_or_else(|| "исходный срез вне серии.".to_string())?;
                    let spacing = image.pixel_spacing();
                    if image.columns() != plane.columns
                        || image.rows() != plane.rows
                        || (spacing[1] - plane.column_spacing_mm()).abs() > 1e-6
                        || (spacing[0] - plane.row_spacing_mm()).abs() > 1e-6
                    {
                        return Err(
                            "кадр 2D не совпадает с точной геометрией исходного среза.".to_string()
                        );
                    }
                    let center_pixel = self
                        .visible_image_center_pixel(spacing, geometry)
                        .unwrap_or([
                            image.columns() as f64 * 0.5 - 0.5,
                            image.rows() as f64 * 0.5 - 0.5,
                        ]);
                    let center_patient =
                        plane
                            .pixel_to_patient(center_pixel[0], center_pixel[1])
                            .ok_or_else(|| "физический центр недоступен.".to_string())?;
                    let camera = self.camera();
                    let points_per_mm = camera
                        .scale(
                            geometry.viewport_width(),
                            geometry.viewport_height(),
                            image.display_width(),
                            image.display_height(),
                        )
                        .ok_or_else(|| "масштаб 2D недоступен.".to_string())?;
                    let key = MprSeriesKey {
                        generation: self.generation,
                        series: position.series,
                    };
                    let entry = MprSourceEntry {
                        source_slice: position.slice,
                        center_pixel,
                        center_patient,
                        columns: plane.columns,
                        rows: plane.rows,
                        column_spacing_mm: plane.column_spacing_mm(),
                        row_spacing_mm: plane.row_spacing_mm(),
                        position: plane.position,
                        column_dir: plane.column_dir,
                        row_dir: plane.row_dir,
                        mode,
                        thickness_mm,
                        camera,
                        points_per_mm,
                        single_window: origin.layout == Layout::Single && !origin.expanded,
                    };
                    Ok((key, series, entry))
                })();
                result.map(|(key, series, entry)| (key, series, entry, origin))
            }
            _ => Err("нужна открытая серия.".to_string()),
        };
        let (key, series, entry, origin) = match prepared {
            Ok(prepared) => prepared,
            Err(reason) => {
                self.mpr_notice = Some(format!("Толстый слой из 2D недоступен: {reason}"));
                return false;
            }
        };
        let Some(loader) = self.mpr_loader.as_ref() else {
            self.mpr_notice =
                Some("Толстый слой из 2D недоступен: нет фонового загрузчика.".to_string());
            return false;
        };
        let reserved_bytes = self.decode_worker.as_ref().map_or(0, |worker| {
            let stats = worker.stats();
            stats.used_cpu_bytes.saturating_sub(stats.mpr_reserve_bytes)
        });
        let request_id = loader.submit_with_reserve(key, series, reserved_bytes);
        self.mpr_pending = Some(MprPending {
            key,
            request_id,
            initial_projection: MprProjection::Axial,
            initial_layout: MprLayout::Single,
            origin,
            slab_entry: Some(entry),
        });
        self.mpr_notice = linked_grid.then(|| "Связь будет разорвана при входе в MPR.".to_string());
        self.reset_gestures();
        if linked_grid {
            self.sync_route.clear_correction();
            self.sync_alt_active = false;
        }
        true
    }

    /// Poll the already built slab UI while 2D stays visible. Only a fully
    /// coherent pane set transfers the view; any refusal leaves 2D untouched.
    fn poll_pending_slab_entry(&mut self, ctx: &egui::Context, now: Duration) -> bool {
        if self.mpr_prepared_ui.is_none() {
            return false;
        }
        let Some(pending) = self.mpr_pending else {
            self.mpr_prepared_ui = None;
            return false;
        };
        let origin = pending.origin;
        let (slot, values) = match &self.state {
            ViewState::Directory(directory) => {
                let place = directory.workspace.place(origin.place);
                let choice = place.window_choice();
                (choice.preset(), choice.values(&self.window_levels))
            }
            _ => {
                self.mpr_prepared_ui = None;
                self.mpr_pending = None;
                return false;
            }
        };
        let Some(ui_box) = self.mpr_prepared_ui.take() else {
            return false;
        };
        let mut ui = *ui_box;
        if let Some(failure) = ui.poll_slab(slot, values) {
            self.mpr_pending = None;
            self.mpr_notice = Some(failure.message);
            return true;
        }
        if ui.slab_pending() || !ui.valid_state() || ui.active_pane().is_none() {
            self.mpr_prepared_ui = Some(Box::new(ui));
            ctx.request_repaint_after(Duration::from_millis(16));
            return true;
        }
        let context_ok = match &self.state {
            ViewState::Directory(directory) => {
                self.generation == pending.key.generation
                    && directory.workspace.generation() == pending.key.generation
                    && directory.workspace.active() == origin.place
                    && directory.workspace.layout() == origin.layout
                    && directory.workspace.expanded() == origin.expanded
            }
            _ => false,
        };
        if !context_ok {
            self.mpr_pending = None;
            self.mpr_notice =
                Some("Толстый слой из 2D: состояние вида изменилось до готовности.".to_string());
            return true;
        }
        ui.origin = Some(origin);
        let camera = ui.cameras[ui.active_projection().index()];
        self.set_camera(camera);
        let broke_link = match &mut self.state {
            ViewState::Directory(directory) => directory.workspace.disconnect_sync(),
            _ => false,
        };
        self.mpr = Some(ui);
        self.mpr_pending = None;
        self.gestures.set_mpr_plane_mode(true);
        self.reset_gestures();
        self.mpr_notice = None;
        if broke_link {
            self.sync_route.reset();
            self.sync_alt_held = false;
            self.sync_alt_active = false;
            self.sync_directory_now(now, None);
        }
        self.flush_mpr_target();
        ctx.request_repaint();
        true
    }

    /// Commit the dialog draft. Invalid thickness keeps the dialog open with
    /// an error; a valid choice preserves point, cameras, W/C and scroll step.
    pub(super) fn commit_mpr_slab_dialog(&mut self) -> bool {
        let Some(dialog) = self.mpr.as_ref().and_then(|mpr| mpr.slab_dialog.clone()) else {
            return false;
        };
        let Some(thickness) = dialog.thickness_mm() else {
            if let Some(mpr) = self.mpr.as_mut() {
                if let Some(draft) = mpr.slab_dialog.as_mut() {
                    draft.error = Some("Толщина слоя: число больше 0 и не больше 100 мм.");
                }
            }
            return false;
        };
        let mut changed = false;
        if let Some(mpr) = self.mpr.as_mut() {
            changed |= mpr.view.set_slab_mode(dialog.mode);
            if let Ok(updated) = mpr.view.set_slab_thickness_mm(thickness) {
                changed |= updated;
            }
            mpr.slab_dialog = None;
        }
        if changed {
            self.reset_gestures();
            self.mpr_notice = None;
        }
        self.flush_mpr_target();
        true
    }

    pub(super) fn set_mpr_slab_mode(&mut self, mode: MprSlabMode) -> bool {
        let changed = self
            .mpr
            .as_mut()
            .is_some_and(|mpr| mpr.view.set_slab_mode(mode));
        if changed {
            self.reset_gestures();
            self.mpr_notice = None;
            self.flush_mpr_target();
        }
        changed
    }

    pub(super) fn step_mpr_slab_thickness_preset(&mut self, direction: i32) -> bool {
        let changed = self
            .mpr
            .as_mut()
            .is_some_and(|mpr| mpr.view.step_slab_thickness_preset(direction));
        if changed {
            self.mpr_notice = None;
            self.flush_mpr_target();
        }
        changed
    }

    pub(super) fn poll_mpr_slab(&mut self) {
        let (slot, values) = (self.window_slot(), self.current_window_values());
        let result = self
            .mpr
            .as_mut()
            .and_then(|mpr| mpr.poll_slab(slot, values));
        if let Some(failure) = result {
            self.mpr_notice = Some(failure.message);
            if failure.preserved {
                self.gestures.cancel_holds();
                self.restore_mpr_view_controls();
                self.sync_mpr_session();
            } else {
                let message = self.mpr_notice.take().unwrap_or_default();
                self.fail_mpr_to_2d(message);
            }
        }
    }

    fn start_mpr_request(&mut self, initial_projection: MprProjection, initial_layout: MprLayout) {
        if self.pair.is_some() || self.pair_pending.is_some() {
            self.mpr_notice = Some("MPR недоступна: активен парный MPR.".to_string());
            return;
        }
        self.pair_notice = None;
        let linked_grid = matches!(&self.state, ViewState::Directory(directory) if directory.workspace.has_sync());
        match &self.state {
            ViewState::Synthetic(_) | ViewState::Image(_) => {
                self.mpr_notice = Some(
                    "MPR недоступна: одиночный файл и градиент не являются объёмом.".to_string(),
                );
            }
            ViewState::Directory(directory) => {
                let owner = directory.workspace.active();
                let origin = MprOrigin {
                    place: owner,
                    layout: directory.workspace.layout(),
                    expanded: directory.workspace.expanded(),
                };
                let session = directory.workspace.place(owner).session();
                let Some(shown) = session.shown() else {
                    self.mpr_notice = Some("MPR недоступна: серия ещё не показана.".to_string());
                    return;
                };
                if directory.view(owner).is_none() {
                    self.mpr_notice = Some("MPR недоступна: нет показанного кадра.".to_string());
                    return;
                }
                let position = shown.position;
                let Some(series) = session.catalog().series.get(position.series).cloned() else {
                    self.mpr_notice = Some("MPR недоступна: серия не найдена.".to_string());
                    return;
                };
                let Some(loader) = self.mpr_loader.as_ref() else {
                    self.mpr_notice = Some("MPR недоступна: нет фонового загрузчика.".to_string());
                    return;
                };
                let key = MprSeriesKey {
                    generation: self.generation,
                    series: position.series,
                };
                // The shared 2D budget already owns hidden grid places,
                // shown frames, thumbnails and in-flight work. Subtract it
                // (apart from the MPR temporary reserve counted in the plan)
                // from the MPR volume budget so hidden windows and the cache
                // are never double-spent.
                let reserved_bytes = self.decode_worker.as_ref().map_or(0, |worker| {
                    let stats = worker.stats();
                    stats.used_cpu_bytes.saturating_sub(stats.mpr_reserve_bytes)
                });
                let request_id = loader.submit_with_reserve(key, series, reserved_bytes);
                self.mpr_pending = Some(MprPending {
                    key,
                    request_id,
                    initial_projection,
                    initial_layout,
                    origin,
                    slab_entry: None,
                });
                self.mpr_notice =
                    linked_grid.then(|| "Связь будет разорвана при входе в MPR.".to_string());
                self.reset_gestures();
                if linked_grid {
                    self.sync_route.clear_correction();
                    self.sync_alt_active = false;
                }
            }
            ViewState::Picker | ViewState::Loading | ViewState::Error { .. } => {
                self.mpr_notice = Some("MPR недоступна: нет открытой серии.".to_string());
            }
        }
    }

    pub(super) fn handle_mpr_tab(&mut self) {
        if self.mpr.is_some() {
            self.cycle_mpr_projection();
            return;
        }
        if self.mpr_pending.is_some() {
            return;
        }
        if self.try_start_pair_mpr(PairMprStart::Pair) {
            return;
        }
        self.start_mpr_request(MprProjection::Sagittal, MprLayout::Single);
    }

    pub(super) fn handle_mpr_layout_key(&mut self) {
        if self.mpr.is_some() {
            self.toggle_mpr_layout();
            return;
        }
        if let Some(pending) = &mut self.mpr_pending {
            // One loading request stays in place; only its first view changes.
            if pending.initial_layout == MprLayout::Single {
                pending.initial_layout = MprLayout::Triptych;
                pending.initial_projection = MprProjection::Axial;
            }
            return;
        }
        if self.try_start_pair_mpr(PairMprStart::Correction) {
            return;
        }
        self.start_mpr_request(MprProjection::Axial, MprLayout::Triptych);
    }

    pub(super) fn toggle_mpr_layout(&mut self) {
        if self.mpr.is_none() {
            return;
        }
        // Finish a deferred point change before the visible panel set changes.
        self.flush_mpr_target();
        let Some(mpr) = self.mpr.as_mut() else {
            return;
        };
        mpr.layout = mpr.layout.toggle();
        let active = mpr.view.active_projection();
        if let Some(geometry) = mpr.panel_geometries[active.index()] {
            self.view_geometry = Some(geometry);
        }
        self.reset_gestures();
        // Expanding to three columns prepares the newly visible planes once.
        self.flush_mpr_target();
    }

    pub(super) fn mpr_select_neighbor(&mut self, delta: i32) -> bool {
        let Some(mpr) = self.mpr.as_ref() else {
            return false;
        };
        if !mpr.layout.is_triptych() {
            return false;
        }
        let current = mpr.view.active_projection();
        let Some(target) = adjacent_projection(current, delta) else {
            return false;
        };
        self.mpr_activate_panel(target);
        true
    }

    pub(super) fn mpr_activate_panel(&mut self, projection: MprProjection) {
        let Some(mpr) = self.mpr.as_ref() else {
            return;
        };
        if !mpr.layout.is_triptych() || mpr.view.active_projection() == projection {
            return;
        }
        // A panel change is a command boundary: finish the pending point and
        // prepare all three panes at that point before switching focus.
        self.flush_mpr_target();
        let Some(mpr) = self.mpr.as_ref() else {
            return;
        };
        let old = mpr.view.active_projection();
        let new_camera = mpr.cameras[projection.index()];
        let new_geometry = mpr.panel_geometries[projection.index()];
        let old_camera = self.camera();
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.cameras[old.index()] = old_camera;
            mpr.view.set_active_projection(projection);
            mpr.pointer_panel = Some(projection);
        }
        self.set_camera(new_camera);
        if new_geometry.is_some() {
            self.view_geometry = new_geometry;
        }
        self.reset_gestures();
    }

    pub(super) fn mpr_common_info_prefix(&self) -> Option<String> {
        let mpr = self.mpr.as_ref()?;
        let ViewState::Directory(directory) = &self.state else {
            return None;
        };
        let series = directory
            .session()
            .catalog()
            .series
            .get(mpr.view.key.series)?;
        Some(series.with_info(format!(
            "MPR · {}",
            mpr.view.source_slice_label(&series.frames)
        )))
    }

    pub(super) fn mpr_panel_geometries_for_input(&self) -> [Option<ViewGeometry>; 3] {
        let mut result = [None; 3];
        let Some(mpr) = self.mpr.as_ref() else {
            return result;
        };
        if !mpr.layout.is_triptych() {
            result[mpr.active_projection().index()] = self.view_geometry;
            return result;
        }
        if mpr
            .visible_projections()
            .iter()
            .all(|projection| mpr.panel_geometries[projection.index()].is_some())
        {
            return mpr.panel_geometries;
        }
        let Some(fallback) = self.view_geometry else {
            return mpr.panel_geometries;
        };
        let full = fallback.area;
        let x1 = full.min.x + full.width() / 3.0;
        let x2 = full.min.x + full.width() * 2.0 / 3.0;
        let rects = [
            egui::Rect::from_min_max(full.min, egui::pos2(x1, full.max.y)),
            egui::Rect::from_min_max(egui::pos2(x1, full.min.y), egui::pos2(x2, full.max.y)),
            egui::Rect::from_min_max(egui::pos2(x2, full.min.y), full.max),
        ];
        for projection in MprProjection::ALL {
            let index = projection.index();
            result[index] = mpr.panel_geometries[index].or_else(|| {
                let pane = mpr.pane_for(projection)?;
                let image = pane.frame.image();
                Some(ViewGeometry {
                    area: rects[index],
                    image_width: image.display_width(),
                    image_height: image.display_height(),
                })
            });
        }
        result
    }

    pub(super) fn mpr_panel_at_pos(&self, pos: egui::Pos2) -> Option<MprProjection> {
        let mpr = self.mpr.as_ref()?;
        if !mpr.layout.is_triptych() {
            return None;
        }
        let geometries = self.mpr_panel_geometries_for_input();
        MprProjection::ALL.into_iter().find(|projection| {
            geometries[projection.index()]
                .map(|geometry| geometry.area.contains(pos))
                .unwrap_or(false)
        })
    }

    pub(super) fn mpr_activate_panel_at(&mut self, pos: egui::Pos2) -> Option<MprProjection> {
        let projection = self.mpr_panel_at_pos(pos)?;
        if self.mpr.as_ref().is_some_and(|mpr| {
            mpr.layout.is_triptych() && mpr.view.active_projection() != projection
        }) {
            self.mpr_activate_panel(projection);
        }
        let geometry = self.mpr_panel_geometries_for_input()[projection.index()];
        if self
            .mpr
            .as_ref()
            .is_some_and(|mpr| mpr.layout.is_triptych())
            && geometry.is_some()
        {
            self.view_geometry = geometry;
        }
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.pointer_panel = Some(projection);
        }
        Some(projection)
    }

    pub(super) fn mpr_restore_gesture_panel(&mut self, projection: MprProjection) {
        let Some(mpr) = self.mpr.as_ref() else {
            return;
        };
        if !mpr.layout.is_triptych() || mpr.view.active_projection() == projection {
            return;
        }
        // Keep the gesture on its original panel: finish what was already
        // requested there, then switch focus without touching the drag state.
        self.flush_mpr_target();
        let Some(mpr) = self.mpr.as_ref() else {
            return;
        };
        let old = mpr.view.active_projection();
        let new_camera = mpr.cameras[projection.index()];
        let new_geometry = mpr.panel_geometries[projection.index()];
        let old_camera = self.camera();
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.cameras[old.index()] = old_camera;
            mpr.view.set_active_projection(projection);
        }
        self.set_camera(new_camera);
        if new_geometry.is_some() {
            self.view_geometry = new_geometry;
        }
    }

    pub(super) fn mpr_clear_pointer_panel(&mut self) {
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.pointer_panel = None;
        }
    }

    pub(super) fn set_mpr_panel_geometries(&mut self, geometries: [Option<ViewGeometry>; 3]) {
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.panel_geometries = geometries;
        }
    }

    pub(super) fn prepare_mpr_triptych_overlays(&mut self) -> [ToolOverlay; 3] {
        let KddvApp {
            mpr,
            measurements,
            active_tool,
            ellipse_cache,
            viewer_settings,
            ..
        } = self;
        let mut result = [
            ToolOverlay::default(),
            ToolOverlay::default(),
            ToolOverlay::default(),
        ];
        let Some(mpr) = mpr.as_ref() else {
            return result;
        };
        let mut visible_keys = Vec::new();
        let mut required_all = Vec::new();
        for projection in MprProjection::ALL {
            let Some(pane) = mpr.pane_for(projection) else {
                continue;
            };
            let Some(key) = mpr.frame_key_for(projection) else {
                continue;
            };
            let fixed = measurements.get(key).to_vec();
            let active = active_tool
                .as_ref()
                .filter(|tool| tool.key == key)
                .map(|tool| (tool.kind, tool.draft));
            let (overlay, required) = build_tool_overlay(
                key,
                pane.frame.image(),
                &fixed,
                active,
                ellipse_cache,
                viewer_settings.density,
                viewer_settings.colors,
            );
            visible_keys.push(key);
            required_all.extend(required);
            result[projection.index()] = overlay;
        }
        ellipse_cache.retain(|cache_key, _| {
            visible_keys.contains(&cache_key.frame) && required_all.contains(cache_key)
        });
        result
    }

    pub(super) fn cycle_mpr_projection(&mut self) {
        if self.mpr.is_none() {
            return;
        }
        // Finish a deferred point change for the old projection before Tab
        // switches which plane is shown; the new projection is prepared below.
        self.flush_mpr_target();
        let Some(mpr) = self.mpr.as_ref() else {
            return;
        };
        let old = mpr.view.active_projection();
        let mut new_camera = self.camera();
        let old_camera = new_camera;
        let mut new_geometry = None;
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.cameras[old.index()] = old_camera;
            mpr.view.cycle_projection();
            let new = mpr.view.active_projection();
            new_camera = mpr.cameras[new.index()];
            new_geometry = mpr.panel_geometries[new.index()];
        }
        self.set_camera(new_camera);
        if new_geometry.is_some() {
            self.view_geometry = new_geometry;
        }
        self.reset_gestures();
        self.mpr_notice = None;
        self.flush_mpr_target();
    }

    /// Rotate around the active plane normal: positive direction is clockwise
    /// on the active image (L), negative is counter-clockwise (H), one degree
    /// per step. Rebuilds are deferred to the next frame flush.
    pub(super) fn mpr_rotate(&mut self, direction: i32, steps: u32) -> bool {
        if direction == 0 || steps == 0 {
            return false;
        }
        let Some(mpr) = self.mpr.as_mut() else {
            return false;
        };
        let angle = f64::from(direction) * f64::from(steps);
        mpr.view.rotate_active(angle)
    }

    /// Reset the orientation to the exact series basis (snapping the common
    /// point along the active base normal as defined by N11j).
    pub(super) fn mpr_reset_orientation(&mut self) -> bool {
        let Some(mpr) = self.mpr.as_mut() else {
            return false;
        };
        mpr.view.reset_orientation()
    }

    pub(super) fn mpr_move_plane(&mut self, column_delta: i32, row_delta: i32, steps: u32) -> bool {
        let Some(mpr) = self.mpr.as_mut() else {
            return false;
        };
        let steps_i = steps.min(i32::MAX as u32) as i32;
        let dc = column_delta.saturating_mul(steps_i);
        let dr = row_delta.saturating_mul(steps_i);
        if !mpr.view.move_in_plane_pixels(dc, dr) {
            return false;
        }
        true
    }

    pub(super) fn mpr_scroll(&mut self, delta: i32, steps: u32) -> bool {
        let Some(mpr) = self.mpr.as_mut() else {
            return false;
        };
        let continuing = mpr.slab_pending.as_ref().is_some_and(|pending| {
            let axis = mpr.view.active_projection();
            let previous = pending.ahead.as_ref().unwrap_or(&pending.view);
            mpr.layout == MprLayout::Single
                && mpr.last_valid_layout == MprLayout::Single
                && !mpr.view.is_oblique()
                && previous.same_display_state(&mpr.view)
                && mpr.last_valid_view.active_projection() == axis
                && mpr.last_valid_view.slab_spec() == mpr.view.slab_spec()
                && pending
                    .view
                    .plane_index(axis)
                    .cmp(&mpr.last_valid_view.plane_index(axis))
                    == delta.cmp(&0)
        });
        if !mpr.view.scroll_active(delta, steps) {
            return false;
        }
        if let Some(pending) = mpr.slab_pending.as_mut() {
            if continuing {
                pending.ahead = Some(mpr.view.clone());
            } else if pending.ahead.is_some() {
                mpr.cancel_slab_pending();
            }
        }
        if self.active_tool.is_some() {
            self.reset_gestures();
        }
        true
    }

    pub(super) fn mpr_jump_boundary(&mut self, last: bool) -> bool {
        let Some(mpr) = self.mpr.as_mut() else {
            return false;
        };
        if !mpr.view.jump_active_boundary(last) {
            return false;
        }
        if self.active_tool.is_some() {
            self.reset_gestures();
        }
        true
    }

    pub(super) fn poll_mpr(&mut self, ctx: &egui::Context, now: Duration) {
        let max_side = ctx.input(|input| input.max_texture_side);
        self.sync_mpr_texture_limits(max_side);
        self.poll_mpr_slab();
        if self.poll_pending_slab_entry(ctx, now) {
            return;
        }
        let Some(outcome) = self
            .mpr_loader
            .as_ref()
            .and_then(|loader| loader.take_result())
        else {
            return;
        };
        let Some(mut pending) = self.mpr_pending.take() else {
            return;
        };
        if pending.key != outcome.key || pending.request_id != outcome.request_id {
            self.mpr_pending = Some(pending);
            return;
        }
        let origin = pending.origin;
        // A late result from a previous owner, layout, expansion or
        // generation must never take over the grid or lose its state.
        let context_ok = match &self.state {
            ViewState::Directory(directory) => {
                self.generation == outcome.key.generation
                    && directory.workspace.generation() == outcome.key.generation
                    && directory.workspace.active() == origin.place
                    && directory.workspace.layout() == origin.layout
                    && directory.workspace.expanded() == origin.expanded
                    && directory
                        .workspace
                        .place(origin.place)
                        .session()
                        .generation()
                        == outcome.key.generation
            }
            _ => false,
        };
        if !context_ok {
            if let Some(loader) = &self.mpr_loader {
                loader.clear_cache();
            }
            return;
        }
        let volume = match outcome.result {
            Ok(volume) => volume,
            Err(error) => {
                self.mpr_notice = Some(if pending.slab_entry.is_some() {
                    format!("Толстый слой из 2D недоступен: {}", error.message())
                } else {
                    format!("MPR недоступна: {}", error.message())
                });
                return;
            }
        };
        if let Some(entry) = pending.slab_entry.clone() {
            let target = match validate_slab_source_volume(&volume, &entry) {
                Ok(point) => point,
                Err(reason) => {
                    self.mpr_notice = Some(format!("Толстый слой из 2D недоступен: {reason}"));
                    if let Some(loader) = &self.mpr_loader {
                        loader.clear_cache();
                    }
                    return;
                }
            };
            let Some(mut view) = MprView::from_patient_target(
                volume,
                outcome.key,
                target,
                MprProjection::Axial,
                None,
            ) else {
                self.mpr_notice = Some(
                    "Толстый слой из 2D недоступен: точная ориентация исходного среза недоступна."
                        .to_string(),
                );
                if let Some(loader) = &self.mpr_loader {
                    loader.clear_cache();
                }
                return;
            };
            if !source_entry_plane_matches(&view, &entry) || !view.set_slab_mode(entry.mode) {
                self.mpr_notice = Some(
                    "Толстый слой из 2D недоступен: точная геометрия исходного среза недоступна."
                        .to_string(),
                );
                if let Some(loader) = &self.mpr_loader {
                    loader.clear_cache();
                }
                return;
            }
            if let Err(error) = view.set_slab_thickness_mm(entry.thickness_mm) {
                self.mpr_notice = Some(format!(
                    "Толстый слой из 2D недоступен: {}",
                    error.message()
                ));
                if let Some(loader) = &self.mpr_loader {
                    loader.clear_cache();
                }
                return;
            }
            let mut mpr = MprUi::from_view(view, MprLayout::Single, outcome.budget_bytes);
            mpr.slab_ctx = Some(ctx.clone());
            let active = mpr.active_projection();
            let image_width = entry.columns as f64 * entry.column_spacing_mm;
            let image_height = entry.rows as f64 * entry.row_spacing_mm;
            mpr.cameras[active.index()] = if entry.single_window {
                entry.camera
            } else {
                Camera::physical(
                    entry.camera.center(),
                    entry.points_per_mm,
                    image_width,
                    image_height,
                )
                .unwrap_or_else(|| Camera::fit(image_width, image_height))
            };
            mpr.source_entry_camera = Some(entry.camera);
            mpr.set_texture_limit(max_side);
            mpr.origin = Some(origin);
            let (slot, values) = match &self.state {
                ViewState::Directory(directory) => {
                    let place = directory.workspace.place(origin.place);
                    let choice = place.window_choice();
                    (choice.preset(), choice.values(&self.window_levels))
                }
                _ => (self.window_slot(), self.current_window_values()),
            };
            if let Err(failure) = mpr.sync_frames(slot, values) {
                self.mpr_notice = Some(format!(
                    "Толстый слой из 2D недоступен: {}",
                    failure.message
                ));
                if let Some(loader) = &self.mpr_loader {
                    loader.clear_cache();
                }
                return;
            }
            pending.slab_entry = None;
            self.mpr_pending = Some(pending);
            self.mpr_prepared_ui = Some(Box::new(mpr));
            ctx.request_repaint_after(Duration::from_millis(16));
            return;
        }
        let owner = origin.place;
        let prepared = match &self.state {
            ViewState::Directory(directory) => {
                let session = directory.workspace.place(owner).session();
                let shown = session.shown().cloned();
                let frame = directory.view(owner).map(|view| view.frame.image());
                match (shown, frame) {
                    (Some(shown), Some(image)) if shown.position.series == outcome.key.series => {
                        let geometry = self.active_view_geometry();
                        let center = geometry
                            .and_then(|geometry| {
                                self.visible_image_center_pixel(image.pixel_spacing(), geometry)
                            })
                            .unwrap_or([
                                image.columns() as f64 * 0.5 - 0.5,
                                image.rows() as f64 * 0.5 - 0.5,
                            ]);
                        Some((shown.position.slice, center))
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        let Some((source_slice, center)) = prepared else {
            if let Some(loader) = &self.mpr_loader {
                loader.clear_cache();
            }
            return;
        };
        let mut mpr = MprUi::new(
            volume,
            outcome.key,
            source_slice,
            center,
            pending.initial_projection,
            pending.initial_layout,
            outcome.budget_bytes,
        );
        mpr.slab_ctx = Some(ctx.clone());
        let (slot, values) = match &self.state {
            ViewState::Directory(directory) => {
                let place = directory.workspace.place(owner);
                let choice = place.window_choice();
                (choice.preset(), choice.values(&self.window_levels))
            }
            _ => (self.window_slot(), self.current_window_values()),
        };
        mpr.set_texture_limit(max_side);
        mpr.origin = Some(origin);
        if let Err(failure) = mpr.sync_frames(slot, values) {
            self.mpr_notice = Some(failure.message);
            if let Some(loader) = &self.mpr_loader {
                loader.clear_cache();
            }
            return;
        }
        let camera = mpr.cameras[mpr.active_projection().index()];
        self.set_camera(camera);
        let broke_link = match &mut self.state {
            ViewState::Directory(directory) => directory.workspace.disconnect_sync(),
            _ => false,
        };
        self.mpr = Some(mpr);
        self.gestures.set_mpr_plane_mode(true);
        self.reset_gestures();
        self.mpr_notice = None;
        if broke_link {
            self.sync_route.reset();
            self.sync_alt_held = false;
            self.sync_alt_active = false;
            self.sync_directory_now(now, None);
        }
        self.flush_mpr_target();
        ctx.request_repaint();
    }

    pub(super) fn cancel_mpr_preparation(&mut self) -> bool {
        if self.pair_pending.is_some() {
            self.cancel_pair_preparation();
            return true;
        }
        if self.mpr_pending.is_none() {
            return false;
        }
        if let Some(loader) = &self.mpr_loader {
            loader.cancel();
            loader.clear_cache();
        }
        self.mpr_pending = None;
        self.mpr_prepared_ui = None;
        self.mpr_notice = None;
        true
    }
}

fn mpr_crosshair_overlay(
    mpr: &MprUi,
    pane: &MprPane,
    projection: MprProjection,
) -> Option<CrosshairOverlay> {
    if !mpr.crosshair_visible {
        return None;
    }
    if let Some(lines) = mpr.view.intersection_pixel_lines(projection) {
        return Some(CrosshairOverlay {
            center: lines[0].1.point,
            directions: [lines[0].1.direction, lines[1].1.direction],
        });
    }
    let center = match &pane.plane {
        Some(plane) => plane.patient_to_pixel(mpr.view.point_patient()),
        None => pane.geometry.patient_to_pixel(mpr.view.point_patient()),
    };
    Some(CrosshairOverlay {
        center,
        directions: [[1.0, 0.0], [0.0, 1.0]],
    })
}

/// Compact mouse action returning from a temporary grid-origin MPR to the
/// saved 2D grid context. It is recorded in the same pointer map as the grid
/// frame actions so a press is routed before any MPR gesture.
pub(super) fn draw_return_to_2d_action(
    ui: &egui::Ui,
    area: egui::Rect,
    pointer_map: &mut PointerMap,
) -> Option<egui::Rect> {
    if !area.width().is_finite()
        || !area.height().is_finite()
        || area.width() < 56.0
        || area.height() < 30.0
    {
        return None;
    }
    let rect = egui::Rect::from_min_size(
        egui::pos2(area.max.x - 56.0, area.min.y + 6.0),
        egui::vec2(48.0, 22.0),
    );
    let hovered = ui
        .input(|input| input.pointer.hover_pos())
        .is_some_and(|pos| rect.contains(pos));
    paint_compact_action(ui, rect, "2D", hovered);
    pointer_map.push_action(
        kddv_native::view_grid::GridRect::new(
            f64::from(rect.min.x),
            f64::from(rect.min.y),
            f64::from(rect.max.x),
            f64::from(rect.max.y),
        ),
        PointerAction::ReturnTo2D,
    );
    Some(rect)
}

pub(super) fn mpr_slab_thickness_id() -> egui::Id {
    egui::Id::unique("kddv-mpr-slab-thickness")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MprSlabModalAction {
    None,
    Cancel,
    Apply,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct MprSlabModalGeometry {
    pub(super) panel: egui::Rect,
    pub(super) mode_buttons: [(MprSlabMode, egui::Rect); 3],
    pub(super) thickness_field: egui::Rect,
    pub(super) thickness_down: egui::Rect,
    pub(super) thickness_up: egui::Rect,
    pub(super) preset_buttons: [(f64, egui::Rect); 7],
    pub(super) apply_button: egui::Rect,
    pub(super) cancel_button: egui::Rect,
}

/// Deterministic geometry so keyboard choices, mouse clicks and tests share
/// the same selector rectangles.
pub(super) fn mpr_slab_modal_geometry(screen: egui::Rect) -> MprSlabModalGeometry {
    let width = (screen.width() - 32.0).clamp(300.0, 380.0);
    let height = 300.0_f32.min(screen.height().max(0.0));
    let panel = egui::Rect::from_center_size(screen.center(), egui::vec2(width, height));
    let pad = 14.0;
    let inner_x = panel.min.x + pad;
    let inner_w = (panel.width() - pad * 2.0).max(1.0);
    let gap = 6.0;
    let mode_w = (inner_w - gap * 2.0).max(1.0) / 3.0;
    let mode_top = panel.min.y + 54.0;
    let mode_buttons = [
        (MprSlabMode::Normal, 0usize),
        (MprSlabMode::Average, 1),
        (MprSlabMode::Mip, 2),
    ]
    .map(|(mode, index)| {
        (
            mode,
            egui::Rect::from_min_size(
                egui::pos2(inner_x + index as f32 * (mode_w + gap), mode_top),
                egui::vec2(mode_w, 34.0),
            ),
        )
    });
    let thickness_top = panel.min.y + 132.0;
    let step_w = 28.0;
    let field_w = (inner_w - 92.0 - 2.0 * step_w - 2.0 * 4.0).max(60.0);
    let thickness_field = egui::Rect::from_min_size(
        egui::pos2(inner_x + 92.0, thickness_top),
        egui::vec2(field_w, 30.0),
    );
    let thickness_down = egui::Rect::from_min_size(
        egui::pos2(thickness_field.max.x + 4.0, thickness_top),
        egui::vec2(step_w, 30.0),
    );
    let thickness_up = egui::Rect::from_min_size(
        egui::pos2(thickness_down.max.x + 4.0, thickness_top),
        egui::vec2(step_w, 30.0),
    );
    let preset_top = panel.min.y + 184.0;
    let preset_gap = 4.0;
    let preset_w = (inner_w - preset_gap * 6.0).max(1.0) / 7.0;
    let preset_buttons: [(f64, egui::Rect); 7] = kddv_native::mpr_view::SLAB_THICKNESS_PRESETS_MM
        .into_iter()
        .enumerate()
        .map(|(index, preset)| {
            (
                preset,
                egui::Rect::from_min_size(
                    egui::pos2(inner_x + index as f32 * (preset_w + preset_gap), preset_top),
                    egui::vec2(preset_w, 28.0),
                ),
            )
        })
        .collect::<Vec<_>>()
        .try_into()
        .unwrap_or_else(|_| unreachable!());
    let button_gap = 8.0;
    let button_w = (inner_w - button_gap).max(1.0) / 2.0;
    let button_top = panel.max.y - 44.0;
    let cancel_button =
        egui::Rect::from_min_size(egui::pos2(inner_x, button_top), egui::vec2(button_w, 34.0));
    let apply_button = egui::Rect::from_min_size(
        egui::pos2(inner_x + button_w + button_gap, button_top),
        egui::vec2(button_w, 34.0),
    );
    MprSlabModalGeometry {
        panel,
        mode_buttons,
        thickness_field,
        thickness_down,
        thickness_up,
        preset_buttons,
        apply_button,
        cancel_button,
    }
}

pub(super) fn draw_mpr_slab_modal(
    ctx: &egui::Context,
    dialog: &mut MprSlabDialog,
) -> MprSlabModalAction {
    let screen = ctx.content_rect();
    let geometry = mpr_slab_modal_geometry(screen);
    let pointer = ctx.input(|input| input.pointer.hover_pos());
    let mut action = MprSlabModalAction::None;
    egui::Area::new(egui::Id::unique("kddv-mpr-slab-modal"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            ui.set_min_size(screen.size());
            let (backdrop, backdrop_response) =
                ui.allocate_exact_size(screen.size(), egui::Sense::click_and_drag());
            let painter = ui.painter().with_clip_rect(backdrop);
            painter.rect_filled(
                backdrop,
                egui::CornerRadius::same(0),
                egui::Color32::from_black_alpha(110),
            );
            painter.rect_filled(geometry.panel, 8.0, LOADER_BACKGROUND);
            painter.rect_stroke(
                geometry.panel,
                8.0,
                egui::Stroke::new(1.0, primary_with_alpha(0.55)),
                egui::StrokeKind::Inside,
            );
            painter.text(
                egui::pos2(geometry.panel.center().x, geometry.panel.min.y + 20.0),
                egui::Align2::CENTER_CENTER,
                "Толстый слой MPR",
                egui::FontId::proportional(15.0),
                egui::Color32::from_gray(235),
            );
            painter.text(
                egui::pos2(geometry.panel.center().x, geometry.panel.min.y + 38.0),
                egui::Align2::CENTER_CENTER,
                "Подпись панели показывает готовый результат",
                egui::FontId::proportional(10.5),
                egui::Color32::from_gray(180),
            );
            for (index, (mode, rect)) in geometry.mode_buttons.into_iter().enumerate() {
                let response = ui.interact(
                    rect,
                    egui::Id::unique(("kddv-mpr-slab-mode", index)),
                    egui::Sense::click(),
                );
                let hovered = response.hovered();
                painter.rect_filled(
                    rect,
                    4.0,
                    if hovered {
                        egui::Color32::from_rgb(57, 71, 66)
                    } else {
                        PICKER_BUTTON_BG
                    },
                );
                if mode == dialog.mode {
                    painter.rect_stroke(
                        rect,
                        4.0,
                        egui::Stroke::new(1.0, LOADER_PRIMARY),
                        egui::StrokeKind::Inside,
                    );
                }
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    format!("{} — {}", index + 1, mode.title()),
                    egui::FontId::proportional(13.0),
                    egui::Color32::from_gray(235),
                );
                if response.clicked() {
                    dialog.mode = mode;
                    dialog.error = None;
                }
            }
            painter.text(
                egui::pos2(
                    geometry.panel.min.x + 14.0,
                    geometry.thickness_field.center().y,
                ),
                egui::Align2::LEFT_CENTER,
                "Толщина, мм",
                egui::FontId::proportional(12.0),
                egui::Color32::from_gray(220),
            );
            let field = ui.put(
                geometry.thickness_field,
                egui::TextEdit::singleline(&mut dialog.thickness_text)
                    .id(mpr_slab_thickness_id())
                    .desired_width(geometry.thickness_field.width()),
            );
            if field.changed() {
                dialog.error = None;
            }
            let step_button =
                |ui: &egui::Ui, rect: egui::Rect, id: (&str, u8), label: &str| -> bool {
                    let response = ui.interact(rect, egui::Id::unique(id), egui::Sense::click());
                    paint_compact_action(ui, rect, label, response.hovered());
                    response.clicked()
                };
            let current_thickness = dialog
                .thickness_mm()
                .unwrap_or(kddv_native::mpr_view::DEFAULT_SLAB_THICKNESS_MM);
            if step_button(ui, geometry.thickness_down, ("kddv-mpr-slab-step", 0), "−") {
                dialog.set_thickness(adjusted_slab_thickness(current_thickness, -1, 1));
            }
            if step_button(ui, geometry.thickness_up, ("kddv-mpr-slab-step", 1), "+") {
                dialog.set_thickness(adjusted_slab_thickness(current_thickness, 1, 1));
            }
            for (index, (preset, rect)) in geometry.preset_buttons.into_iter().enumerate() {
                let response = ui.interact(
                    rect,
                    egui::Id::unique(("kddv-mpr-slab-preset", index)),
                    egui::Sense::click(),
                );
                let selected = dialog
                    .thickness_mm()
                    .is_some_and(|value| (value - preset).abs() < 1e-9);
                painter.rect_filled(
                    rect,
                    4.0,
                    if response.hovered() {
                        egui::Color32::from_rgb(57, 71, 66)
                    } else {
                        PICKER_BUTTON_BG
                    },
                );
                if selected {
                    painter.rect_stroke(
                        rect,
                        4.0,
                        egui::Stroke::new(1.0, LOADER_PRIMARY),
                        egui::StrokeKind::Inside,
                    );
                }
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    format_slab_input(preset),
                    egui::FontId::proportional(12.0),
                    egui::Color32::from_gray(235),
                );
                if response.clicked() {
                    dialog.set_thickness(preset);
                }
            }
            if let Some(error) = dialog.error {
                painter.text(
                    egui::pos2(geometry.panel.min.x + 14.0, geometry.panel.min.y + 220.0),
                    egui::Align2::LEFT_TOP,
                    error,
                    egui::FontId::proportional(11.5),
                    SETTINGS_ERROR_COLOR,
                );
            }
            for (rect, id, label, chosen) in [
                (
                    geometry.cancel_button,
                    ("kddv-mpr-slab-button", 0u8),
                    "Отмена (Esc)",
                    MprSlabModalAction::Cancel,
                ),
                (
                    geometry.apply_button,
                    ("kddv-mpr-slab-button", 1u8),
                    "Применить (Enter)",
                    MprSlabModalAction::Apply,
                ),
            ] {
                let response = ui.interact(rect, egui::Id::unique(id), egui::Sense::click());
                paint_compact_action(ui, rect, label, response.hovered());
                if response.clicked() {
                    action = chosen;
                }
            }
            if action == MprSlabModalAction::None && backdrop_response.clicked() {
                let outside = pointer.is_some_and(|pos| !geometry.panel.contains(pos));
                if outside {
                    action = MprSlabModalAction::Cancel;
                }
            }
        });
    action
}

/// Register only the displayed result, never a requested thickness.
pub(super) fn draw_slab_header(ui: &mut egui::Ui, slab: SlabSpec, map: &mut PointerMap) {
    let text = egui::RichText::new(slab_spec_label(slab))
        .strong()
        .color(egui::Color32::from_rgb(125, 210, 235));
    let rect = ui
        .add(egui::Label::new(text).truncate())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("Режим и толщина (X)")
        .rect
        .intersect(ui.clip_rect());
    if rect.is_positive() {
        map.push_action(
            kddv_native::view_grid::GridRect::new(
                f64::from(rect.min.x),
                f64::from(rect.min.y),
                f64::from(rect.max.x),
                f64::from(rect.max.y),
            ),
            PointerAction::OpenMprSlabMenu,
        );
    }
}

pub(super) fn draw_mpr_pane(
    ui: &mut egui::Ui,
    mpr: &MprUi,
    camera: &Camera,
    show_zoom_frame: bool,
    overlay: &ToolOverlay,
) -> ImageDraw {
    let Some(pane) = mpr.active_pane() else {
        return ImageDraw {
            showed: false,
            geometry: None,
        };
    };
    let available = ui.available_size();
    let (area, _) = ui.allocate_exact_size(available, egui::Sense::hover());
    let crosshair = mpr_crosshair_overlay(mpr, pane, mpr.active_projection());
    let texture = pane.texture_id();
    draw_frame_image_in_area(
        ui,
        &pane.frame,
        texture,
        camera,
        show_zoom_frame,
        overlay,
        area,
        crosshair,
    )
}

#[allow(clippy::too_many_arguments)]
fn draw_mpr_panel(
    ui: &mut egui::Ui,
    pane: &MprPane,
    label: &str,
    camera: &Camera,
    show_zoom_frame: bool,
    overlay: &ToolOverlay,
    area: egui::Rect,
    active: bool,
    crosshair: Option<CrosshairOverlay>,
) -> ImageDraw {
    let texture = pane.texture_id();
    let drawn = draw_frame_image_in_area(
        ui,
        &pane.frame,
        texture,
        camera,
        show_zoom_frame,
        overlay,
        area,
        crosshair,
    );
    let panel_painter = ui.painter().with_clip_rect(area);
    let border = if active {
        egui::Stroke::new(2.0, LOADER_PRIMARY)
    } else {
        egui::Stroke::new(1.0, egui::Color32::from_white_alpha(28))
    };
    panel_painter.rect_stroke(area, 0.0, border, egui::StrokeKind::Inside);
    let font = egui::FontId::proportional(11.0);
    let galley = panel_painter.layout_no_wrap(
        label.to_owned(),
        font,
        egui::Color32::from_rgb(232, 240, 236),
    );
    let pad = egui::vec2(4.0, 2.0);
    let label_rect =
        egui::Rect::from_min_size(area.min + egui::vec2(6.0, 6.0), galley.size() + pad * 2.0);
    if area.width() > 0.0 && area.height() > 0.0 && label_rect.intersects(area) {
        panel_painter.rect_filled(
            label_rect,
            2.0,
            egui::Color32::from_rgba_premultiplied(8, 8, 10, 190),
        );
        panel_painter.galley(
            label_rect.min + pad,
            galley,
            egui::Color32::from_rgb(232, 240, 236),
        );
    }
    drawn
}

/// Draw the three equal vertical columns. Returns the active panel geometry,
/// all panel geometries and whether any image was shown.
pub(super) fn draw_mpr_triptych(
    ui: &mut egui::Ui,
    mpr: &MprUi,
    overlays: &[ToolOverlay; 3],
    show_zoom_frame: bool,
) -> (bool, [Option<ViewGeometry>; 3], Option<ViewGeometry>) {
    let full = ui.available_rect_before_wrap();
    let _ = ui.allocate_rect(full, egui::Sense::hover());
    let width = full.width();
    let x1 = full.min.x + width / 3.0;
    let x2 = full.min.x + width * 2.0 / 3.0;
    let y_max = full.max.y;
    let rects = [
        egui::Rect::from_min_max(full.min, egui::pos2(x1, y_max)),
        egui::Rect::from_min_max(egui::pos2(x1, full.min.y), egui::pos2(x2, y_max)),
        egui::Rect::from_min_max(egui::pos2(x2, full.min.y), egui::pos2(full.max.x, y_max)),
    ];
    let mut geometries = [None; 3];
    let mut active_geometry = None;
    let mut showed = false;
    let active = mpr.active_projection();
    for projection in MprProjection::ALL {
        let index = projection.index();
        let Some(pane) = mpr.pane_for(projection) else {
            continue;
        };
        let label = mpr.view.projection_label(projection);
        let crosshair = mpr_crosshair_overlay(mpr, pane, projection);
        let drawn = draw_mpr_panel(
            ui,
            pane,
            &label,
            &mpr.cameras[index],
            show_zoom_frame,
            &overlays[index],
            rects[index],
            projection == active,
            crosshair,
        );
        geometries[index] = drawn.geometry;
        if projection == active {
            active_geometry = drawn.geometry;
        }
        showed |= drawn.showed;
    }
    (showed, geometries, active_geometry)
}

/// Clip one infinite straight crosshair line through `center` to `clip`
/// with a symmetric gap around the common point. `direction` is in screen
/// points; rows point down, so rotated oblique intersections keep their true
/// screen angle. Returns `None` when the center or direction is invalid or
/// outside the visible panel.
pub(super) fn crosshair_line_segments(
    clip: egui::Rect,
    center: egui::Pos2,
    direction: egui::Vec2,
    gap: f32,
) -> Option<Vec<[egui::Pos2; 2]>> {
    if !center.x.is_finite()
        || !center.y.is_finite()
        || !direction.x.is_finite()
        || !direction.y.is_finite()
        || !gap.is_finite()
        || gap < 0.0
        || clip.width() <= 0.0
        || clip.height() <= 0.0
        || !clip.contains(center)
    {
        return None;
    }
    let length = direction.x.hypot(direction.y);
    if !length.is_finite() || length <= 0.0 {
        return None;
    }
    let dir = egui::vec2(direction.x / length, direction.y / length);
    let mut t_min = f32::NEG_INFINITY;
    let mut t_max = f32::INFINITY;
    for (component, origin, low, high) in [
        (dir.x, center.x, clip.min.x, clip.max.x),
        (dir.y, center.y, clip.min.y, clip.max.y),
    ] {
        if component.abs() <= f32::EPSILON {
            if origin < low || origin > high {
                return None;
            }
            continue;
        }
        let first = (low - origin) / component;
        let second = (high - origin) / component;
        let (near, far) = if first <= second {
            (first, second)
        } else {
            (second, first)
        };
        t_min = t_min.max(near);
        t_max = t_max.min(far);
    }
    if !t_min.is_finite() || !t_max.is_finite() || t_max <= t_min {
        return None;
    }
    let clamp = |point: egui::Pos2| {
        egui::pos2(
            point.x.clamp(clip.min.x, clip.max.x),
            point.y.clamp(clip.min.y, clip.max.y),
        )
    };
    let mut segments = Vec::with_capacity(2);
    if t_min < -gap {
        let end = (-gap).min(t_max);
        if end > t_min {
            segments.push([
                clamp(egui::pos2(
                    center.x + t_min * dir.x,
                    center.y + t_min * dir.y,
                )),
                clamp(egui::pos2(center.x + end * dir.x, center.y + end * dir.y)),
            ]);
        }
    }
    if t_max > gap {
        let start = gap.max(t_min);
        if t_max > start {
            segments.push([
                clamp(egui::pos2(
                    center.x + start * dir.x,
                    center.y + start * dir.y,
                )),
                clamp(egui::pos2(
                    center.x + t_max * dir.x,
                    center.y + t_max * dir.y,
                )),
            ]);
        }
    }
    Some(segments)
}

/// Screen segments for the orthogonal MPR crosshair: two thin axis-aligned
/// lines through `center` with a small gap around it, clipped to `clip`.
/// Returns `None` when the common point is outside the visible panel.
pub(super) fn crosshair_segments(
    clip: egui::Rect,
    center: egui::Pos2,
    gap: f32,
) -> Option<Vec<[egui::Pos2; 2]>> {
    if !center.x.is_finite()
        || !center.y.is_finite()
        || !gap.is_finite()
        || gap < 0.0
        || clip.width() <= 0.0
        || clip.height() <= 0.0
        || !clip.contains(center)
    {
        return None;
    }
    let mut segments = Vec::with_capacity(4);
    if center.y - gap > clip.min.y {
        segments.push([
            egui::pos2(center.x, clip.min.y),
            egui::pos2(center.x, center.y - gap),
        ]);
    }
    if center.y + gap < clip.max.y {
        segments.push([
            egui::pos2(center.x, center.y + gap),
            egui::pos2(center.x, clip.max.y),
        ]);
    }
    if center.x - gap > clip.min.x {
        segments.push([
            egui::pos2(clip.min.x, center.y),
            egui::pos2(center.x - gap, center.y),
        ]);
    }
    if center.x + gap < clip.max.x {
        segments.push([
            egui::pos2(center.x + gap, center.y),
            egui::pos2(clip.max.x, center.y),
        ]);
    }
    Some(segments)
}
