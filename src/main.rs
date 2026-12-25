#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui;
use kddv_native::camera::{self, Camera, CameraKey};
use kddv_native::decode::{
    checked_frame_pixels, DecodeDispatcher as DecodeWorker, DecodeFailure, RequestAddress,
    SubmitOutcome, WorkerResponse,
};
use kddv_native::dicom::LoadError;
use kddv_native::frame::{
    self, FrameState, WindowChoice, WindowLevel, WindowLevels, WindowSlot, WindowValues,
};
use kddv_native::gesture::{GestureAction, GestureController, GestureInput, ViewerKey};
use kddv_native::help;
use kddv_native::loader::{self, LoadingVisual};
use kddv_native::measure::{
    self, cross_axis_direction, cross_label_step_mm, cross_tick_step_mm, ellipse_stats,
    CobbAngleMeasurement, CrossRulerMeasurement, EllipseMeasurement, EllipseStats, FrameKey,
    LineDraft, LineMeasurement, Measurement, MeasurementStore, CROSS_MIN_LABEL_GAP_POINTS,
    CROSS_MIN_TICK_GAP_POINTS,
};
use kddv_native::mpr_load::{MprLoader, MprSeriesKey};
use kddv_native::mpr_view::{MprProjection, MprView};
use kddv_native::open::{LoadedTarget, OpenPool, OpenProgressSnapshot};
use kddv_native::picker::{
    self, ListPool, PickerActivate, PickerHistory, PickerModel, PickerWorkdir,
};
use kddv_native::scroll::{ScrollTiming, ScrollTrace};
use kddv_native::series::NO_SERIES_MESSAGE;
use kddv_native::series_list::{
    compact_series_label, study_count, SeriesKey, SeriesListModel, SeriesListTarget,
};
use kddv_native::session::{
    fits_texture, DecodeResponse, PairMprSession, ResponseOutcome, Session,
};
use kddv_native::settings::{self, DensityMetrics, SaveError, ViewerSettings};
use kddv_native::sync_route::{LinkStatus, SyncMenuAction, SyncRoute};
use kddv_native::sync_setup::SyncSetupDraft;
use kddv_native::sync_view::SyncBaseline;
use kddv_native::thumbnail::{fit_rect_size, middle_frame_index, ThumbnailJob, Thumbnails};
use kddv_native::view_grid::PlaceRects;
use kddv_native::view_route::{PointerAction, PointerMap, PointerRegionKind, ViewRoute};
use kddv_native::workspace::{Layout, PlaceId, Workspace};

mod app_frame;
mod slice_nav;
mod study_ui;

mod measure_ui;
use measure_ui::*;
mod measure_panel;
use measure_panel::*;

mod place_ui;
use place_ui::*;

mod mpr_ui;
use mpr_ui::*;

#[allow(dead_code)]
mod mpr_pair_ui;
use mpr_pair_ui::*;

#[allow(dead_code)]
mod mpr_pair_nav;
use mpr_pair_nav::*;

#[allow(dead_code)]
mod mpr_pair_correction;
use mpr_pair_correction::*;

mod mpr_pair_mode;
use mpr_pair_mode::*;

mod picker_ui;
use picker_ui::draw_picker;

mod series_list_ui;
use series_list_ui::*;

mod settings_ui;
use settings_ui::*;

mod decode_ui;
mod dialogs_ui;
use dialogs_ui::*;
mod slab_gesture;
mod slab_stats;
mod view_place;
mod viewer_input;
use view_place::GridPointerRoute;

mod view_route_ui;
use view_route_ui::*;

mod sync_menu_ui;
mod sync_setup_ui;
use sync_menu_ui::*;

mod sync_controls_ui;

mod cursor;
use cursor::*;

const WINDOW_TITLE: &str = "KDDV";
const BACKGROUND: egui::Color32 = egui::Color32::from_rgb(20, 20, 22);
const PICKER_BUTTON_BG: egui::Color32 = egui::Color32::from_rgb(46, 52, 64);
// `--background: 160 25% 6%` and `--primary: 150 52% 67%` from kddv-theme.css.
const LOADER_BACKGROUND: egui::Color32 = egui::Color32::from_rgb(11, 19, 17);
const LOADER_PRIMARY: egui::Color32 = egui::Color32::from_rgb(127, 215, 171);
const LOADER_REPAINT: Duration = Duration::from_millis(33);
const SETTINGS_ERROR_COLOR: egui::Color32 = egui::Color32::from_rgb(242, 150, 150);
const SETTINGS_VALIDATION_ERROR: &str =
    "Проверьте значения: задержка 0-600 мс, интервал 4-120 мс, шаг зума 1-10 %.";
const SETTINGS_SAVE_ERROR: &str = "Не удалось сохранить настройки. Изменения не применены.";
const SETTINGS_DENSITY_ERROR: &str = "Выберите хотя бы один показатель плотности.";
const WINDOWS_SAVE_ERROR: &str = "Не удалось сохранить окна. Изменения не применены.";
const WINDOW_NAME_ERROR: &str = "Название: 1-40 символов, одна строка без управляющих символов.";
const WINDOW_WIDTH_ERROR: &str = "Ширина W: целое число 1-32000.";
const WINDOW_CENTER_ERROR: &str = "Центр C: целое число от -32000 до 32000.";
// KDDV holds Z frame highlight: hsl(42 95% 60%) from app-config.js.
const DOUBLE_CLICK_MS: u64 = 300;
const CLICK_MAX_DIST: f32 = 6.0;
/// Two physical G presses within this monotonic interval jump to the first
/// slice; later presses start a new pair. No timer or repaint is scheduled.
const GG_PAIR_WINDOW_MS: u64 = 700;
const DECODE_BUDGET_MESSAGE: &str = "Недостаточно памяти для кадра";

#[derive(Debug, PartialEq, Eq)]
enum Startup {
    Picker,
    Synthetic,
    File(PathBuf),
    Error(&'static str),
}

#[derive(Debug, PartialEq, Eq)]
struct CliArgs {
    startup: Startup,
    trace: bool,
    scroll_trace: bool,
}

fn parse_args<I>(args: I) -> CliArgs
where
    I: IntoIterator<Item = OsString>,
{
    let dashdash = OsStr::new("--");
    let trace_flag = OsStr::new("--startup-trace");
    let scroll_trace_flag = OsStr::new("--scroll-trace");
    let synthetic_flag = OsStr::new("--synthetic");
    let mut trace = false;
    let mut scroll_trace = false;
    let mut synthetic = false;
    let mut end_of_options = false;
    let mut path: Option<PathBuf> = None;
    let mut error: Option<&'static str> = None;

    for arg in args {
        if !end_of_options {
            if arg.as_os_str() == dashdash {
                end_of_options = true;
                continue;
            }
            if arg.as_os_str() == trace_flag {
                trace = true;
                continue;
            }
            if arg.as_os_str() == scroll_trace_flag {
                scroll_trace = true;
                continue;
            }
            if arg.as_os_str() == synthetic_flag {
                synthetic = true;
                continue;
            }
            if arg.to_str().is_some_and(|text| text.starts_with('-')) {
                if error.is_none() {
                    error = Some("Неизвестный флаг");
                }
                continue;
            }
        }
        if path.is_some() {
            if error.is_none() {
                error = Some("Лишние аргументы");
            }
        } else {
            path = Some(PathBuf::from(arg));
        }
    }

    let startup = if let Some(message) = error {
        Startup::Error(message)
    } else if synthetic && path.is_some() {
        Startup::Error("--synthetic не сочетается с путём")
    } else if synthetic {
        Startup::Synthetic
    } else if let Some(path) = path {
        Startup::File(path)
    } else {
        Startup::Picker
    };
    CliArgs {
        startup,
        trace,
        scroll_trace,
    }
}

struct LoadedView {
    frame: FrameState,
    texture: egui::TextureHandle,
}

struct DirectoryView {
    workspace: Workspace,
    /// Place one, kept under the historical field name for the 1×1 path and
    /// existing tests. Places two–four are stored in `other_views`.
    shown: Option<LoadedView>,
    other_views: [Option<LoadedView>; 3],
    skipped: usize,
    sources_total: usize,
    sources_failed: usize,
}

impl DirectoryView {
    fn session(&self) -> &Session {
        self.workspace.active_session()
    }

    fn session_mut(&mut self) -> &mut Session {
        self.workspace.active_session_mut()
    }

    fn view(&self, place: PlaceId) -> Option<&LoadedView> {
        if place == PlaceId::ONE {
            self.shown.as_ref()
        } else {
            self.other_views[place.index() - 1].as_ref()
        }
    }

    fn view_mut(&mut self, place: PlaceId) -> &mut Option<LoadedView> {
        if place == PlaceId::ONE {
            &mut self.shown
        } else {
            &mut self.other_views[place.index() - 1]
        }
    }

    fn active_view(&self) -> Option<&LoadedView> {
        self.view(self.workspace.active())
    }
}

/// Cursor gesture started on the image viewport. The start camera and pointer
/// are kept so every move recomputes from the gesture start, not by summing
/// incremental deltas. Left-button slice dragging accumulates increments and
/// keeps the last pointer Y plus the unused distance remainder.
#[derive(Clone, Copy, Debug, PartialEq)]
struct LinkedZoomStart {
    place: PlaceId,
    baseline: SyncBaseline,
    anchor_local_mm: [f64; 2],
    offset_points: [f64; 2],
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum PointerGesture {
    Zoom {
        anchor: [f64; 2],
        start_camera: Camera,
        start_pointer: [f64; 2],
        linked: Option<LinkedZoomStart>,
    },
    Pan {
        start_camera: Camera,
        start_pointer: [f64; 2],
        linked: Option<SyncBaseline>,
    },
    Scroll {
        last_y: f64,
        remainder: f64,
    },
    /// MPR crosshair center drag: move the common point by whole pixels like
    /// Shift+H/J/K/L, keeping the other planes on exact source grids.
    MprCrosshairMove {
        last_pointer: [f64; 2],
        remainder: [f64; 2],
        pixels_per_point: [f64; 2],
    },
    /// MPR crosshair line drag: rotate the planes around the active normal
    /// like R+H/L, following the pointer angle around the common point.
    MprCrosshairRotate {
        center: [f64; 2],
        last_angle_deg: f64,
    },
    /// Held correction modifier (or menu latch): change only the active
    /// linked place's depth correction like a slice drag.
    CorrectionScroll {
        place: PlaceId,
        last_y: f64,
        remainder: f64,
    },
    /// Held correction modifier (or menu latch): shift only the active
    /// linked place in-plane from the drag-start correction baseline.
    CorrectionShift {
        place: PlaceId,
        start_pointer: [f64; 2],
        baseline: [f64; 3],
    },
    /// Linked pair MPR common physical pan (middle drag).
    PairPan {
        start_pointer: [f64; 2],
        last_pointer: [f64; 2],
    },
    /// Linked pair MPR common physical zoom around the pointer anchor.
    PairZoom {
        last_pointer_y: f64,
        anchor: [f64; 2],
        viewport: [f64; 2],
    },
    /// Held Alt in pair view: change only the active date's depth.
    PairCorrectionScroll {
        place: PlaceId,
        last_y: f64,
        remainder: f64,
    },
    /// Held Alt in pair view: shift only the active date in-plane.
    PairCorrectionShift {
        place: PlaceId,
        last_pointer: [f64; 2],
    },
    ToolDrag,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct WindowDragAnchor {
    pointer: [f64; 2],
    base: WindowValues,
}

/// Logical points per slice for left-button dragging, as in OHIF `StackScroll`:
/// one slice per `max(2, viewport_height / max(slice_count, 8))`.
fn slice_drag_threshold(viewport_height: f64, slice_count: usize) -> f64 {
    if !viewport_height.is_finite() || viewport_height <= 0.0 {
        return 2.0;
    }
    (viewport_height / slice_count.max(8) as f64).max(2.0)
}

/// Fold one pointer Y increment into whole slice steps toward zero and the
/// unused remainder. The caller applies series boundaries.
fn accumulate_slice_drag(remainder: f64, dy: f64, threshold: f64) -> (i32, f64) {
    if !remainder.is_finite() || !dy.is_finite() || !threshold.is_finite() || threshold <= 0.0 {
        return (0, 0.0);
    }
    let total = remainder + dy;
    if !total.is_finite() {
        return (0, 0.0);
    }
    let raw = (total / threshold).trunc();
    let steps = if raw >= f64::from(i32::MAX) {
        i32::MAX
    } else if raw <= f64::from(i32::MIN) {
        i32::MIN
    } else {
        raw as i32
    };
    let rest = total - f64::from(steps) * threshold;
    (steps, if rest.is_finite() { rest } else { 0.0 })
}

#[derive(Clone, Copy, Debug)]
struct MiddleClick {
    at: Duration,
    pos: egui::Pos2,
}

enum ViewState {
    Picker,
    Synthetic(LoadedView),
    Loading,
    Image(LoadedView),
    Directory(DirectoryView),
    Error {
        message: &'static str,
        skipped: Option<usize>,
        sources_total: usize,
        sources_failed: usize,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PickerInput {
    Move(i32),
    Activate,
    Up,
    OpenFile,
    OpenFolder,
    ToggleMark,
    ClearMarks,
    EnterDirectory,
    Back,
    SetWorkingDirectory,
    ClearWorkingDirectory,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum UiAction {
    ResetToPicker,
    PickerSelect(usize),
    PickerActivate(usize),
    PickerToggleMark(usize),
    OpenLayer,
    OpenSeriesList,
    OpenSeriesListAt(PlaceId),
}

fn parse_window_width(text: &str) -> Option<u32> {
    let text = text.trim();
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let value: u32 = text.parse().ok()?;
    frame::window_width_is_valid(value).then_some(value)
}

fn parse_window_center(text: &str) -> Option<i32> {
    let text = text.trim();
    let digits = text.strip_prefix('-').unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let value: i32 = text.parse().ok()?;
    frame::window_center_is_valid(value).then_some(value)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum WindowField {
    Name,
    Width,
    Center,
}

impl WindowField {
    const ALL: [Self; 3] = [Self::Name, Self::Width, Self::Center];

    const fn label(self) -> &'static str {
        match self {
            Self::Name => "название",
            Self::Width => "ширина W",
            Self::Center => "центр C",
        }
    }

    const fn message(self) -> &'static str {
        match self {
            Self::Name => WINDOW_NAME_ERROR,
            Self::Width => WINDOW_WIDTH_ERROR,
            Self::Center => WINDOW_CENTER_ERROR,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WindowDraftIssue {
    slot: WindowSlot,
    field: WindowField,
}

impl WindowDraftIssue {
    fn text(self) -> String {
        format!(
            "Клавиша {} — {}: {}",
            self.slot.number(),
            self.field.label(),
            self.field.message()
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowsDialogError {
    Field(WindowDraftIssue),
    Save,
}

impl WindowsDialogError {
    fn text(self) -> String {
        match self {
            Self::Field(issue) => issue.text(),
            Self::Save => WINDOWS_SAVE_ERROR.to_string(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct WindowRowDraft {
    slot: WindowSlot,
    name: String,
    width: String,
    center: String,
}

impl WindowRowDraft {
    fn from_level(slot: WindowSlot, level: &WindowLevel) -> Self {
        Self {
            slot,
            name: level.name().to_string(),
            width: level.width().to_string(),
            center: level.center().to_string(),
        }
    }

    fn cell_issue(&self, field: WindowField) -> Option<WindowDraftIssue> {
        let invalid = match field {
            WindowField::Name => !frame::window_name_is_valid(&self.name),
            WindowField::Width => parse_window_width(&self.width).is_none(),
            WindowField::Center => parse_window_center(&self.center).is_none(),
        };
        invalid.then_some(WindowDraftIssue {
            slot: self.slot,
            field,
        })
    }

    fn parsed(&self) -> Result<WindowLevel, WindowDraftIssue> {
        for field in WindowField::ALL {
            if let Some(issue) = self.cell_issue(field) {
                return Err(issue);
            }
        }
        let width = parse_window_width(&self.width).expect("validated width");
        let center = parse_window_center(&self.center).expect("validated center");
        WindowLevel::new(self.name.as_str(), width, center).ok_or(WindowDraftIssue {
            slot: self.slot,
            field: WindowField::Name,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct WindowsDialog {
    rows: Vec<WindowRowDraft>,
    error: Option<WindowsDialogError>,
}

impl WindowsDialog {
    fn new(levels: &WindowLevels) -> Self {
        Self {
            rows: levels
                .slots()
                .map(|slot| WindowRowDraft::from_level(slot, levels.level(slot)))
                .collect(),
            error: None,
        }
    }

    fn reset_defaults(&mut self) {
        *self = Self::new(&WindowLevels::default());
    }

    fn available(&self, slot: WindowSlot) -> bool {
        WindowSlot::EXTRA.contains(&slot) && !self.rows.iter().any(|row| row.slot == slot)
    }

    fn add(&mut self, slot: WindowSlot) {
        if self.available(slot) {
            self.rows.push(WindowRowDraft {
                slot,
                name: String::new(),
                width: String::new(),
                center: String::new(),
            });
            self.rows.sort_by_key(|row| row.slot);
            self.error = None;
        }
    }

    fn remove(&mut self, slot: WindowSlot) {
        if WindowSlot::EXTRA.contains(&slot) {
            self.rows.retain(|row| row.slot != slot);
            self.error = None;
        }
    }

    #[cfg(test)]
    fn cell_issue(&self, slot: WindowSlot, field: WindowField) -> Option<WindowDraftIssue> {
        self.rows
            .iter()
            .find(|row| row.slot == slot)?
            .cell_issue(field)
    }

    fn parsed(&self) -> Result<WindowLevels, WindowDraftIssue> {
        let mut levels = WindowLevels::default();
        for row in &self.rows {
            levels.set(row.slot, row.parsed()?);
        }
        Ok(levels)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowsModalAction {
    None,
    Apply,
    Cancel,
}

fn window_field_id(slot: WindowSlot, field: WindowField) -> egui::Id {
    egui::Id::unique(("kddv-window-cell", slot, field))
}

fn release_windows_focus(ctx: &egui::Context) {
    ctx.memory_mut(|memory| {
        for slot in WindowSlot::all() {
            for field in WindowField::ALL {
                memory.surrender_focus(window_field_id(slot, field));
            }
        }
    });
}

struct KddvApp {
    state: ViewState,
    picker: PickerModel,
    picker_refresh_at: Option<Duration>,
    picker_fallback: Option<PathBuf>,
    workdir: PickerWorkdir,
    workdir_notice_until: Duration,
    picker_history: PickerHistory,
    pending_picker_folder: Option<PathBuf>,
    open_pool: Option<OpenPool>,
    list_pool: Option<ListPool>,
    decode_worker: Option<DecodeWorker>,
    generation: u64,
    single_window: WindowChoice,
    window_levels: WindowLevels,
    w_held: bool,
    z_mouse_held: bool,
    zoom_y: Option<f64>,
    w_anchor: Option<WindowDragAnchor>,
    last_pointer_pos: Option<[f64; 2]>,
    trace_start: Option<Instant>,
    show_info: bool,
    first_frame_logged: bool,
    scroll_to_selection: bool,
    animation_clock: Instant,
    loader_visual: Option<LoadingVisual>,
    gestures: GestureController,
    single_camera: Camera,
    single_camera_key: Option<CameraKey>,
    view_geometry: Option<ViewGeometry>,
    view_geometries: [Option<ViewGeometry>; 4],
    view_geometry_layout: Option<Layout>,
    view_geometry_expanded: bool,
    view_place_rects: Option<PlaceRects>,
    pointer_map: PointerMap,
    view_route: ViewRoute,
    measurements: MeasurementStore,
    measurement_nav: Option<MeasurementNav>,
    measurement_panel_scroll: bool,
    measurements_panel: bool,
    measurements_panel_rect: Option<egui::Rect>,
    active_tool: Option<ActiveTool>,
    tool_drag: Option<ToolDragState>,
    preserve_cross_scroll: bool,
    ellipse_cache: HashMap<EllipseCacheKey, EllipseStats>,
    pointer_gesture: Option<PointerGesture>,
    last_middle_click: Option<MiddleClick>,
    grid_click: view_place::GridClick,
    gg_prefix: Option<Duration>,
    scroll_trace: ScrollTrace,
    viewer_settings: ViewerSettings,
    cursor_auto_hide: CursorAutoHide,
    help_modal: Option<HelpDialog>,
    series_list_modal: Option<SeriesListDialog>,
    thumbnails: Thumbnails,
    thumbnail_textures: HashMap<SeriesKey, egui::TextureHandle>,
    settings_modal: Option<ScrollSettingsDialog>,
    settings_path: Option<PathBuf>,
    windows_modal: Option<WindowsDialog>,
    windows_path: Option<PathBuf>,
    mpr_loader: Option<MprLoader>,
    mpr_pending: Option<MprPending>,
    // Active 2D series, idle deadline and last attempted request.
    mpr_warmup: Option<(MprSeriesKey, Duration, Option<u64>)>,
    mpr: Option<MprUi>,
    max_texture_side: usize,
    mpr_notice: Option<String>,
    /// Thick-slab selector opened directly from ordinary 2D.
    slab_entry_dialog: Option<MprSlabDialog>,
    slab_hold: Option<slab_gesture::SlabHold>,
    /// Prepared slab UI waiting for its first coherent pane set; 2D stays
    /// visible until it is ready.
    mpr_prepared_ui: Option<Box<MprUi>>,
    /// Linked two-date MPR and its active-date correction triptych.
    pair: Option<PairMprController>,
    pair_pending: Option<PairMprPending>,
    pair_session: PairMprSession,
    pair_notice: Option<String>,
    /// Temporary anchor placement draft over the 2D grid; never a persistent
    /// panel and destroyed without restore on a generation change.
    sync_setup: Option<SyncSetupDraft>,
    /// Transient link menu and correction latch, plus the held Alt state used
    /// for per-place depth/shift correction.
    sync_route: SyncRoute,
    sync_alt_held: bool,
    sync_alt_active: bool,
}

impl KddvApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
        startup: Startup,
        trace_start: Option<Instant>,
        scroll_trace_enabled: bool,
    ) -> Self {
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        mpr_ui::install_slab_device(cc);
        let list_wake = {
            let ctx = cc.egui_ctx.clone();
            move || ctx.request_repaint()
        };
        let open_wake = {
            let ctx = cc.egui_ctx.clone();
            move || ctx.request_repaint()
        };
        let list_pool = ListPool::spawn(list_wake);
        let open_pool = OpenPool::spawn(open_wake);
        let decode_ctx = cc.egui_ctx.clone();
        let decode_worker = DecodeWorker::spawn(move || decode_ctx.request_repaint());
        let mpr_wake = {
            let ctx = cc.egui_ctx.clone();
            move || ctx.request_repaint()
        };
        let mpr_loader = MprLoader::spawn(mpr_wake);
        let thumbnail_wake = {
            let ctx = cc.egui_ctx.clone();
            move || ctx.request_repaint()
        };
        let thumbnails = Thumbnails::spawn(0, thumbnail_wake);
        let workdir = PickerWorkdir::load(picker::working_directory_file_path());
        let (start_dir, fallback) =
            picker::start_directories_with(workdir.directory().map(PathBuf::from));
        let settings_path = settings::config_file_path();
        let viewer_settings = settings_path
            .as_deref()
            .map(settings::load_from)
            .unwrap_or_default();
        let windows_path = settings::windows_config_file_path();
        let window_levels = windows_path
            .as_deref()
            .map(settings::load_windows_from)
            .unwrap_or_default();
        let mut app = Self {
            state: ViewState::Picker,
            picker: PickerModel::new(start_dir.clone()),
            picker_refresh_at: None,
            picker_fallback: fallback,
            workdir,
            workdir_notice_until: Duration::ZERO,
            picker_history: PickerHistory::default(),
            pending_picker_folder: None,
            open_pool,
            list_pool,
            decode_worker,
            generation: 0,
            single_window: WindowChoice::default(),
            window_levels,
            w_held: false,
            z_mouse_held: false,
            zoom_y: None,
            w_anchor: None,
            last_pointer_pos: None,
            trace_start,
            show_info: true,
            first_frame_logged: false,
            scroll_to_selection: false,
            animation_clock: Instant::now(),
            loader_visual: None,
            gestures: GestureController::new(viewer_settings.timing),
            single_camera: Camera::default(),
            single_camera_key: None,
            view_geometry: None,
            view_geometries: [None; 4],
            view_geometry_layout: None,
            view_geometry_expanded: false,
            view_place_rects: None,
            pointer_map: PointerMap::default(),
            view_route: ViewRoute::default(),
            measurements: MeasurementStore::default(),
            measurement_nav: None,
            measurement_panel_scroll: false,
            measurements_panel: false,
            measurements_panel_rect: None,
            active_tool: None,
            tool_drag: None,
            preserve_cross_scroll: false,
            ellipse_cache: HashMap::new(),
            pointer_gesture: None,
            last_middle_click: None,
            grid_click: Default::default(),
            gg_prefix: None,
            scroll_trace: ScrollTrace::new(scroll_trace_enabled),
            viewer_settings,
            cursor_auto_hide: CursorAutoHide::default(),
            help_modal: None,
            series_list_modal: None,
            thumbnails,
            thumbnail_textures: HashMap::new(),
            settings_modal: None,
            settings_path,
            windows_modal: None,
            windows_path,
            mpr_loader,
            mpr_pending: None,
            mpr_warmup: None,
            mpr: None,
            max_texture_side: usize::MAX,
            mpr_notice: None,
            slab_entry_dialog: None,
            slab_hold: None,
            mpr_prepared_ui: None,
            pair: None,
            pair_pending: None,
            pair_session: PairMprSession::new(),
            pair_notice: None,
            sync_setup: None,
            sync_route: SyncRoute::new(),
            sync_alt_held: false,
            sync_alt_active: false,
        };

        match startup {
            Startup::Picker => {
                app.submit_picker_request(start_dir, true);
            }
            Startup::Synthetic => {
                let frame = FrameState::from_image_with_window(
                    frame::synthetic_image(),
                    app.window_slot(),
                    app.current_window_values(),
                );
                let mut camera = Camera::default();
                camera.reset_fit(
                    frame.image().display_width(),
                    frame.image().display_height(),
                );
                app.single_camera = camera;
                app.single_camera_key = Some(CameraKey::Synthetic);
                let texture = cc.egui_ctx.load_texture(
                    "synthetic-frame",
                    gray_image(&frame),
                    egui::TextureOptions::LINEAR,
                );
                app.state = ViewState::Synthetic(LoadedView { frame, texture });
            }
            Startup::File(path) => {
                app.open_study(path);
            }
            Startup::Error(message) => {
                app.state = ViewState::Error {
                    message,
                    skipped: None,
                    sources_total: 0,
                    sources_failed: 0,
                };
            }
        }
        app
    }

    fn submit_picker_request(&mut self, path: PathBuf, keep_fallback: bool) {
        if !keep_fallback {
            self.picker_fallback = None;
        }
        let id = self.picker.request(path.clone());
        if let Some(pool) = &self.list_pool {
            pool.submit(id, path);
        } else {
            self.picker.apply_result(id, Err(LoadError::Io));
            self.picker_fallback = None;
        }
        self.scroll_to_selection = true;
    }

    fn request_picker_directory(&mut self, path: PathBuf) {
        self.submit_picker_request(path, false);
    }

    fn reset_w_gesture(&mut self) {
        self.z_mouse_held = false;
        self.zoom_y = None;
        self.w_held = false;
        self.w_anchor = None;
    }

    fn reset_gestures(&mut self) {
        self.gestures.reset();
        self.gestures.set_tool_mode(false);
        self.gestures.set_tool_slice_keys(false);
        self.gestures
            .set_mpr_plane_mode(self.mpr.is_some() || self.pair.is_some());
        self.active_tool = None;
        self.tool_drag = None;
        self.preserve_cross_scroll = false;
        self.pointer_gesture = None;
        self.last_middle_click = None;
        self.grid_click = Default::default();
        self.gg_prefix = None;
        self.slab_hold = None;
        self.reset_w_gesture();
        self.view_route.end_capture();
    }

    fn reset_scroll_abort(&mut self, now: Duration) {
        let was_slice = self.gestures.is_slice_active();
        self.reset_gestures();
        if was_slice {
            self.scroll_trace.end_hold(now, false);
        }
        self.scroll_trace.discard_pending();
    }

    fn has_viewer_image(&self) -> bool {
        if self.mpr.is_some() || self.pair.is_some() {
            return true;
        }
        match &self.state {
            ViewState::Synthetic(_) | ViewState::Image(_) => true,
            ViewState::Directory(directory) => directory.active_view().is_some(),
            ViewState::Picker | ViewState::Loading | ViewState::Error { .. } => false,
        }
    }

    fn current_frame_key(&self) -> Option<FrameKey> {
        if let Some(key) = self.mpr_frame_key() {
            return Some(key);
        }
        if self.pair.is_some() {
            return self.active_pair_frame_key();
        }
        match &self.state {
            ViewState::Synthetic(_) => Some(FrameKey::Synthetic),
            ViewState::Image(_) => Some(FrameKey::File(self.generation)),
            ViewState::Directory(directory) => directory
                .workspace
                .active_place()
                .session()
                .shown()
                .map(|shown| FrameKey::Series {
                    generation: self.generation,
                    series: shown.position.series,
                    slice: shown.position.slice,
                }),
            ViewState::Picker | ViewState::Loading | ViewState::Error { .. } => None,
        }
    }

    fn current_image_meta(&self) -> Option<(FrameKey, [f64; 2], usize, usize)> {
        if let Some(meta) = self.mpr_image_meta() {
            return Some(meta);
        }
        if self.pair.is_some() {
            return self.active_pair_image_meta();
        }
        let key = self.current_frame_key()?;
        let image = match &self.state {
            ViewState::Synthetic(view) | ViewState::Image(view) => view.frame.image(),
            ViewState::Directory(directory) => directory.active_view()?.frame.image(),
            ViewState::Picker | ViewState::Loading | ViewState::Error { .. } => return None,
        };
        Some((key, image.pixel_spacing(), image.columns(), image.rows()))
    }

    fn active_tool_on_shown_frame(&self) -> bool {
        self.active_tool
            .as_ref()
            .is_some_and(|tool| Some(tool.key) == self.current_frame_key())
    }

    fn visible_image_center_pixel(
        &self,
        spacing: [f64; 2],
        geometry: ViewGeometry,
    ) -> Option<[f64; 2]> {
        let vw = geometry.viewport_width();
        let vh = geometry.viewport_height();
        let camera = self.camera();
        let rect = camera.screen_rect(vw, vh, geometry.image_width, geometry.image_height)?;
        let min_x = rect.min[0].max(0.0).min(vw);
        let max_x = rect.max[0].clamp(0.0, vw);
        let min_y = rect.min[1].max(0.0).min(vh);
        let max_y = rect.max[1].clamp(0.0, vh);
        if max_x <= min_x || max_y <= min_y {
            return None;
        }
        let local = [(min_x + max_x) * 0.5, (min_y + max_y) * 0.5];
        let physical =
            camera.image_point_at(local, vw, vh, geometry.image_width, geometry.image_height)?;
        Some(measure::physical_to_pixel(physical, spacing))
    }

    fn pointer_image_pixel(&self, pos: egui::Pos2, geometry: ViewGeometry) -> Option<[f64; 2]> {
        let (_, spacing, columns, rows) = self.current_image_meta()?;
        let local = [
            f64::from(pos.x - geometry.area.min.x),
            f64::from(pos.y - geometry.area.min.y),
        ];
        let physical = self.camera().image_point_at(
            local,
            geometry.viewport_width(),
            geometry.viewport_height(),
            geometry.image_width,
            geometry.image_height,
        )?;
        if physical[0] < 0.0
            || physical[1] < 0.0
            || physical[0] > geometry.image_width
            || physical[1] > geometry.image_height
        {
            return None;
        }
        Some(measure::clamp_pixel(
            measure::physical_to_pixel(physical, spacing),
            columns,
            rows,
        ))
    }

    fn current_info_prefix(&self) -> Option<String> {
        if let Some(info) = self.mpr_info_prefix(true) {
            return Some(info);
        }
        if self.pair.is_some() {
            return None;
        }
        match &self.state {
            ViewState::Synthetic(_) => Some("SYNTHETIC".to_string()),
            ViewState::Image(view) => Some(single_file_info_prefix(view.frame.image())),
            ViewState::Directory(directory) => {
                if directory.session().is_out_of_coverage() {
                    let series = directory.session().assigned_series()?;
                    return compact_series_label(directory.workspace.catalog(), series);
                }
                let shown = directory.session().shown()?;
                let view = directory.active_view()?;
                let series = directory
                    .workspace
                    .catalog()
                    .series
                    .get(shown.position.series)?;
                Some(
                    series.with_info(directory_info_prefix(
                        shown.position.series + 1,
                        directory.session().series_count(),
                        shown.position.slice + 1,
                        directory
                            .session()
                            .series_frame_count(shown.position.series),
                        view.frame.image().instance_number(),
                    )),
                )
            }
            ViewState::Picker | ViewState::Loading | ViewState::Error { .. } => None,
        }
    }

    fn current_image_ref(&self) -> Option<&kddv_native::frame::Image> {
        if let Some(image) = self.mpr_image_ref() {
            return Some(image);
        }
        if self.pair.is_some() {
            return self.active_pair_image();
        }
        match &self.state {
            ViewState::Synthetic(view) | ViewState::Image(view) => Some(view.frame.image()),
            ViewState::Directory(directory) => {
                directory.session().shown()?;
                directory.active_view().map(|view| view.frame.image())
            }
            ViewState::Picker | ViewState::Loading | ViewState::Error { .. } => None,
        }
    }

    fn physical_screen_pos(
        &self,
        physical: [f64; 2],
        geometry: ViewGeometry,
    ) -> Option<egui::Pos2> {
        let local = self.camera().viewport_point_of(
            physical,
            geometry.viewport_width(),
            geometry.viewport_height(),
            geometry.image_width,
            geometry.image_height,
        )?;
        Some(egui::pos2(
            geometry.area.min.x + local[0] as f32,
            geometry.area.min.y + local[1] as f32,
        ))
    }

    fn pixel_screen_pos(&self, point: [f64; 2], geometry: ViewGeometry) -> Option<egui::Pos2> {
        let (_, spacing, _, _) = self.current_image_meta()?;
        let physical = measure::pixel_to_physical(point, spacing);
        self.physical_screen_pos(physical, geometry)
    }

    fn begin_camera_for_frame(
        &mut self,
        key: CameraKey,
        image_width: f64,
        image_height: f64,
    ) -> bool {
        if self.camera_key() == Some(key) {
            return false;
        }
        self.camera_mut().reset_fit(image_width, image_height);
        self.set_camera_key(Some(key));
        self.pointer_gesture = None;
        true
    }

    fn begin_camera_for_place(
        &mut self,
        place: PlaceId,
        key: CameraKey,
        image_width: f64,
        image_height: f64,
    ) -> bool {
        let active = match &self.state {
            ViewState::Directory(directory) => Some(directory.workspace.active()),
            _ => None,
        };
        let linked_route = self.mpr.is_none()
            && self.mpr_pending.is_none()
            && self.pair.is_none()
            && self.pair_pending.is_none()
            && self.sync_setup.is_none()
            && matches!(&self.state, ViewState::Directory(directory)
                if directory.workspace.sync_is_member(place)
                    && directory.workspace.sync_view().is_some());
        let mut same_linked_series = false;
        let changed = if let ViewState::Directory(directory) = &mut self.state {
            if linked_route {
                let cameras_changed = directory.workspace.apply_sync_cameras();
                let target = directory.workspace.place_mut(place);
                let key_changed = target.camera_key() != Some(key);
                same_linked_series = !key_changed;
                if key_changed {
                    target.set_camera_key(Some(key));
                }
                cameras_changed || key_changed
            } else {
                let target = directory.workspace.place_mut(place);
                if target.camera_key() == Some(key) {
                    false
                } else {
                    target.camera_mut().reset_fit(image_width, image_height);
                    target.set_camera_key(Some(key));
                    true
                }
            }
        } else {
            false
        };
        // A new plane (including a neighbour's) may change the linked camera,
        // but the ongoing depth drag only depends on the viewport height.
        let depth_drag = matches!(
            self.pointer_gesture,
            Some(
                PointerGesture::Scroll { .. }
                    | PointerGesture::CorrectionScroll { .. }
                    | PointerGesture::PairCorrectionScroll { .. }
            )
        );
        if changed && active == Some(place) && !(same_linked_series && depth_drag) {
            self.pointer_gesture = None;
        }
        changed
    }

    fn zoom_camera(&mut self, direction: i32, steps: u32) -> bool {
        self.zoom_camera_by_factor(camera::zoom_factor(
            direction,
            steps,
            self.viewer_settings.zoom_step_percent,
        ))
    }

    fn zoom_camera_by_factor(&mut self, factor: f64) -> bool {
        let Some(geometry) = self.active_view_geometry() else {
            return false;
        };
        if self.sync_correction_place().is_some() {
            return false;
        }
        if let Some(changed) = self.pair_zoom_camera(factor) {
            return changed;
        }
        if let Some(place) = self.ensure_linked_camera() {
            let anchor = if self.sync_setup.is_some() {
                geometry.center_anchor()
            } else {
                self.tool_anchor_viewport()
                    .unwrap_or_else(|| geometry.center_anchor())
            };
            let viewport = [geometry.viewport_width(), geometry.viewport_height()];
            let ViewState::Directory(directory) = &mut self.state else {
                return false;
            };
            return directory
                .workspace
                .sync_zoom_at_viewport(place, factor, viewport, anchor)
                .unwrap_or(false);
        }
        let anchor = if self.sync_setup.is_some() {
            geometry.center_anchor()
        } else {
            self.tool_anchor_viewport()
                .unwrap_or_else(|| geometry.center_anchor())
        };
        let mut camera = self.camera();
        let changed = camera.zoom_by_factor(
            factor,
            geometry.image_width,
            geometry.image_height,
            geometry.viewport_width(),
            geometry.viewport_height(),
            anchor,
        );
        self.set_camera(camera);
        self.sync_pair_from_app_camera();
        changed
    }

    fn pan_camera(&mut self, dx: i32, dy: i32, steps: u32) -> bool {
        let Some(geometry) = self.active_view_geometry() else {
            return false;
        };
        let step = if self.sync_setup.is_some() {
            camera::PAN_STEP_POINTS / 4.0
        } else {
            camera::PAN_STEP_POINTS
        };
        let mut dx_points = f64::from(dx) * step * f64::from(steps);
        let mut dy_points = f64::from(dy) * step * f64::from(steps);
        // Invert only keyboard panning, immediately before applying the
        // movement; middle-button dragging and zoom keep their own directions.
        if self.viewer_settings.invert_pan {
            dx_points = -dx_points;
            dy_points = -dy_points;
        }
        if let Some(changed) = self.pair_pan_camera(dx_points, dy_points) {
            return changed;
        }
        if let Some(place) = self.sync_correction_place() {
            let ViewState::Directory(directory) = &mut self.state else {
                return false;
            };
            return directory
                .workspace
                .sync_adjust_shift_by_points(place, dx_points, dy_points);
        }
        if self.ensure_linked_camera().is_some() {
            let ViewState::Directory(directory) = &mut self.state else {
                return false;
            };
            return directory
                .workspace
                .sync_pan_by_points(dx_points, dy_points)
                .unwrap_or(false);
        }
        let mut camera = self.camera();
        let changed = camera.pan_by_points(
            dx_points,
            dy_points,
            geometry.image_width,
            geometry.image_height,
            geometry.viewport_width(),
            geometry.viewport_height(),
        );
        self.set_camera(camera);
        self.sync_pair_from_app_camera();
        changed
    }

    fn apply_camera_action(&mut self, action: GestureAction, steps: u32) -> bool {
        match action {
            GestureAction::Zoom(direction) => self.zoom_camera(direction, steps),
            GestureAction::Pan(dx, dy) => self.pan_camera(dx, dy, steps),
            GestureAction::Slice(_)
            | GestureAction::Tool(..)
            | GestureAction::MovePoint(..)
            | GestureAction::Rotate(_) => false,
        }
    }

    fn reset_camera_to_fit(&mut self) -> bool {
        let Some(geometry) = self.active_view_geometry() else {
            return false;
        };
        if let Some(changed) = self.pair_reset_camera(geometry) {
            return changed;
        }
        if let Some(place) = self.ensure_linked_camera() {
            let viewport = [geometry.viewport_width(), geometry.viewport_height()];
            let ViewState::Directory(directory) = &mut self.state else {
                return false;
            };
            return directory
                .workspace
                .sync_reset_view(place, viewport)
                .unwrap_or(false);
        }
        let before = self.camera();
        let mut camera = before;
        camera.reset_fit(geometry.image_width, geometry.image_height);
        self.set_camera(camera);
        self.mpr_store_active_camera();
        camera != before
    }

    fn linked_zoom_start(
        &mut self,
        geometry: ViewGeometry,
        anchor: [f64; 2],
    ) -> Option<LinkedZoomStart> {
        let place = self.ensure_linked_camera()?;
        let viewport = [geometry.viewport_width(), geometry.viewport_height()];
        let ViewState::Directory(directory) = &self.state else {
            return None;
        };
        let baseline = directory.workspace.sync_baseline()?;
        let anchor_local_mm = directory
            .workspace
            .sync_local_at_viewport(place, viewport, anchor)?;
        let offset_points = [anchor[0] - viewport[0] * 0.5, anchor[1] - viewport[1] * 0.5];
        Some(LinkedZoomStart {
            place,
            baseline,
            anchor_local_mm,
            offset_points,
        })
    }

    fn linked_pan_baseline(&mut self) -> Option<SyncBaseline> {
        let _ = self.ensure_linked_camera()?;
        let ViewState::Directory(directory) = &self.state else {
            return None;
        };
        directory.workspace.sync_baseline()
    }

    /// Leader's physical screen scale at link confirmation, from its current
    /// camera and actual drawn viewport. Missing geometry falls back to the
    /// legacy scale-less install used by library tests.
    fn sync_leader_physical_scale(&self, leader: PlaceId) -> Option<f64> {
        let ViewState::Directory(directory) = &self.state else {
            return None;
        };
        let geometry = self.view_geometries[leader.index()].or_else(|| {
            if directory.workspace.layout() == Layout::Single {
                self.view_geometry
            } else {
                None
            }
        })?;
        let (image_width, image_height) = match directory.view(leader) {
            Some(view) => {
                let image = view.frame.image();
                (image.display_width(), image.display_height())
            }
            None => (geometry.image_width, geometry.image_height),
        };
        let camera = directory.workspace.place(leader).camera();
        camera.scale(
            geometry.viewport_width(),
            geometry.viewport_height(),
            image_width,
            image_height,
        )
    }

    /// Space fits only the active camera; an old keyboard/mouse camera
    /// motion must not overwrite the reset on the next repeat or pointer move.
    fn fit_current_slice_camera(&mut self) -> bool {
        if matches!(
            self.gestures.active_action(),
            Some(GestureAction::Zoom(_)) | Some(GestureAction::Pan(..))
        ) {
            self.gestures.cancel_holds();
        }
        if matches!(
            self.pointer_gesture,
            Some(PointerGesture::Zoom { .. }) | Some(PointerGesture::Pan { .. })
        ) {
            self.pointer_gesture = None;
        }
        self.last_middle_click = None;
        self.reset_camera_to_fit()
    }

    /// Ruler and Cobb angle keep the previous Space meaning (switch the
    /// active end or line; while waiting for the first point they create no
    /// line and do not change the camera). Otherwise Space fits the current
    /// slice.
    fn space_keeps_ruler_priority(&self) -> bool {
        self.active_tool_on_shown_frame()
            && self
                .active_tool
                .is_some_and(|tool| matches!(tool.kind, ToolKind::Ruler | ToolKind::CobbAngle))
    }

    fn flush_scroll_trace(&mut self) {
        for summary in self.scroll_trace.flush() {
            eprintln!("{summary}");
        }
    }

    fn can_open_scroll_settings(&self) -> bool {
        match &self.state {
            ViewState::Picker | ViewState::Synthetic(_) | ViewState::Image(_) => true,
            ViewState::Directory(directory) => directory.active_view().is_some(),
            ViewState::Loading | ViewState::Error { .. } => false,
        }
    }

    fn can_open_help(&self) -> bool {
        match &self.state {
            ViewState::Picker
            | ViewState::Synthetic(_)
            | ViewState::Image(_)
            | ViewState::Error { .. } => true,
            ViewState::Directory(directory) => {
                directory.active_view().is_some() || directory.session().error_message().is_some()
            }
            ViewState::Loading => false,
        }
    }

    /// F2 is available in the picker and wherever an image/series is shown,
    /// but not during loading or on the error screen, same as F12.
    fn can_open_windows(&self) -> bool {
        self.can_open_scroll_settings()
    }

    fn current_window_values(&self) -> WindowValues {
        self.window_choice().values(&self.window_levels)
    }

    fn current_window_display(&self) -> String {
        let level = self.window_levels.level(self.window_slot());
        format!("{} {}", level.name(), self.current_window_values().label())
    }

    /// Apply a manual W/C correction to the shown frame only. The saved
    /// presets and both config files stay untouched; the frame is re-rendered
    /// from cached HU, and only new integer values touch the texture.
    fn apply_manual_window(&mut self, values: WindowValues) -> bool {
        if self.current_window_values() == values {
            return false;
        }
        self.window_choice_mut().set_manual(values);
        self.propagate_sync_window_choice();
        let slot = self.window_slot();
        self.apply_window_to_views(slot, values)
    }

    fn apply_window_drag_move(&mut self, pointer: [f64; 2], geometry: ViewGeometry) {
        let pos = egui::pos2(pointer[0] as f32, pointer[1] as f32);
        if !geometry.area.contains(pos) {
            // Leaving the image pauses the correction without a jump; the next
            // point inside becomes a fresh anchor from the current values.
            self.w_anchor = None;
            return;
        }
        match self.w_anchor {
            Some(anchor) => {
                let target = frame::adjust_window_from_anchor(anchor.base, anchor.pointer, pointer);
                self.apply_manual_window(target);
            }
            None => {
                self.w_anchor = Some(WindowDragAnchor {
                    pointer,
                    base: self.current_window_values(),
                });
            }
        }
    }

    fn apply_window_to_views(&mut self, slot: WindowSlot, values: WindowValues) -> bool {
        let mut changed = false;
        if let Some(mpr) = &mut self.mpr {
            changed |= mpr.apply_window(slot, values);
        }
        changed |= self.pair_apply_window(slot, values);
        let levels = &self.window_levels;
        match &mut self.state {
            ViewState::Synthetic(view) | ViewState::Image(view) => {
                if view.frame.set_preset(slot, values) {
                    view.texture
                        .set(gray_image(&view.frame), egui::TextureOptions::LINEAR);
                    changed = true;
                }
            }
            ViewState::Directory(directory) => {
                let active = directory.workspace.active();
                for place_id in PlaceId::ALL {
                    let (place_slot, place_values) = if place_id == active {
                        (slot, values)
                    } else {
                        let choice = directory.workspace.place(place_id).window_choice();
                        (choice.preset(), choice.values(levels))
                    };
                    if let Some(view) = directory.view_mut(place_id) {
                        if view.frame.set_preset(place_slot, place_values) {
                            view.texture
                                .set(gray_image(&view.frame), egui::TextureOptions::LINEAR);
                            changed = true;
                        }
                    }
                }
            }
            ViewState::Picker | ViewState::Loading | ViewState::Error { .. } => {}
        }
        changed
    }

    fn set_window_slot(&mut self, slot: WindowSlot) {
        let values = self.window_levels.level(slot).values();
        self.window_choice_mut().set_preset(slot);
        self.propagate_sync_window_choice();
        self.w_anchor = None;
        self.apply_window_to_views(slot, values);
    }
}

fn sync_thumbnail_textures(
    ctx: &egui::Context,
    thumbnails: &Thumbnails,
    textures: &mut HashMap<SeriesKey, egui::TextureHandle>,
) {
    textures.retain(|key, _| thumbnails.cache_contains(key));
    for (key, thumbnail) in thumbnails.entries() {
        if textures.contains_key(key) {
            continue;
        }
        let image = egui::ColorImage::from_gray(
            [thumbnail.width(), thumbnail.height()],
            thumbnail.pixels(),
        );
        let texture = ctx.load_texture("series-thumbnail", image, egui::TextureOptions::LINEAR);
        textures.insert(key.clone(), texture);
    }
}

fn gray_image(frame: &FrameState) -> egui::ColorImage {
    let image = frame.image();
    let size = [image.columns(), image.rows()];
    if image.coverage().is_none() {
        return egui::ColorImage::from_gray(size, frame.pixels());
    }
    let mut pixels = Vec::with_capacity(frame.pixels().len());
    for (index, &gray) in frame.pixels().iter().enumerate() {
        if image.is_covered_index(index) {
            pixels.push(egui::Color32::from_gray(gray));
        } else {
            pixels.push(BACKGROUND);
        }
    }
    egui::ColorImage::new(size, pixels)
}

fn primary_with_alpha(opacity: f32) -> egui::Color32 {
    let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    egui::Color32::from_rgba_unmultiplied(
        LOADER_PRIMARY.r(),
        LOADER_PRIMARY.g(),
        LOADER_PRIMARY.b(),
        alpha,
    )
}

fn draw_loading_mark(
    painter: &egui::Painter,
    area: egui::Rect,
    visual: &mut LoadingVisual,
    snapshot: OpenProgressSnapshot,
    now: f64,
) {
    visual.update(snapshot.total, snapshot.done, now);
    let pad = 8.0;
    let max_scale = loader::LOGICAL_WIDTH / loader::VIEWBOX_WIDTH;
    let available_w = (area.width() - 2.0 * pad).max(0.0);
    let available_h = (area.height() - 2.0 * pad).max(0.0);
    let scale = max_scale
        .min(available_w / loader::VIEWBOX_WIDTH)
        .min(available_h / loader::VIEWBOX_HEIGHT);
    if !scale.is_finite() || scale <= 0.0 {
        return;
    }

    let mark_size = egui::vec2(
        loader::VIEWBOX_WIDTH * scale,
        loader::VIEWBOX_HEIGHT * scale,
    );
    let origin = egui::pos2(
        area.center().x - mark_size.x * 0.5,
        area.center().y - mark_size.y * 0.5,
    );
    let frame = loader::FRAME;
    let frame_rect = egui::Rect::from_min_size(
        origin + egui::vec2(frame.x * scale, frame.y * scale),
        egui::vec2(frame.width * scale, frame.height * scale),
    );
    painter.rect_stroke(
        frame_rect,
        frame.radius * scale,
        egui::Stroke::new(
            loader::FRAME_STROKE_WIDTH * scale,
            primary_with_alpha(loader::FRAME_STROKE_OPACITY),
        ),
        egui::StrokeKind::Middle,
    );
    for (index, key) in loader::KEYS.iter().enumerate() {
        let rect = egui::Rect::from_min_size(
            origin + egui::vec2(key.x * scale, key.y * scale),
            egui::vec2(key.width * scale, key.height * scale),
        );
        // Preserve the SVG's fractional key widths and gaps at every DPI.
        painter.add(
            egui::epaint::RectShape::filled(
                rect,
                loader::KEY_RADIUS * scale,
                primary_with_alpha(visual.opacity(index, now)),
            )
            .with_round_to_pixels(false),
        );
    }
}

fn draw_loading_screen(
    ui: &mut egui::Ui,
    snapshot: OpenProgressSnapshot,
    visual: &mut LoadingVisual,
    now: f64,
    actions: &mut Vec<UiAction>,
) -> bool {
    let full = ui.available_rect_before_wrap();
    ui.painter().rect_filled(full, 0.0, LOADER_BACKGROUND);
    // Keep the keyboard centred on the window, not the space below a toolbar.
    let (back, response) = ui.allocate_exact_size(egui::vec2(40.0, 40.0), egui::Sense::click());
    let opacity = if response.hovered() { 1.0 } else { 0.5 };
    ui.painter().arrow(
        back.center() + egui::vec2(8.0, 0.0),
        egui::vec2(-16.0, 0.0),
        egui::Stroke::new(1.6, primary_with_alpha(opacity)),
    );
    if response
        .on_hover_text("Сменить исследование (F5)")
        .clicked()
    {
        actions.push(UiAction::ResetToPicker);
    }
    let area = full.shrink2(egui::vec2(0.0, back.height()));
    draw_loading_mark(ui.painter(), area, visual, snapshot, now);
    visual.is_animating(now)
}

fn windows_modal_width(screen: egui::Rect) -> f32 {
    (screen.width() - 24.0).clamp(280.0, 460.0)
}

fn windows_modal_body_height(screen: egui::Rect) -> f32 {
    (screen.height() - 180.0).max(72.0)
}

struct WindowsColumns {
    key: f32,
    name: f32,
    width: f32,
    center: f32,
}

fn windows_columns(available_width: f32) -> WindowsColumns {
    let spacing = 6.0;
    let key = 20.0;
    let number = ((available_width - key - spacing * 3.0) * 0.20).clamp(50.0, 72.0);
    let name = (available_width - key - number * 2.0 - spacing * 3.0).max(48.0);
    WindowsColumns {
        key,
        name,
        width: number,
        center: number,
    }
}

fn draw_window_text_cell(
    ui: &mut egui::Ui,
    id: egui::Id,
    text: &mut String,
    width: f32,
    align: egui::Align2,
    invalid: bool,
) -> bool {
    let response = ui.add(
        egui::TextEdit::singleline(text)
            .id(id)
            .desired_width(width)
            .align(align)
            .text_color(egui::Color32::from_rgb(232, 240, 236)),
    );
    if invalid {
        ui.painter().rect_stroke(
            response.rect.expand(1.0),
            2.0,
            egui::Stroke::new(1.0, SETTINGS_ERROR_COLOR),
            egui::StrokeKind::Inside,
        );
    }
    response.changed()
}

fn draw_windows_modal(ctx: &egui::Context, dialog: &mut WindowsDialog) -> WindowsModalAction {
    // Full-window backdrop on the middle layer blocks pointers to the picker
    // or image underneath; the window itself sits on the foreground layer.
    let screen = ctx.content_rect();
    egui::Area::new(egui::Id::unique("kddv-windows-backdrop"))
        .order(egui::Order::Middle)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            ui.set_min_size(screen.size());
            let (rect, _) = ui.allocate_exact_size(screen.size(), egui::Sense::click_and_drag());
            ui.painter().rect_filled(
                rect,
                egui::CornerRadius::same(0),
                egui::Color32::from_black_alpha(110),
            );
        });

    let modal_width = windows_modal_width(screen);
    let max_body_height = windows_modal_body_height(screen);
    let mut action = WindowsModalAction::None;
    let frame = egui::Frame::new()
        .fill(LOADER_BACKGROUND)
        .stroke(egui::Stroke::new(1.0, primary_with_alpha(0.55)))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::same(14))
        .shadow(egui::epaint::Shadow {
            offset: [0, 6],
            blur: 18,
            spread: 0,
            color: egui::Color32::from_black_alpha(140),
        });

    egui::Window::new("Окна W/C")
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .movable(false)
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .min_width(modal_width)
        .max_width(modal_width)
        .frame(frame)
        .show(ctx, |ui| {
            ui.visuals_mut().selection.bg_fill = LOADER_PRIMARY;
            ui.visuals_mut().selection.stroke = egui::Stroke::new(1.0, LOADER_BACKGROUND);
            ui.visuals_mut().extreme_bg_color = egui::Color32::from_rgb(7, 12, 11);
            ui.visuals_mut().widgets.inactive.bg_fill = PICKER_BUTTON_BG;
            ui.visuals_mut().widgets.hovered.bg_fill = egui::Color32::from_rgb(57, 71, 66);
            ui.visuals_mut().widgets.active.bg_fill = egui::Color32::from_rgb(48, 84, 71);

            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Окна W/C")
                        .heading()
                        .color(LOADER_PRIMARY),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::click());
                    let color = if response.hovered() {
                        LOADER_PRIMARY
                    } else {
                        egui::Color32::from_gray(155)
                    };
                    let stroke = egui::Stroke::new(1.5, color);
                    let cross = rect.shrink(5.0);
                    ui.painter()
                        .line_segment([cross.left_top(), cross.right_bottom()], stroke);
                    ui.painter()
                        .line_segment([cross.right_top(), cross.left_bottom()], stroke);
                    let clicked = response.clicked();
                    response.on_hover_text("Отменить (Esc или F2)");
                    if clicked {
                        action = WindowsModalAction::Cancel;
                    }
                });
            });
            ui.add_space(4.0);

            let mut changed = false;
            egui::ScrollArea::vertical()
                .id_salt("kddv-windows-body")
                .max_height(max_body_height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let columns = windows_columns(ui.available_width() - 30.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.add_sized(
                            [columns.key, 20.0],
                            egui::Label::new(egui::RichText::new("Кл.").small().weak()),
                        );
                        ui.add_sized(
                            [columns.name, 20.0],
                            egui::Label::new(egui::RichText::new("Название").small().weak()),
                        );
                        ui.add_sized(
                            [columns.width, 20.0],
                            egui::Label::new(egui::RichText::new("W").small().weak()),
                        );
                        ui.add_sized(
                            [columns.center, 20.0],
                            egui::Label::new(egui::RichText::new("C").small().weak()),
                        );
                    });
                    ui.separator();
                    let mut remove = None;
                    for row in &mut dialog.rows {
                        let slot = row.slot;
                        let name_issue = row.cell_issue(WindowField::Name);
                        let width_issue = row.cell_issue(WindowField::Width);
                        let center_issue = row.cell_issue(WindowField::Center);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.add_sized(
                                [columns.key, 24.0],
                                egui::Label::new(
                                    egui::RichText::new(slot.key_label())
                                        .strong()
                                        .color(LOADER_PRIMARY),
                                ),
                            );
                            changed |= draw_window_text_cell(
                                ui,
                                window_field_id(slot, WindowField::Name),
                                &mut row.name,
                                columns.name,
                                egui::Align2::LEFT_CENTER,
                                name_issue.is_some(),
                            );
                            changed |= draw_window_text_cell(
                                ui,
                                window_field_id(slot, WindowField::Width),
                                &mut row.width,
                                columns.width,
                                egui::Align2::RIGHT_CENTER,
                                width_issue.is_some(),
                            );
                            changed |= draw_window_text_cell(
                                ui,
                                window_field_id(slot, WindowField::Center),
                                &mut row.center,
                                columns.center,
                                egui::Align2::RIGHT_CENTER,
                                center_issue.is_some(),
                            );
                            if WindowSlot::EXTRA.contains(&slot)
                                && ui.small_button("×").on_hover_text("Удалить окно").clicked()
                            {
                                remove = Some(slot);
                            }
                        });
                    }
                    if let Some(slot) = remove {
                        dialog.remove(slot);
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Добавить на клавишу:");
                        for slot in WindowSlot::EXTRA {
                            if ui
                                .add_enabled(
                                    dialog.available(slot),
                                    egui::Button::new(slot.key_label()),
                                )
                                .clicked()
                            {
                                dialog.add(slot);
                                ui.memory_mut(|memory| {
                                    memory.request_focus(window_field_id(slot, WindowField::Name))
                                });
                            }
                        }
                    });
                    ui.label(
                        egui::RichText::new(
                            "W: целое 1-32000, C: целое -32000…32000; название до 40 символов.",
                        )
                        .small()
                        .weak(),
                    );
                });
            if changed {
                dialog.error = None;
            }

            ui.add_space(6.0);
            ui.separator();
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::Button::new("По умолчанию")
                            .fill(PICKER_BUTTON_BG)
                            .stroke(egui::Stroke::new(1.0, primary_with_alpha(0.35))),
                    )
                    .clicked()
                {
                    dialog.reset_defaults();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let apply = egui::Button::new(
                        egui::RichText::new("Применить")
                            .strong()
                            .color(LOADER_BACKGROUND),
                    )
                    .fill(LOADER_PRIMARY)
                    .stroke(egui::Stroke::new(1.0, LOADER_PRIMARY));
                    if ui.add(apply).clicked() {
                        match dialog.parsed() {
                            Ok(_) => {
                                dialog.error = None;
                                action = WindowsModalAction::Apply;
                            }
                            Err(issue) => {
                                dialog.error = Some(WindowsDialogError::Field(issue));
                            }
                        }
                    }
                });
            });
            if let Some(error) = dialog.error {
                ui.add_space(4.0);
                ui.colored_label(SETTINGS_ERROR_COLOR, error.text());
            }
        });
    action
}

// Only open_study starts a loader. Retire it on the first frame or error:
// navigating away from a failed slice clears Session's error before new pixels arrive.
fn active_loader<'a>(
    state: &ViewState,
    visual: &'a mut Option<LoadingVisual>,
) -> Option<&'a mut LoadingVisual> {
    match state {
        ViewState::Loading => {}
        ViewState::Directory(directory)
            if directory.session().shown().is_none()
                && directory.session().error_message().is_none() => {}
        _ => *visual = None,
    }
    visual.as_mut()
}

fn im_label(instance_number: Option<i64>) -> String {
    match instance_number {
        Some(number) => format!("Im {number}"),
        None => "Im —".to_string(),
    }
}

fn single_file_info_prefix(image: &frame::Image) -> String {
    im_label(image.instance_number())
}

fn directory_info_prefix(
    series: usize,
    series_count: usize,
    slice: usize,
    slice_count: usize,
    instance_number: Option<i64>,
) -> String {
    format!(
        "Серия {series}/{series_count} · Срез {slice}/{slice_count} · {}",
        im_label(instance_number)
    )
}

// egui treats Space and Enter on a focused label as a click. In the viewer
// both keys belong to the camera or active tool, even after focus moves to a
// label, so series labels accept only pointer or accessibility activation.
fn series_list_clicked(response: &egui::Response) -> bool {
    response.clicked_by(egui::PointerButton::Primary)
        || (response.clicked()
            && !response
                .ctx
                .input(|i| i.key_pressed(egui::Key::Space) || i.key_pressed(egui::Key::Enter)))
}

fn draw_series_prefix(ui: &mut egui::Ui, prefix: &str, actions: &mut Vec<UiAction>) {
    let response = ui
        .add(egui::Label::new(prefix).sense(egui::Sense::click()))
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("ЛКМ — серии, ПКМ — толстый слой");
    if series_list_clicked(&response) {
        actions.push(UiAction::OpenSeriesList);
    } else if response.secondary_clicked() {
        actions.push(UiAction::OpenLayer);
    }
}

fn draw_info_frame(
    ui: &mut egui::Ui,
    frame: &FrameState,
    prefix: Option<&str>,
    window_display: &str,
    actions: Option<&mut Vec<UiAction>>,
) {
    let image = frame.image();
    ui.horizontal_wrapped(|ui| {
        if let Some(prefix) = prefix {
            if let Some(actions) = actions {
                draw_series_prefix(ui, prefix, actions);
            } else {
                ui.label(prefix);
            }
        }
        ui.label(format!("W/C {window_display}"));
        ui.label(format!("{}×{}", image.columns(), image.rows()));
    });
    ui.add_space(6.0);
}

fn change_study_button(ui: &mut egui::Ui, actions: &mut Vec<UiAction>) {
    if ui.button("Сменить исследование (F5)").clicked() {
        actions.push(UiAction::ResetToPicker);
    }
}

fn source_failure_notice(failed: usize, total: usize) -> Option<String> {
    (failed > 0).then(|| format!("Не удалось открыть источников: {failed} из {total}"))
}

fn picker_row_action(index: usize, ctrl: bool, double: bool, x: f32) -> UiAction {
    if ctrl || (0.0..20.0).contains(&x) {
        UiAction::PickerToggleMark(index)
    } else if double {
        UiAction::PickerActivate(index)
    } else {
        UiAction::PickerSelect(index)
    }
}

fn digit_for_key(key: egui::Key) -> Option<u8> {
    match key {
        egui::Key::Num1 => Some(1),
        egui::Key::Num2 => Some(2),
        egui::Key::Num3 => Some(3),
        egui::Key::Num4 => Some(4),
        egui::Key::Num5 => Some(5),
        egui::Key::Num6 => Some(6),
        egui::Key::Num7 => Some(7),
        egui::Key::Num8 => Some(8),
        egui::Key::Num9 => Some(9),
        egui::Key::Num0 => Some(0),
        _ => None,
    }
}

/// Pick the window slot from key events only, using the state carried by each
/// event.
///
/// Physical key position wins; the logical key is a fallback only when the
/// event has no physical key. Modifiers are taken from the event, not from the
/// frame's current input state, so a modifier released in the same frame cannot
/// turn a modified press into a preset switch. The last matching press in the
/// frame wins. Release events and key numbers without a slot are ignored.
fn window_slot_from_events(events: &[egui::Event], levels: &WindowLevels) -> Option<WindowSlot> {
    let mut selected = None;
    for event in events {
        let egui::Event::Key {
            key,
            physical_key,
            pressed,
            modifiers,
            ..
        } = event
        else {
            continue;
        };
        if !*pressed || modifiers.any() {
            continue;
        }
        let effective_key = physical_key.or(Some(*key));
        if let Some(slot) = effective_key
            .and_then(digit_for_key)
            .and_then(WindowSlot::for_key_number)
            .filter(|&slot| levels.contains(slot))
        {
            selected = Some(slot);
        }
    }
    selected
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ViewerEvent {
    PanModifier(bool),
    Press {
        key: ViewerKey,
        shift: bool,
        ctrl: bool,
        blocked: bool,
    },
    Release(ViewerKey),
    Modifiers {
        shift: bool,
        ctrl: bool,
        blocked: bool,
    },
    FocusLost,
    ResetMprOrientation,
    Series(i32),
    WheelSlice(i32),
    AltWheel(i32),
    GKey {
        shift: bool,
        ctrl: bool,
        blocked: bool,
    },
    ToolCommand(ToolCommand),
    ResetFrame,
    ToolSpace,
    CommitTool,
    ClearMeasurements,
    MeasurementStep(i32),
    BreakGg,
}

fn viewer_key_from_key(key: egui::Key) -> Option<ViewerKey> {
    match key {
        egui::Key::J => Some(ViewerKey::J),
        egui::Key::K => Some(ViewerKey::K),
        egui::Key::ArrowDown => Some(ViewerKey::ArrowDown),
        egui::Key::ArrowUp => Some(ViewerKey::ArrowUp),
        egui::Key::H => Some(ViewerKey::H),
        egui::Key::L => Some(ViewerKey::L),
        egui::Key::R => Some(ViewerKey::R),
        egui::Key::Z => Some(ViewerKey::Z),
        egui::Key::A => Some(ViewerKey::A),
        egui::Key::Plus | egui::Key::Equals => Some(ViewerKey::ZoomIn),
        egui::Key::Minus => Some(ViewerKey::ZoomOut),
        _ => None,
    }
}

fn series_delta_for_key(key: egui::Key) -> Option<i32> {
    match key {
        egui::Key::Period => Some(1),
        egui::Key::Comma => Some(-1),
        _ => None,
    }
}

/// Ctrl (and the platform command alias) selects panning instead of blocking.
fn ctrl_modifier(modifiers: egui::Modifiers) -> bool {
    modifiers.ctrl || modifiers.command
}

/// Alt/Meta are hard blocks for every gesture; Ctrl is handled separately so
/// Ctrl+H/J/K/L can pan while Ctrl has priority over Z.
fn blocked_modifiers(modifiers: egui::Modifiers) -> bool {
    modifiers.alt || modifiers.mac_cmd
}

struct EarlyInput {
    blocking: bool,
    close_window: bool,
    apply_settings: bool,
    apply_windows: bool,
}

impl EarlyInput {
    fn none() -> Self {
        Self {
            blocking: false,
            close_window: false,
            apply_settings: false,
            apply_windows: false,
        }
    }
}

fn key_pressed_once(events: &[egui::Event], wanted: egui::Key) -> bool {
    events.iter().any(|event| {
        matches!(
            event,
            egui::Event::Key {
                key,
                physical_key,
                pressed: true,
                repeat: false,
                ..
            } if physical_key.unwrap_or(*key) == wanted
        )
    })
}

/// Parse viewer input in event order. Gesture keys become press/release input
/// for the gesture controller with system repeats removed; Ctrl selects pan
/// and Alt/Meta blocks gestures. Series switching and wheel navigation keep
/// their existing behaviour.
fn parsed_viewer_events(events: &[egui::Event]) -> Vec<ViewerEvent> {
    let mut parsed = Vec::new();
    for event in events {
        match event {
            egui::Event::Key {
                key,
                physical_key,
                pressed,
                repeat,
                modifiers,
            } => {
                let effective_key = physical_key.or(Some(*key));
                if effective_key == Some(egui::Key::Q) {
                    if !*repeat && (!*pressed || (!ctrl_modifier(*modifiers) && !modifiers.mac_cmd))
                    {
                        parsed.push(ViewerEvent::PanModifier(*pressed));
                    }
                    continue;
                }
                if effective_key == Some(egui::Key::G) {
                    if *repeat || !*pressed {
                        continue;
                    }
                    parsed.push(ViewerEvent::GKey {
                        shift: modifiers.shift,
                        ctrl: ctrl_modifier(*modifiers),
                        blocked: blocked_modifiers(*modifiers),
                    });
                    continue;
                }
                if *pressed && !*repeat && effective_key == Some(egui::Key::R) {
                    let ctrl = ctrl_modifier(*modifiers);
                    let blocked = blocked_modifiers(*modifiers);
                    if modifiers.shift && !ctrl && !blocked {
                        parsed.push(ViewerEvent::ResetMprOrientation);
                        continue;
                    }
                }
                if *pressed && !*repeat {
                    let ctrl = ctrl_modifier(*modifiers);
                    let blocked = blocked_modifiers(*modifiers);
                    if effective_key == Some(egui::Key::D) && modifiers.shift && !ctrl && !blocked {
                        parsed.push(ViewerEvent::ToolCommand(ToolCommand::Ruler));
                        continue;
                    }
                    if effective_key == Some(egui::Key::D) && *modifiers == egui::Modifiers::NONE {
                        parsed.push(ViewerEvent::ToolCommand(ToolCommand::CrossRuler));
                        continue;
                    }
                    if effective_key == Some(egui::Key::E) && *modifiers == egui::Modifiers::NONE {
                        parsed.push(ViewerEvent::ToolCommand(ToolCommand::Ellipse));
                        continue;
                    }
                    if effective_key == Some(egui::Key::B) && *modifiers == egui::Modifiers::NONE {
                        parsed.push(ViewerEvent::ToolCommand(ToolCommand::CobbAngle));
                        continue;
                    }
                    if *modifiers == egui::Modifiers::NONE {
                        if effective_key == Some(egui::Key::Backspace) {
                            parsed.push(ViewerEvent::ResetFrame);
                            continue;
                        }
                        if effective_key == Some(egui::Key::Space) {
                            parsed.push(ViewerEvent::ToolSpace);
                            continue;
                        }
                        if effective_key == Some(egui::Key::Enter) {
                            parsed.push(ViewerEvent::CommitTool);
                            continue;
                        }
                        if effective_key == Some(egui::Key::Delete) {
                            parsed.push(ViewerEvent::ClearMeasurements);
                            continue;
                        }
                        if effective_key == Some(egui::Key::N) {
                            parsed.push(ViewerEvent::MeasurementStep(1));
                            continue;
                        }
                        if effective_key == Some(egui::Key::P) {
                            parsed.push(ViewerEvent::MeasurementStep(-1));
                            continue;
                        }
                    }
                }
                if let Some(viewer_key) = effective_key.and_then(viewer_key_from_key) {
                    if *repeat {
                        continue;
                    }
                    if *pressed {
                        parsed.push(ViewerEvent::Press {
                            key: viewer_key,
                            shift: modifiers.shift,
                            ctrl: ctrl_modifier(*modifiers),
                            blocked: blocked_modifiers(*modifiers),
                        });
                    } else {
                        parsed.push(ViewerEvent::Release(viewer_key));
                    }
                    continue;
                }
                if *pressed {
                    if *modifiers == egui::Modifiers::SHIFT {
                        if let Some(delta) = effective_key.and_then(series_delta_for_key) {
                            parsed.push(ViewerEvent::Series(delta));
                            continue;
                        }
                    }
                    parsed.push(ViewerEvent::BreakGg);
                }
            }
            egui::Event::ModifiersChanged(modifiers) => {
                parsed.push(ViewerEvent::Modifiers {
                    shift: modifiers.shift,
                    ctrl: ctrl_modifier(*modifiers),
                    blocked: blocked_modifiers(*modifiers),
                });
            }
            egui::Event::WindowFocused(false) => parsed.push(ViewerEvent::FocusLost),
            egui::Event::MouseWheel {
                delta, modifiers, ..
            } => {
                if delta.y != 0.0 && modifiers.is_none() {
                    let direction = if delta.y > 0.0 { 1 } else { -1 };
                    parsed.push(ViewerEvent::WheelSlice(direction));
                } else if delta.y != 0.0 && (modifiers.alt || modifiers.mac_cmd) {
                    let direction = if delta.y > 0.0 { 1 } else { -1 };
                    parsed.push(ViewerEvent::AltWheel(direction));
                } else if *delta != egui::Vec2::ZERO {
                    parsed.push(ViewerEvent::BreakGg);
                }
            }
            egui::Event::PointerButton { pressed: true, .. } => {
                parsed.push(ViewerEvent::BreakGg);
            }
            _ => {}
        }
    }
    parsed
}

/// Parse picker navigation in event order using physical key positions and
/// explicit modifier combinations. Digit presses here are picker actions only and
/// must not be treated as W/C presets by the caller.
fn picker_inputs_from_events(events: &[egui::Event]) -> Vec<PickerInput> {
    let mut inputs = Vec::new();
    for event in events {
        let egui::Event::Key {
            key,
            physical_key,
            pressed,
            repeat,
            modifiers,
        } = event
        else {
            continue;
        };
        if !*pressed || *repeat {
            continue;
        }
        let effective_key = physical_key.or(Some(*key));
        let Some(effective_key) = effective_key else {
            continue;
        };
        let no_modifiers = *modifiers == egui::Modifiers::NONE;
        let ctrl = ctrl_modifier(*modifiers) && !modifiers.alt && !modifiers.mac_cmd;
        let input = if no_modifiers {
            match effective_key {
                egui::Key::J | egui::Key::ArrowDown => Some(PickerInput::Move(1)),
                egui::Key::K | egui::Key::ArrowUp => Some(PickerInput::Move(-1)),
                egui::Key::Enter => Some(PickerInput::Activate),
                egui::Key::Backspace => Some(PickerInput::Up),
                egui::Key::Num1 => Some(PickerInput::OpenFile),
                egui::Key::Num2 => Some(PickerInput::OpenFolder),
                egui::Key::Space => Some(PickerInput::ToggleMark),
                egui::Key::Delete => Some(PickerInput::ClearMarks),
                _ => None,
            }
        } else if ctrl {
            match (effective_key, modifiers.shift) {
                (egui::Key::Enter, false) => Some(PickerInput::EnterDirectory),
                (egui::Key::Backspace, false) => Some(PickerInput::Back),
                (egui::Key::D, false) => Some(PickerInput::SetWorkingDirectory),
                (egui::Key::D, true) => Some(PickerInput::ClearWorkingDirectory),
                _ => None,
            }
        } else {
            None
        };
        if let Some(input) = input {
            inputs.push(input);
        }
    }
    inputs
}

#[cfg(all(windows, not(debug_assertions)))]
fn show_startup_error() {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(
            owner: *mut std::ffi::c_void,
            text: *const u16,
            title: *const u16,
            style: u32,
        ) -> i32;
    }

    let text: Vec<u16> = "Не удалось запустить KDDV. Проверьте драйвер видеокарты.\0"
        .encode_utf16()
        .collect();
    let title: Vec<u16> = "KDDV\0".encode_utf16().collect();
    // SAFETY: both UTF-16 strings are NUL-terminated and live until the dialog closes.
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), 0x10) };
}

fn main() -> eframe::Result {
    let result = run();
    #[cfg(all(windows, not(debug_assertions)))]
    if result.is_err() {
        show_startup_error();
    }
    result
}

fn startup_graphics(
    windows: bool,
    backends: eframe::wgpu::Backends,
    explicit_backend: bool,
    slab_gpu: Option<&OsStr>,
) -> (eframe::wgpu::Backends, bool) {
    // Limit instance creation itself: selecting DX12 after probing other
    // drivers would still load them before a window can be shown.
    let backends = if windows && !explicit_backend {
        eframe::wgpu::Backends::DX12
    } else {
        backends
    };
    let request_f64 = if windows {
        slab_gpu == Some(OsStr::new("1"))
    } else {
        slab_gpu != Some(OsStr::new("0"))
    };
    (backends, request_f64)
}

fn startup_viewport(windows: bool) -> egui::ViewportBuilder {
    egui::ViewportBuilder::default()
        .with_title(WINDOW_TITLE)
        .with_inner_size([900.0, 720.0])
        .with_min_inner_size([320.0, 260.0])
        .with_fullscreen(windows)
}

fn run() -> eframe::Result {
    let start = Instant::now();
    let CliArgs {
        startup,
        trace,
        scroll_trace,
    } = parse_args(std::env::args_os().skip(1));
    let trace_start = trace.then_some(start);
    if slab_stats::Probe::requested() {
        eprintln!("SLAB STATS ON");
    }

    let mut options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: startup_viewport(cfg!(windows)),
        centered: true,
        system_font_fallback: false,
        ..Default::default()
    };

    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        let (backends, request_f64) = startup_graphics(
            cfg!(windows),
            setup.instance_descriptor.backends,
            std::env::var_os("WGPU_BACKEND").is_some(),
            std::env::var_os("KDDV_SLAB_GPU").as_deref(),
        );
        setup.instance_descriptor.backends = backends;
        if request_f64 {
            let previous = setup.device_descriptor.clone();
            setup.device_descriptor = std::sync::Arc::new(move |adapter| {
                let mut descriptor = previous(adapter);
                descriptor.required_features |=
                    adapter.features() & eframe::wgpu::Features::SHADER_F64;
                descriptor
            });
        }
    }

    eframe::run_native(
        WINDOW_TITLE,
        options,
        Box::new(move |cc| {
            if let Some(start) = trace_start {
                eprintln!("event=ui_init elapsed_us={}", start.elapsed().as_micros());
            }
            Ok(Box::new(KddvApp::new(
                cc,
                startup,
                trace_start,
                scroll_trace,
            )))
        }),
    )
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod timing;
