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
    /// Owner, layout and expansion returned by `V` or a fallback.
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
    layout: MprLayout,
    view: MprView,
    ahead: Option<MprView>,
}

impl MprSlabPending {
    fn follows(&self, view: &MprView, layout: MprLayout) -> bool {
        self.layout == layout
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
        let accelerated = if request.key.visible.iter().flatten().count() == 1 {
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
        draw::mpr_crosshair_overlay(self, pane, projection)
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
            "Измерения недоступны на слое {} ({}); вернитесь к обычному срезу (Shift+R).",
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

    pub(super) fn has_deferred_slab_step(&self) -> bool {
        self.slab_pending
            .as_ref()
            .is_some_and(|pending| pending.follows(&self.view, self.layout))
    }

    fn sync_slab_frames(&mut self, slab: SlabSpec) -> Result<(), MprSyncFailure> {
        // Repeated UI flushes need no plane plans for an unchanged request
        // or a deferred target. The latter is planned once after publication.
        if self.slab_pending.as_ref().is_some_and(|pending| {
            pending.layout == self.layout && pending.view.same_display_state(&self.view)
        }) || self.has_deferred_slab_step()
        {
            return Ok(());
        }
        let (key, mut planes) = match self.planned_slab_planes(slab) {
            Ok(planned) => planned,
            Err(message) => return Err(self.sync_failure(message)),
        };
        // The key describes the whole display, the worker only gets missing images.
        planes.retain(|plane| !self.slab_shown(plane.projection, plane.plane.identity(), slab));
        if planes.is_empty() {
            self.cancel_slab_pending();
            for (projection, geometry) in key.visible.iter().flatten() {
                self.plane_keys[projection.index()] = Some(*geometry);
            }
            self.last_valid_view = self.view.clone();
            self.last_valid_layout = self.layout;
            self.valid_state = true;
            return Ok(());
        }
        if self
            .slab_pending
            .as_ref()
            .is_some_and(|pending| pending.key == key)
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
            layout: self.layout,
            view: self.view.clone(),
            ahead: None,
        });
        Ok(())
    }

    fn slab_shown(&self, projection: MprProjection, key: PlaneGeometryKey, slab: SlabSpec) -> bool {
        self.panes[projection.index()].as_ref().is_some_and(|pane| {
            pane.projection == projection
                && pane.geometry_key == Some(key)
                && pane.slab == Some(slab)
        })
    }

    fn publish_slab_panes(
        &mut self,
        key: MprSlabRequestKey,
        responses: Vec<MprSlabPlaneResponse>,
        slab: SlabSpec,
        slot: WindowSlot,
        values: WindowValues,
    ) -> Option<MprSyncFailure> {
        let visible = self.visible_projections();
        // Recheck retained panes before committing any changes (including after rollback).
        let covered = visible.iter().all(|&projection| {
            let index = projection.index();
            let Some((_, geometry)) = key.visible[index] else {
                return false;
            };
            match responses.iter().find(|r| r.projection == projection) {
                Some(r) => r.plane.identity() == geometry,
                None => self.slab_shown(projection, geometry, slab),
            }
        });
        if !covered {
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
        let previous_view = self.last_valid_view.clone();
        let previous_layout = self.last_valid_layout;
        let previous_keys = self.plane_keys;
        let previous_valid = self.valid_state;
        let mut old_panes: [Option<Option<MprPane>>; 3] = [None, None, None];
        let mut updated_keys = self.plane_keys;
        for projection in &visible {
            let index = projection.index();
            if updates[index].is_some() {
                old_panes[index] = Some(self.panes[index].take());
            }
            updated_keys[index] = key.visible[index].map(|(_, geometry)| geometry);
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
                    if let Some(error) =
                        self.publish_slab_panes(response.key, planes, slab, slot, values)
                    {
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
            Ok(planes) => self.publish_slab_panes(response.key, planes, slab, slot, values),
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

mod controller;
mod draw;

pub(super) use draw::*;
