use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use kddv_native::camera::{self, Camera};
use kddv_native::dicom::{self, LoadError};
use kddv_native::frame::{self, FrameState, WindowLevel, WindowLevels, WindowSlot, WindowValues};
use kddv_native::gesture::{GestureAction, GestureController, GestureInput, ViewerKey};
use kddv_native::help;
use kddv_native::loader::{self, LoadingVisual};
use kddv_native::measure::{
    self, cross_axis_direction, cross_label_step_mm, cross_tick_step_mm, ellipse_stats,
    CrossRulerMeasurement, EllipseMeasurement, EllipseStats, FrameKey, LineDraft, LineMeasurement,
    Measurement, MeasurementStore, CROSS_MIN_LABEL_GAP_POINTS, CROSS_MIN_TICK_GAP_POINTS,
};
use kddv_native::mpr_load::{MprLoader, MprSeriesKey};
use kddv_native::mpr_view::{MprProjection, MprView};
use kddv_native::open::{LoadedTarget, OpenPool, OpenProgressSnapshot};
use kddv_native::picker::{self, ListPool, PickerActivate, PickerModel};
use kddv_native::scroll::{ScrollTiming, ScrollTrace};
use kddv_native::series::NO_SERIES_MESSAGE;
use kddv_native::series_list::{study_count, SeriesKey, SeriesListModel};
use kddv_native::session::{fits_texture, DecodeRequest, DecodeResponse, ResponseOutcome, Session};
use kddv_native::settings::{self, DensityMetrics, SaveError, ViewerSettings};
use kddv_native::thumbnail::{fit_rect_size, middle_frame_index, ThumbnailJob, Thumbnails};

mod measure_ui;
use measure_ui::*;

mod mpr_ui;
use mpr_ui::*;

mod series_list_ui;
use series_list_ui::*;

mod settings_ui;
use settings_ui::*;

mod cursor;
use cursor::*;

const WINDOW_TITLE: &str = "KDDV Native";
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
const MIDDLE_DOUBLE_CLICK_MS: u64 = 300;
const MIDDLE_CLICK_MAX_DIST: f32 = 6.0;
/// Two physical G presses within this monotonic interval jump to the first
/// slice; later presses start a new pair. No timer or repaint is scheduled.
const GG_PAIR_WINDOW_MS: u64 = 700;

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

/// Single-slot request/response mailbox shared with the persistent decode worker.
struct MailboxState {
    pending: Option<DecodeRequest>,
    result: Option<DecodeResponse>,
    stop: bool,
    generation: u64,
}

struct DecodeMailbox {
    state: Mutex<MailboxState>,
    condvar: Condvar,
}

impl DecodeMailbox {
    fn submit(&self, request: DecodeRequest) {
        let mut state = self.state.lock().expect("decode mailbox lock");
        if request.generation != state.generation {
            return;
        }
        // Only the latest waiting request is kept.
        state.pending = Some(request);
        self.condvar.notify_one();
    }

    fn reset(&self, generation: u64) {
        let mut state = self.state.lock().expect("decode mailbox lock");
        state.generation = generation;
        state.pending = None;
        state.result = None;
    }

    fn take_result(&self) -> Option<DecodeResponse> {
        self.state
            .lock()
            .expect("decode mailbox lock")
            .result
            .take()
    }
}

/// One persistent worker thread; never one thread per study or key press.
struct DecodeWorker {
    mailbox: Arc<DecodeMailbox>,
}

impl DecodeWorker {
    fn spawn(ctx: egui::Context) -> Option<Self> {
        let mailbox = Arc::new(DecodeMailbox {
            state: Mutex::new(MailboxState {
                pending: None,
                result: None,
                stop: false,
                generation: 0,
            }),
            condvar: Condvar::new(),
        });
        let worker_mailbox = Arc::clone(&mailbox);
        let spawned = std::thread::Builder::new()
            .name("kddv-decode".to_string())
            .spawn(move || loop {
                let request = {
                    let mut state = worker_mailbox.state.lock().expect("decode mailbox lock");
                    loop {
                        if state.stop {
                            break None;
                        }
                        if let Some(request) = state.pending.take() {
                            if request.generation == state.generation {
                                break Some(request);
                            }
                            continue;
                        }
                        state = worker_mailbox
                            .condvar
                            .wait(state)
                            .expect("decode mailbox wait");
                    }
                };
                let Some(request) = request else {
                    break;
                };

                let result = dicom::load_source(&request.source);
                {
                    let mut state = worker_mailbox.state.lock().expect("decode mailbox lock");
                    if state.stop {
                        break;
                    }
                    if request.generation == state.generation {
                        // Bounded response slot: the newest result replaces an
                        // older one instead of growing a queue.
                        state.result = Some(DecodeResponse {
                            generation: request.generation,
                            id: request.id,
                            result,
                        });
                        drop(state);
                        ctx.request_repaint();
                    }
                }
            });
        spawned.ok().map(|_| Self { mailbox })
    }

    fn submit(&self, request: DecodeRequest) {
        self.mailbox.submit(request);
    }

    fn reset(&self, generation: u64) {
        self.mailbox.reset(generation);
    }

    fn take_result(&self) -> Option<DecodeResponse> {
        self.mailbox.take_result()
    }
}

impl Drop for DecodeWorker {
    fn drop(&mut self) {
        let mut state = self.mailbox.state.lock().expect("decode mailbox lock");
        state.stop = true;
        state.pending = None;
        self.mailbox.condvar.notify_all();
    }
}

struct LoadedView {
    frame: FrameState,
    texture: egui::TextureHandle,
}

struct DirectoryView {
    session: Session,
    shown: Option<LoadedView>,
    skipped: usize,
    sources_total: usize,
    sources_failed: usize,
}

/// Last drawn image viewport; input uses it before the next draw.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ViewGeometry {
    area: egui::Rect,
    image_width: f64,
    image_height: f64,
}

impl ViewGeometry {
    fn viewport_width(&self) -> f64 {
        f64::from(self.area.width())
    }

    fn viewport_height(&self) -> f64 {
        f64::from(self.area.height())
    }

    fn center_anchor(&self) -> [f64; 2] {
        [self.viewport_width() * 0.5, self.viewport_height() * 0.5]
    }
}

/// Identity of the frame series whose camera is currently active. A reset is
/// bound to a frame that was actually shown, never to a stale response/error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CameraKey {
    Synthetic,
    File(u64),
    Series { generation: u64, series: usize },
}

/// Cursor gesture started on the image viewport. The start camera and pointer
/// are kept so every move recomputes from the gesture start, not by summing
/// incremental deltas. Left-button slice dragging accumulates increments and
/// keeps the last pointer Y plus the unused distance remainder.
#[derive(Clone, Copy, Debug, PartialEq)]
enum PointerGesture {
    Zoom {
        anchor: [f64; 2],
        start_camera: Camera,
        start_pointer: [f64; 2],
    },
    Pan {
        start_camera: Camera,
        start_pointer: [f64; 2],
    },
    Scroll {
        last_y: f64,
        remainder: f64,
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
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum UiAction {
    ResetToPicker,
    PickerInput(PickerInput),
    PickerSelect(usize),
    PickerActivate(usize),
    PickerToggleMark(usize),
    PickerBack,
    OpenSeriesList,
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
            "Строка {} — {}: {}",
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
    name: String,
    width: String,
    center: String,
}

impl WindowRowDraft {
    fn from_level(level: &WindowLevel) -> Self {
        Self {
            name: level.name().to_string(),
            width: level.width().to_string(),
            center: level.center().to_string(),
        }
    }

    fn cell_issue(&self, slot: WindowSlot, field: WindowField) -> Option<WindowDraftIssue> {
        let invalid = match field {
            WindowField::Name => !frame::window_name_is_valid(&self.name),
            WindowField::Width => parse_window_width(&self.width).is_none(),
            WindowField::Center => parse_window_center(&self.center).is_none(),
        };
        invalid.then_some(WindowDraftIssue { slot, field })
    }

    fn parsed(&self, slot: WindowSlot) -> Result<WindowLevel, WindowDraftIssue> {
        for field in WindowField::ALL {
            if let Some(issue) = self.cell_issue(slot, field) {
                return Err(issue);
            }
        }
        let width = parse_window_width(&self.width).expect("validated width");
        let center = parse_window_center(&self.center).expect("validated center");
        WindowLevel::new(self.name.as_str(), width, center).ok_or(WindowDraftIssue {
            slot,
            field: WindowField::Name,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct WindowsDialog {
    rows: [WindowRowDraft; 4],
    error: Option<WindowsDialogError>,
}

impl WindowsDialog {
    fn new(levels: &WindowLevels) -> Self {
        Self {
            rows: WindowSlot::ALL.map(|slot| WindowRowDraft::from_level(levels.level(slot))),
            error: None,
        }
    }

    fn reset_defaults(&mut self) {
        let defaults = WindowLevels::default();
        for slot in WindowSlot::ALL {
            self.rows[slot.index()] = WindowRowDraft::from_level(defaults.level(slot));
        }
        self.error = None;
    }

    #[cfg(test)]
    fn cell_issue(&self, slot: WindowSlot, field: WindowField) -> Option<WindowDraftIssue> {
        self.rows[slot.index()].cell_issue(slot, field)
    }

    fn parsed(&self) -> Result<WindowLevels, WindowDraftIssue> {
        let mut levels = Vec::with_capacity(WindowSlot::ALL.len());
        for slot in WindowSlot::ALL {
            levels.push(self.rows[slot.index()].parsed(slot)?);
        }
        let levels: [WindowLevel; 4] = levels.try_into().expect("four window slots");
        Ok(WindowLevels::from_array(levels))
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
        for slot in WindowSlot::ALL {
            for field in WindowField::ALL {
                memory.surrender_focus(window_field_id(slot, field));
            }
        }
    });
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct HelpDialog {
    query: String,
    focus_search: bool,
    scroll_to_top: bool,
}

impl HelpDialog {
    fn new() -> Self {
        Self {
            query: String::new(),
            focus_search: true,
            scroll_to_top: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HelpModalAction {
    None,
    Close,
}

fn help_search_id() -> egui::Id {
    egui::Id::unique("kddv-help-search")
}

struct KddvApp {
    state: ViewState,
    picker: PickerModel,
    picker_fallback: Option<PathBuf>,
    open_pool: Option<OpenPool>,
    list_pool: Option<ListPool>,
    decode_worker: Option<DecodeWorker>,
    generation: u64,
    window_slot: WindowSlot,
    window_levels: WindowLevels,
    manual_window: Option<WindowValues>,
    w_held: bool,
    w_anchor: Option<WindowDragAnchor>,
    last_pointer_pos: Option<[f64; 2]>,
    trace_start: Option<Instant>,
    show_info: bool,
    first_frame_logged: bool,
    scroll_to_selection: bool,
    animation_clock: Instant,
    loader_visual: Option<LoadingVisual>,
    gestures: GestureController,
    camera: Camera,
    camera_key: Option<CameraKey>,
    view_geometry: Option<ViewGeometry>,
    measurements: MeasurementStore,
    active_tool: Option<ActiveTool>,
    tool_drag: Option<ToolDragState>,
    preserve_cross_scroll: bool,
    ellipse_cache: HashMap<EllipseCacheKey, EllipseStats>,
    pointer_gesture: Option<PointerGesture>,
    last_middle_click: Option<MiddleClick>,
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
    mpr: Option<MprUi>,
    mpr_notice: Option<String>,
}

impl KddvApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
        startup: Startup,
        trace_start: Option<Instant>,
        scroll_trace_enabled: bool,
    ) -> Self {
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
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
        let decode_worker = DecodeWorker::spawn(cc.egui_ctx.clone());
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
        let (start_dir, fallback) = picker::start_directories();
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
            picker_fallback: fallback,
            open_pool,
            list_pool,
            decode_worker,
            generation: 0,
            window_slot: WindowSlot::default(),
            window_levels,
            manual_window: None,
            w_held: false,
            w_anchor: None,
            last_pointer_pos: None,
            trace_start,
            show_info: true,
            first_frame_logged: false,
            scroll_to_selection: false,
            animation_clock: Instant::now(),
            loader_visual: None,
            gestures: GestureController::new(viewer_settings.timing),
            camera: Camera::default(),
            camera_key: None,
            view_geometry: None,
            measurements: MeasurementStore::default(),
            active_tool: None,
            tool_drag: None,
            preserve_cross_scroll: false,
            ellipse_cache: HashMap::new(),
            pointer_gesture: None,
            last_middle_click: None,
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
            mpr: None,
            mpr_notice: None,
        };

        match startup {
            Startup::Picker => {
                app.submit_picker_request(start_dir, true);
            }
            Startup::Synthetic => {
                let frame = FrameState::from_image_with_window(
                    frame::synthetic_image(),
                    app.window_slot,
                    app.current_window_values(),
                );
                app.camera.reset_fit(
                    frame.image().display_width(),
                    frame.image().display_height(),
                );
                app.camera_key = Some(CameraKey::Synthetic);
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

    fn ensure_picker_listing(&mut self) {
        if !self.picker.is_listed() && !self.picker.is_loading() {
            let path = self.picker.current_folder();
            self.submit_picker_request(path, true);
        }
    }

    fn reset_w_gesture(&mut self) {
        self.w_held = false;
        self.w_anchor = None;
    }

    fn reset_gestures(&mut self) {
        self.gestures.reset();
        self.gestures.set_tool_mode(false);
        self.gestures.set_tool_slice_keys(false);
        self.gestures.set_mpr_plane_mode(self.mpr.is_some());
        self.active_tool = None;
        self.tool_drag = None;
        self.preserve_cross_scroll = false;
        self.pointer_gesture = None;
        self.last_middle_click = None;
        self.gg_prefix = None;
        self.reset_w_gesture();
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
        if self.mpr.is_some() {
            return true;
        }
        match &self.state {
            ViewState::Synthetic(_) | ViewState::Image(_) => true,
            ViewState::Directory(directory) => directory.shown.is_some(),
            ViewState::Picker | ViewState::Loading | ViewState::Error { .. } => false,
        }
    }

    fn current_frame_key(&self) -> Option<FrameKey> {
        if let Some(key) = self.mpr_frame_key() {
            return Some(key);
        }
        match &self.state {
            ViewState::Synthetic(_) => Some(FrameKey::Synthetic),
            ViewState::Image(_) => Some(FrameKey::File(self.generation)),
            ViewState::Directory(directory) => {
                directory.session.shown().map(|shown| FrameKey::Series {
                    generation: self.generation,
                    series: shown.position.series,
                    slice: shown.position.slice,
                })
            }
            ViewState::Picker | ViewState::Loading | ViewState::Error { .. } => None,
        }
    }

    fn current_image_meta(&self) -> Option<(FrameKey, [f64; 2], usize, usize)> {
        if let Some(meta) = self.mpr_image_meta() {
            return Some(meta);
        }
        let key = self.current_frame_key()?;
        let image = match &self.state {
            ViewState::Synthetic(view) | ViewState::Image(view) => view.frame.image(),
            ViewState::Directory(directory) => directory.shown.as_ref()?.frame.image(),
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
        let rect = self
            .camera
            .screen_rect(vw, vh, geometry.image_width, geometry.image_height)?;
        let min_x = rect.min[0].max(0.0).min(vw);
        let max_x = rect.max[0].clamp(0.0, vw);
        let min_y = rect.min[1].max(0.0).min(vh);
        let max_y = rect.max[1].clamp(0.0, vh);
        if max_x <= min_x || max_y <= min_y {
            return None;
        }
        let local = [(min_x + max_x) * 0.5, (min_y + max_y) * 0.5];
        let physical = self.camera.image_point_at(
            local,
            vw,
            vh,
            geometry.image_width,
            geometry.image_height,
        )?;
        Some(measure::physical_to_pixel(physical, spacing))
    }

    fn pointer_image_pixel(&self, pos: egui::Pos2, geometry: ViewGeometry) -> Option<[f64; 2]> {
        let (_, spacing, columns, rows) = self.current_image_meta()?;
        let local = [
            f64::from(pos.x - geometry.area.min.x),
            f64::from(pos.y - geometry.area.min.y),
        ];
        let physical = self.camera.image_point_at(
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
        if let Some(info) = self.mpr_info_prefix() {
            return Some(info);
        }
        match &self.state {
            ViewState::Synthetic(_) => Some("SYNTHETIC".to_string()),
            ViewState::Image(view) => Some(single_file_info_prefix(view.frame.image())),
            ViewState::Directory(directory) => {
                let shown = directory.session.shown()?;
                let view = directory.shown.as_ref()?;
                Some(directory_info_prefix(
                    shown.position.series + 1,
                    directory.session.series_count(),
                    shown.position.slice + 1,
                    directory.session.series_frame_count(shown.position.series),
                    view.frame.image().instance_number(),
                ))
            }
            ViewState::Picker | ViewState::Loading | ViewState::Error { .. } => None,
        }
    }

    fn current_image_ref(&self) -> Option<&kddv_native::frame::Image> {
        if let Some(image) = self.mpr_image_ref() {
            return Some(image);
        }
        match &self.state {
            ViewState::Synthetic(view) | ViewState::Image(view) => Some(view.frame.image()),
            ViewState::Directory(directory) => {
                directory.session.shown()?;
                directory.shown.as_ref().map(|view| view.frame.image())
            }
            ViewState::Picker | ViewState::Loading | ViewState::Error { .. } => None,
        }
    }

    fn physical_screen_pos(
        &self,
        physical: [f64; 2],
        geometry: ViewGeometry,
    ) -> Option<egui::Pos2> {
        let local = self.camera.viewport_point_of(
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
        if self.camera_key == Some(key) {
            return false;
        }
        self.camera.reset_fit(image_width, image_height);
        self.camera_key = Some(key);
        self.pointer_gesture = None;
        true
    }

    fn zoom_camera(&mut self, direction: i32, steps: u32) -> bool {
        let Some(geometry) = self.view_geometry else {
            return false;
        };
        let anchor = self
            .tool_anchor_viewport()
            .unwrap_or_else(|| geometry.center_anchor());
        self.camera.zoom_by_steps(
            direction,
            steps,
            self.viewer_settings.zoom_step_percent,
            geometry.image_width,
            geometry.image_height,
            geometry.viewport_width(),
            geometry.viewport_height(),
            anchor,
        )
    }

    fn pan_camera(&mut self, dx: i32, dy: i32, steps: u32) -> bool {
        let Some(geometry) = self.view_geometry else {
            return false;
        };
        let mut dx_points = f64::from(dx) * camera::PAN_STEP_POINTS * f64::from(steps);
        let mut dy_points = f64::from(dy) * camera::PAN_STEP_POINTS * f64::from(steps);
        // Invert only keyboard panning, immediately before applying the
        // movement; middle-button dragging and zoom keep their own directions.
        if self.viewer_settings.invert_pan {
            dx_points = -dx_points;
            dy_points = -dy_points;
        }
        self.camera.pan_by_points(
            dx_points,
            dy_points,
            geometry.image_width,
            geometry.image_height,
            geometry.viewport_width(),
            geometry.viewport_height(),
        )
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
        let Some(geometry) = self.view_geometry else {
            return false;
        };
        let before = self.camera;
        self.camera
            .reset_fit(geometry.image_width, geometry.image_height);
        self.mpr_store_active_camera();
        self.camera != before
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

    /// Ruler keeps the previous Space meaning (switch the active end; while
    /// waiting for the first point it creates no line and does not change the
    /// camera). Otherwise Space fits the current slice.
    fn space_keeps_ruler_priority(&self) -> bool {
        self.active_tool_on_shown_frame()
            && self
                .active_tool
                .is_some_and(|tool| tool.kind == ToolKind::Ruler)
    }

    fn flush_scroll_trace(&mut self) {
        for summary in self.scroll_trace.flush() {
            eprintln!("{summary}");
        }
    }

    fn can_open_scroll_settings(&self) -> bool {
        match &self.state {
            ViewState::Picker | ViewState::Synthetic(_) | ViewState::Image(_) => true,
            ViewState::Directory(directory) => directory.shown.is_some(),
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
                directory.shown.is_some() || directory.session.error_message().is_some()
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
        self.manual_window
            .unwrap_or_else(|| self.window_levels.level(self.window_slot).values())
    }

    fn current_window_display(&self) -> String {
        let level = self.window_levels.level(self.window_slot);
        format!("{} {}", level.name(), self.current_window_values().label())
    }

    /// Apply a manual W/C correction to the shown frame only. The four saved
    /// presets and both config files stay untouched; the frame is re-rendered
    /// from cached HU, and only new integer values touch the texture.
    fn apply_manual_window(&mut self, values: WindowValues) -> bool {
        if self.current_window_values() == values {
            return false;
        }
        self.manual_window = Some(values);
        let slot = self.window_slot;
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
        match &mut self.state {
            ViewState::Synthetic(view) | ViewState::Image(view) => {
                if view.frame.set_preset(slot, values) {
                    view.texture
                        .set(gray_image(&view.frame), egui::TextureOptions::LINEAR);
                    changed = true;
                }
            }
            ViewState::Directory(directory) => {
                if let Some(view) = &mut directory.shown {
                    if view.frame.set_preset(slot, values) {
                        view.texture
                            .set(gray_image(&view.frame), egui::TextureOptions::LINEAR);
                        changed = true;
                    }
                }
            }
            ViewState::Picker | ViewState::Loading | ViewState::Error { .. } => {}
        }
        changed
    }

    fn set_window_slot(&mut self, slot: WindowSlot) {
        let values = self.window_levels.level(slot).values();
        self.window_slot = slot;
        self.manual_window = None;
        self.w_anchor = None;
        self.apply_window_to_views(slot, values);
    }

    fn stop_gestures_for_modal(&mut self, now: Duration) {
        let was_slice = self.gestures.is_slice_active();
        self.reset_gestures();
        if was_slice {
            // Keep the last in-flight response in the trace and let it finish
            // normally; only the hold itself is stopped.
            self.scroll_trace.end_hold(now, true);
        }
    }

    fn open_scroll_settings(&mut self, now: Duration) {
        if self.help_modal.is_some() || self.windows_modal.is_some() {
            return;
        }
        self.stop_gestures_for_modal(now);
        self.settings_modal = Some(ScrollSettingsDialog::new(self.viewer_settings));
    }

    fn open_help(&mut self, now: Duration) {
        if self.settings_modal.is_some()
            || self.help_modal.is_some()
            || self.windows_modal.is_some()
        {
            return;
        }
        self.stop_gestures_for_modal(now);
        self.help_modal = Some(HelpDialog::new());
    }

    fn open_windows_dialog(&mut self, now: Duration) {
        if self.settings_modal.is_some()
            || self.help_modal.is_some()
            || self.windows_modal.is_some()
        {
            return;
        }
        self.stop_gestures_for_modal(now);
        self.windows_modal = Some(WindowsDialog::new(&self.window_levels));
    }

    fn close_windows_dialog(&mut self, ctx: &egui::Context) {
        if self.windows_modal.take().is_some() {
            release_windows_focus(ctx);
        }
    }

    fn close_help(&mut self, ctx: &egui::Context) {
        if self.help_modal.take().is_some() {
            self.reset_gestures();
            ctx.memory_mut(|memory| memory.surrender_focus(help_search_id()));
        }
    }

    fn can_open_series_list(&self) -> bool {
        matches!(self.state, ViewState::Directory(_))
    }

    /// Stop held/pointer input for the list without dropping an open
    /// measurement tool; cancelling the list restores the previous view.
    fn stop_gestures_for_series_list(&mut self, now: Duration) {
        let was_slice = self.gestures.is_slice_active();
        let active_tool = self.active_tool.take();
        let tool_kind = active_tool.as_ref().map(|tool| tool.kind);
        self.reset_gestures();
        if let Some(kind) = tool_kind {
            self.gestures.set_tool_mode(true);
            self.gestures
                .set_tool_slice_keys(kind == ToolKind::CrossRuler);
        }
        self.active_tool = active_tool;
        if was_slice {
            self.scroll_trace.end_hold(now, true);
        }
    }

    fn open_series_list(&mut self, now: Duration) {
        if self.help_modal.is_some()
            || self.settings_modal.is_some()
            || self.windows_modal.is_some()
            || self.series_list_modal.is_some()
        {
            return;
        }
        let model = match &self.state {
            ViewState::Directory(directory) => SeriesListModel::new(
                directory.session.catalog(),
                directory.session.requested_position().series,
            ),
            _ => return,
        };
        if model.is_empty() {
            return;
        }
        self.stop_gestures_for_series_list(now);
        self.series_list_modal = Some(SeriesListDialog::new(model));
    }

    fn current_shown_series_key(&self) -> Option<SeriesKey> {
        let ViewState::Directory(directory) = &self.state else {
            return None;
        };
        let series_index = if let Some(mpr) = &self.mpr {
            mpr.view.key.series
        } else {
            directory.session.shown()?.position.series
        };
        let series = directory.session.catalog().series.get(series_index)?;
        Some(SeriesKey::new(series))
    }

    /// Leave MPR through the existing series-switch rules after the requested
    /// series actually changed.
    fn apply_series_switch(&mut self, now: Duration) {
        if self.mpr.is_some() {
            let _ = self.restore_2d_from_mpr();
        }
        self.reset_mpr();
        let was_slice = self.gestures.is_slice_active();
        self.reset_gestures();
        if was_slice {
            self.scroll_trace.end_hold(now, false);
        }
    }

    fn commit_series_list(&mut self, key: &SeriesKey, now: Duration) {
        self.series_list_modal = None;
        self.cancel_thumbnail_work();
        let changed = match &mut self.state {
            ViewState::Directory(directory) => directory
                .session
                .select_series_key(&key.study_instance_uid, &key.series_instance_uid),
            _ => false,
        };
        if !changed {
            return;
        }
        self.apply_series_switch(now);
        if matches!(self.state, ViewState::Directory(_)) {
            self.sync_directory_now(now, None);
        }
    }

    fn apply_series_list_action(&mut self, action: SeriesListModalAction, now: Duration) {
        match action {
            SeriesListModalAction::None => {}
            SeriesListModalAction::Cancel => {
                self.series_list_modal = None;
                self.cancel_thumbnail_work();
            }
            SeriesListModalAction::Commit(key) => self.commit_series_list(&key, now),
        }
    }

    fn cancel_thumbnail_work(&mut self) {
        self.thumbnails.cancel_work();
    }

    fn reset_thumbnails(&mut self, generation: u64) {
        self.thumbnails.reset(generation);
        self.thumbnail_textures.clear();
    }

    fn poll_thumbnails(&mut self, ctx: &egui::Context) {
        self.thumbnails.poll();
        sync_thumbnail_textures(ctx, &self.thumbnails, &mut self.thumbnail_textures);
    }

    fn request_visible_thumbnails(&mut self, visible: &[SeriesKey]) {
        let generation = self.generation;
        let jobs: Vec<ThumbnailJob> = match &self.state {
            ViewState::Directory(directory) => {
                let catalog = directory.session.catalog();
                visible
                    .iter()
                    .filter_map(|key| {
                        let series = catalog
                            .series
                            .iter()
                            .find(|series| &SeriesKey::new(series) == key)?;
                        let frame_index = middle_frame_index(series.frames.len())?;
                        let source = series.frames.get(frame_index)?.source.clone();
                        Some(ThumbnailJob {
                            generation,
                            key: key.clone(),
                            frame_index,
                            source,
                        })
                    })
                    .collect()
            }
            _ => Vec::new(),
        };
        self.thumbnails.request_visible(&jobs);
    }

    fn draw_series_list(&mut self, ctx: &egui::Context) -> SeriesListModalAction {
        let shown_key = self.current_shown_series_key();
        let mut output = SeriesListModalOutput {
            action: SeriesListModalAction::None,
            visible: Vec::new(),
        };
        if let Some(dialog) = self.series_list_modal.as_mut() {
            output = draw_series_list_modal(
                ctx,
                dialog,
                shown_key.as_ref(),
                &self.thumbnails,
                &mut self.thumbnail_textures,
            );
        }
        if self.series_list_modal.is_some() && matches!(output.action, SeriesListModalAction::None)
        {
            self.request_visible_thumbnails(&output.visible);
        }
        output.action
    }

    fn try_apply_scroll_settings(&mut self, now: Duration) -> bool {
        let parsed = match self.settings_modal.as_mut() {
            Some(dialog) => dialog.parsed(),
            None => return false,
        };
        let settings = match parsed {
            Ok(settings) => settings,
            Err(message) => {
                if let Some(dialog) = &mut self.settings_modal {
                    dialog.error = Some(message);
                }
                return false;
            }
        };
        let saved = match self.settings_path.as_deref() {
            Some(path) => settings::save_to(path, settings),
            None => Err(SaveError::Io),
        };
        match saved {
            Ok(()) => {
                self.settings_modal = None;
                self.viewer_settings = settings;
                self.gestures.set_timing(settings.timing, now);
                true
            }
            Err(_) => {
                if let Some(dialog) = &mut self.settings_modal {
                    dialog.error = Some(SETTINGS_SAVE_ERROR);
                }
                false
            }
        }
    }

    fn try_apply_windows(&mut self) -> bool {
        let parsed = match self.windows_modal.as_ref() {
            Some(dialog) => dialog.parsed(),
            None => return false,
        };
        let levels = match parsed {
            Ok(levels) => levels,
            Err(issue) => {
                if let Some(dialog) = &mut self.windows_modal {
                    dialog.error = Some(WindowsDialogError::Field(issue));
                }
                return false;
            }
        };
        let saved = match self.windows_path.as_deref() {
            Some(path) => settings::save_windows_to(path, &levels),
            None => Err(SaveError::Io),
        };
        match saved {
            Ok(()) => {
                self.windows_modal = None;
                self.window_levels = levels;
                self.manual_window = None;
                self.w_anchor = None;
                let slot = self.window_slot;
                let values = self.window_levels.level(slot).values();
                // Re-renders the shown frame from cached HU only if the active
                // slot's numbers actually changed; renaming or editing another
                // slot leaves the texture untouched.
                self.apply_window_to_views(slot, values);
                true
            }
            Err(_) => {
                if let Some(dialog) = &mut self.windows_modal {
                    dialog.error = Some(WindowsDialogError::Save);
                }
                false
            }
        }
    }

    /// Handle keys that must be decided before egui draws: F1 and F12 own the
    /// modal frames (including their opening and closing frames), so no input
    /// leaks to the picker or viewer underneath. F12 opens the settings modal,
    /// F1 opens help; they never stack and Esc closes only the open modal.
    fn process_early_input(
        &mut self,
        events: &[egui::Event],
        now: Duration,
        ctx: &egui::Context,
    ) -> EarlyInput {
        let f1 = key_pressed_once(events, egui::Key::F1);
        let f12 = key_pressed_once(events, egui::Key::F12);
        let f2 = key_pressed_once(events, egui::Key::F2);
        let escape = key_pressed_once(events, egui::Key::Escape);
        let enter = key_pressed_once(events, egui::Key::Enter);
        if let Some(pos) = ctx.input(|input| input.pointer.hover_pos()) {
            self.last_pointer_pos = Some([f64::from(pos.x), f64::from(pos.y)]);
        }

        if self.series_list_modal.is_some() {
            if escape {
                self.series_list_modal = None;
                self.cancel_thumbnail_work();
                return EarlyInput {
                    blocking: true,
                    close_window: false,
                    apply_settings: false,
                    apply_windows: false,
                };
            }
            for input in series_list_inputs_from_events(events) {
                if self.series_list_modal.is_none() {
                    break;
                }
                match input {
                    SeriesListInput::Move(delta) => {
                        if let Some(dialog) = self.series_list_modal.as_mut() {
                            dialog.move_focus(delta);
                        }
                    }
                    SeriesListInput::Commit => {
                        let key = self
                            .series_list_modal
                            .as_ref()
                            .and_then(SeriesListDialog::focused_key);
                        if let Some(key) = key {
                            self.commit_series_list(&key, now);
                        }
                    }
                }
            }
            return EarlyInput {
                blocking: true,
                close_window: false,
                apply_settings: false,
                apply_windows: false,
            };
        }

        if self.help_modal.is_some() {
            if escape || f1 {
                self.close_help(ctx);
            }
            return EarlyInput {
                blocking: true,
                close_window: false,
                apply_settings: false,
                apply_windows: false,
            };
        }

        if self.settings_modal.is_some() {
            if escape || f12 {
                self.settings_modal = None;
                return EarlyInput {
                    blocking: true,
                    close_window: false,
                    apply_settings: false,
                    apply_windows: false,
                };
            }
            // Enter is applied after the modal has been drawn, so digits or
            // edits arriving in the same UI frame are already in the draft.
            return EarlyInput {
                blocking: true,
                close_window: false,
                apply_settings: enter,
                apply_windows: false,
            };
        }

        if self.windows_modal.is_some() {
            if escape || f2 {
                self.close_windows_dialog(ctx);
                return EarlyInput {
                    blocking: true,
                    close_window: false,
                    apply_settings: false,
                    apply_windows: false,
                };
            }
            // Apply after drawing so the last edit in this frame is included.
            return EarlyInput {
                blocking: true,
                close_window: false,
                apply_settings: false,
                apply_windows: enter,
            };
        }

        if f1 && self.can_open_help() {
            self.open_help(now);
            return EarlyInput {
                blocking: true,
                close_window: false,
                apply_settings: false,
                apply_windows: false,
            };
        }

        if f12 && self.can_open_scroll_settings() {
            self.open_scroll_settings(now);
            return EarlyInput {
                blocking: true,
                close_window: false,
                apply_settings: false,
                apply_windows: false,
            };
        }

        if f2 && self.can_open_windows() {
            self.open_windows_dialog(now);
            return EarlyInput {
                blocking: true,
                close_window: false,
                apply_settings: false,
                apply_windows: false,
            };
        }

        if escape {
            if self.cancel_mpr_preparation() {
                return EarlyInput {
                    blocking: true,
                    close_window: false,
                    apply_settings: false,
                    apply_windows: false,
                };
            }
            if self.active_tool.is_some() {
                // First Esc cancels the temporary measurement and never also
                // closes the application.
                self.reset_gestures();
                return EarlyInput {
                    blocking: true,
                    close_window: false,
                    apply_settings: false,
                    apply_windows: false,
                };
            }
            return EarlyInput {
                blocking: true,
                close_window: true,
                apply_settings: false,
                apply_windows: false,
            };
        }

        let initial_picker = matches!(self.state, ViewState::Picker);
        if initial_picker {
            let inputs = picker_inputs_from_events(events);
            for input in inputs {
                if !matches!(self.state, ViewState::Picker) {
                    break;
                }
                self.apply_picker_input(input);
            }
        } else {
            let f5 = key_pressed_once(events, egui::Key::F5);
            if f5 {
                self.return_to_picker(ctx);
            } else {
                if unmodified_key_pressed_once(events, egui::Key::S) && self.can_open_series_list()
                {
                    self.open_series_list(now);
                    return EarlyInput {
                        blocking: true,
                        close_window: false,
                        apply_settings: false,
                        apply_windows: false,
                    };
                }
                if let Some(slot) = window_slot_from_events(events) {
                    // W/C slot changes re-render shown frames, so finish any
                    // deferred MPR target first.
                    self.flush_mpr_target();
                    self.set_window_slot(slot);
                }
                if matches!(
                    self.state,
                    ViewState::Synthetic(_) | ViewState::Image(_) | ViewState::Directory(_)
                ) {
                    if events.iter().any(|event| matches!(event,
                        egui::Event::Key { key, physical_key, pressed: true, repeat: false, modifiers }
                        if modifiers.is_none() && physical_key.unwrap_or(*key) == egui::Key::I
                    )) {
                        self.show_info = !self.show_info;
                    }
                    self.handle_mpr_shortcuts(events);
                    // Pointer and held-W state are processed before key/wheel
                    // gestures so the same frame cannot both start a mouse
                    // gesture and correct W/C, or scroll with the wheel while
                    // W owns the mouse.
                    self.process_pointer_events(events, now);
                    let viewer_events = if ctx.memory(|memory| memory.focused().is_some()) {
                        let filtered: Vec<egui::Event> = events
                            .iter()
                            .filter(|event| {
                                !matches!(
                                    event,
                                    egui::Event::Key {
                                        key,
                                        physical_key,
                                        ..
                                    } if physical_key.unwrap_or(*key) == egui::Key::Delete
                                )
                            })
                            .cloned()
                            .collect();
                        parsed_viewer_events(&filtered)
                    } else {
                        parsed_viewer_events(events)
                    };
                    let (changed, owner) = self.process_viewer_events(&viewer_events, now);
                    // Apply the final MPR target of this update once, before
                    // the aligned source slice is checked or anything is drawn.
                    if self.mpr.is_some() {
                        self.flush_mpr_target();
                    }
                    if changed && matches!(self.state, ViewState::Directory(_)) {
                        self.sync_directory_now(now, owner);
                    }
                }
            }
        }
        EarlyInput::none()
    }

    fn return_to_picker(&mut self, ctx: &egui::Context) {
        let now = self.animation_clock.elapsed();
        self.series_list_modal = None;
        self.reset_mpr();
        self.reset_scroll_abort(now);
        self.measurements.clear();
        self.ellipse_cache.clear();
        self.manual_window = None;
        self.camera = Camera::default();
        self.camera_key = None;
        self.view_geometry = None;
        self.generation += 1;
        if let Some(pool) = &self.open_pool {
            pool.reset(self.generation);
        }
        if let Some(worker) = &self.decode_worker {
            worker.reset(self.generation);
        }
        self.reset_thumbnails(self.generation);
        self.state = ViewState::Picker;
        self.loader_visual = None;
        self.ensure_picker_listing();
        ctx.request_repaint();
    }

    fn begin_study_open(&mut self) -> u64 {
        let now = self.animation_clock.elapsed();
        self.series_list_modal = None;
        self.reset_mpr();
        self.reset_scroll_abort(now);
        self.measurements.clear();
        self.ellipse_cache.clear();
        self.manual_window = None;
        self.camera = Camera::default();
        self.camera_key = None;
        self.view_geometry = None;
        self.generation += 1;
        let generation = self.generation;
        if let Some(worker) = &self.decode_worker {
            worker.reset(generation);
        }
        self.reset_thumbnails(generation);
        generation
    }

    fn start_loading(&mut self) {
        self.loader_visual = Some(LoadingVisual::new(
            self.animation_clock.elapsed().as_secs_f64(),
        ));
        self.state = ViewState::Loading;
    }

    fn open_study(&mut self, path: PathBuf) {
        self.picker.clear_marks();
        let generation = self.begin_study_open();
        if let Some(pool) = &self.open_pool {
            pool.submit(generation, path);
            self.start_loading();
        } else {
            self.state = ViewState::Error {
                message: LoadError::Io.message(),
                skipped: None,
                sources_total: 0,
                sources_failed: 0,
            };
        }
    }

    /// Open all marked sources as one batch/request of the current generation.
    /// Taking the marks clears them before the request so an open action never
    /// leaves hidden marks behind.
    fn open_selected_sources(&mut self) {
        let paths = self.picker.take_marked();
        if paths.is_empty() {
            return;
        }
        let generation = self.begin_study_open();
        if let Some(pool) = &self.open_pool {
            pool.submit_many(generation, paths);
            self.start_loading();
        } else {
            self.state = ViewState::Error {
                message: LoadError::Io.message(),
                skipped: None,
                sources_total: 0,
                sources_failed: 0,
            };
        }
    }

    fn activate_picker_entry(&mut self, activate: PickerActivate) {
        match activate {
            PickerActivate::OpenFile(path) => self.open_study(path),
            PickerActivate::EnterDirectory(path) => self.request_picker_directory(path),
        }
    }

    fn apply_picker_input(&mut self, input: PickerInput) {
        match input {
            PickerInput::Move(delta) => {
                if self.picker.move_selection(delta) {
                    self.scroll_to_selection = true;
                }
            }
            PickerInput::Activate => {
                if self.picker.has_marks() {
                    self.open_selected_sources();
                } else if let Some(activate) = self.picker.activate_selected() {
                    self.activate_picker_entry(activate);
                }
            }
            PickerInput::Up => {
                if let Some(parent) = self.picker.up_target() {
                    self.request_picker_directory(parent);
                }
            }
            PickerInput::OpenFile => {
                if let Some(path) = self.picker.selected_file() {
                    self.open_study(path);
                }
            }
            PickerInput::OpenFolder => {
                let folder = self.picker.current_folder();
                self.open_study(folder);
            }
            PickerInput::ToggleMark => {
                self.picker.toggle_mark_selected();
            }
            PickerInput::ClearMarks => {
                self.picker.clear_marks();
            }
            PickerInput::EnterDirectory => {
                if let Some(path) = self.picker.selected_directory() {
                    self.request_picker_directory(path);
                }
            }
        }
    }

    fn apply_ui_action(&mut self, action: UiAction, ctx: &egui::Context) {
        match action {
            UiAction::ResetToPicker => {
                if !matches!(self.state, ViewState::Picker) {
                    self.return_to_picker(ctx);
                }
            }
            UiAction::PickerInput(input) => {
                if matches!(self.state, ViewState::Picker) {
                    self.apply_picker_input(input);
                }
            }
            UiAction::PickerSelect(index) => {
                if matches!(self.state, ViewState::Picker) {
                    self.picker.select(index);
                }
            }
            UiAction::PickerActivate(index) => {
                if matches!(self.state, ViewState::Picker) {
                    self.picker.select(index);
                    if let Some(activate) = self.picker.activate_selected() {
                        self.activate_picker_entry(activate);
                    }
                }
            }
            UiAction::PickerToggleMark(index) => {
                if matches!(self.state, ViewState::Picker) {
                    if let Some(path) = self
                        .picker
                        .entries()
                        .get(index)
                        .map(|entry| entry.path.clone())
                    {
                        self.picker.toggle_mark(&path);
                    }
                }
            }
            UiAction::PickerBack => {
                if matches!(self.state, ViewState::Picker) {
                    if let Some(path) = self.picker.back_target() {
                        self.request_picker_directory(path);
                    }
                }
            }
            UiAction::OpenSeriesList => {
                let now = self.animation_clock.elapsed();
                self.open_series_list(now);
            }
        }
    }

    fn navigate_slice_requested(&mut self, delta: i32) -> i32 {
        if let ViewState::Directory(directory) = &mut self.state {
            let before = directory.session.requested_position().slice as i64;
            directory.session.navigate_slice(delta);
            let after = directory.session.requested_position().slice as i64;
            (after - before) as i32
        } else {
            0
        }
    }

    /// Slice dragging works only on a shown series image whose requested
    /// series matches the shown one: an unfinished series switch must not
    /// start a drag against the old series still on screen.
    fn slice_drag_context(&self) -> Option<(usize, usize)> {
        if let Some(mpr) = &self.mpr {
            let projection = mpr.view.active_projection();
            return Some((
                mpr.view.plane_dimension(projection),
                mpr.view.active_plane_index(),
            ));
        }
        let ViewState::Directory(directory) = &self.state else {
            return None;
        };
        directory.shown.as_ref()?;
        let requested = directory.session.requested_position();
        if let Some(shown) = directory.session.shown() {
            if shown.position.series != requested.series {
                return None;
            }
        }
        let slice_count = directory.session.series_frame_count(requested.series);
        if slice_count == 0 {
            return None;
        }
        Some((slice_count, requested.slice))
    }

    fn requested_slice_at_boundary(&self, slice_count: usize) -> bool {
        let ViewState::Directory(directory) = &self.state else {
            return false;
        };
        let slice = directory.session.requested_position().slice;
        slice == 0 || slice + 1 >= slice_count
    }

    fn apply_slice_drag_move(
        &mut self,
        pointer_y: f64,
        geometry: ViewGeometry,
        last_y: f64,
        remainder: f64,
    ) -> bool {
        let dy = pointer_y - last_y;
        let Some((slice_count, current_slice)) = self.slice_drag_context() else {
            self.pointer_gesture = None;
            return false;
        };
        if self.mpr.as_ref().is_some_and(|mpr| mpr.view.is_oblique()) {
            // Oblique drag uses the active panel's local normal in physical
            // coordinates: the nearest base-plane index can stay unchanged
            // even when the common point really moved.
            let threshold = slice_drag_threshold(f64::from(geometry.area.height()), slice_count);
            let (steps, rest) = if !dy.is_finite() || slice_count == 0 {
                (0, 0.0)
            } else {
                accumulate_slice_drag(remainder, dy, threshold)
            };
            let mut new_remainder = rest;
            let mut changed = false;
            if steps != 0 {
                let before = self
                    .mpr
                    .as_ref()
                    .map(|mpr| mpr.view.point_patient())
                    .unwrap_or([0.0; 3]);
                let moved_any = self.mpr_scroll(steps, 1);
                let after = self
                    .mpr
                    .as_ref()
                    .map(|mpr| mpr.view.point_patient())
                    .unwrap_or(before);
                if !moved_any || after == before {
                    new_remainder = 0.0;
                } else {
                    changed = true;
                    if let Some(ranges) = self
                        .mpr
                        .as_ref()
                        .and_then(|mpr| mpr.view.active_movement_ranges())
                    {
                        let at_boundary = if steps > 0 {
                            ranges.normal.1 <= 1e-9
                        } else {
                            ranges.normal.0 >= -1e-9
                        };
                        if at_boundary {
                            new_remainder = 0.0;
                        }
                    }
                }
            }
            self.pointer_gesture = Some(PointerGesture::Scroll {
                last_y: pointer_y,
                remainder: new_remainder,
            });
            return changed;
        }
        if self.mpr.is_some() {
            let mut steps = 0;
            let at_first = current_slice == 0;
            let at_last = current_slice + 1 >= slice_count;
            let mut new_remainder = if !dy.is_finite() || slice_count <= 1 {
                0.0
            } else if (at_last && dy > 0.0) || (at_first && dy < 0.0) {
                0.0
            } else {
                let threshold =
                    slice_drag_threshold(f64::from(geometry.area.height()), slice_count);
                let (computed, rest) = accumulate_slice_drag(remainder, dy, threshold);
                steps = computed;
                rest
            };
            let mut changed = false;
            if steps != 0 {
                let before = current_slice as i64;
                self.mpr_scroll(steps, 1);
                let after = self
                    .mpr
                    .as_ref()
                    .map_or(before, |mpr| mpr.view.active_plane_index() as i64);
                let moved = after - before;
                if moved == 0 {
                    new_remainder = 0.0;
                } else {
                    changed = true;
                    let at_last_after = after + 1 >= slice_count as i64;
                    let at_first_after = after == 0;
                    if moved != i64::from(steps) || at_last_after || at_first_after {
                        new_remainder = 0.0;
                    }
                }
            }
            self.pointer_gesture = Some(PointerGesture::Scroll {
                last_y: pointer_y,
                remainder: new_remainder,
            });
            return changed;
        }
        let mut steps = 0;
        let at_first = current_slice == 0;
        let at_last = current_slice + 1 >= slice_count;
        let mut new_remainder = if !dy.is_finite() || slice_count <= 1 {
            0.0
        } else if (at_last && dy > 0.0) || (at_first && dy < 0.0) {
            // Beyond the series boundary keep no debt, so reversing direction
            // takes effect after one threshold again.
            0.0
        } else {
            let threshold = slice_drag_threshold(f64::from(geometry.area.height()), slice_count);
            let (computed, rest) = accumulate_slice_drag(remainder, dy, threshold);
            steps = computed;
            rest
        };
        let mut changed = false;
        if steps != 0 {
            let moved = self.navigate_slice_requested(steps);
            if moved == 0 {
                new_remainder = 0.0;
            } else {
                changed = true;
                if moved != steps || self.requested_slice_at_boundary(slice_count) {
                    new_remainder = 0.0;
                }
            }
        }
        self.pointer_gesture = Some(PointerGesture::Scroll {
            last_y: pointer_y,
            remainder: new_remainder,
        });
        changed
    }

    /// Jump to the first/last slice of the requested series in one Session
    /// change. Cancels repetition and pointer capture, finishes the active
    /// trace hold, and leaves camera, W/C, info row and modifier state alone.
    fn jump_to_slice_boundary(&mut self, last: bool, now: Duration) -> bool {
        let was_slice = self.gestures.is_slice_active();
        self.gestures.cancel_holds();
        self.pointer_gesture = None;
        self.last_middle_click = None;
        if was_slice {
            self.scroll_trace.end_hold(now, true);
        }
        if let ViewState::Directory(directory) = &mut self.state {
            directory.session.navigate_slice_boundary(last)
        } else {
            false
        }
    }

    fn navigate_series_requested(&mut self, delta: i32) -> bool {
        if let ViewState::Directory(directory) = &mut self.state {
            directory.session.navigate_series(delta)
        } else {
            false
        }
    }

    /// Submit the session's current target if needed, updating trace counters
    /// for replaced or cancelled in-flight requests.
    fn sync_directory_now(&mut self, now: Duration, owner: Option<u64>) {
        let (old_id, request, still_outstanding) = match &mut self.state {
            ViewState::Directory(directory) => {
                let old_id = directory.session.outstanding_id();
                let request = directory.session.sync();
                let still_outstanding = directory.session.outstanding_id();
                (old_id, request, still_outstanding)
            }
            _ => return,
        };
        if let Some(old_id) = old_id {
            let replaced = request.as_ref().is_some_and(|request| request.id != old_id);
            if replaced {
                self.scroll_trace.request_replaced(old_id, owner);
            } else if request.is_none() && still_outstanding.is_none() {
                self.scroll_trace.request_cancelled(old_id);
            }
        }
        if let Some(request) = request {
            let id = request.id;
            self.scroll_trace.request_issued(owner, id, now);
            if let Some(worker) = &self.decode_worker {
                worker.submit(request);
            }
        }
    }

    fn apply_slice_step(&mut self, direction: i32, steps: u32) -> (bool, Option<u64>) {
        let delta = direction.saturating_mul(steps as i32);
        let moved = self.navigate_slice_requested(delta);
        if moved == 0 {
            return (false, None);
        }
        let actual = moved.unsigned_abs();
        let owner = self
            .scroll_trace
            .record_step(actual, actual.saturating_sub(1));
        (true, owner)
    }

    fn process_viewer_events(
        &mut self,
        events: &[ViewerEvent],
        now: Duration,
    ) -> (bool, Option<u64>) {
        let mut changed = false;
        let mut owner = None;
        let directory_view = matches!(self.state, ViewState::Directory(_));
        for event in events {
            match *event {
                ViewerEvent::Modifiers {
                    shift,
                    ctrl,
                    blocked,
                } => {
                    self.gg_prefix = None;
                    let was_slice = self.gestures.is_slice_active();
                    self.gestures.handle(
                        GestureInput::Modifiers {
                            shift,
                            ctrl,
                            blocked,
                        },
                        now,
                    );
                    if was_slice && !self.gestures.is_slice_active() {
                        self.scroll_trace.end_hold(now, true);
                    }
                }
                ViewerEvent::Press {
                    key,
                    shift,
                    ctrl,
                    blocked,
                } => {
                    // Any other key press breaks a pending `g` prefix.
                    self.gg_prefix = None;
                    if self
                        .mpr
                        .as_ref()
                        .is_some_and(|mpr| mpr.layout.is_triptych())
                        && matches!(key, ViewerKey::H | ViewerKey::L)
                        && !ctrl
                        && !blocked
                        && !shift
                        && !self.gestures.r_held()
                        && self.active_tool.is_none()
                        && !self.gestures.tool_mode()
                        && !self.gestures.z_held()
                    {
                        let delta = if key == ViewerKey::H { -1 } else { 1 };
                        self.mpr_select_neighbor(delta);
                        continue;
                    }
                    let was_slice = self.gestures.is_slice_active();
                    let step = self.gestures.handle(
                        GestureInput::Press {
                            key,
                            shift,
                            ctrl,
                            blocked,
                        },
                        now,
                    );
                    if !was_slice && self.gestures.is_slice_active() && directory_view {
                        self.scroll_trace.begin_hold(now);
                    } else if was_slice && !self.gestures.is_slice_active() {
                        self.scroll_trace.end_hold(now, true);
                    }
                    if let Some(step) = step {
                        match step.action {
                            GestureAction::Slice(direction) => {
                                if self.mpr.is_some() {
                                    if self.mpr_scroll(direction, step.steps) {
                                        changed = true;
                                    } else if self.gestures.is_active() {
                                        let was = self.gestures.is_slice_active();
                                        self.gestures.clear_active();
                                        if was {
                                            self.scroll_trace.end_hold(now, true);
                                        }
                                    }
                                } else if directory_view {
                                    let cross_tool = self
                                        .active_tool
                                        .is_some_and(|tool| tool.kind == ToolKind::CrossRuler);
                                    let (moved, step_owner) =
                                        self.apply_slice_step(direction, step.steps);
                                    if moved {
                                        if cross_tool {
                                            self.preserve_cross_scroll = true;
                                        }
                                        changed = true;
                                        owner = step_owner.or(owner);
                                    } else if self.gestures.is_active() {
                                        // Boundary: stop the repeat instead of
                                        // spinning a repaint timer that can never
                                        // move the target.
                                        let was = self.gestures.is_slice_active();
                                        self.gestures.clear_active();
                                        if was {
                                            self.scroll_trace.end_hold(now, true);
                                        }
                                    }
                                } else if self.gestures.is_active() {
                                    // Slice keys do nothing in a single frame
                                    // or synthetic view, but camera keys still
                                    // work there.
                                    self.gestures.clear_active();
                                }
                            }
                            GestureAction::Tool(key, shift) => {
                                // Tool changes need the shown frame pixels.
                                self.flush_mpr_target();
                                if !self.apply_tool_action(key, shift, step.steps) {
                                    self.gestures.clear_active();
                                }
                            }
                            GestureAction::MovePoint(dx, dy) => {
                                if self.mpr_move_plane(dx, dy, step.steps) {
                                    changed = true;
                                } else {
                                    self.gestures.clear_active();
                                }
                            }
                            GestureAction::Rotate(direction) => {
                                if self.mpr_rotate(direction, step.steps) {
                                    changed = true;
                                } else {
                                    self.gestures.clear_active();
                                }
                            }
                            action => {
                                if !self.has_viewer_image()
                                    || !self.apply_camera_action(action, step.steps)
                                {
                                    self.gestures.clear_active();
                                }
                            }
                        }
                    }
                    if !directory_view && self.gestures.is_slice_active() {
                        self.gestures.clear_active();
                    }
                }
                ViewerEvent::Release(key) => {
                    self.gg_prefix = None;
                    let was_slice = self.gestures.is_slice_active();
                    self.gestures.handle(GestureInput::Release(key), now);
                    if !directory_view && self.gestures.is_slice_active() {
                        self.gestures.clear_active();
                    }
                    if !was_slice && self.gestures.is_slice_active() && directory_view {
                        // A boundary stopped the timer, not the underlying hold.
                        self.scroll_trace.begin_hold(now);
                    } else if was_slice && !self.gestures.is_slice_active() {
                        self.scroll_trace.end_hold(now, true);
                    }
                }
                ViewerEvent::ResetMprOrientation => {
                    self.gg_prefix = None;
                    if self.mpr.is_some() {
                        let reset = self.mpr_reset_orientation();
                        let was_slice = self.gestures.is_slice_active();
                        self.reset_gestures();
                        if was_slice {
                            self.scroll_trace.end_hold(now, false);
                        }
                        if reset {
                            self.flush_mpr_target();
                            changed = true;
                            owner = None;
                        }
                    }
                }
                ViewerEvent::FocusLost => {
                    // Commit the final requested target before clearing inputs.
                    self.flush_mpr_target();
                    let was_slice = self.gestures.is_slice_active();
                    self.gestures.handle(GestureInput::FocusLost, now);
                    self.gestures.set_tool_mode(false);
                    self.active_tool = None;
                    self.tool_drag = None;
                    self.pointer_gesture = None;
                    self.last_middle_click = None;
                    self.gg_prefix = None;
                    self.reset_w_gesture();
                    if was_slice && !self.gestures.is_slice_active() {
                        self.scroll_trace.end_hold(now, true);
                    }
                }
                ViewerEvent::Series(delta) => {
                    self.gg_prefix = None;
                    if self.navigate_series_requested(delta) {
                        changed = true;
                        owner = None;
                        self.apply_series_switch(now);
                    }
                }
                ViewerEvent::WheelSlice(delta) => {
                    self.gg_prefix = None;
                    if self.w_held {
                        // While physical W is held the mouse belongs to W/C.
                        continue;
                    }
                    if self.mpr.is_some() {
                        if self.mpr_scroll(delta, 1) {
                            changed = true;
                        }
                    } else if self.navigate_slice_requested(delta) != 0 {
                        if self.active_tool.is_some() {
                            self.reset_gestures();
                        }
                        changed = true;
                    }
                }
                ViewerEvent::ToolCommand(command) => {
                    self.gg_prefix = None;
                    // Switching the instrument is a command boundary.
                    self.flush_mpr_target();
                    match command {
                        ToolCommand::Ruler => self.toggle_tool(ToolKind::Ruler, now),
                        ToolCommand::Ellipse => self.toggle_tool(ToolKind::Ellipse, now),
                        ToolCommand::CrossRuler => self.toggle_tool(ToolKind::CrossRuler, now),
                    };
                }
                ViewerEvent::ToolSpace => {
                    self.gg_prefix = None;
                    self.flush_mpr_target();
                    if self.space_keeps_ruler_priority() {
                        self.switch_tool_end();
                    } else {
                        self.fit_current_slice_camera();
                    }
                }
                ViewerEvent::CommitTool => {
                    self.gg_prefix = None;
                    self.flush_mpr_target();
                    self.commit_active_tool();
                }
                ViewerEvent::DeleteLast => {
                    self.gg_prefix = None;
                    self.flush_mpr_target();
                    self.delete_last_measurement();
                }
                ViewerEvent::BreakGg => {
                    self.gg_prefix = None;
                }
                ViewerEvent::GKey {
                    shift,
                    ctrl,
                    blocked,
                } => {
                    if ctrl
                        || blocked
                        || self.gestures.z_held()
                        || !matches!(self.state, ViewState::Directory(_))
                    {
                        self.gg_prefix = None;
                        continue;
                    }
                    if self.mpr.is_some() {
                        let was_slice = self.gestures.is_slice_active();
                        self.gestures.cancel_holds();
                        self.pointer_gesture = None;
                        self.last_middle_click = None;
                        if was_slice {
                            self.scroll_trace.end_hold(now, true);
                        }
                        if shift {
                            self.gg_prefix = None;
                            if self.mpr_jump_boundary(true) {
                                changed = true;
                                owner = None;
                            }
                            continue;
                        }
                        if let Some(start) = self.gg_prefix {
                            if now.checked_sub(start).is_some_and(|elapsed| {
                                elapsed <= Duration::from_millis(GG_PAIR_WINDOW_MS)
                            }) {
                                self.gg_prefix = None;
                                if self.mpr_jump_boundary(false) {
                                    changed = true;
                                    owner = None;
                                }
                            } else {
                                self.gg_prefix = Some(now);
                            }
                        } else {
                            self.gg_prefix = Some(now);
                        }
                        continue;
                    }
                    if shift {
                        // Shift+G jumps to the last slice immediately.
                        self.gg_prefix = None;
                        if self.jump_to_slice_boundary(true, now) {
                            if self.active_tool.is_some() {
                                self.reset_gestures();
                            }
                            changed = true;
                            owner = None;
                        }
                        continue;
                    }
                    if let Some(start) = self.gg_prefix {
                        if now.checked_sub(start).is_some_and(|elapsed| {
                            elapsed <= Duration::from_millis(GG_PAIR_WINDOW_MS)
                        }) {
                            self.gg_prefix = None;
                            if self.jump_to_slice_boundary(false, now) {
                                if self.active_tool.is_some() {
                                    self.reset_gestures();
                                }
                                changed = true;
                                owner = None;
                            }
                        } else {
                            // Expired pair: this G starts a new pair.
                            self.gg_prefix = Some(now);
                        }
                    } else {
                        self.gg_prefix = Some(now);
                    }
                }
            }
        }
        (changed, owner)
    }

    fn process_pointer_events(&mut self, events: &[egui::Event], now: Duration) {
        let has_image = self.has_viewer_image();
        let mut geometry = self.view_geometry;
        let mut slice_changed = false;
        for event in events {
            match event {
                egui::Event::Key {
                    key,
                    physical_key,
                    pressed,
                    repeat,
                    ..
                } => {
                    // Physical W (Ц on the Russian layout) owns the mouse
                    // while held. Repeats never start or resume the gesture.
                    if physical_key.unwrap_or(*key) != egui::Key::W || *repeat {
                        continue;
                    }
                    if *pressed {
                        self.flush_mpr_target();
                        if !has_image {
                            self.reset_w_gesture();
                            continue;
                        }
                        self.w_held = true;
                        self.w_anchor = None;
                        // Pressing W cancels any mouse gesture already begun so
                        // movement cannot zoom/pan/scroll and correct W/C at once.
                        self.pointer_gesture = None;
                        self.tool_drag = None;
                        self.last_middle_click = None;
                        if let (Some(geometry), Some(pointer)) = (geometry, self.last_pointer_pos) {
                            let pos = egui::pos2(pointer[0] as f32, pointer[1] as f32);
                            if geometry.area.contains(pos) {
                                self.w_anchor = Some(WindowDragAnchor {
                                    pointer,
                                    base: self.current_window_values(),
                                });
                            }
                        }
                    } else {
                        self.w_held = false;
                        self.w_anchor = None;
                    }
                }
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers,
                    ..
                } => {
                    self.last_pointer_pos = Some([f64::from(pos.x), f64::from(pos.y)]);
                    // Button press/release is a command boundary: commit the
                    // final dragged target (including the last step on release)
                    // before tool/panel actions read shown pixels.
                    self.flush_mpr_target();
                    if self.w_held {
                        self.pointer_gesture = None;
                        self.last_middle_click = None;
                        continue;
                    }
                    if !has_image {
                        self.pointer_gesture = None;
                        self.last_middle_click = None;
                        continue;
                    }
                    if *pressed && self.mpr_activate_panel_at(*pos).is_some() {
                        geometry = self.view_geometry;
                    }
                    let Some(geometry) = geometry else {
                        self.pointer_gesture = None;
                        continue;
                    };
                    let tool_active = self.active_tool_on_shown_frame();
                    match (*button, *pressed) {
                        (egui::PointerButton::Primary, true) => {
                            if tool_active && geometry.area.contains(*pos) {
                                let kind =
                                    self.active_tool.map_or(ToolKind::Ruler, |tool| tool.kind);
                                match kind {
                                    ToolKind::Ruler => {
                                        if let Some(pixel) =
                                            self.pointer_image_pixel(*pos, geometry)
                                        {
                                            if let Some(end) =
                                                self.draft_endpoint_at(*pos, geometry)
                                            {
                                                if let Some(tool) = self.active_tool.as_mut() {
                                                    match &mut tool.draft {
                                                        ToolDraft::Ruler(draft) => {
                                                            draft.active_end = end;
                                                        }
                                                        ToolDraft::RulerPending
                                                        | ToolDraft::Ellipse(_)
                                                        | ToolDraft::CrossRuler(_) => {}
                                                    }
                                                }
                                                self.tool_drag = Some(ToolDragState::LineEndpoint);
                                                self.pointer_gesture =
                                                    Some(PointerGesture::ToolDrag);
                                                continue;
                                            }
                                            if self.start_ruler_pointer(pixel) {
                                                continue;
                                            }
                                        }
                                    }
                                    ToolKind::Ellipse => {
                                        let Some(pixel) = self.pointer_image_pixel(*pos, geometry)
                                        else {
                                            continue;
                                        };
                                        if let Some(handle) = self.ellipse_handle_at(*pos, geometry)
                                        {
                                            self.tool_drag = Some(match handle {
                                                EllipseHandle::Width => {
                                                    ToolDragState::EllipseResizeWidth
                                                }
                                                EllipseHandle::Height => {
                                                    ToolDragState::EllipseResizeHeight
                                                }
                                            });
                                            self.pointer_gesture = Some(PointerGesture::ToolDrag);
                                            continue;
                                        }
                                        let Some((_, spacing, _, _)) = self.current_image_meta()
                                        else {
                                            continue;
                                        };
                                        let Some(tool) = self.active_tool.as_ref() else {
                                            continue;
                                        };
                                        let ToolDraft::Ellipse(ellipse) = tool.draft else {
                                            continue;
                                        };
                                        if ellipse.contains_pixel(pixel, spacing) {
                                            self.tool_drag = Some(ToolDragState::EllipseMove {
                                                start_center: ellipse.center,
                                                start_pixel: pixel,
                                            });
                                            self.pointer_gesture = Some(PointerGesture::ToolDrag);
                                        }
                                        continue;
                                    }
                                    ToolKind::CrossRuler => continue,
                                }
                            } else if !tool_active
                                && self.pointer_gesture.is_none()
                                && modifiers.is_none()
                                && geometry.area.contains(*pos)
                                && self.slice_drag_context().is_some()
                            {
                                self.pointer_gesture = Some(PointerGesture::Scroll {
                                    last_y: f64::from(pos.y),
                                    remainder: 0.0,
                                });
                            }
                        }
                        (egui::PointerButton::Primary, false) => {
                            if matches!(self.pointer_gesture, Some(PointerGesture::ToolDrag)) {
                                self.release_tool_drag();
                            } else if matches!(
                                self.pointer_gesture,
                                Some(PointerGesture::Scroll { .. })
                            ) {
                                self.pointer_gesture = None;
                                self.tool_drag = None;
                            }
                            self.mpr_clear_pointer_panel();
                        }
                        (egui::PointerButton::Secondary, true) => {
                            if self.pointer_gesture.is_none() && geometry.area.contains(*pos) {
                                let anchor = self.tool_anchor_viewport().unwrap_or([
                                    f64::from(pos.x - geometry.area.min.x),
                                    f64::from(pos.y - geometry.area.min.y),
                                ]);
                                self.pointer_gesture = Some(PointerGesture::Zoom {
                                    anchor,
                                    start_camera: self.camera,
                                    start_pointer: [f64::from(pos.x), f64::from(pos.y)],
                                });
                            }
                        }
                        (egui::PointerButton::Secondary, false) => {
                            if matches!(self.pointer_gesture, Some(PointerGesture::Zoom { .. })) {
                                self.pointer_gesture = None;
                            }
                        }
                        (egui::PointerButton::Middle, true) => {
                            let in_area = geometry.area.contains(*pos);
                            let double = in_area
                                && self.last_middle_click.is_some_and(|last| {
                                    now.saturating_sub(last.at)
                                        <= Duration::from_millis(MIDDLE_DOUBLE_CLICK_MS)
                                        && last.pos.distance(*pos) <= MIDDLE_CLICK_MAX_DIST
                                });
                            if !in_area {
                                self.last_middle_click = None;
                            } else if double {
                                self.last_middle_click = None;
                                self.pointer_gesture = None;
                                self.reset_camera_to_fit();
                            } else if self.pointer_gesture.is_none() {
                                self.pointer_gesture = Some(PointerGesture::Pan {
                                    start_camera: self.camera,
                                    start_pointer: [f64::from(pos.x), f64::from(pos.y)],
                                });
                            }
                        }
                        (egui::PointerButton::Middle, false) => {
                            if let Some(PointerGesture::Pan { start_pointer, .. }) =
                                self.pointer_gesture
                            {
                                let dx = f64::from(pos.x) - start_pointer[0];
                                let dy = f64::from(pos.y) - start_pointer[1];
                                if dx.hypot(dy) <= f64::from(MIDDLE_CLICK_MAX_DIST)
                                    && geometry.area.contains(*pos)
                                {
                                    self.last_middle_click =
                                        Some(MiddleClick { at: now, pos: *pos });
                                } else {
                                    self.last_middle_click = None;
                                }
                                self.pointer_gesture = None;
                            }
                        }
                        _ => {}
                    }
                }
                egui::Event::PointerMoved(pos) => {
                    let pointer = [f64::from(pos.x), f64::from(pos.y)];
                    self.last_pointer_pos = Some(pointer);
                    if self.w_held {
                        self.pointer_gesture = None;
                        if has_image {
                            if let Some(geometry) = geometry {
                                self.apply_window_drag_move(pointer, geometry);
                            } else {
                                self.w_anchor = None;
                            }
                        } else {
                            self.w_anchor = None;
                        }
                        continue;
                    }
                    if matches!(self.pointer_gesture, Some(PointerGesture::ToolDrag)) {
                        if has_image {
                            if let Some(geometry) = geometry {
                                self.update_tool_drag(*pos, geometry);
                            }
                        }
                        continue;
                    }
                    if self.pointer_gesture.is_some() {
                        if let Some(panel) = self
                            .mpr
                            .as_ref()
                            .filter(|mpr| mpr.layout.is_triptych())
                            .and_then(|mpr| mpr.pointer_panel)
                        {
                            if self
                                .mpr
                                .as_ref()
                                .is_some_and(|mpr| mpr.view.active_projection() != panel)
                            {
                                self.mpr_restore_gesture_panel(panel);
                                geometry = self.view_geometry;
                            }
                        }
                    }
                    let Some(gesture) = self.pointer_gesture else {
                        continue;
                    };
                    let Some(geometry) = geometry else {
                        self.pointer_gesture = None;
                        continue;
                    };
                    match gesture {
                        PointerGesture::Zoom {
                            anchor,
                            start_camera,
                            start_pointer,
                        } => {
                            let dy = pointer[1] - start_pointer[1];
                            let mut camera = start_camera;
                            camera.zoom_by_factor(
                                camera::drag_zoom_factor(dy),
                                geometry.image_width,
                                geometry.image_height,
                                geometry.viewport_width(),
                                geometry.viewport_height(),
                                anchor,
                            );
                            self.camera = camera;
                        }
                        PointerGesture::Pan {
                            start_camera,
                            start_pointer,
                        } => {
                            let dx = pointer[0] - start_pointer[0];
                            let dy = pointer[1] - start_pointer[1];
                            let mut camera = start_camera;
                            camera.pan_by_points(
                                dx,
                                dy,
                                geometry.image_width,
                                geometry.image_height,
                                geometry.viewport_width(),
                                geometry.viewport_height(),
                            );
                            self.camera = camera;
                        }
                        PointerGesture::Scroll { last_y, remainder } => {
                            if self.apply_slice_drag_move(pointer[1], geometry, last_y, remainder) {
                                slice_changed = true;
                            }
                        }
                        PointerGesture::ToolDrag => {}
                    }
                }
                egui::Event::PointerGone | egui::Event::WindowFocused(false) => {
                    // Keep the final target requested before focus/capture loss,
                    // then cancel the capture so later moves do nothing.
                    self.flush_mpr_target();
                    self.pointer_gesture = None;
                    self.tool_drag = None;
                    self.last_middle_click = None;
                    self.w_anchor = None;
                    self.mpr_clear_pointer_panel();
                    if matches!(event, egui::Event::PointerGone) {
                        // Pausing while the pointer is out of the window keeps
                        // W physically held; returning inside re-anchors.
                        self.last_pointer_pos = None;
                    } else {
                        self.w_held = false;
                    }
                }
                _ => {}
            }
        }
        // Keep accumulating movement in requested_position, but let the
        // decoder finish a useful frame before submitting the newest target.
        // Reversal or release can supersede that frame immediately.
        let dragging = matches!(self.pointer_gesture, Some(PointerGesture::Scroll { .. }));
        let on_path =
            matches!(&self.state, ViewState::Directory(d) if d.session.pending_on_drag_path());
        // MPR never decodes during a drag; its deferred target is flushed once
        // at the end of the update, so only the 2D path syncs here.
        if self.mpr.is_none() && ((on_path && !dragging) || (slice_changed && !on_path)) {
            self.sync_directory_now(now, None);
        }
    }

    /// Automatic repeating steps run after a ready decode response has been
    /// shown. While a slice decode is in flight no timer repaint is scheduled,
    /// so slow decoding is not flooded with target changes or replacement
    /// requests; camera gestures do not wait for the decoder.
    fn auto_scroll_step(&mut self, now: Duration) -> Option<Duration> {
        if !self.gestures.is_active() {
            return None;
        }
        let Some(action) = self.gestures.active_action() else {
            return None;
        };
        match action {
            GestureAction::Slice(_) => {
                let (is_directory, ready) = if self.mpr.is_some() {
                    (true, true)
                } else {
                    match &self.state {
                        ViewState::Directory(directory) => (true, !directory.session.is_loading()),
                        _ => (false, false),
                    }
                };
                if !is_directory {
                    let was_slice = self.gestures.is_slice_active();
                    self.gestures.reset();
                    if was_slice {
                        self.scroll_trace.end_hold(now, true);
                    }
                    return None;
                }
                if !ready {
                    return None;
                }
            }
            GestureAction::Zoom(_) | GestureAction::Pan(..) => {
                if !self.has_viewer_image() {
                    self.gestures.reset();
                    return None;
                }
            }
            GestureAction::Tool(..) => {
                if !self.has_viewer_image() || !self.active_tool_on_shown_frame() {
                    self.reset_gestures();
                    return None;
                }
            }
            GestureAction::MovePoint(..) | GestureAction::Rotate(..) => {
                if self.mpr.is_none() {
                    self.gestures.reset();
                    return None;
                }
            }
        }
        let Some(step) = self.gestures.poll(now) else {
            return self.gestures.next_due().map(|due| due.saturating_sub(now));
        };
        match step.action {
            GestureAction::Slice(direction) => {
                if self.mpr.is_some() {
                    if !self.mpr_scroll(direction, step.steps) {
                        let was_slice = self.gestures.is_slice_active();
                        self.gestures.clear_active();
                        if was_slice {
                            self.scroll_trace.end_hold(now, true);
                        }
                        return None;
                    }
                    return self.gestures.next_due().map(|due| due.saturating_sub(now));
                }
                let cross_tool = self
                    .active_tool
                    .is_some_and(|tool| tool.kind == ToolKind::CrossRuler);
                let (moved, step_owner) = self.apply_slice_step(direction, step.steps);
                if !moved {
                    let was_slice = self.gestures.is_slice_active();
                    self.gestures.clear_active();
                    if was_slice {
                        self.scroll_trace.end_hold(now, true);
                    }
                    return None;
                }
                if cross_tool {
                    self.preserve_cross_scroll = true;
                }
                self.sync_directory_now(now, step_owner);
                let loading = match &self.state {
                    ViewState::Directory(directory) => directory.session.is_loading(),
                    _ => false,
                };
                if loading {
                    None
                } else {
                    self.gestures.next_due().map(|due| due.saturating_sub(now))
                }
            }
            GestureAction::Tool(key, shift) => {
                if !self.apply_tool_action(key, shift, step.steps) {
                    self.gestures.clear_active();
                    return None;
                }
                self.gestures.next_due().map(|due| due.saturating_sub(now))
            }
            GestureAction::MovePoint(dx, dy) => {
                if !self.mpr_move_plane(dx, dy, step.steps) {
                    self.gestures.clear_active();
                    return None;
                }
                self.gestures.next_due().map(|due| due.saturating_sub(now))
            }
            GestureAction::Rotate(direction) => {
                if !self.mpr_rotate(direction, step.steps) {
                    self.gestures.clear_active();
                    return None;
                }
                self.gestures.next_due().map(|due| due.saturating_sub(now))
            }
            action => {
                if !self.apply_camera_action(action, step.steps) {
                    self.gestures.clear_active();
                    return None;
                }
                self.gestures.next_due().map(|due| due.saturating_sub(now))
            }
        }
    }

    fn poll_list(&mut self) {
        loop {
            let received = self.list_pool.as_ref().and_then(|pool| pool.take_result());
            let Some((id, result)) = received else {
                break;
            };
            if !self.picker.is_pending(id) {
                continue;
            }
            if result.is_err() {
                if let Some(fallback) = self.picker_fallback.take() {
                    if fallback.as_path() != self.picker.current_path() {
                        let new_id = self.picker.request(fallback.clone());
                        if let Some(pool) = &self.list_pool {
                            pool.submit(new_id, fallback);
                        } else {
                            self.picker.apply_result(new_id, Err(LoadError::Io));
                        }
                        self.scroll_to_selection = true;
                        continue;
                    }
                }
            }
            if self.picker.apply_result(id, result) {
                self.picker_fallback = None;
                self.scroll_to_selection = true;
            }
        }
    }

    fn poll_open(&mut self, ctx: &egui::Context) {
        let received = self.open_pool.as_ref().and_then(|pool| pool.take_result());
        let Some(outcome) = received else {
            return;
        };
        if outcome.generation != self.generation || !matches!(self.state, ViewState::Loading) {
            return;
        }
        self.apply_loaded_target(ctx, outcome.target);
    }

    fn apply_loaded_target(&mut self, ctx: &egui::Context, target: LoadedTarget) {
        let max_side = ctx.input(|input| input.max_texture_side);
        // A new study starts with the active slot's preset, never with a
        // manual window left from the previous study.
        self.series_list_modal = None;
        self.reset_thumbnails(self.generation);
        self.reset_mpr();
        self.measurements.clear();
        self.active_tool = None;
        self.tool_drag = None;
        self.ellipse_cache.clear();
        self.manual_window = None;
        self.reset_w_gesture();
        match target {
            LoadedTarget::File(Ok(image)) => {
                if !fits_texture(image.columns(), image.rows(), max_side) {
                    self.state = ViewState::Error {
                        message: "Image exceeds GPU texture size limit",
                        skipped: None,
                        sources_total: 0,
                        sources_failed: 0,
                    };
                } else {
                    let width = image.display_width();
                    let height = image.display_height();
                    let slot = self.window_slot;
                    let values = self.current_window_values();
                    let frame = FrameState::from_image_with_window(image, slot, values);
                    let texture =
                        ctx.load_texture("frame", gray_image(&frame), egui::TextureOptions::LINEAR);
                    self.begin_camera_for_frame(CameraKey::File(self.generation), width, height);
                    self.state = ViewState::Image(LoadedView { frame, texture });
                }
            }
            LoadedTarget::File(Err(error)) | LoadedTarget::Failed(error) => {
                self.state = ViewState::Error {
                    message: error.message(),
                    skipped: None,
                    sources_total: 0,
                    sources_failed: 0,
                };
            }
            LoadedTarget::Directory(Err(error)) => {
                self.state = ViewState::Error {
                    message: error.message(),
                    skipped: None,
                    sources_total: 0,
                    sources_failed: 0,
                };
            }
            LoadedTarget::Directory(Ok(catalog)) => {
                let skipped = catalog.skipped;
                let sources_total = catalog.sources_total;
                let sources_failed = catalog.sources_failed;
                let multiple_studies = study_count(&catalog) > 1;
                if catalog.is_empty() {
                    self.state = ViewState::Error {
                        message: NO_SERIES_MESSAGE,
                        skipped: Some(skipped),
                        sources_total,
                        sources_failed,
                    };
                } else {
                    let session = Session::with_generation(catalog, self.generation);
                    if self.decode_worker.is_some() {
                        self.camera_key = None;
                        self.state = ViewState::Directory(DirectoryView {
                            session,
                            shown: None,
                            skipped,
                            sources_total,
                            sources_failed,
                        });
                        let now = self.animation_clock.elapsed();
                        self.sync_directory_now(now, None);
                        if multiple_studies {
                            self.open_series_list(now);
                        }
                    } else {
                        self.state = ViewState::Error {
                            message: LoadError::Io.message(),
                            skipped: Some(skipped),
                            sources_total,
                            sources_failed,
                        };
                    }
                }
            }
        }
    }

    fn poll_decode(&mut self, ctx: &egui::Context, now: Duration) {
        let response = self
            .decode_worker
            .as_ref()
            .and_then(|worker| worker.take_result());
        let Some(response) = response else {
            return;
        };
        self.finish_decode(ctx, now, response);
    }

    fn finish_decode(&mut self, ctx: &egui::Context, now: Duration, response: DecodeResponse) {
        if response.generation != self.generation {
            return;
        }
        let response_id = response.id;
        let max_side = ctx.input(|input| input.max_texture_side);
        let slot = self.window_slot;
        let values = self.current_window_values();

        let ViewState::Directory(directory) = &mut self.state else {
            return;
        };
        let deferred = directory.session.pending_on_drag_path();
        let outcome =
            if deferred && matches!(self.pointer_gesture, Some(PointerGesture::Scroll { .. })) {
                directory.session.handle_drag_response(response, max_side)
            } else {
                directory.session.handle_response(response, max_side)
            };
        self.apply_decode_outcome(ctx, response_id, outcome, slot, values, now);
        if deferred {
            // Also advance past a failed intermediate frame or lost capture.
            self.sync_directory_now(now, None);
        }
    }

    fn apply_decode_outcome(
        &mut self,
        ctx: &egui::Context,
        response_id: u64,
        outcome: ResponseOutcome,
        slot: WindowSlot,
        values: WindowValues,
        now: Duration,
    ) {
        let shown = matches!(outcome, ResponseOutcome::Shown { .. });
        self.scroll_trace.response(response_id, shown, now);
        if !matches!(&outcome, ResponseOutcome::Stale) {
            let preserve_cross = self.preserve_cross_scroll
                && self.active_tool.as_ref().is_some_and(|tool| {
                    tool.kind == ToolKind::CrossRuler
                        && match (tool.key, &outcome) {
                            (
                                FrameKey::Series {
                                    generation, series, ..
                                },
                                ResponseOutcome::Shown { position, .. },
                            ) => generation == self.generation && series == position.series,
                            _ => false,
                        }
                });
            if preserve_cross {
                if let (Some(tool), ResponseOutcome::Shown { position, .. }) =
                    (&mut self.active_tool, &outcome)
                {
                    tool.key = FrameKey::Series {
                        generation: self.generation,
                        series: position.series,
                        slice: position.slice,
                    };
                }
                self.preserve_cross_scroll = false;
            } else {
                self.preserve_cross_scroll = false;
                if self
                    .active_tool
                    .as_ref()
                    .is_some_and(|tool| Some(tool.key) != self.current_frame_key())
                {
                    self.reset_gestures();
                }
            }
        }
        match outcome {
            ResponseOutcome::Stale => {}
            ResponseOutcome::Shown {
                image, position, ..
            } => {
                let key = CameraKey::Series {
                    generation: self.generation,
                    series: position.series,
                };
                if self.mpr.is_none() {
                    self.begin_camera_for_frame(key, image.display_width(), image.display_height());
                }
                let frame = FrameState::from_image_with_window(image, slot, values);
                let colors = gray_image(&frame);
                if let ViewState::Directory(directory) = &mut self.state {
                    match &mut directory.shown {
                        Some(view) => {
                            view.frame = frame;
                            view.texture.set(colors, egui::TextureOptions::LINEAR);
                        }
                        None => {
                            let texture =
                                ctx.load_texture("frame", colors, egui::TextureOptions::LINEAR);
                            directory.shown = Some(LoadedView { frame, texture });
                        }
                    }
                }
            }
            ResponseOutcome::Failed { .. } => {
                // Old pixels must not be presented as the failed slice. The
                // camera and manual W/C are deliberately kept: an error does
                // not recentre or reset the window.
                self.pointer_gesture = None;
                self.last_middle_click = None;
                self.reset_w_gesture();
                if let ViewState::Directory(directory) = &mut self.state {
                    directory.shown = None;
                }
            }
        }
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

struct ImageDraw {
    showed: bool,
    geometry: Option<ViewGeometry>,
}

/// Crosshair lines in continuous image pixel coordinates: the common point and
/// the two actual plane-intersection directions (not necessarily axis-aligned).
#[derive(Clone, Copy, Debug)]
struct CrosshairOverlay {
    center: [f64; 2],
    directions: [[f64; 2]; 2],
}

fn draw_image(
    ui: &mut egui::Ui,
    view: &LoadedView,
    camera: &Camera,
    show_zoom_frame: bool,
    overlay: &ToolOverlay,
) -> ImageDraw {
    draw_frame_image(
        ui,
        &view.frame,
        Some(view.texture.id()),
        camera,
        show_zoom_frame,
        overlay,
    )
}

fn draw_frame_image(
    ui: &mut egui::Ui,
    frame_state: &FrameState,
    texture: Option<egui::TextureId>,
    camera: &Camera,
    show_zoom_frame: bool,
    overlay: &ToolOverlay,
) -> ImageDraw {
    let available = ui.available_size();
    let (area, _) = ui.allocate_exact_size(available, egui::Sense::hover());
    draw_frame_image_in_area(
        ui,
        frame_state,
        texture,
        camera,
        show_zoom_frame,
        overlay,
        area,
        None,
    )
}

fn draw_frame_image_in_area(
    ui: &mut egui::Ui,
    frame_state: &FrameState,
    texture: Option<egui::TextureId>,
    camera: &Camera,
    show_zoom_frame: bool,
    overlay: &ToolOverlay,
    area: egui::Rect,
    crosshair: Option<CrosshairOverlay>,
) -> ImageDraw {
    let image = frame_state.image();
    let width = image.display_width();
    let height = image.display_height();
    if !width.is_finite()
        || !height.is_finite()
        || width <= 0.0
        || height <= 0.0
        || !area.width().is_finite()
        || !area.height().is_finite()
        || area.width() <= 0.0
        || area.height() <= 0.0
    {
        return ImageDraw {
            showed: false,
            geometry: None,
        };
    }
    let geometry = ViewGeometry {
        area,
        image_width: width,
        image_height: height,
    };
    let Some(screen) = camera.screen_rect(
        f64::from(area.width()),
        f64::from(area.height()),
        width,
        height,
    ) else {
        return ImageDraw {
            showed: false,
            geometry: Some(geometry),
        };
    };
    let min = egui::pos2(
        area.min.x + screen.min[0] as f32,
        area.min.y + screen.min[1] as f32,
    );
    let max = egui::pos2(
        area.min.x + screen.max[0] as f32,
        area.min.y + screen.max[1] as f32,
    );
    if !min.x.is_finite() || !min.y.is_finite() || !max.x.is_finite() || !max.y.is_finite() {
        return ImageDraw {
            showed: false,
            geometry: Some(geometry),
        };
    }
    let draw_rect = egui::Rect::from_min_max(min, max);
    let clip = area.intersect(ui.clip_rect());
    if let Some(texture) = texture {
        if clip.width() > 0.0 && clip.height() > 0.0 {
            ui.painter().with_clip_rect(clip).image(
                texture,
                draw_rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        }
    }
    let image_clip = area.intersect(ui.clip_rect()).intersect(draw_rect);
    if image_clip.width() > 0.0 && image_clip.height() > 0.0 {
        let painter = ui.painter().with_clip_rect(image_clip);
        let panel_clip = area.intersect(ui.clip_rect());
        let label_painter = ui.painter().with_clip_rect(panel_clip);
        let spacing = image.pixel_spacing();
        if let Some(crosshair) = crosshair {
            let physical = measure::pixel_to_physical(crosshair.center, spacing);
            if let Some(local) = camera.viewport_point_of(
                physical,
                f64::from(area.width()),
                f64::from(area.height()),
                width,
                height,
            ) {
                let center = egui::pos2(area.min.x + local[0] as f32, area.min.y + local[1] as f32);
                if image_clip.contains(center) {
                    if let Some(scale) = camera.scale(
                        f64::from(area.width()),
                        f64::from(area.height()),
                        width,
                        height,
                    ) {
                        let stroke = egui::Stroke::new(
                            1.0,
                            egui::Color32::from_rgba_unmultiplied(235, 245, 255, 155),
                        );
                        for direction in crosshair.directions {
                            let screen = egui::vec2(
                                (direction[0] * spacing[1] * scale) as f32,
                                (direction[1] * spacing[0] * scale) as f32,
                            );
                            if let Some(segments) =
                                crosshair_line_segments(image_clip, center, screen, 6.0)
                            {
                                for [a, b] in segments {
                                    painter.line_segment([a, b], stroke);
                                }
                            }
                        }
                    }
                }
            }
        }
        let to_screen = |pixel: [f64; 2]| -> Option<egui::Pos2> {
            let physical = measure::pixel_to_physical(pixel, spacing);
            let local = camera.viewport_point_of(
                physical,
                f64::from(area.width()),
                f64::from(area.height()),
                width,
                height,
            )?;
            Some(egui::pos2(
                area.min.x + local[0] as f32,
                area.min.y + local[1] as f32,
            ))
        };
        for overlay_measurement in &overlay.fixed {
            match overlay_measurement.measurement {
                Measurement::Line(line) => {
                    let color = measurement_color(ToolKind::Ruler, false, overlay.colors);
                    draw_measure_line(&painter, &line, spacing, &to_screen, None, false, color);
                }
                Measurement::Ellipse(ellipse) => {
                    let color = measurement_color(ToolKind::Ellipse, false, overlay.colors);
                    draw_measure_ellipse(
                        &painter,
                        &label_painter,
                        panel_clip,
                        &ellipse,
                        spacing,
                        &to_screen,
                        overlay_measurement.ellipse_stats,
                        overlay.density,
                        overlay.interpolated,
                        false,
                        color,
                    );
                }
                Measurement::CrossRuler(ruler) => {
                    if let Some(scale) = camera.scale(
                        f64::from(area.width()),
                        f64::from(area.height()),
                        width,
                        height,
                    ) {
                        let color = measurement_color(ToolKind::CrossRuler, false, overlay.colors);
                        draw_measure_cross(
                            &painter, &ruler, &to_screen, scale, image_clip, false, color,
                        );
                    }
                }
            }
        }
        if let Some(overlay_draft) = &overlay.draft {
            match (overlay_draft.kind, overlay_draft.draft) {
                (ToolKind::Ruler, ToolDraft::Ruler(draft)) => {
                    let color = measurement_color(ToolKind::Ruler, true, overlay.colors);
                    draw_measure_line(
                        &painter,
                        &draft.line,
                        spacing,
                        &to_screen,
                        Some(draft.active_end),
                        true,
                        color,
                    );
                }
                (ToolKind::Ellipse, ToolDraft::Ellipse(ellipse)) => {
                    let color = measurement_color(ToolKind::Ellipse, true, overlay.colors);
                    draw_measure_ellipse(
                        &painter,
                        &label_painter,
                        panel_clip,
                        &ellipse,
                        spacing,
                        &to_screen,
                        overlay_draft.ellipse_stats,
                        overlay.density,
                        overlay.interpolated,
                        true,
                        color,
                    );
                }
                (ToolKind::CrossRuler, ToolDraft::CrossRuler(ruler)) => {
                    if let Some(scale) = camera.scale(
                        f64::from(area.width()),
                        f64::from(area.height()),
                        width,
                        height,
                    ) {
                        let color = measurement_color(ToolKind::CrossRuler, true, overlay.colors);
                        draw_measure_cross(
                            &painter, &ruler, &to_screen, scale, image_clip, true, color,
                        );
                    }
                }
                _ => {}
            }
        }
    }
    let tool_frame = overlay.draft.is_some();
    if tool_frame {
        ui.painter().rect_stroke(
            area,
            0.0,
            egui::Stroke::new(2.0, TOOL_FRAME_COLOR),
            egui::StrokeKind::Inside,
        );
    } else if show_zoom_frame {
        ui.painter().rect_stroke(
            area,
            0.0,
            egui::Stroke::new(2.0, ZOOM_FRAME_COLOR),
            egui::StrokeKind::Inside,
        );
    }
    ImageDraw {
        showed: true,
        geometry: Some(geometry),
    }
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
                    let columns = windows_columns(ui.available_width());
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
                    for slot in WindowSlot::ALL {
                        let row = &mut dialog.rows[slot.index()];
                        let name_issue = row.cell_issue(slot, WindowField::Name);
                        let width_issue = row.cell_issue(slot, WindowField::Width);
                        let center_issue = row.cell_issue(slot, WindowField::Center);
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
                        });
                    }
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

fn help_modal_width(screen: egui::Rect) -> f32 {
    (screen.width() - 48.0).clamp(200.0, 640.0)
}

fn help_modal_list_height(screen: egui::Rect) -> f32 {
    (screen.height() - 180.0).clamp(60.0, 580.0)
}

fn help_row(ui: &mut egui::Ui, action: &str, keys: &str, heading: bool) {
    let width = ui.available_width();
    let split = width * 0.63;
    let font = if heading {
        egui::TextStyle::Small
    } else {
        egui::TextStyle::Body
    }
    .resolve(ui.style());
    let muted = egui::Color32::from_gray(165);
    let left = if heading {
        muted
    } else {
        egui::Color32::from_rgb(232, 240, 236)
    };
    let right = if heading { muted } else { LOADER_PRIMARY };
    let action = ui.painter().layout(
        action.to_owned(),
        font.clone(),
        left,
        (split - 16.0).max(1.0),
    );
    let keys = ui.painter().layout(
        keys.to_owned(),
        font,
        right,
        (width - split - 16.0).max(1.0),
    );
    let height = action.size().y.max(keys.size().y) + 10.0;
    let (row, response) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let painter = ui.painter();
    if heading || response.hovered() {
        painter.rect_filled(row, 3.0, primary_with_alpha(0.07));
    }
    painter.hline(
        row.x_range(),
        row.bottom(),
        egui::Stroke::new(1.0, primary_with_alpha(0.12)),
    );
    painter.galley(
        row.left_top() + egui::vec2(8.0, (height - action.size().y) / 2.0),
        action,
        left,
    );
    painter.galley(
        row.left_top() + egui::vec2(split + 8.0, (height - keys.size().y) / 2.0),
        keys,
        right,
    );
}

fn draw_help_modal(ctx: &egui::Context, dialog: &mut HelpDialog) -> HelpModalAction {
    // Full-window backdrop on the middle layer blocks pointers to the picker
    // or image underneath; the window itself sits on the foreground layer.
    let screen = ctx.content_rect();
    egui::Area::new(egui::Id::unique("kddv-help-backdrop"))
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

    let modal_width = help_modal_width(screen);
    let max_list_height = help_modal_list_height(screen);
    let mut action = HelpModalAction::None;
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

    egui::Window::new("Управление")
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
                    egui::RichText::new("Управление")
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
                    response.on_hover_text("Закрыть (F1 или Esc)");
                    if clicked {
                        action = HelpModalAction::Close;
                    }
                });
            });
            ui.add_space(6.0);

            let search = ui.add(
                egui::TextEdit::singleline(&mut dialog.query)
                    .id(help_search_id())
                    .hint_text("Поиск: действие, клавиша или синоним")
                    .desired_width(ui.available_width())
                    .text_color(egui::Color32::from_rgb(232, 240, 236)),
            );
            if dialog.focus_search {
                search.request_focus();
                dialog.focus_search = false;
            }
            if search.changed() {
                dialog.scroll_to_top = true;
            }
            ui.add_space(4.0);

            let matches = help::filter(&dialog.query);
            ui.spacing_mut().scroll.floating = true;
            help_row(ui, "Действие", "Клавиши / мышь", true);
            let mut area = egui::ScrollArea::vertical()
                .id_salt("kddv-help-list")
                .max_height(max_list_height)
                .auto_shrink([false, true]);
            if dialog.scroll_to_top {
                area = area.vertical_scroll_offset(0.0);
                dialog.scroll_to_top = false;
            }
            area.show(ui, |ui| {
                if matches.is_empty() {
                    ui.add_space(6.0);
                    ui.label("Ничего не найдено. Измените запрос.");
                    return;
                }
                ui.spacing_mut().item_spacing.y = 0.0;
                let mut current_section: Option<&str> = None;
                for entry in matches {
                    if current_section != Some(entry.section) {
                        if current_section.is_some() {
                            ui.add_space(6.0);
                        }
                        ui.label(
                            egui::RichText::new(entry.section)
                                .small()
                                .strong()
                                .color(LOADER_PRIMARY),
                        );
                        current_section = Some(entry.section);
                    }
                    help_row(ui, entry.action, entry.keys, false);
                }
            });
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
            if directory.session.shown().is_none()
                && directory.session.error_message().is_none() => {}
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

fn draw_info(ui: &mut egui::Ui, view: &LoadedView, prefix: Option<&str>, window_display: &str) {
    draw_info_frame(ui, &view.frame, prefix, window_display);
}

fn draw_info_frame(
    ui: &mut egui::Ui,
    frame: &FrameState,
    prefix: Option<&str>,
    window_display: &str,
) {
    let image = frame.image();
    ui.horizontal_wrapped(|ui| {
        if let Some(prefix) = prefix {
            ui.label(prefix);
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

fn draw_picker(
    ui: &mut egui::Ui,
    picker: &PickerModel,
    scroll_to_selection: bool,
    actions: &mut Vec<UiAction>,
) {
    let marked = picker.marked_count();
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new("Выбор исследования").strong());
        ui.label(format!("Отмечено: {marked}"));
        if picker.is_loading() {
            ui.label("Загрузка...");
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label("Папка:");
        ui.label(picker.current_path().display().to_string());
    });
    ui.label(
        egui::RichText::new(
            "↑/↓ или J/K — выбор · Space — отметить · Ctrl+клик — отметить · Enter — открыть выбранное/набор · Ctrl+Enter — войти в папку · Delete — снять все · Backspace — наверх · 1 — файл/ZIP · 2 — текущая папка · Esc — выход",
        )
        .small()
        .weak(),
    );
    ui.add_space(4.0);

    if let Some(message) = picker.error_message() {
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("Ошибка").strong());
            ui.label(message);
            if ui.button("Наверх").clicked() {
                actions.push(UiAction::PickerInput(PickerInput::Up));
            }
            if picker.back_target().is_some() && ui.button("Назад").clicked() {
                actions.push(UiAction::PickerBack);
            }
        });
    }

    ui.horizontal_wrapped(|ui| {
        if ui.button("Наверх").clicked() {
            actions.push(UiAction::PickerInput(PickerInput::Up));
        }
        let file_enabled = picker.selected_file().is_some();
        if ui
            .add_enabled(file_enabled, egui::Button::new("Открыть файл/ZIP (1)"))
            .clicked()
        {
            actions.push(UiAction::PickerInput(PickerInput::OpenFile));
        }
        if ui.button("Открыть папку (2)").clicked() {
            actions.push(UiAction::PickerInput(PickerInput::OpenFolder));
        }
        if ui
            .add_enabled(
                picker.selected_directory().is_some(),
                egui::Button::new("Войти в папку (Ctrl+Enter)"),
            )
            .clicked()
        {
            actions.push(UiAction::PickerInput(PickerInput::EnterDirectory));
        }
        if ui
            .add_enabled(
                marked > 0,
                egui::Button::new(format!("Открыть выбранные ({marked}) (Enter)")),
            )
            .clicked()
        {
            actions.push(UiAction::PickerInput(PickerInput::Activate));
        }
        if ui
            .add_enabled(marked > 0, egui::Button::new("Снять все (Delete)"))
            .clicked()
        {
            actions.push(UiAction::PickerInput(PickerInput::ClearMarks));
        }
    });
    ui.separator();

    let entries = picker.entries();
    if entries.is_empty() {
        if picker.is_loading() {
            ui.label("Загрузка...");
        } else if picker.error_message().is_none() {
            ui.label("Папка пуста");
        }
        return;
    }

    let row_height = 22.0;
    let spacing = ui.spacing().item_spacing.y;
    let row_with_spacing = row_height + spacing;
    let selected = picker.selected();
    let ctrl_down = ui.input(|input| ctrl_modifier(input.modifiers));
    let mut clicked: Option<(usize, bool)> = None;
    let mut double_clicked: Option<(usize, bool)> = None;
    egui::ScrollArea::vertical()
        .id_salt("kddv-picker-list")
        .auto_shrink([false, false])
        .show_rows(ui, row_height, entries.len(), |ui, range| {
            if scroll_to_selection {
                if let Some(selected) = selected {
                    if selected < entries.len() {
                        let top = ui.max_rect().top()
                            + (selected as f32 - range.start as f32) * row_with_spacing;
                        let rect = egui::Rect::from_min_size(
                            egui::pos2(ui.max_rect().left(), top),
                            egui::vec2(ui.max_rect().width(), row_height),
                        );
                        ui.scroll_to_rect(rect, Some(egui::Align::Center));
                    }
                }
            }
            for index in range {
                let entry = &entries[index];
                let is_marked = picker.is_marked(&entry.path);
                let width = ui.available_width();
                let (rect, response) =
                    ui.allocate_exact_size(egui::vec2(width, row_height), egui::Sense::click());
                let is_selected = selected == Some(index);
                if ui.is_rect_visible(rect) {
                    let bg = if is_selected {
                        PICKER_BUTTON_BG
                    } else if is_marked {
                        egui::Color32::from_rgb(24, 38, 32)
                    } else if response.hovered() {
                        egui::Color32::from_rgb(30, 32, 38)
                    } else {
                        egui::Color32::TRANSPARENT
                    };
                    if bg != egui::Color32::TRANSPARENT {
                        ui.painter().rect_filled(rect, 2.0, bg);
                    }
                    let mark_center = rect.left_center() + egui::vec2(10.0, 0.0);
                    let mark_rect =
                        egui::Rect::from_center_size(mark_center, egui::vec2(11.0, 11.0));
                    if is_marked {
                        ui.painter().rect_filled(mark_rect, 1.5, LOADER_PRIMARY);
                        let check_stroke =
                            egui::Stroke::new(1.6, egui::Color32::from_rgb(13, 24, 20));
                        ui.painter().line_segment(
                            [
                                mark_center + egui::vec2(-3.0, 0.0),
                                mark_center + egui::vec2(-1.0, 2.5),
                            ],
                            check_stroke,
                        );
                        ui.painter().line_segment(
                            [
                                mark_center + egui::vec2(-1.0, 2.5),
                                mark_center + egui::vec2(3.5, -2.5),
                            ],
                            check_stroke,
                        );
                    } else {
                        ui.painter().rect_stroke(
                            mark_rect,
                            1.5,
                            egui::Stroke::new(1.0, egui::Color32::from_gray(120)),
                            egui::StrokeKind::Inside,
                        );
                    }
                    // Draw the folder chevron independently of font coverage.
                    if entry.kind == picker::EntryKind::Directory {
                        let center = rect.left_center() + egui::vec2(27.0, 0.0);
                        let tip = center + egui::vec2(2.0, 0.0);
                        let stroke = egui::Stroke::new(1.5, egui::Color32::from_gray(170));
                        for y in [-3.5, 3.5] {
                            ui.painter()
                                .line_segment([center + egui::vec2(-1.5, y), tip], stroke);
                        }
                    }
                    let color = match entry.kind {
                        picker::EntryKind::Directory => egui::Color32::from_rgb(222, 226, 234),
                        picker::EntryKind::File => egui::Color32::from_rgb(178, 182, 192),
                    };
                    ui.painter().text(
                        rect.left_center() + egui::vec2(37.0, 0.0),
                        egui::Align2::LEFT_CENTER,
                        entry.display_name(),
                        egui::TextStyle::Body.resolve(ui.style()),
                        color,
                    );
                }
                if response.double_clicked() {
                    double_clicked = Some((index, ctrl_down));
                } else if response.clicked() {
                    clicked = Some((index, ctrl_down));
                }
            }
        });
    if let Some((index, ctrl)) = double_clicked {
        if ctrl {
            actions.push(UiAction::PickerToggleMark(index));
        } else {
            actions.push(UiAction::PickerActivate(index));
        }
    } else if let Some((index, ctrl)) = clicked {
        if ctrl {
            actions.push(UiAction::PickerToggleMark(index));
        } else {
            actions.push(UiAction::PickerSelect(index));
        }
    }
}

fn digit_for_key(key: egui::Key) -> Option<u8> {
    match key {
        egui::Key::Num1 => Some(1),
        egui::Key::Num2 => Some(2),
        egui::Key::Num3 => Some(3),
        egui::Key::Num4 => Some(4),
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
fn window_slot_from_events(events: &[egui::Event]) -> Option<WindowSlot> {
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
        {
            selected = Some(slot);
        }
    }
    selected
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ViewerEvent {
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
    GKey {
        shift: bool,
        ctrl: bool,
        blocked: bool,
    },
    ToolCommand(ToolCommand),
    ToolSpace,
    CommitTool,
    DeleteLast,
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
                    if *modifiers == egui::Modifiers::NONE {
                        if effective_key == Some(egui::Key::Space) {
                            parsed.push(ViewerEvent::ToolSpace);
                            continue;
                        }
                        if effective_key == Some(egui::Key::Enter) {
                            parsed.push(ViewerEvent::CommitTool);
                            continue;
                        }
                        if effective_key == Some(egui::Key::Delete) {
                            parsed.push(ViewerEvent::DeleteLast);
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
                    let direction = if delta.y < 0.0 { 1 } else { -1 };
                    parsed.push(ViewerEvent::WheelSlice(direction));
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
/// rejecting modified presses. Digit presses here are picker actions only and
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
        let ctrl_only =
            ctrl_modifier(*modifiers) && !modifiers.shift && !modifiers.alt && !modifiers.mac_cmd;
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
        } else if ctrl_only && effective_key == egui::Key::Enter {
            Some(PickerInput::EnterDirectory)
        } else {
            None
        };
        if let Some(input) = input {
            inputs.push(input);
        }
    }
    inputs
}

impl eframe::App for KddvApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let now = self.animation_clock.elapsed();
        let events = ctx.input(|input| input.events.clone());
        let early = self.process_early_input(&events, now, &ctx);
        if early.close_window {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        // Explicit input and any new request are processed before applying
        // worker responses, so stale results can never overwrite newer
        // targets. The automatic scroll step comes after a ready response has
        // reached the screen.
        self.poll_list();
        self.poll_open(&ctx);
        self.poll_decode(&ctx, now);
        self.poll_mpr(&ctx, now);
        if self.series_list_modal.is_some() {
            self.poll_thumbnails(&ctx);
        }
        self.flush_mpr_target();
        let scroll_repaint = if self.settings_modal.is_some()
            || self.help_modal.is_some()
            || self.windows_modal.is_some()
        {
            None
        } else {
            self.auto_scroll_step(now)
        };

        if self.mpr.is_some() {
            // Repeat steps may have changed the target after early input;
            // prepare the final plane once and load only its texture.
            self.flush_mpr_target();
            self.ensure_mpr_textures(&ctx);
        }
        let mpr_triptych = self
            .mpr
            .as_ref()
            .is_some_and(|mpr| mpr.layout.is_triptych());
        let mpr_common_info = self.mpr_common_info_prefix();
        let mpr_overlays = if mpr_triptych {
            Some(self.prepare_mpr_triptych_overlays())
        } else {
            None
        };
        let window_display = self.current_window_display();
        let overlay = if mpr_triptych {
            ToolOverlay::default()
        } else {
            self.prepare_tool_overlay()
        };
        let info_prefix = self.current_info_prefix();
        let mpr_progress_label = self.mpr_progress_label();
        let mpr_notice = self.mpr_notice.clone();
        let mpr_ref = self.mpr.as_ref();
        let mut loader = active_loader(&self.state, &mut self.loader_visual);
        let mut loader_animating = false;
        let mut draw_pending = |ui: &mut egui::Ui, actions: &mut Vec<UiAction>| {
            if let Some(visual) = &mut loader {
                let progress = self
                    .open_pool
                    .as_ref()
                    .map_or_else(OpenProgressSnapshot::default, OpenPool::progress);
                let now = self.animation_clock.elapsed().as_secs_f64();
                loader_animating = draw_loading_screen(ui, progress, visual, now, actions);
            } else {
                // Navigating away from a failed slice, not opening a study.
                change_study_button(ui, actions);
            }
        };

        let mut ui_actions: Vec<UiAction> = Vec::new();
        let rendered_picker = matches!(self.state, ViewState::Picker);
        let scroll_to_selection = self.scroll_to_selection;
        let camera = self.camera;
        let show_zoom_frame = self.gestures.z_held();
        let mut drawn_geometry: Option<ViewGeometry> = None;
        let mut mpr_panel_geometries_out: [Option<ViewGeometry>; 3] = [None, None, None];
        let mut showed_image = false;
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(BACKGROUND))
            .show(ui, |ui| match &self.state {
                ViewState::Picker => {
                    draw_picker(ui, &self.picker, scroll_to_selection, &mut ui_actions);
                }
                ViewState::Synthetic(view) | ViewState::Image(view) => {
                    if self.show_info {
                        draw_info(ui, view, info_prefix.as_deref(), &window_display);
                    }
                    let drawn = draw_image(ui, view, &camera, show_zoom_frame, &overlay);
                    showed_image = drawn.showed;
                    drawn_geometry = drawn.geometry;
                    if let Some(notice) = &mpr_notice {
                        if let Some(geometry) = drawn.geometry {
                            ui.painter().text(
                                geometry.area.min + egui::vec2(8.0, 8.0),
                                egui::Align2::LEFT_TOP,
                                notice,
                                egui::FontId::proportional(12.0),
                                SETTINGS_ERROR_COLOR,
                            );
                        }
                    }
                }
                ViewState::Directory(directory) => {
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Серии (S)").clicked() {
                            ui_actions.push(UiAction::OpenSeriesList);
                        }
                        if let Some(notice) =
                            source_failure_notice(directory.sources_failed, directory.sources_total)
                        {
                            ui.label(egui::RichText::new(notice).color(SETTINGS_ERROR_COLOR));
                        }
                    });
                    ui.add_space(4.0);
                    if let Some(mpr) = mpr_ref {
                        if mpr.layout.is_triptych() {
                            if self.show_info {
                                ui.horizontal_wrapped(|ui| {
                                    if let Some(prefix) = &mpr_common_info {
                                        ui.label(prefix);
                                    }
                                    ui.label(format!("W/C {window_display}"));
                                });
                                ui.add_space(6.0);
                            }
                            let overlay_column = mpr_overlays.as_ref().expect("triptych overlays");
                            let (showed, geometries, active_geometry) =
                                draw_mpr_triptych(ui, mpr, overlay_column, show_zoom_frame);
                            mpr_panel_geometries_out = geometries;
                            showed_image = showed;
                            drawn_geometry = active_geometry;
                        } else if let Some(pane) = mpr.active_pane() {
                            if self.show_info {
                                draw_info_frame(
                                    ui,
                                    &pane.frame,
                                    info_prefix.as_deref(),
                                    &window_display,
                                );
                            }
                            let drawn = draw_mpr_pane(ui, mpr, &camera, show_zoom_frame, &overlay);
                            showed_image = drawn.showed;
                            drawn_geometry = drawn.geometry;
                        }
                    } else if let (Some(view), true) =
                        (&directory.shown, directory.session.shown().is_some())
                    {
                        if self.show_info {
                            draw_info(ui, view, info_prefix.as_deref(), &window_display);
                        }
                        if let Some(message) = directory.session.error_message() {
                            ui.label(message);
                        }
                        let drawn = draw_image(ui, view, &camera, show_zoom_frame, &overlay);
                        showed_image = drawn.showed;
                        drawn_geometry = drawn.geometry;
                        if let Some(label) = &mpr_progress_label {
                            if let Some(geometry) = drawn.geometry {
                                ui.painter().text(
                                    geometry.area.min + egui::vec2(8.0, 8.0),
                                    egui::Align2::LEFT_TOP,
                                    label,
                                    egui::FontId::proportional(12.0),
                                    LOADER_PRIMARY,
                                );
                            }
                        }
                        if let Some(notice) = &mpr_notice {
                            if let Some(geometry) = drawn.geometry {
                                ui.painter().text(
                                    geometry.area.min + egui::vec2(8.0, 26.0),
                                    egui::Align2::LEFT_TOP,
                                    notice,
                                    egui::FontId::proportional(12.0),
                                    SETTINGS_ERROR_COLOR,
                                );
                            }
                        }
                    } else if let Some(message) = directory.session.error_message() {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(egui::RichText::new("Ошибка").strong());
                            ui.label(message);
                            ui.label(format!("Пропущено: {}", directory.skipped));
                            change_study_button(ui, &mut ui_actions);
                        });
                    } else {
                        draw_pending(ui, &mut ui_actions);
                    }
                }
                ViewState::Loading => draw_pending(ui, &mut ui_actions),
                ViewState::Error {
                    message,
                    skipped,
                    sources_total,
                    sources_failed,
                } => {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new("Ошибка").strong());
                        ui.label(*message);
                        if let Some(skipped) = skipped {
                            ui.label(format!("Пропущено: {skipped}"));
                        }
                        if let Some(notice) = source_failure_notice(*sources_failed, *sources_total)
                        {
                            ui.label(egui::RichText::new(notice).color(SETTINGS_ERROR_COLOR));
                        }
                        change_study_button(ui, &mut ui_actions);
                    });
                }
            });

        self.view_geometry = drawn_geometry;
        if mpr_triptych {
            self.set_mpr_panel_geometries(mpr_panel_geometries_out);
        }
        if self.mpr.is_some() {
            if let Some(mpr) = self.mpr.as_mut() {
                let active = mpr.active_projection();
                mpr.panel_geometries[active.index()] = drawn_geometry;
            }
        }
        if rendered_picker {
            self.scroll_to_selection = false;
        }
        if !early.blocking {
            for action in ui_actions {
                self.apply_ui_action(action, &ctx);
            }
        }
        let series_list_action = self.draw_series_list(&ctx);
        self.apply_series_list_action(series_list_action, now);
        let mut apply_after_draw = early.apply_settings;
        if let Some(dialog) = self.settings_modal.as_mut() {
            match draw_scroll_settings_modal(&ctx, dialog) {
                SettingsModalAction::None => {}
                SettingsModalAction::Cancel => {
                    self.settings_modal = None;
                    apply_after_draw = false;
                }
                SettingsModalAction::Apply => apply_after_draw = true,
            }
        }
        if apply_after_draw && self.settings_modal.is_some() {
            let _ = self.try_apply_scroll_settings(now);
            // Repaint even after success so visible ellipse labels pick up
            // the newly applied metric set without changing their geometry.
            ctx.request_repaint();
        }
        let mut apply_windows_after_draw = early.apply_windows;
        if let Some(dialog) = self.windows_modal.as_mut() {
            match draw_windows_modal(&ctx, dialog) {
                WindowsModalAction::None => {}
                WindowsModalAction::Cancel => {
                    self.windows_modal = None;
                    release_windows_focus(&ctx);
                    apply_windows_after_draw = false;
                }
                WindowsModalAction::Apply => apply_windows_after_draw = true,
            }
        }
        if apply_windows_after_draw && self.windows_modal.is_some() {
            if self.try_apply_windows() {
                release_windows_focus(&ctx);
            } else {
                ctx.request_repaint();
            }
        }
        if let Some(dialog) = self.help_modal.as_mut() {
            match draw_help_modal(&ctx, dialog) {
                HelpModalAction::None => {}
                HelpModalAction::Close => self.close_help(&ctx),
            }
        }
        let focused = ctx.input(|input| input.focused);
        let pointer_down = ctx.input(|input| input.pointer.any_down());
        self.update_cursor_idle(&ctx, now, &events, focused, pointer_down);
        if loader_animating && self.loader_visual.is_some() {
            ctx.request_repaint_after(LOADER_REPAINT);
        }
        if self.gestures.is_active() {
            if let Some(delay) = scroll_repaint {
                ctx.request_repaint_after(delay);
            }
        }
        self.flush_scroll_trace();

        if showed_image && !self.first_frame_logged {
            if let Some(start) = self.trace_start {
                eprintln!(
                    "event=first_ui_frame elapsed_us={}",
                    start.elapsed().as_micros()
                );
            }
            self.first_frame_logged = true;
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        BACKGROUND.to_normalized_gamma_f32()
    }
}

fn main() -> eframe::Result {
    let start = Instant::now();
    let CliArgs {
        startup,
        trace,
        scroll_trace,
    } = parse_args(std::env::args_os().skip(1));
    let trace_start = trace.then_some(start);

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default()
            .with_title(WINDOW_TITLE)
            .with_inner_size([900.0, 720.0])
            .with_min_inner_size([320.0, 260.0]),
        centered: true,
        system_font_fallback: false,
        ..Default::default()
    };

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
