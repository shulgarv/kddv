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
    ELLIPSE_SCALE_STEP, ELLIPSE_SIZE_STEP_MM,
};
use kddv_native::open::{LoadedTarget, OpenPool, OpenProgressSnapshot};
use kddv_native::picker::{self, ListPool, PickerActivate, PickerModel};
use kddv_native::scroll::{ScrollTiming, ScrollTrace};
use kddv_native::series::NO_SERIES_MESSAGE;
use kddv_native::session::{fits_texture, DecodeRequest, DecodeResponse, ResponseOutcome, Session};
use kddv_native::settings::{self, DensityMetrics, SaveError, ViewerSettings};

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
const ZOOM_FRAME_COLOR: egui::Color32 = egui::Color32::from_rgb(250, 192, 56);
// Temporary measurement mode frame and overlay colours.
const TOOL_FRAME_COLOR: egui::Color32 = egui::Color32::from_rgb(190, 140, 255);
const MEASURE_LINE_COLOR: egui::Color32 = egui::Color32::from_rgb(127, 215, 171);
const MEASURE_FIXED_COLOR: egui::Color32 = egui::Color32::from_rgb(186, 224, 208);
const MEASURE_ACTIVE_COLOR: egui::Color32 = egui::Color32::from_rgb(255, 228, 150);
const MEASURE_MARKER_RADIUS: f32 = 4.0;
const MEASURE_HIT_RADIUS: f32 = 10.0;
const CROSS_MAJOR_TICK_HALF: f32 = 7.0;
const CROSS_MINOR_TICK_HALF: f32 = 3.5;
const CROSS_LABEL_OFFSET: f32 = 6.0;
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
enum ToolDragState {
    LineEndpoint,
    EllipseMove {
        start_center: [f64; 2],
        start_pixel: [f64; 2],
    },
    EllipseResizeWidth,
    EllipseResizeHeight,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum EllipseHandle {
    Width,
    Height,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct EllipseCacheKey {
    frame: FrameKey,
    center_bits: [u64; 2],
    radii_bits: [u64; 2],
}

impl EllipseCacheKey {
    fn new(frame: FrameKey, ellipse: EllipseMeasurement) -> Self {
        Self {
            frame,
            center_bits: [ellipse.center[0].to_bits(), ellipse.center[1].to_bits()],
            radii_bits: [ellipse.radii_mm[0].to_bits(), ellipse.radii_mm[1].to_bits()],
        }
    }
}

/// Anchor of a manual W/C correction while physical W is held: the pointer
/// position where the gesture started (or where it re-entered the image) and
/// the actual window values at that moment.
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
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToolKind {
    Ruler,
    Ellipse,
    CrossRuler,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ToolDraft {
    Ruler(LineDraft),
    Ellipse(EllipseMeasurement),
    CrossRuler(CrossRulerMeasurement),
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ActiveTool {
    key: FrameKey,
    kind: ToolKind,
    draft: ToolDraft,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToolCommand {
    Ruler,
    Ellipse,
    CrossRuler,
}

#[derive(Clone, Debug)]
struct OverlayMeasurement {
    measurement: Measurement,
    ellipse_stats: Option<EllipseStats>,
}

#[derive(Clone, Debug)]
struct OverlayDraft {
    kind: ToolKind,
    draft: ToolDraft,
    ellipse_stats: Option<EllipseStats>,
}

#[derive(Clone, Debug, Default)]
struct ToolOverlay {
    fixed: Vec<OverlayMeasurement>,
    draft: Option<OverlayDraft>,
    density: DensityMetrics,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PickerInput {
    Move(i32),
    Activate,
    Up,
    OpenFile,
    OpenFolder,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum UiAction {
    ResetToPicker,
    PickerInput(PickerInput),
    PickerSelect(usize),
    PickerActivate(usize),
    PickerBack,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ScrollSettingsDialog {
    start_text: String,
    interval_text: String,
    zoom_text: String,
    invert_pan: bool,
    density_mean: bool,
    density_min: bool,
    density_max: bool,
    density_sd: bool,
    density_area: bool,
    last_start: u32,
    last_interval: u32,
    last_zoom: u32,
    error: Option<&'static str>,
}

impl ScrollSettingsDialog {
    fn new(settings: ViewerSettings) -> Self {
        Self {
            start_text: settings.timing.start_ms.to_string(),
            interval_text: settings.timing.interval_ms.to_string(),
            zoom_text: settings.zoom_step_percent.to_string(),
            invert_pan: settings.invert_pan,
            density_mean: settings.density.mean,
            density_min: settings.density.min,
            density_max: settings.density.max,
            density_sd: settings.density.sd,
            density_area: settings.density.area,
            last_start: settings.timing.start_ms,
            last_interval: settings.timing.interval_ms,
            last_zoom: settings.zoom_step_percent,
            error: None,
        }
    }

    fn reset_defaults(&mut self) {
        let defaults = ViewerSettings::default();
        self.start_text = defaults.timing.start_ms.to_string();
        self.interval_text = defaults.timing.interval_ms.to_string();
        self.zoom_text = defaults.zoom_step_percent.to_string();
        self.invert_pan = defaults.invert_pan;
        self.density_mean = defaults.density.mean;
        self.density_min = defaults.density.min;
        self.density_max = defaults.density.max;
        self.density_sd = defaults.density.sd;
        self.density_area = defaults.density.area;
        self.last_start = defaults.timing.start_ms;
        self.last_interval = defaults.timing.interval_ms;
        self.last_zoom = defaults.zoom_step_percent;
        self.error = None;
    }

    fn parsed(&self) -> Result<ViewerSettings, &'static str> {
        let start_ms = parse_setting_value(
            &self.start_text,
            settings::START_MIN_MS,
            settings::START_MAX_MS,
        )
        .ok_or(SETTINGS_VALIDATION_ERROR)?;
        let interval_ms = parse_setting_value(
            &self.interval_text,
            settings::INTERVAL_MIN_MS,
            settings::INTERVAL_MAX_MS,
        )
        .ok_or(SETTINGS_VALIDATION_ERROR)?;
        let zoom_step_percent = parse_setting_value(
            &self.zoom_text,
            settings::ZOOM_STEP_MIN_PERCENT,
            settings::ZOOM_STEP_MAX_PERCENT,
        )
        .ok_or(SETTINGS_VALIDATION_ERROR)?;
        let density = DensityMetrics {
            mean: self.density_mean,
            min: self.density_min,
            max: self.density_max,
            sd: self.density_sd,
            area: self.density_area,
        };
        if !density.any_enabled() {
            return Err(SETTINGS_DENSITY_ERROR);
        }
        Ok(ViewerSettings {
            timing: ScrollTiming {
                start_ms,
                interval_ms,
            },
            zoom_step_percent,
            invert_pan: self.invert_pan,
            density,
        })
    }
}

fn parse_setting_value(text: &str, min: u32, max: u32) -> Option<u32> {
    let text = text.trim();
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let value: u32 = text.parse().ok()?;
    (min..=max).contains(&value).then_some(value)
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
    help_modal: Option<HelpDialog>,
    settings_modal: Option<ScrollSettingsDialog>,
    settings_path: Option<PathBuf>,
    windows_modal: Option<WindowsDialog>,
    windows_path: Option<PathBuf>,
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
            help_modal: None,
            settings_modal: None,
            settings_path,
            windows_modal: None,
            windows_path,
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
        match &self.state {
            ViewState::Synthetic(_) | ViewState::Image(_) => true,
            ViewState::Directory(directory) => directory.shown.is_some(),
            ViewState::Picker | ViewState::Loading | ViewState::Error { .. } => false,
        }
    }

    fn current_frame_key(&self) -> Option<FrameKey> {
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

    fn ellipse_axis_points(ellipse: &EllipseMeasurement, spacing: [f64; 2]) -> [[f64; 2]; 4] {
        let rx_px = ellipse.radii_mm[0] / spacing[1];
        let ry_px = ellipse.radii_mm[1] / spacing[0];
        [
            [ellipse.center[0] - rx_px, ellipse.center[1]],
            [ellipse.center[0] + rx_px, ellipse.center[1]],
            [ellipse.center[0], ellipse.center[1] - ry_px],
            [ellipse.center[0], ellipse.center[1] + ry_px],
        ]
    }

    fn ellipse_handle_at(&self, pos: egui::Pos2, geometry: ViewGeometry) -> Option<EllipseHandle> {
        let tool = self.active_tool.as_ref()?;
        if Some(tool.key) != self.current_frame_key() {
            return None;
        }
        let ToolDraft::Ellipse(ellipse) = tool.draft else {
            return None;
        };
        let (_, spacing, _, _) = self.current_image_meta()?;
        let points = Self::ellipse_axis_points(&ellipse, spacing);
        let mut best: Option<(f32, EllipseHandle)> = None;
        for (index, point) in points.into_iter().enumerate() {
            let screen = self.pixel_screen_pos(point, geometry)?;
            let distance = screen.distance(pos);
            let handle = if index < 2 {
                EllipseHandle::Width
            } else {
                EllipseHandle::Height
            };
            if distance <= MEASURE_HIT_RADIUS
                && best.is_none_or(|(previous, _)| distance < previous)
            {
                best = Some((distance, handle));
            }
        }
        best.map(|(_, handle)| handle)
    }

    /// Build the per-frame drawing data once. Ellipse statistics are cached
    /// by frame and exact geometry, so a repaint or W/C change with unchanged
    /// geometry never walks pixel centers again.
    fn prepare_tool_overlay(&mut self) -> ToolOverlay {
        let Some(frame_key) = self.current_frame_key() else {
            self.ellipse_cache.clear();
            return ToolOverlay::default();
        };
        let fixed = self.measurements.get(frame_key).to_vec();
        let active = self
            .active_tool
            .filter(|tool| tool.key == frame_key)
            .map(|tool| (tool.kind, tool.draft));
        let mut required_geometries = Vec::new();
        for measurement in &fixed {
            if let Measurement::Ellipse(ellipse) = measurement {
                required_geometries.push(*ellipse);
            }
        }
        if let Some((_, ToolDraft::Ellipse(ellipse))) = active {
            required_geometries.push(ellipse);
        }
        let mut required_keys = Vec::with_capacity(required_geometries.len());
        let mut stats = Vec::with_capacity(required_geometries.len());
        let mut missing = Vec::new();
        {
            let Some(image) = self.current_image_ref() else {
                self.ellipse_cache.clear();
                return ToolOverlay::default();
            };
            for ellipse in &required_geometries {
                let cache_key = EllipseCacheKey::new(frame_key, *ellipse);
                required_keys.push(cache_key);
                if let Some(cached) = self.ellipse_cache.get(&cache_key) {
                    stats.push(*cached);
                } else {
                    let computed = ellipse_stats(image, ellipse);
                    stats.push(computed);
                    missing.push((cache_key, computed));
                }
            }
        }
        for (key, value) in missing {
            self.ellipse_cache.insert(key, value);
        }
        self.ellipse_cache
            .retain(|key, _| key.frame == frame_key && required_keys.contains(key));
        let mut stat_index = 0usize;
        let mut fixed_overlay = Vec::with_capacity(fixed.len());
        for measurement in fixed {
            let ellipse_stats_value = if matches!(measurement, Measurement::Ellipse(_)) {
                let value = stats.get(stat_index).copied();
                stat_index += 1;
                value
            } else {
                None
            };
            fixed_overlay.push(OverlayMeasurement {
                measurement,
                ellipse_stats: ellipse_stats_value,
            });
        }
        let draft = active.map(|(kind, draft)| {
            let ellipse_stats_value = if matches!(draft, ToolDraft::Ellipse(_)) {
                let value = stats.get(stat_index).copied();
                value
            } else {
                None
            };
            OverlayDraft {
                kind,
                draft,
                ellipse_stats: ellipse_stats_value,
            }
        });
        ToolOverlay {
            fixed: fixed_overlay,
            draft,
            density: self.viewer_settings.density,
        }
    }

    fn draft_endpoint_at(&self, pos: egui::Pos2, geometry: ViewGeometry) -> Option<usize> {
        let tool = self.active_tool.as_ref()?;
        if Some(tool.key) != self.current_frame_key() {
            return None;
        }
        let ToolDraft::Ruler(draft) = tool.draft else {
            return None;
        };
        let mut best: Option<(f32, usize)> = None;
        for (index, point) in [draft.line.a, draft.line.b].into_iter().enumerate() {
            let screen = self.pixel_screen_pos(point, geometry)?;
            let distance = screen.distance(pos);
            if distance <= MEASURE_HIT_RADIUS
                && best.is_none_or(|(previous, _)| distance < previous)
            {
                best = Some((distance, index));
            }
        }
        best.map(|(_, index)| index)
    }

    fn tool_anchor_viewport(&self) -> Option<[f64; 2]> {
        let tool = self.active_tool.as_ref()?;
        if Some(tool.key) != self.current_frame_key() {
            return None;
        }
        let geometry = self.view_geometry?;
        let (_, spacing, _, _) = self.current_image_meta()?;
        let point = match tool.draft {
            ToolDraft::Ruler(draft) => draft.line.midpoint(),
            ToolDraft::Ellipse(ellipse) => ellipse.center,
            ToolDraft::CrossRuler(ruler) => ruler.center,
        };
        let physical = measure::pixel_to_physical(point, spacing);
        self.camera.viewport_point_of(
            physical,
            geometry.viewport_width(),
            geometry.viewport_height(),
            geometry.image_width,
            geometry.image_height,
        )
    }

    fn start_tool(&mut self, kind: ToolKind, now: Duration) -> bool {
        let Some((key, spacing, columns, rows)) = self.current_image_meta() else {
            return false;
        };
        let Some(geometry) = self.view_geometry else {
            return false;
        };
        let Some(center) = self.visible_image_center_pixel(spacing, geometry) else {
            return false;
        };
        let draft = match kind {
            ToolKind::Ruler => {
                let Some(draft) = LineDraft::centered(center, spacing, columns, rows) else {
                    return false;
                };
                ToolDraft::Ruler(draft)
            }
            ToolKind::Ellipse => {
                let Some(ellipse) = EllipseMeasurement::centered(center, spacing, columns, rows)
                else {
                    return false;
                };
                ToolDraft::Ellipse(ellipse)
            }
            ToolKind::CrossRuler => {
                let Some(ruler) = CrossRulerMeasurement::centered(center, columns, rows) else {
                    return false;
                };
                ToolDraft::CrossRuler(ruler)
            }
        };
        let was_slice = self.gestures.is_slice_active();
        self.reset_gestures();
        if was_slice {
            self.scroll_trace.end_hold(now, true);
        }
        self.gestures.set_tool_mode(true);
        self.gestures
            .set_tool_slice_keys(kind == ToolKind::CrossRuler);
        self.active_tool = Some(ActiveTool { key, kind, draft });
        true
    }

    fn toggle_tool(&mut self, kind: ToolKind, now: Duration) -> bool {
        if self
            .active_tool
            .as_ref()
            .is_some_and(|tool| tool.kind == kind)
        {
            self.reset_gestures();
            false
        } else {
            self.start_tool(kind, now)
        }
    }

    fn switch_tool_end(&mut self) -> bool {
        if !self.active_tool_on_shown_frame() {
            return false;
        }
        let Some(tool) = self.active_tool.as_mut() else {
            return false;
        };
        match &mut tool.draft {
            ToolDraft::Ruler(draft) => {
                draft.switch_end();
                true
            }
            ToolDraft::Ellipse(_) | ToolDraft::CrossRuler(_) => false,
        }
    }

    fn commit_active_tool(&mut self) -> bool {
        let Some(tool) = self.active_tool.as_ref() else {
            return false;
        };
        if Some(tool.key) != self.current_frame_key() {
            return false;
        }
        let measurement = match &tool.draft {
            ToolDraft::Ruler(draft) => draft.commit(),
            ToolDraft::Ellipse(ellipse) => {
                if !ellipse.is_valid() {
                    None
                } else if self
                    .current_image_ref()
                    .is_some_and(|image| ellipse_stats(image, ellipse).count > 0)
                {
                    Some(Measurement::Ellipse(*ellipse))
                } else {
                    None
                }
            }
            ToolDraft::CrossRuler(ruler) => {
                ruler.is_valid().then_some(Measurement::CrossRuler(*ruler))
            }
        };
        let Some(measurement) = measurement else {
            return false;
        };
        let key = tool.key;
        self.measurements.push(key, measurement);
        self.reset_gestures();
        true
    }

    fn delete_last_measurement(&mut self) -> bool {
        if self.active_tool.is_some() {
            return false;
        }
        let Some(key) = self.current_frame_key() else {
            return false;
        };
        self.measurements.pop(key).is_some()
    }

    fn apply_tool_action(&mut self, key: ViewerKey, shift: bool, steps: u32) -> bool {
        if !self.active_tool_on_shown_frame() {
            return false;
        }
        let Some(tool) = self.active_tool.as_ref() else {
            return false;
        };
        let kind = tool.kind;
        match key {
            ViewerKey::H | ViewerKey::J | ViewerKey::K | ViewerKey::L => {
                let Some((_, spacing, columns, rows)) = self.current_image_meta() else {
                    return false;
                };
                let (dx, dy) = match key {
                    ViewerKey::H => (-1.0, 0.0),
                    ViewerKey::J => (0.0, 1.0),
                    ViewerKey::K => (0.0, -1.0),
                    ViewerKey::L => (1.0, 0.0),
                    _ => unreachable!(),
                };
                let steps_f = f64::from(steps);
                let Some(tool) = self.active_tool.as_mut() else {
                    return false;
                };
                match &mut tool.draft {
                    ToolDraft::Ruler(draft) => {
                        draft.move_active(dx * steps_f, dy * steps_f, columns, rows)
                    }
                    ToolDraft::CrossRuler(ruler) => {
                        if shift && matches!(key, ViewerKey::H | ViewerKey::L) {
                            let direction = if key == ViewerKey::H { -1.0 } else { 1.0 };
                            ruler.rotate(direction, steps)
                        } else {
                            ruler.move_center(dx * steps_f, dy * steps_f, columns, rows)
                        }
                    }
                    ToolDraft::Ellipse(ellipse) => {
                        if kind == ToolKind::Ellipse && shift {
                            match key {
                                ViewerKey::H => ellipse.resize_width_mm(
                                    -ELLIPSE_SIZE_STEP_MM * steps_f,
                                    spacing,
                                    columns,
                                    rows,
                                ),
                                ViewerKey::L => ellipse.resize_width_mm(
                                    ELLIPSE_SIZE_STEP_MM * steps_f,
                                    spacing,
                                    columns,
                                    rows,
                                ),
                                ViewerKey::J => ellipse.resize_height_mm(
                                    ELLIPSE_SIZE_STEP_MM * steps_f,
                                    spacing,
                                    columns,
                                    rows,
                                ),
                                ViewerKey::K => ellipse.resize_height_mm(
                                    -ELLIPSE_SIZE_STEP_MM * steps_f,
                                    spacing,
                                    columns,
                                    rows,
                                ),
                                _ => false,
                            }
                        } else {
                            ellipse.move_center(dx * steps_f, dy * steps_f, spacing, columns, rows)
                        }
                    }
                }
            }
            ViewerKey::ZoomIn | ViewerKey::ZoomOut => {
                if kind == ToolKind::Ellipse {
                    let direction = if key == ViewerKey::ZoomIn { 1.0 } else { -1.0 };
                    let factor = ELLIPSE_SCALE_STEP.powf(direction * f64::from(steps));
                    let Some((_, spacing, columns, rows)) = self.current_image_meta() else {
                        return false;
                    };
                    let Some(tool) = self.active_tool.as_mut() else {
                        return false;
                    };
                    match &mut tool.draft {
                        ToolDraft::Ellipse(ellipse) => {
                            ellipse.scale_radii(factor, spacing, columns, rows)
                        }
                        ToolDraft::Ruler(_) | ToolDraft::CrossRuler(_) => false,
                    }
                } else {
                    let direction = if key == ViewerKey::ZoomIn { 1 } else { -1 };
                    self.zoom_camera(direction, steps)
                }
            }
            ViewerKey::Z | ViewerKey::A | ViewerKey::ArrowUp | ViewerKey::ArrowDown => false,
        }
    }

    fn pointer_pixel_clamped(&self, pos: egui::Pos2, geometry: ViewGeometry) -> Option<[f64; 2]> {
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
        Some(measure::clamp_pixel(
            measure::physical_to_pixel(physical, spacing),
            columns,
            rows,
        ))
    }

    fn update_tool_drag(&mut self, pos: egui::Pos2, geometry: ViewGeometry) -> bool {
        if !self.active_tool_on_shown_frame() {
            return false;
        }
        let Some((_, spacing, columns, rows)) = self.current_image_meta() else {
            return false;
        };
        let Some(pixel) = self.pointer_pixel_clamped(pos, geometry) else {
            return false;
        };
        let Some(drag) = self.tool_drag else {
            return false;
        };
        let Some(tool) = self.active_tool.as_mut() else {
            return false;
        };
        match &mut tool.draft {
            ToolDraft::Ruler(draft) => draft.set_active_point(pixel, columns, rows),
            ToolDraft::CrossRuler(_) => false,
            ToolDraft::Ellipse(ellipse) => match drag {
                ToolDragState::LineEndpoint => false,
                ToolDragState::EllipseMove {
                    start_center,
                    start_pixel,
                } => {
                    ellipse.center = start_center;
                    ellipse.move_center(
                        pixel[0] - start_pixel[0],
                        pixel[1] - start_pixel[1],
                        spacing,
                        columns,
                        rows,
                    )
                }
                ToolDragState::EllipseResizeWidth => {
                    let radius = (pixel[0] - ellipse.center[0]).abs() * spacing[1];
                    ellipse.set_width_mm(radius, spacing, columns, rows)
                }
                ToolDragState::EllipseResizeHeight => {
                    let radius = (pixel[1] - ellipse.center[1]).abs() * spacing[0];
                    ellipse.set_height_mm(radius, spacing, columns, rows)
                }
            },
        }
    }

    /// Fit and centre for the frame that is actually shown. Calling this only
    /// from a successful frame presentation keeps late/error responses from
    /// resetting an older camera.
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
            GestureAction::Slice(_) | GestureAction::Tool(..) => false,
        }
    }

    fn reset_camera_to_fit(&mut self) -> bool {
        let Some(geometry) = self.view_geometry else {
            return false;
        };
        self.camera
            .reset_fit(geometry.image_width, geometry.image_height);
        true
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
                if let Some(slot) = window_slot_from_events(events) {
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
        self.state = ViewState::Picker;
        self.loader_visual = None;
        self.ensure_picker_listing();
        ctx.request_repaint();
    }

    fn open_study(&mut self, path: PathBuf) {
        let now = self.animation_clock.elapsed();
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
        if let Some(pool) = &self.open_pool {
            pool.submit(generation, path);
            self.loader_visual = Some(LoadingVisual::new(
                self.animation_clock.elapsed().as_secs_f64(),
            ));
            self.state = ViewState::Loading;
        } else {
            self.state = ViewState::Error {
                message: LoadError::Io.message(),
                skipped: None,
            };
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
                if let Some(activate) = self.picker.activate_selected() {
                    match activate {
                        PickerActivate::OpenFile(path) => self.open_study(path),
                        PickerActivate::EnterDirectory(path) => self.request_picker_directory(path),
                    }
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
                    self.apply_picker_input(PickerInput::Activate);
                }
            }
            UiAction::PickerBack => {
                if matches!(self.state, ViewState::Picker) {
                    if let Some(path) = self.picker.back_target() {
                        self.request_picker_directory(path);
                    }
                }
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
                                if directory_view {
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
                                if !self.apply_tool_action(key, shift, step.steps) {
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
                ViewerEvent::FocusLost => {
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
                        let was_slice = self.gestures.is_slice_active();
                        self.reset_gestures();
                        if was_slice {
                            self.scroll_trace.end_hold(now, false);
                        }
                    }
                }
                ViewerEvent::WheelSlice(delta) => {
                    self.gg_prefix = None;
                    if self.w_held {
                        // While physical W is held the mouse belongs to W/C.
                        continue;
                    }
                    if self.navigate_slice_requested(delta) != 0 {
                        if self.active_tool.is_some() {
                            self.reset_gestures();
                        }
                        changed = true;
                    }
                }
                ViewerEvent::ToolCommand(command) => match command {
                    ToolCommand::Ruler => {
                        self.gg_prefix = None;
                        self.toggle_tool(ToolKind::Ruler, now);
                    }
                    ToolCommand::Ellipse => {
                        self.gg_prefix = None;
                        self.toggle_tool(ToolKind::Ellipse, now);
                    }
                    ToolCommand::CrossRuler => {
                        self.gg_prefix = None;
                        self.toggle_tool(ToolKind::CrossRuler, now);
                    }
                },
                ViewerEvent::ToolSpace => {
                    self.gg_prefix = None;
                    self.switch_tool_end();
                }
                ViewerEvent::CommitTool => {
                    self.gg_prefix = None;
                    self.commit_active_tool();
                }
                ViewerEvent::DeleteLast => {
                    self.gg_prefix = None;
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
        let geometry = self.view_geometry;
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
                    let Some(geometry) = geometry else {
                        self.pointer_gesture = None;
                        continue;
                    };
                    let tool_active = self.active_tool_on_shown_frame();
                    match (*button, *pressed) {
                        (egui::PointerButton::Primary, true) => {
                            if tool_active && modifiers.is_none() && geometry.area.contains(*pos) {
                                let kind =
                                    self.active_tool.map_or(ToolKind::Ruler, |tool| tool.kind);
                                match kind {
                                    ToolKind::Ruler => {
                                        if let Some(pixel) =
                                            self.pointer_image_pixel(*pos, geometry)
                                        {
                                            let Some(end) = self.draft_endpoint_at(*pos, geometry)
                                            else {
                                                let Some(tool) = self.active_tool.as_mut() else {
                                                    continue;
                                                };
                                                match &mut tool.draft {
                                                    ToolDraft::Ruler(draft) => {
                                                        draft.line =
                                                            LineMeasurement { a: pixel, b: pixel };
                                                        draft.active_end = 1;
                                                    }
                                                    ToolDraft::Ellipse(_)
                                                    | ToolDraft::CrossRuler(_) => {}
                                                }
                                                self.tool_drag = Some(ToolDragState::LineEndpoint);
                                                self.pointer_gesture =
                                                    Some(PointerGesture::ToolDrag);
                                                continue;
                                            };
                                            if let Some(tool) = self.active_tool.as_mut() {
                                                match &mut tool.draft {
                                                    ToolDraft::Ruler(draft) => {
                                                        draft.active_end = end;
                                                    }
                                                    ToolDraft::Ellipse(_)
                                                    | ToolDraft::CrossRuler(_) => {}
                                                }
                                            }
                                            self.tool_drag = Some(ToolDragState::LineEndpoint);
                                            self.pointer_gesture = Some(PointerGesture::ToolDrag);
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
                            if matches!(
                                self.pointer_gesture,
                                Some(PointerGesture::Scroll { .. } | PointerGesture::ToolDrag)
                            ) {
                                self.pointer_gesture = None;
                                self.tool_drag = None;
                            }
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
                    self.pointer_gesture = None;
                    self.tool_drag = None;
                    self.last_middle_click = None;
                    self.w_anchor = None;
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
        if (on_path && !dragging) || (slice_changed && !on_path) {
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
                let (is_directory, ready) = match &self.state {
                    ViewState::Directory(directory) => (true, !directory.session.is_loading()),
                    _ => (false, false),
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
        }
        let Some(step) = self.gestures.poll(now) else {
            return self.gestures.next_due().map(|due| due.saturating_sub(now));
        };
        match step.action {
            GestureAction::Slice(direction) => {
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
                };
            }
            LoadedTarget::Directory(Err(error)) => {
                self.state = ViewState::Error {
                    message: error.message(),
                    skipped: None,
                };
            }
            LoadedTarget::Directory(Ok(catalog)) => {
                if catalog.is_empty() {
                    self.state = ViewState::Error {
                        message: NO_SERIES_MESSAGE,
                        skipped: Some(catalog.skipped),
                    };
                } else {
                    let skipped = catalog.skipped;
                    let session = Session::with_generation(catalog, self.generation);
                    if self.decode_worker.is_some() {
                        self.camera_key = None;
                        self.state = ViewState::Directory(DirectoryView {
                            session,
                            shown: None,
                            skipped,
                        });
                        let now = self.animation_clock.elapsed();
                        self.sync_directory_now(now, None);
                    } else {
                        self.state = ViewState::Error {
                            message: LoadError::Io.message(),
                            skipped: Some(skipped),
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
                self.begin_camera_for_frame(key, image.display_width(), image.display_height());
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

fn gray_image(frame: &FrameState) -> egui::ColorImage {
    let image = frame.image();
    egui::ColorImage::from_gray([image.columns(), image.rows()], frame.pixels())
}

struct ImageDraw {
    showed: bool,
    geometry: Option<ViewGeometry>,
}

fn draw_measure_line(
    painter: &egui::Painter,
    line: &LineMeasurement,
    spacing: [f64; 2],
    to_screen: &dyn Fn([f64; 2]) -> Option<egui::Pos2>,
    active_end: Option<usize>,
    draft: bool,
) {
    let (Some(a), Some(b)) = (to_screen(line.a), to_screen(line.b)) else {
        return;
    };
    let color = if draft {
        MEASURE_LINE_COLOR
    } else {
        MEASURE_FIXED_COLOR
    };
    painter.line_segment(
        [a, b],
        egui::Stroke::new(if draft { 2.0 } else { 1.5 }, color),
    );
    for (index, point) in [a, b].into_iter().enumerate() {
        let active = active_end == Some(index);
        let marker_color = if active { MEASURE_ACTIVE_COLOR } else { color };
        painter.circle_filled(
            point,
            if active {
                MEASURE_MARKER_RADIUS + 1.0
            } else {
                MEASURE_MARKER_RADIUS
            },
            marker_color,
        );
    }
    let text = format!("{:.1} мм", line.length_mm(spacing));
    let midpoint = egui::pos2((a.x + b.x) * 0.5, (a.y + b.y) * 0.5);
    painter.text(
        midpoint + egui::vec2(8.0, -8.0),
        egui::Align2::LEFT_BOTTOM,
        text,
        egui::FontId::proportional(12.0),
        color,
    );
}

fn ellipse_label(stats: Option<EllipseStats>, metrics: DensityMetrics) -> String {
    let stats = stats.unwrap_or(EllipseStats::EMPTY);
    let has_samples = stats.count > 0;
    let hu_value = |value: Option<f64>| -> String {
        if !has_samples {
            return "—".to_string();
        }
        match value {
            Some(value) => format!("{:.1} HU", value),
            None => "—".to_string(),
        }
    };
    if metrics.mean && !metrics.min && !metrics.max && !metrics.sd && !metrics.area {
        return hu_value(stats.mean);
    }
    let mut parts = Vec::new();
    if metrics.mean {
        parts.push(format!("ср {}", hu_value(stats.mean)));
    }
    if metrics.min {
        parts.push(format!("мин {}", hu_value(stats.min)));
    }
    if metrics.max {
        parts.push(format!("макс {}", hu_value(stats.max)));
    }
    if metrics.sd {
        parts.push(format!("SD {}", hu_value(stats.sd)));
    }
    if metrics.area {
        parts.push(format!("площадь {:.1} мм²", stats.area_mm2));
    }
    if parts.is_empty() {
        "—".to_string()
    } else {
        parts.join(" · ")
    }
}

fn draw_measure_ellipse(
    painter: &egui::Painter,
    ellipse: &EllipseMeasurement,
    spacing: [f64; 2],
    to_screen: &dyn Fn([f64; 2]) -> Option<egui::Pos2>,
    stats: Option<EllipseStats>,
    metrics: DensityMetrics,
    draft: bool,
) {
    let color = if draft {
        MEASURE_LINE_COLOR
    } else {
        MEASURE_FIXED_COLOR
    };
    let rx_px = ellipse.radii_mm[0] / spacing[1];
    let ry_px = ellipse.radii_mm[1] / spacing[0];
    let mut points = Vec::with_capacity(65);
    for step in 0..=64 {
        let angle = std::f64::consts::TAU * step as f64 / 64.0;
        let point = [
            ellipse.center[0] + rx_px * angle.cos(),
            ellipse.center[1] + ry_px * angle.sin(),
        ];
        let Some(screen) = to_screen(point) else {
            return;
        };
        points.push(screen);
    }
    painter.add(egui::Shape::line(
        points,
        egui::Stroke::new(if draft { 2.0 } else { 1.5 }, color),
    ));
    if draft {
        for point in [
            [ellipse.center[0] - rx_px, ellipse.center[1]],
            [ellipse.center[0] + rx_px, ellipse.center[1]],
            [ellipse.center[0], ellipse.center[1] - ry_px],
            [ellipse.center[0], ellipse.center[1] + ry_px],
        ] {
            if let Some(screen) = to_screen(point) {
                painter.circle_filled(screen, MEASURE_MARKER_RADIUS, MEASURE_ACTIVE_COLOR);
            }
        }
    }
    if let Some(center) = to_screen(ellipse.center) {
        painter.text(
            center + egui::vec2(8.0, -8.0),
            egui::Align2::LEFT_BOTTOM,
            ellipse_label(stats, metrics),
            egui::FontId::proportional(12.0),
            color,
        );
    }
}

fn line_rect_range(center: [f32; 2], direction: [f32; 2], rect: egui::Rect) -> Option<(f32, f32)> {
    let mut t_min = f32::NEG_INFINITY;
    let mut t_max = f32::INFINITY;
    for (c, d, low, high) in [
        (center[0], direction[0], rect.min.x, rect.max.x),
        (center[1], direction[1], rect.min.y, rect.max.y),
    ] {
        if d.abs() < 1e-6 {
            if c < low || c > high {
                return None;
            }
        } else {
            let a = (low - c) / d;
            let b = (high - c) / d;
            t_min = t_min.max(a.min(b));
            t_max = t_max.min(a.max(b));
            if t_min > t_max {
                return None;
            }
        }
    }
    (t_min.is_finite() && t_max.is_finite() && t_min <= t_max).then_some((t_min, t_max))
}

fn ruler_number(value_mm: f64) -> String {
    if (value_mm - value_mm.round()).abs() < 1e-9 {
        format!("{}", value_mm.round() as i64)
    } else {
        format!("{:.1}", value_mm)
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_measure_cross(
    painter: &egui::Painter,
    ruler: &CrossRulerMeasurement,
    to_screen: &dyn Fn([f64; 2]) -> Option<egui::Pos2>,
    scale: f64,
    clip_rect: egui::Rect,
    draft: bool,
) {
    if !(scale.is_finite() && scale > 0.0) {
        return;
    }
    let Some(center_screen) = to_screen(ruler.center) else {
        return;
    };
    let center = [center_screen.x, center_screen.y];
    let mm_per_point = 1.0 / scale;
    let label_step = cross_label_step_mm(mm_per_point, CROSS_MIN_LABEL_GAP_POINTS);
    let tick_step = cross_tick_step_mm(label_step, mm_per_point, CROSS_MIN_TICK_GAP_POINTS);
    if !(label_step > 0.0) || !(tick_step > 0.0) {
        return;
    }
    let color = if draft {
        MEASURE_LINE_COLOR
    } else {
        MEASURE_FIXED_COLOR
    };
    let stroke = egui::Stroke::new(if draft { 1.5 } else { 1.25 }, color);
    let per_label = (label_step / tick_step).round().max(1.0) as i64;
    for axis in [0usize, 1usize] {
        let direction = cross_axis_direction(ruler.angle_deg, axis);
        let dir_screen = [direction[0] as f32, direction[1] as f32];
        let Some((t_min, t_max)) = line_rect_range(center, dir_screen, clip_rect) else {
            continue;
        };
        let start = egui::pos2(
            center[0] + dir_screen[0] * t_min,
            center[1] + dir_screen[1] * t_min,
        );
        let end = egui::pos2(
            center[0] + dir_screen[0] * t_max,
            center[1] + dir_screen[1] * t_max,
        );
        painter.line_segment([start, end], stroke);
        let perpendicular = [-dir_screen[1], dir_screen[0]];
        let tick_points = (tick_step * scale) as f32;
        if !(tick_points > 0.0 && tick_points.is_finite()) {
            continue;
        }
        let first_index = (t_min / tick_points).floor() as i64;
        let last_index = (t_max / tick_points).ceil() as i64;
        if last_index.saturating_sub(first_index) > 20_000 {
            continue;
        }
        for index in first_index..=last_index {
            if index == 0 {
                continue;
            }
            let distance_points = index as f32 * tick_points;
            let point = egui::pos2(
                center[0] + dir_screen[0] * distance_points,
                center[1] + dir_screen[1] * distance_points,
            );
            let major = index % per_label == 0;
            let half = if major {
                CROSS_MAJOR_TICK_HALF
            } else {
                CROSS_MINOR_TICK_HALF
            };
            let offset = [perpendicular[0] * half, perpendicular[1] * half];
            painter.line_segment(
                [
                    egui::pos2(point.x - offset[0], point.y - offset[1]),
                    egui::pos2(point.x + offset[0], point.y + offset[1]),
                ],
                stroke,
            );
            if major {
                let value_mm = (index as f64 * tick_step).abs();
                let label_offset = CROSS_MAJOR_TICK_HALF + CROSS_LABEL_OFFSET;
                let label_pos = egui::pos2(
                    point.x + perpendicular[0] * label_offset,
                    point.y + perpendicular[1] * label_offset,
                );
                painter.text(
                    label_pos,
                    egui::Align2::CENTER_CENTER,
                    ruler_number(value_mm),
                    egui::FontId::proportional(10.0),
                    color,
                );
            }
        }
    }
    painter.circle_filled(center_screen, if draft { 3.5 } else { 2.5 }, color);
}

fn draw_image(
    ui: &mut egui::Ui,
    view: &LoadedView,
    camera: &Camera,
    show_zoom_frame: bool,
    overlay: &ToolOverlay,
) -> ImageDraw {
    let available = ui.available_size();
    let (area, _) = ui.allocate_exact_size(available, egui::Sense::hover());
    let image = view.frame.image();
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
    if clip.width() > 0.0 && clip.height() > 0.0 {
        ui.painter().with_clip_rect(clip).image(
            view.texture.id(),
            draw_rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
    }
    let image_clip = area.intersect(ui.clip_rect()).intersect(draw_rect);
    if image_clip.width() > 0.0 && image_clip.height() > 0.0 {
        let painter = ui.painter().with_clip_rect(image_clip);
        let spacing = image.pixel_spacing();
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
                    draw_measure_line(&painter, &line, spacing, &to_screen, None, false);
                }
                Measurement::Ellipse(ellipse) => {
                    draw_measure_ellipse(
                        &painter,
                        &ellipse,
                        spacing,
                        &to_screen,
                        overlay_measurement.ellipse_stats,
                        overlay.density,
                        false,
                    );
                }
                Measurement::CrossRuler(ruler) => {
                    if let Some(scale) = camera.scale(
                        f64::from(area.width()),
                        f64::from(area.height()),
                        width,
                        height,
                    ) {
                        draw_measure_cross(&painter, &ruler, &to_screen, scale, image_clip, false);
                    }
                }
            }
        }
        if let Some(overlay_draft) = &overlay.draft {
            match (overlay_draft.kind, overlay_draft.draft) {
                (ToolKind::Ruler, ToolDraft::Ruler(draft)) => {
                    draw_measure_line(
                        &painter,
                        &draft.line,
                        spacing,
                        &to_screen,
                        Some(draft.active_end),
                        true,
                    );
                }
                (ToolKind::Ellipse, ToolDraft::Ellipse(ellipse)) => {
                    draw_measure_ellipse(
                        &painter,
                        &ellipse,
                        spacing,
                        &to_screen,
                        overlay_draft.ellipse_stats,
                        overlay.density,
                        true,
                    );
                }
                (ToolKind::CrossRuler, ToolDraft::CrossRuler(ruler)) => {
                    if let Some(scale) = camera.scale(
                        f64::from(area.width()),
                        f64::from(area.height()),
                        width,
                        height,
                    ) {
                        draw_measure_cross(&painter, &ruler, &to_screen, scale, image_clip, true);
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsModalAction {
    None,
    Apply,
    Cancel,
}

#[allow(clippy::too_many_arguments)]
fn draw_setting_row(
    ui: &mut egui::Ui,
    label: &str,
    unit: &str,
    char_limit: usize,
    hint: &str,
    text: &mut String,
    last_valid: &mut u32,
    min: u32,
    max: u32,
    step: u32,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(label).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(unit);
            let edit = ui.add(
                egui::TextEdit::singleline(text)
                    .desired_width(52.0)
                    .char_limit(char_limit)
                    .align(egui::Align2::RIGHT_CENTER)
                    .text_color(egui::Color32::from_rgb(232, 240, 236)),
            );
            if edit.changed() {
                changed = true;
            }
        });
    });

    let parsed = parse_setting_value(text, min, max);
    if let Some(value) = parsed {
        *last_valid = value;
    }
    let mut slider_value = parsed.unwrap_or(*last_valid).clamp(min, max);
    ui.spacing_mut().slider_width = ui.available_width();
    let slider = ui.add(
        egui::Slider::new(&mut slider_value, min..=max)
            .integer()
            .step_by(f64::from(step))
            .show_value(false)
            .trailing_fill(true),
    );
    if slider.changed() {
        *text = slider_value.to_string();
        *last_valid = slider_value;
        changed = true;
    }
    ui.label(egui::RichText::new(hint).small().weak());
    changed
}

fn scroll_settings_modal_width(screen: egui::Rect) -> f32 {
    (screen.width() - 24.0).clamp(260.0, 340.0)
}

fn scroll_settings_modal_body_height(screen: egui::Rect) -> f32 {
    (screen.height() - 170.0).max(72.0)
}

fn draw_scroll_settings_modal(
    ctx: &egui::Context,
    dialog: &mut ScrollSettingsDialog,
) -> SettingsModalAction {
    // Full-window backdrop on the middle layer blocks pointers to the picker
    // or image underneath; the window itself sits on the foreground layer.
    let screen = ctx.content_rect();
    egui::Area::new(egui::Id::unique("kddv-settings-backdrop"))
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

    let modal_width = scroll_settings_modal_width(screen);
    let max_body_height = scroll_settings_modal_body_height(screen);
    let mut action = SettingsModalAction::None;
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
                    response.on_hover_text("Отменить (Esc)");
                    if clicked {
                        action = SettingsModalAction::Cancel;
                    }
                });
            });
            ui.add_space(4.0);

            let changed = egui::ScrollArea::vertical()
                .id_salt("kddv-settings-body")
                .max_height(max_body_height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let mut changed = false;
                    changed |= draw_setting_row(
                        ui,
                        "Задержка повтора",
                        "мс",
                        3,
                        "Первый шаг — сразу; при 0 повтор через один интервал.",
                        &mut dialog.start_text,
                        &mut dialog.last_start,
                        settings::START_MIN_MS,
                        settings::START_MAX_MS,
                        settings::START_SLIDER_STEP_MS,
                    );
                    ui.add_space(4.0);
                    changed |= draw_setting_row(
                        ui,
                        "Интервал между срезами",
                        "мс",
                        3,
                        "Меньше интервал — быстрее смена срезов.",
                        &mut dialog.interval_text,
                        &mut dialog.last_interval,
                        settings::INTERVAL_MIN_MS,
                        settings::INTERVAL_MAX_MS,
                        settings::INTERVAL_SLIDER_STEP_MS,
                    );
                    ui.add_space(4.0);
                    changed |= draw_setting_row(
                        ui,
                        "Шаг зума",
                        "%",
                        2,
                        "Только Z+J/K, Z+стрелки и +/−. Меньше шаг — медленнее изменение масштаба; 10% возвращают прежнюю скорость. Зум ПКМ не зависит от шага (0,9 на 100 точек).",
                        &mut dialog.zoom_text,
                        &mut dialog.last_zoom,
                        settings::ZOOM_STEP_MIN_PERCENT,
                        settings::ZOOM_STEP_MAX_PERCENT,
                        settings::ZOOM_STEP_SLIDER_STEP,
                    );
                    ui.add_space(4.0);
                    ui.separator();
                    if ui
                        .checkbox(
                            &mut dialog.invert_pan,
                            "Инвертировать Ctrl+H/J/K/L",
                        )
                        .changed()
                    {
                        changed = true;
                    }
                    ui.label(
                        egui::RichText::new(
                            "H двигает изображение вправо вместо влево; средняя кнопка мыши и зум не меняются.",
                        )
                        .small()
                        .weak(),
                    );
                    ui.add_space(4.0);
                    ui.separator();
                    ui.label(egui::RichText::new("Измерения плотности").strong());
                    for (flag, label) in [
                        (&mut dialog.density_mean, "Среднее (HU)"),
                        (&mut dialog.density_min, "Минимум (HU)"),
                        (&mut dialog.density_max, "Максимум (HU)"),
                        (&mut dialog.density_sd, "Стандартное отклонение (HU)"),
                        (&mut dialog.density_area, "Площадь (мм²)"),
                    ] {
                        if ui.checkbox(flag, label).changed() {
                            changed = true;
                        }
                    }
                    ui.label(
                        egui::RichText::new(
                            "Минимум, максимум и SD используют один набор пикселей эллипса; SD — генеральная совокупность (делитель N), площадь — π·rx·ry по полуосям.",
                        )
                        .small()
                        .weak(),
                    );

                    let accelerated_interval = parse_setting_value(
                        &dialog.interval_text,
                        settings::INTERVAL_MIN_MS,
                        settings::INTERVAL_MAX_MS,
                    )
                    .unwrap_or(dialog.last_interval);
                    let accelerated_start = parse_setting_value(
                        &dialog.start_text,
                        settings::START_MIN_MS,
                        settings::START_MAX_MS,
                    )
                    .unwrap_or(dialog.last_start);
                    let accelerated = ScrollTiming {
                        start_ms: accelerated_start,
                        interval_ms: accelerated_interval,
                    }
                    .effective(true);
                    ui.label(
                        egui::RichText::new(format!(
                            "С A интервал: {} мс",
                            accelerated.interval.as_millis()
                        ))
                        .color(LOADER_PRIMARY),
                    );
                    changed
                })
                .inner;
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
                                action = SettingsModalAction::Apply;
                            }
                            Err(message) => dialog.error = Some(message),
                        }
                    }
                });
            });
            if let Some(error) = dialog.error {
                ui.add_space(4.0);
                ui.colored_label(SETTINGS_ERROR_COLOR, error);
            }
        });
    action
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
    let image = view.frame.image();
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

fn draw_picker(
    ui: &mut egui::Ui,
    picker: &PickerModel,
    scroll_to_selection: bool,
    actions: &mut Vec<UiAction>,
) {
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new("Выбор исследования").strong());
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
            "↑/↓ или J/K — выбор · Enter — открыть · Backspace — наверх · 1 — файл/ZIP · 2 — текущая папка · Esc — выход",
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
    let mut clicked: Option<usize> = None;
    let mut double_clicked: Option<usize> = None;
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
                let width = ui.available_width();
                let (rect, response) =
                    ui.allocate_exact_size(egui::vec2(width, row_height), egui::Sense::click());
                let is_selected = selected == Some(index);
                if ui.is_rect_visible(rect) {
                    let bg = if is_selected {
                        PICKER_BUTTON_BG
                    } else if response.hovered() {
                        egui::Color32::from_rgb(30, 32, 38)
                    } else {
                        egui::Color32::TRANSPARENT
                    };
                    if bg != egui::Color32::TRANSPARENT {
                        ui.painter().rect_filled(rect, 2.0, bg);
                    }
                    // Draw the folder chevron independently of font coverage.
                    if entry.kind == picker::EntryKind::Directory {
                        let center = rect.left_center() + egui::vec2(11.0, 0.0);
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
                        rect.left_center() + egui::vec2(22.0, 0.0),
                        egui::Align2::LEFT_CENTER,
                        entry.display_name(),
                        egui::TextStyle::Body.resolve(ui.style()),
                        color,
                    );
                }
                if response.double_clicked() {
                    double_clicked = Some(index);
                } else if response.clicked() {
                    clicked = Some(index);
                }
            }
        });
    if let Some(index) = double_clicked {
        actions.push(UiAction::PickerActivate(index));
    } else if let Some(index) = clicked {
        actions.push(UiAction::PickerSelect(index));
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
        let Some(effective_key) = effective_key else {
            continue;
        };
        let input = match effective_key {
            egui::Key::J | egui::Key::ArrowDown => Some(PickerInput::Move(1)),
            egui::Key::K | egui::Key::ArrowUp => Some(PickerInput::Move(-1)),
            egui::Key::Enter => Some(PickerInput::Activate),
            egui::Key::Backspace => Some(PickerInput::Up),
            egui::Key::Num1 => Some(PickerInput::OpenFile),
            egui::Key::Num2 => Some(PickerInput::OpenFolder),
            _ => None,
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
        let scroll_repaint = if self.settings_modal.is_some()
            || self.help_modal.is_some()
            || self.windows_modal.is_some()
        {
            None
        } else {
            self.auto_scroll_step(now)
        };

        let window_display = self.current_window_display();
        let overlay = self.prepare_tool_overlay();
        let info_prefix = self.current_info_prefix();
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
                }
                ViewState::Directory(directory) => {
                    if let (Some(view), true) =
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
                ViewState::Error { message, skipped } => {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new("Ошибка").strong());
                        ui.label(*message);
                        if let Some(skipped) = skipped {
                            ui.label(format!("Пропущено: {skipped}"));
                        }
                        change_study_button(ui, &mut ui_actions);
                    });
                }
            });

        self.view_geometry = drawn_geometry;
        if rendered_picker {
            self.scroll_to_selection = false;
        }
        if !early.blocking {
            for action in ui_actions {
                self.apply_ui_action(action, &ctx);
            }
        }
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
mod tests {
    use super::*;

    fn key_event(
        key: egui::Key,
        physical_key: Option<egui::Key>,
        pressed: bool,
        modifiers: egui::Modifiers,
    ) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key,
            pressed,
            repeat: false,
            modifiers,
        }
    }

    fn repeat_key_event(key: egui::Key, physical_key: Option<egui::Key>) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key,
            pressed: true,
            repeat: true,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn press(key: egui::Key, physical_key: Option<egui::Key>) -> egui::Event {
        key_event(key, physical_key, true, egui::Modifiers::NONE)
    }

    fn wheel(delta_y: f32, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, delta_y),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers,
        }
    }

    #[test]
    fn texture_limit_applies_to_each_side() {
        assert!(fits_texture(8192, 2, 8192));
        assert!(!fits_texture(32768, 2, 8192));
        assert!(!fits_texture(2, 32768, 8192));
    }

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn physical_num2_with_logical_num1_selects_second_slot() {
        let events = [press(egui::Key::Num1, Some(egui::Key::Num2))];
        assert_eq!(window_slot_from_events(&events), Some(WindowSlot::Two));
    }

    #[test]
    fn physical_a_with_logical_num2_selects_nothing() {
        let events = [press(egui::Key::Num2, Some(egui::Key::A))];
        assert_eq!(window_slot_from_events(&events), None);
    }

    #[test]
    fn missing_physical_key_falls_back_to_logical_digit() {
        let events = [press(egui::Key::Num2, None)];
        assert_eq!(window_slot_from_events(&events), Some(WindowSlot::Two));
    }

    #[test]
    fn release_selects_nothing() {
        let events = [key_event(
            egui::Key::Num1,
            Some(egui::Key::Num1),
            false,
            egui::Modifiers::NONE,
        )];
        assert_eq!(window_slot_from_events(&events), None);
    }

    #[test]
    fn modifiers_on_the_event_select_nothing() {
        for modifiers in [
            egui::Modifiers::SHIFT,
            egui::Modifiers::CTRL,
            egui::Modifiers::ALT,
        ] {
            let events = [key_event(
                egui::Key::Num1,
                Some(egui::Key::Num1),
                true,
                modifiers,
            )];
            assert_eq!(window_slot_from_events(&events), None);
        }
    }

    #[test]
    fn modifier_released_in_the_same_frame_stays_ignored() {
        // The press itself carries Ctrl; the frame's final modifier state is
        // empty (Ctrl was released before the frame was handled). The event's
        // own modifiers must decide, not the current input state.
        let events = [
            key_event(
                egui::Key::Num1,
                Some(egui::Key::Num1),
                true,
                egui::Modifiers::CTRL,
            ),
            key_event(
                egui::Key::Num1,
                Some(egui::Key::Num1),
                false,
                egui::Modifiers::NONE,
            ),
        ];
        assert_eq!(window_slot_from_events(&events), None);
    }

    #[test]
    fn last_matching_press_in_frame_wins() {
        let events = [
            press(egui::Key::Num2, Some(egui::Key::Num2)),
            press(egui::Key::Num1, Some(egui::Key::Num1)),
        ];
        assert_eq!(window_slot_from_events(&events), Some(WindowSlot::One));
    }

    #[test]
    fn slice_keys_use_physical_position_and_arrows() {
        let events = [
            press(egui::Key::J, Some(egui::Key::J)),
            press(egui::Key::ArrowDown, Some(egui::Key::ArrowDown)),
            press(egui::Key::K, Some(egui::Key::K)),
            press(egui::Key::ArrowUp, Some(egui::Key::ArrowUp)),
        ];
        assert_eq!(
            parsed_viewer_events(&events),
            vec![
                ViewerEvent::Press {
                    key: ViewerKey::J,
                    shift: false,
                    ctrl: false,
                    blocked: false
                },
                ViewerEvent::Press {
                    key: ViewerKey::ArrowDown,
                    shift: false,
                    ctrl: false,
                    blocked: false
                },
                ViewerEvent::Press {
                    key: ViewerKey::K,
                    shift: false,
                    ctrl: false,
                    blocked: false
                },
                ViewerEvent::Press {
                    key: ViewerKey::ArrowUp,
                    shift: false,
                    ctrl: false,
                    blocked: false
                },
            ]
        );

        // Physical position wins over logical key (including other layouts).
        assert_eq!(
            parsed_viewer_events(&[press(egui::Key::K, Some(egui::Key::J))]),
            vec![ViewerEvent::Press {
                key: ViewerKey::J,
                shift: false,
                ctrl: false,
                blocked: false
            }]
        );
        assert_eq!(
            parsed_viewer_events(&[press(egui::Key::J, Some(egui::Key::A))]),
            vec![ViewerEvent::Press {
                key: ViewerKey::A,
                shift: false,
                ctrl: false,
                blocked: false
            }]
        );
        assert_eq!(
            parsed_viewer_events(&[press(egui::Key::J, None)]),
            vec![ViewerEvent::Press {
                key: ViewerKey::J,
                shift: false,
                ctrl: false,
                blocked: false
            }]
        );
        assert_eq!(
            parsed_viewer_events(&[key_event(
                egui::Key::J,
                Some(egui::Key::J),
                false,
                egui::Modifiers::NONE
            )]),
            vec![ViewerEvent::Release(ViewerKey::J)]
        );
    }

    #[test]
    fn repeat_is_ignored_and_modifiers_are_carried_for_slice_keys() {
        // System repeat never reaches the hold controller, even after a reset.
        assert!(
            parsed_viewer_events(&[repeat_key_event(egui::Key::J, Some(egui::Key::J))]).is_empty()
        );
        assert_eq!(
            parsed_viewer_events(&[
                egui::Event::WindowFocused(false),
                repeat_key_event(egui::Key::J, Some(egui::Key::J)),
            ]),
            vec![ViewerEvent::FocusLost]
        );

        // Shift accelerates gestures; Ctrl selects panning; Alt blocks them.
        assert_eq!(
            parsed_viewer_events(&[key_event(
                egui::Key::J,
                Some(egui::Key::J),
                true,
                egui::Modifiers::SHIFT
            )]),
            vec![ViewerEvent::Press {
                key: ViewerKey::J,
                shift: true,
                ctrl: false,
                blocked: false
            }]
        );
        for (modifiers, shift, ctrl, blocked) in [
            (egui::Modifiers::CTRL, false, true, false),
            (egui::Modifiers::ALT, false, false, true),
            (
                egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
                true,
                true,
                false,
            ),
        ] {
            let events = [key_event(egui::Key::J, Some(egui::Key::J), true, modifiers)];
            assert_eq!(
                parsed_viewer_events(&events),
                vec![ViewerEvent::Press {
                    key: ViewerKey::J,
                    shift,
                    ctrl,
                    blocked
                }]
            );
        }
        assert_eq!(
            parsed_viewer_events(&[egui::Event::ModifiersChanged(egui::Modifiers::CTRL)]),
            vec![ViewerEvent::Modifiers {
                shift: false,
                ctrl: true,
                blocked: false
            }]
        );
        assert_eq!(
            parsed_viewer_events(&[egui::Event::ModifiersChanged(egui::Modifiers::ALT)]),
            vec![ViewerEvent::Modifiers {
                shift: false,
                ctrl: false,
                blocked: true
            }]
        );
        assert_eq!(
            parsed_viewer_events(&[egui::Event::WindowFocused(false)]),
            vec![ViewerEvent::FocusLost]
        );
    }

    #[test]
    fn shift_period_and_comma_switch_series_without_extra_modifiers() {
        let next = [key_event(
            egui::Key::Period,
            Some(egui::Key::Period),
            true,
            egui::Modifiers::SHIFT,
        )];
        let prev = [key_event(
            egui::Key::Comma,
            Some(egui::Key::Comma),
            true,
            egui::Modifiers::SHIFT,
        )];
        assert_eq!(parsed_viewer_events(&next), vec![ViewerEvent::Series(1)]);
        assert_eq!(parsed_viewer_events(&prev), vec![ViewerEvent::Series(-1)]);

        // Physical position wins; extra modifiers are rejected; no-Shift is not
        // a series switch.
        let physical = [key_event(
            egui::Key::Comma,
            Some(egui::Key::Period),
            true,
            egui::Modifiers::SHIFT,
        )];
        assert_eq!(
            parsed_viewer_events(&physical),
            vec![ViewerEvent::Series(1)]
        );
        for modifiers in [
            egui::Modifiers::NONE,
            egui::Modifiers::SHIFT | egui::Modifiers::CTRL,
            egui::Modifiers::SHIFT | egui::Modifiers::ALT,
        ] {
            let events = [key_event(
                egui::Key::Period,
                Some(egui::Key::Period),
                true,
                modifiers,
            )];
            assert_eq!(parsed_viewer_events(&events), vec![ViewerEvent::BreakGg]);
        }
    }

    #[test]
    fn wheel_down_is_next_slice_and_wheel_up_is_previous() {
        assert_eq!(
            parsed_viewer_events(&[wheel(-1.0, egui::Modifiers::NONE)]),
            vec![ViewerEvent::WheelSlice(1)]
        );
        assert_eq!(
            parsed_viewer_events(&[wheel(1.0, egui::Modifiers::NONE)]),
            vec![ViewerEvent::WheelSlice(-1)]
        );
        assert_eq!(
            parsed_viewer_events(&[wheel(-1.0, egui::Modifiers::CTRL)]),
            vec![ViewerEvent::BreakGg]
        );
        assert!(parsed_viewer_events(&[wheel(0.0, egui::Modifiers::NONE)]).is_empty());
    }

    #[test]
    fn rapid_sequence_is_kept_in_event_order() {
        let events = [
            press(egui::Key::J, Some(egui::Key::J)),
            press(egui::Key::J, Some(egui::Key::J)),
            press(egui::Key::K, Some(egui::Key::K)),
        ];
        assert_eq!(
            parsed_viewer_events(&events),
            vec![
                ViewerEvent::Press {
                    key: ViewerKey::J,
                    shift: false,
                    ctrl: false,
                    blocked: false
                },
                ViewerEvent::Press {
                    key: ViewerKey::J,
                    shift: false,
                    ctrl: false,
                    blocked: false
                },
                ViewerEvent::Press {
                    key: ViewerKey::K,
                    shift: false,
                    ctrl: false,
                    blocked: false
                },
            ]
        );
    }

    #[test]
    fn picker_keys_map_to_navigation_and_actions() {
        let events = [
            press(egui::Key::J, Some(egui::Key::J)),
            press(egui::Key::ArrowDown, Some(egui::Key::ArrowDown)),
            press(egui::Key::K, Some(egui::Key::K)),
            press(egui::Key::ArrowUp, Some(egui::Key::ArrowUp)),
            press(egui::Key::Enter, Some(egui::Key::Enter)),
            press(egui::Key::Backspace, Some(egui::Key::Backspace)),
            press(egui::Key::Num1, Some(egui::Key::Num1)),
            press(egui::Key::Num2, Some(egui::Key::Num2)),
        ];
        assert_eq!(
            picker_inputs_from_events(&events),
            vec![
                PickerInput::Move(1),
                PickerInput::Move(1),
                PickerInput::Move(-1),
                PickerInput::Move(-1),
                PickerInput::Activate,
                PickerInput::Up,
                PickerInput::OpenFile,
                PickerInput::OpenFolder,
            ]
        );
        // Physical position wins, and modifiers reject the key.
        assert_eq!(
            picker_inputs_from_events(&[press(egui::Key::K, Some(egui::Key::J))]),
            vec![PickerInput::Move(1)]
        );
        assert!(
            picker_inputs_from_events(&[press(egui::Key::Num1, Some(egui::Key::A))]).is_empty()
        );
        for modifiers in [
            egui::Modifiers::SHIFT,
            egui::Modifiers::CTRL,
            egui::Modifiers::ALT,
        ] {
            let events = [key_event(
                egui::Key::Num1,
                Some(egui::Key::Num1),
                true,
                modifiers,
            )];
            assert!(picker_inputs_from_events(&events).is_empty());
        }
    }

    #[test]
    fn cli_no_arguments_opens_picker() {
        assert_eq!(
            parse_args(args(&[])),
            CliArgs {
                startup: Startup::Picker,
                trace: false,
                scroll_trace: false
            }
        );
    }

    #[test]
    fn cli_synthetic_flag_returns_gradient_and_rejects_path() {
        assert_eq!(
            parse_args(args(&["--synthetic", "--startup-trace"])),
            CliArgs {
                startup: Startup::Synthetic,
                trace: true,
                scroll_trace: false
            }
        );
        assert_eq!(
            parse_args(args(&["--synthetic", "scan.dcm"])),
            CliArgs {
                startup: Startup::Error("--synthetic не сочетается с путём"),
                trace: false,
                scroll_trace: false
            }
        );
        assert_eq!(
            parse_args(args(&["--", "--synthetic"])),
            CliArgs {
                startup: Startup::File(PathBuf::from("--synthetic")),
                trace: false,
                scroll_trace: false
            }
        );
    }

    #[test]
    fn cli_path_and_trace_flag() {
        assert_eq!(
            parse_args(args(&["--startup-trace", "scan.bin"])),
            CliArgs {
                startup: Startup::File(PathBuf::from("scan.bin")),
                trace: true,
                scroll_trace: false
            }
        );
    }

    #[test]
    fn cli_scroll_trace_is_independent_of_startup_trace() {
        assert_eq!(
            parse_args(args(&["--scroll-trace", "scan.bin"])),
            CliArgs {
                startup: Startup::File(PathBuf::from("scan.bin")),
                trace: false,
                scroll_trace: true
            }
        );
        assert_eq!(
            parse_args(args(&["--startup-trace", "--scroll-trace"])),
            CliArgs {
                startup: Startup::Picker,
                trace: true,
                scroll_trace: true
            }
        );
    }

    #[test]
    fn cli_double_dash_allows_flag_like_path() {
        assert_eq!(
            parse_args(args(&["--", "--startup-trace"])),
            CliArgs {
                startup: Startup::File(PathBuf::from("--startup-trace")),
                trace: false,
                scroll_trace: false
            }
        );
    }

    #[test]
    fn cli_rejects_unknown_flags_and_extra_arguments() {
        assert_eq!(
            parse_args(args(&["--bogus"])),
            CliArgs {
                startup: Startup::Error("Неизвестный флаг"),
                trace: false,
                scroll_trace: false
            }
        );
        assert_eq!(
            parse_args(args(&["first.dcm", "second.dcm"])),
            CliArgs {
                startup: Startup::Error("Лишние аргументы"),
                trace: false,
                scroll_trace: false
            }
        );
        assert_eq!(
            parse_args(args(&["--startup-trace", "first.dcm", "--other"])),
            CliArgs {
                startup: Startup::Error("Неизвестный флаг"),
                trace: true,
                scroll_trace: false
            }
        );
    }

    fn directory_app_with_series(series_frames: &[usize]) -> KddvApp {
        use kddv_native::series::{Catalog, FrameRef, Series};

        let catalog = Catalog {
            series: series_frames
                .iter()
                .enumerate()
                .map(|(series_index, &frames)| Series {
                    study_instance_uid: "study.1".into(),
                    series_instance_uid: format!("series.{}", series_index + 1),
                    series_number: Some((series_index + 1) as i64),
                    frames: (0..frames)
                        .map(|index| {
                            FrameRef::file(
                                format!("series-{series_index}-frame-{index}.dcm"),
                                format!("sop.{series_index}.{index}"),
                                index as f64,
                            )
                        })
                        .collect(),
                })
                .collect(),
            skipped: 0,
        };
        KddvApp {
            state: ViewState::Directory(DirectoryView {
                session: Session::new(catalog),
                shown: None,
                skipped: 0,
            }),
            picker: PickerModel::new(PathBuf::from("/tmp")),
            picker_fallback: None,
            open_pool: None,
            list_pool: None,
            decode_worker: None,
            generation: 0,
            window_slot: WindowSlot::default(),
            window_levels: WindowLevels::default(),
            manual_window: None,
            w_held: false,
            w_anchor: None,
            last_pointer_pos: None,
            trace_start: None,
            show_info: true,
            first_frame_logged: false,
            scroll_to_selection: false,
            animation_clock: Instant::now(),
            loader_visual: None,
            gestures: GestureController::default(),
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
            scroll_trace: ScrollTrace::new(true),
            viewer_settings: ViewerSettings::default(),
            help_modal: None,
            settings_modal: None,
            settings_path: None,
            windows_modal: None,
            windows_path: None,
        }
    }

    fn directory_app(frames: usize) -> KddvApp {
        directory_app_with_series(&[frames])
    }

    fn default_window_values(slot: WindowSlot) -> WindowValues {
        WindowLevels::default().level(slot).values()
    }

    fn requested_position(app: &KddvApp) -> kddv_native::session::Position {
        match &app.state {
            ViewState::Directory(directory) => directory.session.requested_position(),
            _ => panic!("not in a directory view"),
        }
    }

    fn install_viewer_geometry(app: &mut KddvApp, image_width: f64, image_height: f64) {
        let ctx = egui::Context::default();
        let frame = FrameState::new();
        let texture = ctx.load_texture(
            "viewer-geometry-test",
            gray_image(&frame),
            egui::TextureOptions::LINEAR,
        );
        if let ViewState::Directory(directory) = &mut app.state {
            directory.shown = Some(LoadedView { frame, texture });
        }
        app.view_geometry = Some(ViewGeometry {
            area: egui::Rect::from_min_size(egui::pos2(10.0, 40.0), egui::vec2(800.0, 600.0)),
            image_width,
            image_height,
        });
        app.camera.reset_fit(image_width, image_height);
        app.camera_key = Some(CameraKey::Series {
            generation: app.generation,
            series: 0,
        });
    }

    fn pointer_button(pos: egui::Pos2, button: egui::PointerButton, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn pointer_moved(pos: egui::Pos2) -> egui::Event {
        egui::Event::PointerMoved(pos)
    }

    fn pointer_button_with_modifiers(
        pos: egui::Pos2,
        button: egui::PointerButton,
        pressed: bool,
        modifiers: egui::Modifiers,
    ) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers,
        }
    }

    fn set_view_area_height(app: &mut KddvApp, height: f32) {
        let mut geometry = app.view_geometry.expect("view geometry");
        geometry.area =
            egui::Rect::from_min_size(geometry.area.min, egui::vec2(geometry.area.width(), height));
        app.view_geometry = Some(geometry);
    }

    fn drag_start(app: &KddvApp) -> egui::Pos2 {
        app.view_geometry.expect("view geometry").area.center()
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn press_and_release_in_one_frame_give_one_step_and_no_repeat() {
        let mut app = directory_app(4);
        let parsed = parsed_viewer_events(&[
            key_event(
                egui::Key::K,
                Some(egui::Key::K),
                true,
                egui::Modifiers::NONE,
            ),
            key_event(
                egui::Key::K,
                Some(egui::Key::K),
                false,
                egui::Modifiers::NONE,
            ),
        ]);
        let (changed, owner) = app.process_viewer_events(&parsed, Duration::ZERO);
        assert!(changed);
        assert!(owner.is_some());
        assert!(!app.gestures.is_active());
        assert_eq!(requested_position(&app).slice, 1);
        assert!(app.auto_scroll_step(Duration::ZERO).is_none());

        app.sync_directory_now(Duration::ZERO, owner);
        assert!(app.scroll_trace.flush().is_empty());
        app.reset_scroll_abort(Duration::from_millis(5));
        let summaries = app.scroll_trace.flush();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].steps, 1);
    }

    #[test]
    fn releasing_at_boundary_resumes_the_still_held_key() {
        let mut app = directory_app(2);
        let events = parsed_viewer_events(&[
            press(egui::Key::J, Some(egui::Key::J)),
            press(egui::Key::K, Some(egui::Key::K)),
        ]);
        app.process_viewer_events(&events, Duration::ZERO);
        assert_eq!(requested_position(&app).slice, 1);
        app.auto_scroll_step(Duration::from_millis(15));
        assert!(!app.gestures.is_active());
        app.process_viewer_events(
            &[ViewerEvent::Release(ViewerKey::K)],
            Duration::from_millis(50),
        );
        assert_eq!(app.gestures.active_key(), Some(ViewerKey::J));
        app.auto_scroll_step(Duration::from_millis(65));
        assert_eq!(requested_position(&app).slice, 0);
    }

    #[test]
    fn boundary_hold_stops_without_repaint_timer() {
        let mut app = directory_app(3);
        if let ViewState::Directory(directory) = &mut app.state {
            assert!(directory.session.navigate_slice(10));
        }
        assert_eq!(requested_position(&app).slice, 2);
        let parsed = parsed_viewer_events(&[press(egui::Key::K, Some(egui::Key::K))]);
        let (changed, owner) = app.process_viewer_events(&parsed, Duration::ZERO);
        assert!(!changed);
        assert!(owner.is_none());
        assert!(!app.gestures.is_active());
        assert!(app.gestures.next_due().is_none());
        assert!(app.auto_scroll_step(Duration::from_millis(100)).is_none());
        assert_eq!(requested_position(&app).slice, 2);
    }

    #[test]
    fn loading_mark_only_appears_while_waiting_for_first_frame() {
        use kddv_native::series::{Catalog, FrameRef, Series};

        let mut visual = Some(LoadingVisual::new(0.0));
        assert!(active_loader(&ViewState::Loading, &mut visual).is_some());
        assert!(active_loader(&ViewState::Picker, &mut visual).is_none());
        assert!(visual.is_none());
        let mut visual = Some(LoadingVisual::new(0.0));
        let error = ViewState::Error {
            message: LoadError::Io.message(),
            skipped: None,
        };
        assert!(active_loader(&error, &mut visual).is_none());

        let catalog = Catalog {
            series: vec![Series {
                study_instance_uid: "study.1".into(),
                series_instance_uid: "series.1".into(),
                series_number: None,
                frames: (0..2)
                    .map(|i| {
                        FrameRef::file(format!("frame-{i}.dcm"), format!("sop.{i}"), f64::from(i))
                    })
                    .collect(),
            }],
            skipped: 0,
        };
        let image = kddv_native::frame::Image::new(1, 1, [1.0, 1.0], vec![0.0]).unwrap();
        for result in [Ok(image), Err(LoadError::Corrupt)] {
            let mut visual = Some(LoadingVisual::new(0.0));
            let mut state = ViewState::Directory(DirectoryView {
                session: Session::new(catalog.clone()),
                shown: None,
                skipped: 0,
            });
            assert!(active_loader(&state, &mut visual).is_some());
            let ViewState::Directory(directory) = &mut state else {
                unreachable!()
            };
            let request = directory.session.sync().expect("initial decode request");
            let outcome = directory.session.handle_response(
                DecodeResponse {
                    generation: request.generation,
                    id: request.id,
                    result,
                },
                8192,
            );
            assert!(!matches!(outcome, ResponseOutcome::Stale));
            assert!(active_loader(&state, &mut visual).is_none());

            // J clears a decode error before the next response. Neither path
            // should restart the study loader or its repaint timer.
            let ViewState::Directory(directory) = &mut state else {
                unreachable!()
            };
            assert!(directory.session.navigate_slice(1));
            assert!(directory.session.sync().is_some());
            assert!(directory.session.error_message().is_none());
            assert!(active_loader(&state, &mut visual).is_none());
        }
    }

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    static TEST_TEMP_COUNTER: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(tag: &str) -> Self {
            let id = TEST_TEMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("kddv-main-{tag}-{}-{id}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create test directory");
            Self(path)
        }

        fn path(&self) -> &PathBuf {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn info_toggle_uses_physical_i_only_once_and_respects_settings() {
        let ctx = egui::Context::default();
        let mut app = directory_app(16);
        let toggle = [press(egui::Key::A, Some(egui::Key::I))];
        assert!(app.show_info);
        app.process_early_input(&toggle, ms(0), &ctx);
        assert!(!app.show_info);
        app.process_early_input(&[repeat_key_event(egui::Key::I, None)], ms(1), &ctx);
        assert!(!app.show_info);
        app.process_early_input(&[press(egui::Key::I, None)], ms(2), &ctx);
        assert!(app.show_info);
        app.open_scroll_settings(ms(3));
        app.process_early_input(&toggle, ms(4), &ctx);
        assert!(app.show_info);
    }

    #[test]
    fn settings_modal_blocks_viewer_input_and_resets_hold() {
        let ctx = egui::Context::default();
        let mut app = directory_app(16);
        let press_k = [press(egui::Key::K, Some(egui::Key::K))];
        let early = app.process_early_input(&press_k, ms(0), &ctx);
        assert!(!early.blocking);
        assert_eq!(requested_position(&app).slice, 1);
        assert!(app.gestures.is_active());
        let outstanding = match &app.state {
            ViewState::Directory(directory) => {
                directory.session.outstanding_id().expect("initial request")
            }
            _ => panic!("not in directory"),
        };

        // Opening the settings stops the hold and lets the last requested frame
        // finish in the trace instead of dropping it.
        app.open_scroll_settings(ms(5));
        assert!(app.settings_modal.is_some());
        assert!(!app.gestures.is_active());
        assert!(app.scroll_trace.flush().is_empty());

        let preset_before = app.window_slot;
        let blocked_events = [
            press(egui::Key::J, Some(egui::Key::J)),
            press(egui::Key::ArrowDown, Some(egui::Key::ArrowDown)),
            wheel(-1.0, egui::Modifiers::NONE),
            press(egui::Key::Num2, Some(egui::Key::Num2)),
            press(egui::Key::F5, Some(egui::Key::F5)),
        ];
        let early = app.process_early_input(&blocked_events, ms(6), &ctx);
        assert!(early.blocking);
        assert!(!early.close_window);
        assert_eq!(requested_position(&app).slice, 1);
        assert_eq!(app.window_slot, preset_before);
        assert!(matches!(app.state, ViewState::Directory(_)));
        assert!(app.settings_modal.is_some());

        // Esc cancels the modal, not the application; the hold stays stopped.
        let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];
        let early = app.process_early_input(&esc, ms(10), &ctx);
        assert!(early.blocking);
        assert!(!early.close_window);
        assert!(app.settings_modal.is_none());
        assert!(matches!(app.state, ViewState::Directory(_)));
        assert!(app.auto_scroll_step(ms(100)).is_none());
        assert_eq!(requested_position(&app).slice, 1);

        app.scroll_trace.response(outstanding, true, ms(30));
        let summaries = app.scroll_trace.flush();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].steps, 1);
        assert_eq!(summaries[0].prepared_images, 1);
        assert!((summaries[0].duration_ms - 5.0).abs() < 0.001);

        // After closing, a fresh press starts scrolling again.
        let early = app.process_early_input(&press_k, ms(40), &ctx);
        assert!(!early.blocking);
        assert_eq!(requested_position(&app).slice, 2);
        assert!(app.gestures.is_active());
    }

    #[test]
    fn settings_modal_intercepts_picker_digits_and_enter() {
        let ctx = egui::Context::default();
        let dir = TestDir::new("picker-modal");
        let file = dir.path().join("one.dcm");
        std::fs::write(&file, b"not a dicom, only a listing entry").expect("write file");
        let mut app = directory_app(2);
        app.state = ViewState::Picker;
        app.picker = PickerModel::new(dir.path().clone());
        let id = app.picker.request(dir.path().clone());
        assert!(app.picker.apply_result(
            id,
            Ok(vec![kddv_native::picker::Entry {
                name: "one.dcm".into(),
                path: file,
                kind: kddv_native::picker::EntryKind::File,
            }])
        ));
        assert_eq!(app.picker.selected(), Some(0));
        let settings_file = dir.path().join("scroll.conf");
        app.settings_path = Some(settings_file.clone());

        let f12 = [press(egui::Key::F12, Some(egui::Key::F12))];
        let early = app.process_early_input(&f12, ms(0), &ctx);
        assert!(early.blocking);
        assert!(app.settings_modal.is_some());

        // Digits in the picker would normally open a file/folder; while the
        // modal is open they must not, and Enter applies settings instead of
        // activating the selected file.
        for digit in [egui::Key::Num1, egui::Key::Num2] {
            let events = [press(digit, Some(digit))];
            let early = app.process_early_input(&events, ms(1), &ctx);
            assert!(early.blocking);
            assert!(matches!(app.state, ViewState::Picker));
            assert_eq!(app.picker.current_path(), dir.path());
            assert!(app.settings_modal.is_some());
        }
        let enter = [press(egui::Key::Enter, Some(egui::Key::Enter))];
        let early = app.process_early_input(&enter, ms(2), &ctx);
        assert!(early.blocking);
        assert!(early.apply_settings);
        assert!(app.try_apply_scroll_settings(ms(2)));
        assert!(matches!(app.state, ViewState::Picker));
        assert_eq!(app.picker.current_path(), dir.path());
        assert!(app.settings_modal.is_none());
        assert_eq!(
            settings::load_from(&settings_file),
            ViewerSettings::default()
        );

        // System repeats of F12 neither open nor close the modal.
        let repeat_f12 = [repeat_key_event(egui::Key::F12, Some(egui::Key::F12))];
        let early = app.process_early_input(&repeat_f12, ms(3), &ctx);
        assert!(!early.blocking);
        assert!(app.settings_modal.is_none());
        let early = app.process_early_input(&f12, ms(4), &ctx);
        assert!(early.blocking);
        assert!(app.settings_modal.is_some());
        let early = app.process_early_input(&repeat_f12, ms(5), &ctx);
        assert!(early.blocking);
        assert!(app.settings_modal.is_some());
    }

    #[test]
    fn settings_modal_opens_only_in_picker_or_viewer_not_loading_or_error() {
        let ctx = egui::Context::default();
        let mut app = directory_app(2);
        assert!(!app.can_open_scroll_settings());
        app.state = ViewState::Loading;
        assert!(!app.can_open_scroll_settings());
        app.state = ViewState::Error {
            message: LoadError::Io.message(),
            skipped: None,
        };
        assert!(!app.can_open_scroll_settings());
        app.state = ViewState::Picker;
        assert!(app.can_open_scroll_settings());
        let f12 = [press(egui::Key::F12, Some(egui::Key::F12))];
        app.open_scroll_settings(ms(0));
        app.settings_modal = None;
        app.state = ViewState::Loading;
        let early = app.process_early_input(&f12, ms(1), &ctx);
        assert!(!early.blocking);
        assert!(app.settings_modal.is_none());
    }

    #[test]
    fn settings_apply_reset_cancel_and_write_error() {
        let ctx = egui::Context::default();
        let dir = TestDir::new("settings-flow");
        let settings_file = dir.path().join("scroll.conf");
        let mut app = directory_app(2);
        app.state = ViewState::Picker;
        app.settings_path = Some(settings_file.clone());

        let f12 = [press(egui::Key::F12, Some(egui::Key::F12))];
        let enter = [press(egui::Key::Enter, Some(egui::Key::Enter))];
        let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];

        app.process_early_input(&f12, ms(0), &ctx);
        {
            let dialog = app.settings_modal.as_mut().expect("dialog open");
            dialog.start_text = "120".into();
            dialog.interval_text = "30".into();
            dialog.zoom_text = "10".into();
            dialog.invert_pan = true;
        }
        let early = app.process_early_input(&enter, ms(1), &ctx);
        assert!(early.blocking);
        assert!(early.apply_settings);
        assert!(app.try_apply_scroll_settings(ms(1)));
        assert!(app.settings_modal.is_none());
        let saved = ViewerSettings {
            timing: ScrollTiming {
                start_ms: 120,
                interval_ms: 30,
            },
            zoom_step_percent: 10,
            invert_pan: true,
            density: DensityMetrics::default(),
        };
        assert_eq!(app.viewer_settings, saved);
        assert_eq!(app.gestures.timing(), saved.timing);
        assert_eq!(settings::load_from(&settings_file), saved);

        // A fresh dialog after restart reads back the saved values.
        let reopened = ScrollSettingsDialog::new(settings::load_from(&settings_file));
        assert_eq!(reopened.start_text, "120");
        assert_eq!(reopened.interval_text, "30");
        assert_eq!(reopened.zoom_text, "10");
        assert!(reopened.invert_pan);

        // Draft changes and "По умолчанию" do not apply or save until Apply;
        // Esc discards them without writing the config.
        app.process_early_input(&f12, ms(2), &ctx);
        {
            let dialog = app.settings_modal.as_mut().expect("dialog reopens");
            assert_eq!(dialog.start_text, "120");
            assert_eq!(dialog.interval_text, "30");
            assert_eq!(dialog.zoom_text, "10");
            assert!(dialog.invert_pan);
            dialog.start_text = "5".into();
            dialog.interval_text = "7".into();
            dialog.zoom_text = "3".into();
            dialog.invert_pan = false;
            assert_eq!(
                dialog.parsed(),
                Ok(ViewerSettings {
                    timing: ScrollTiming {
                        start_ms: 5,
                        interval_ms: 7,
                    },
                    zoom_step_percent: 3,
                    invert_pan: false,
                    density: DensityMetrics::default(),
                })
            );
            dialog.reset_defaults();
            assert_eq!(dialog.parsed(), Ok(ViewerSettings::default()));
        }
        app.process_early_input(&esc, ms(3), &ctx);
        assert!(app.settings_modal.is_none());
        assert_eq!(app.viewer_settings, saved);
        assert_eq!(app.gestures.timing(), saved.timing);
        assert_eq!(settings::load_from(&settings_file), saved);

        // Invalid input is not saved, and the dialog stays open with an error.
        app.process_early_input(&f12, ms(4), &ctx);
        {
            let dialog = app.settings_modal.as_mut().expect("dialog reopens");
            dialog.start_text = "601".into();
            dialog.interval_text = "30".into();
            dialog.last_start = 0;
        }
        let early = app.process_early_input(&enter, ms(5), &ctx);
        assert!(early.blocking);
        assert!(early.apply_settings);
        assert!(!app.try_apply_scroll_settings(ms(5)));
        assert!(app.settings_modal.is_some());
        assert_eq!(
            app.settings_modal.as_ref().unwrap().error,
            Some(SETTINGS_VALIDATION_ERROR)
        );
        assert_eq!(app.viewer_settings, saved);
        assert_eq!(app.gestures.timing(), saved.timing);
        assert_eq!(settings::load_from(&settings_file), saved);

        // Invalid zoom step is rejected the same way.
        {
            let dialog = app.settings_modal.as_mut().expect("dialog reopens");
            dialog.start_text = "120".into();
            dialog.interval_text = "30".into();
            dialog.zoom_text = "11".into();
        }
        assert!(!app.try_apply_scroll_settings(ms(6)));
        assert_eq!(
            app.settings_modal.as_ref().unwrap().error,
            Some(SETTINGS_VALIDATION_ERROR)
        );
        assert_eq!(settings::load_from(&settings_file), saved);
        app.process_early_input(&esc, ms(6), &ctx);

        // Reset to defaults applies 0/15, 2% and no inversion; Shift is 8 ms.
        app.process_early_input(&f12, ms(7), &ctx);
        {
            let dialog = app.settings_modal.as_mut().expect("dialog reopens");
            dialog.reset_defaults();
        }
        let early = app.process_early_input(&enter, ms(8), &ctx);
        assert!(early.apply_settings);
        assert!(app.try_apply_scroll_settings(ms(8)));
        assert!(app.settings_modal.is_none());
        assert_eq!(app.viewer_settings, ViewerSettings::default());
        assert_eq!(app.gestures.timing(), ScrollTiming::default());
        assert_eq!(
            app.gestures.timing().effective(true).interval,
            Duration::from_millis(8)
        );
        assert_eq!(
            settings::load_from(&settings_file),
            ViewerSettings::default()
        );

        // A write failure is shown without a path and does not apply or close.
        let blocker = dir.path().join("blocker");
        std::fs::write(&blocker, b"x").expect("write blocker");
        app.settings_path = Some(blocker.join("scroll.conf"));
        app.process_early_input(&f12, ms(9), &ctx);
        {
            let dialog = app.settings_modal.as_mut().expect("dialog reopens");
            dialog.start_text = "120".into();
            dialog.interval_text = "30".into();
            dialog.zoom_text = "5".into();
            dialog.invert_pan = true;
        }
        let early = app.process_early_input(&enter, ms(10), &ctx);
        assert!(early.blocking);
        assert!(early.apply_settings);
        assert!(!app.try_apply_scroll_settings(ms(10)));
        assert!(app.settings_modal.is_some());
        let error = app
            .settings_modal
            .as_ref()
            .unwrap()
            .error
            .expect("save error visible");
        assert_eq!(error, SETTINGS_SAVE_ERROR);
        assert!(!error.contains('/'));
        assert_eq!(app.viewer_settings, ViewerSettings::default());
        assert_eq!(app.gestures.timing(), ScrollTiming::default());
        assert_eq!(
            settings::load_from(&settings_file),
            ViewerSettings::default()
        );
    }

    #[test]
    fn zoom_percent_setting_changes_keyboard_gestures_only() {
        let mut app = directory_app(8);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        let slice_before = requested_position(&app).slice;

        for percent in [1u32, 2, 10] {
            let base = 1.0 - f64::from(percent) / 100.0;
            app.viewer_settings.zoom_step_percent = percent;
            app.camera.reset_fit(300.0, 400.0);
            let center_before = app.camera.center();

            // Z+J, Z+K, Z+ArrowDown and Z+ArrowUp all use the configured base.
            let events = parsed_viewer_events(&[
                press(egui::Key::Z, Some(egui::Key::Z)),
                press(egui::Key::J, Some(egui::Key::J)),
            ]);
            app.process_viewer_events(&events, ms(0));
            assert!(close(app.camera.zoom(), 1.0 / base), "{percent}% Z+J");
            assert!(close(app.camera.center()[0], center_before[0]));
            assert!(close(app.camera.center()[1], center_before[1]));
            let events = parsed_viewer_events(&[
                key_event(
                    egui::Key::J,
                    Some(egui::Key::J),
                    false,
                    egui::Modifiers::NONE,
                ),
                key_event(
                    egui::Key::Z,
                    Some(egui::Key::Z),
                    false,
                    egui::Modifiers::NONE,
                ),
                press(egui::Key::Z, Some(egui::Key::Z)),
                press(egui::Key::K, Some(egui::Key::K)),
            ]);
            app.process_viewer_events(&events, ms(1));
            assert!(close(app.camera.zoom(), 1.0), "{percent}% Z+K back");
            let events = parsed_viewer_events(&[
                key_event(
                    egui::Key::K,
                    Some(egui::Key::K),
                    false,
                    egui::Modifiers::NONE,
                ),
                key_event(
                    egui::Key::Z,
                    Some(egui::Key::Z),
                    false,
                    egui::Modifiers::NONE,
                ),
                press(egui::Key::Z, Some(egui::Key::Z)),
                press(egui::Key::ArrowDown, Some(egui::Key::ArrowDown)),
            ]);
            app.process_viewer_events(&events, ms(2));
            assert!(
                close(app.camera.zoom(), 1.0 / base),
                "{percent}% Z+ArrowDown"
            );
            let events = parsed_viewer_events(&[
                key_event(
                    egui::Key::ArrowDown,
                    Some(egui::Key::ArrowDown),
                    false,
                    egui::Modifiers::NONE,
                ),
                key_event(
                    egui::Key::Z,
                    Some(egui::Key::Z),
                    false,
                    egui::Modifiers::NONE,
                ),
                press(egui::Key::Z, Some(egui::Key::Z)),
                press(egui::Key::ArrowUp, Some(egui::Key::ArrowUp)),
            ]);
            app.process_viewer_events(&events, ms(3));
            assert!(close(app.camera.zoom(), 1.0), "{percent}% Z+ArrowUp back");
            let events = parsed_viewer_events(&[
                key_event(
                    egui::Key::ArrowUp,
                    Some(egui::Key::ArrowUp),
                    false,
                    egui::Modifiers::NONE,
                ),
                key_event(
                    egui::Key::Z,
                    Some(egui::Key::Z),
                    false,
                    egui::Modifiers::NONE,
                ),
            ]);
            app.process_viewer_events(&events, ms(4));

            // Plain +/- use the same base.
            app.camera.reset_fit(300.0, 400.0);
            let events = parsed_viewer_events(&[press(egui::Key::Equals, Some(egui::Key::Equals))]);
            app.process_viewer_events(&events, ms(5));
            assert!(close(app.camera.zoom(), 1.0 / base), "{percent}% +");
            let events = parsed_viewer_events(&[
                key_event(
                    egui::Key::Equals,
                    Some(egui::Key::Equals),
                    false,
                    egui::Modifiers::NONE,
                ),
                press(egui::Key::Minus, Some(egui::Key::Minus)),
            ]);
            app.process_viewer_events(&events, ms(6));
            assert!(close(app.camera.zoom(), 1.0), "{percent}% - back");
            let events = parsed_viewer_events(&[key_event(
                egui::Key::Minus,
                Some(egui::Key::Minus),
                false,
                egui::Modifiers::NONE,
            )]);
            app.process_viewer_events(&events, ms(7));

            // Several individual steps match one coalesced step.
            app.camera.reset_fit(300.0, 400.0);
            for _ in 0..5 {
                assert!(app.zoom_camera(1, 1));
            }
            let single = app.camera;
            app.camera.reset_fit(300.0, 400.0);
            let events = parsed_viewer_events(&[
                press(egui::Key::Z, Some(egui::Key::Z)),
                press(egui::Key::J, Some(egui::Key::J)),
            ]);
            app.process_viewer_events(&events, ms(8));
            let events = parsed_viewer_events(&[
                key_event(
                    egui::Key::J,
                    Some(egui::Key::J),
                    false,
                    egui::Modifiers::NONE,
                ),
                key_event(
                    egui::Key::Z,
                    Some(egui::Key::Z),
                    false,
                    egui::Modifiers::NONE,
                ),
            ]);
            app.process_viewer_events(&events, ms(9));
            app.camera.reset_fit(300.0, 400.0);
            assert!(app.apply_camera_action(GestureAction::Zoom(1), 5));
            assert!(close(single.zoom(), app.camera.zoom()));
            assert!(close(single.center()[0], app.camera.center()[0]));
            assert!(close(single.center()[1], app.camera.center()[1]));

            // A accelerates repeats without changing the per-step factor:
            // A + hold + -> steps at 0 and 8 ms, each the configured base.
            app.camera.reset_fit(300.0, 400.0);
            let events = parsed_viewer_events(&[
                press(egui::Key::A, Some(egui::Key::A)),
                key_event(
                    egui::Key::Equals,
                    Some(egui::Key::Equals),
                    true,
                    egui::Modifiers::NONE,
                ),
            ]);
            app.process_viewer_events(&events, ms(10));
            assert!(close(app.camera.zoom(), 1.0 / base));
            assert_eq!(app.auto_scroll_step(ms(17)), Some(ms(1)));
            assert!(close(app.camera.zoom(), 1.0 / base));
            assert!(app.auto_scroll_step(ms(18)).is_some());
            assert!(close(app.camera.zoom(), (1.0 / base).powi(2)));
            let events = parsed_viewer_events(&[
                key_event(
                    egui::Key::Equals,
                    Some(egui::Key::Equals),
                    false,
                    egui::Modifiers::NONE,
                ),
                key_event(
                    egui::Key::A,
                    Some(egui::Key::A),
                    false,
                    egui::Modifiers::NONE,
                ),
            ]);
            app.process_viewer_events(&events, ms(19));
            assert_eq!(requested_position(&app).slice, slice_before);

            // Right-button drag remains the fixed 0.9 per 100 points even
            // with 1% or 10% keyboard step and inversion enabled.
            app.viewer_settings.invert_pan = true;
            let area_min = app.view_geometry.unwrap().area.min;
            let centre = egui::pos2(area_min.x + 400.0, area_min.y + 300.0);
            let start_camera = Camera::fit(300.0, 400.0);
            app.camera = start_camera;
            app.process_pointer_events(
                &[pointer_button(centre, egui::PointerButton::Secondary, true)],
                ms(20),
            );
            app.process_pointer_events(
                &[pointer_moved(egui::pos2(centre.x, centre.y - 100.0))],
                ms(21),
            );
            assert!(close(app.camera.zoom(), 1.0 / 0.9), "{percent}% drag in");
            app.process_pointer_events(
                &[pointer_moved(egui::pos2(centre.x, centre.y + 100.0))],
                ms(22),
            );
            assert!(close(app.camera.zoom(), 0.9), "{percent}% drag out");
            app.process_pointer_events(
                &[pointer_button(
                    centre,
                    egui::PointerButton::Secondary,
                    false,
                )],
                ms(23),
            );
            app.process_viewer_events(
                &parsed_viewer_events(&[egui::Event::WindowFocused(false)]),
                ms(24),
            );
            app.viewer_settings.invert_pan = false;
        }
        assert_eq!(requested_position(&app).slice, slice_before);
        assert!(app.scroll_trace.flush().is_empty());
    }

    #[test]
    fn inverted_pan_flips_keyboard_directions_only() {
        let mut app = directory_app(8);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        let slice_before = requested_position(&app).slice;
        let cases = [
            (egui::Key::H, ViewerKey::H, (-24.0, 0.0)),
            (egui::Key::J, ViewerKey::J, (0.0, 24.0)),
            (egui::Key::K, ViewerKey::K, (0.0, -24.0)),
            (egui::Key::L, ViewerKey::L, (24.0, 0.0)),
        ];
        for invert in [false, true] {
            app.viewer_settings.invert_pan = invert;
            for (key, viewer_key, (dx, dy)) in cases {
                app.camera.reset_fit(300.0, 400.0);
                let before = app.camera.screen_rect(800.0, 600.0, 300.0, 400.0).unwrap();
                let expected = if invert { (-dx, -dy) } else { (dx, dy) };
                let events = parsed_viewer_events(&[
                    key_event(key, Some(key), true, egui::Modifiers::CTRL),
                    key_event(key, Some(key), false, egui::Modifiers::CTRL),
                ]);
                let (changed, owner) = app.process_viewer_events(&events, ms(0));
                assert!(!changed);
                assert!(owner.is_none());
                assert_eq!(app.gestures.active_key(), None);
                // The helper identifies the same expected direction.
                let _ = viewer_key;
                let after = app.camera.screen_rect(800.0, 600.0, 300.0, 400.0).unwrap();
                assert!(
                    close(after.min[0], before.min[0] + expected.0)
                        && close(after.min[1], before.min[1] + expected.1),
                    "{invert} {viewer_key:?}: {:?} -> {:?}",
                    before,
                    after
                );
            }
        }

        // Middle-button dragging still moves the image with the pointer when
        // keyboard panning is inverted.
        app.viewer_settings.invert_pan = true;
        app.camera.reset_fit(300.0, 400.0);
        let area_min = app.view_geometry.unwrap().area.min;
        let centre = egui::pos2(area_min.x + 400.0, area_min.y + 300.0);
        let before = app.camera.screen_rect(800.0, 600.0, 300.0, 400.0).unwrap();
        app.process_pointer_events(
            &[pointer_button(centre, egui::PointerButton::Middle, true)],
            ms(10),
        );
        app.process_pointer_events(
            &[pointer_moved(egui::pos2(centre.x + 24.0, centre.y + 24.0))],
            ms(11),
        );
        let after = app.camera.screen_rect(800.0, 600.0, 300.0, 400.0).unwrap();
        assert!(close(after.min[0], before.min[0] + 24.0));
        assert!(close(after.min[1], before.min[1] + 24.0));
        app.process_pointer_events(
            &[pointer_button(centre, egui::PointerButton::Middle, false)],
            ms(12),
        );
        assert_eq!(requested_position(&app).slice, slice_before);
        assert!(app.scroll_trace.flush().is_empty());
    }

    #[test]
    fn applying_settings_preserves_camera_and_writes_only_on_apply() {
        let ctx = egui::Context::default();
        let dir = TestDir::new("settings-camera");
        let settings_file = dir.path().join("scroll.conf");
        let mut app = directory_app(8);
        app.state = ViewState::Picker;
        app.settings_path = Some(settings_file.clone());
        app.state = ViewState::Synthetic(LoadedView {
            frame: FrameState::new(),
            texture: ctx.load_texture(
                "settings-camera-test",
                gray_image(&FrameState::new()),
                egui::TextureOptions::LINEAR,
            ),
        });
        app.camera.reset_fit(
            FrameState::new().image().display_width(),
            FrameState::new().image().display_height(),
        );
        app.camera_key = Some(CameraKey::Synthetic);
        app.view_geometry = Some(ViewGeometry {
            area: egui::Rect::from_min_size(egui::pos2(0.0, 40.0), egui::vec2(800.0, 600.0)),
            image_width: FrameState::new().image().display_width(),
            image_height: FrameState::new().image().display_height(),
        });
        assert!(app.zoom_camera(1, 4));
        assert!(app.pan_camera(1, 1, 2));
        let camera_before = app.camera;

        let f12 = [press(egui::Key::F12, Some(egui::Key::F12))];
        let enter = [press(egui::Key::Enter, Some(egui::Key::Enter))];
        app.process_early_input(&f12, ms(0), &ctx);
        {
            let dialog = app.settings_modal.as_mut().expect("dialog opens");
            dialog.start_text = "120".into();
            dialog.interval_text = "30".into();
            dialog.zoom_text = "1".into();
            dialog.invert_pan = true;
        }
        // Draft edits alone do not write the config file.
        assert!(!settings_file.exists());
        let early = app.process_early_input(&enter, ms(1), &ctx);
        assert!(early.apply_settings);
        assert!(app.try_apply_scroll_settings(ms(1)));
        assert!(app.settings_modal.is_none());
        assert_eq!(app.camera, camera_before, "apply keeps the image position");
        assert_eq!(app.viewer_settings.zoom_step_percent, 1);
        assert!(app.viewer_settings.invert_pan);
        assert_eq!(app.gestures.timing().start_ms, 120);
        assert_eq!(app.gestures.timing().interval_ms, 30);
        assert_eq!(
            settings::load_from(&settings_file),
            app.viewer_settings,
            "explicit apply writes the whole v2 config"
        );

        // The next gesture uses the newly applied 1% step and inverted pan.
        let events = parsed_viewer_events(&[
            press(egui::Key::Z, Some(egui::Key::Z)),
            press(egui::Key::J, Some(egui::Key::J)),
        ]);
        app.process_viewer_events(&events, ms(2));
        assert!(close(app.camera.zoom(), camera_before.zoom() / 0.99));
        let events = parsed_viewer_events(&[
            key_event(
                egui::Key::J,
                Some(egui::Key::J),
                false,
                egui::Modifiers::NONE,
            ),
            key_event(
                egui::Key::Z,
                Some(egui::Key::Z),
                false,
                egui::Modifiers::NONE,
            ),
            key_event(
                egui::Key::H,
                Some(egui::Key::H),
                true,
                egui::Modifiers::CTRL,
            ),
            key_event(
                egui::Key::H,
                Some(egui::Key::H),
                false,
                egui::Modifiers::CTRL,
            ),
        ]);
        app.process_viewer_events(&events, ms(3));
        let after_pan = app.camera;
        assert_ne!(after_pan.center(), camera_before.center());
    }

    #[test]
    fn settings_modal_renders_in_small_window() {
        let ctx = egui::Context::default();
        let mut dialog = ScrollSettingsDialog::new(ViewerSettings::default());
        let input = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(320.0, 260.0),
            )),
            ..Default::default()
        };
        // First frame builds fonts/layout, second frame uses the layout.
        for _ in 0..2 {
            let mut output = ctx.run_ui(input(), |ui| {
                let action = draw_scroll_settings_modal(ui.ctx(), &mut dialog);
                assert_eq!(action, SettingsModalAction::None);
            });
            output.textures_delta.clear();
        }
        // The window fits inside the minimum window client area.
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 260.0));
        assert!(screen.width() >= 260.0);
        assert!(scroll_settings_modal_width(screen) <= screen.width());
        assert!(scroll_settings_modal_body_height(screen) > 0.0);
    }

    #[test]
    fn help_opens_in_allowed_states_and_not_while_loading() {
        let ctx = egui::Context::default();
        let f1 = [press(egui::Key::F1, Some(egui::Key::F1))];
        let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];

        // Picker: F1 opens, Esc closes only help, system repeat is ignored.
        let mut app = directory_app(2);
        app.state = ViewState::Picker;
        let repeat_f1 = [repeat_key_event(egui::Key::F1, Some(egui::Key::F1))];
        let early = app.process_early_input(&repeat_f1, ms(0), &ctx);
        assert!(!early.blocking);
        assert!(app.help_modal.is_none());
        let early = app.process_early_input(&f1, ms(1), &ctx);
        assert!(early.blocking);
        assert!(app.help_modal.is_some());
        let early = app.process_early_input(&repeat_f1, ms(2), &ctx);
        assert!(early.blocking);
        assert!(app.help_modal.is_some());
        let early = app.process_early_input(&esc, ms(3), &ctx);
        assert!(early.blocking);
        assert!(!early.close_window);
        assert!(app.help_modal.is_none());

        // Loading / first-frame import does not open help.
        app.state = ViewState::Loading;
        let early = app.process_early_input(&f1, ms(4), &ctx);
        assert!(!early.blocking);
        assert!(app.help_modal.is_none());

        // Error screen opens help.
        app.state = ViewState::Error {
            message: LoadError::Io.message(),
            skipped: None,
        };
        assert!(app.can_open_help());
        let early = app.process_early_input(&f1, ms(5), &ctx);
        assert!(early.blocking);
        assert!(app.help_modal.is_some());
        app.process_early_input(&f1, ms(6), &ctx);
        assert!(app.help_modal.is_none());

        // Synthetic and single-file views open help.
        let frame = FrameState::new();
        let texture = ctx.load_texture(
            "help-synthetic-test",
            gray_image(&frame),
            egui::TextureOptions::LINEAR,
        );
        app.state = ViewState::Synthetic(LoadedView { frame, texture });
        app.process_early_input(&f1, ms(7), &ctx);
        assert!(app.help_modal.is_some());
        app.process_early_input(&esc, ms(8), &ctx);
        assert!(app.help_modal.is_none());

        let image = kddv_native::frame::Image::new(40, 30, [1.0, 1.0], vec![0.0; 1200]).unwrap();
        app.apply_loaded_target(&ctx, LoadedTarget::File(Ok(image)));
        assert!(matches!(app.state, ViewState::Image(_)));
        app.process_early_input(&f1, ms(9), &ctx);
        assert!(app.help_modal.is_some());
        app.process_early_input(&esc, ms(10), &ctx);
        assert!(app.help_modal.is_none());

        // Directory view with a shown frame opens help; a pending directory
        // (first slice still importing) does not, while a first-slice decode
        // error screen does.
        let mut pending = directory_app(2);
        assert!(!pending.can_open_help());
        let early = pending.process_early_input(&f1, ms(11), &ctx);
        assert!(!early.blocking);
        assert!(pending.help_modal.is_none());

        let mut failed = directory_app(2);
        let request = match &mut failed.state {
            ViewState::Directory(directory) => directory.session.sync().expect("initial request"),
            _ => panic!("not in directory"),
        };
        let outcome = match &mut failed.state {
            ViewState::Directory(directory) => directory.session.handle_response(
                DecodeResponse {
                    generation: request.generation,
                    id: request.id,
                    result: Err(LoadError::Corrupt),
                },
                8192,
            ),
            _ => panic!("not in directory"),
        };
        assert!(matches!(outcome, ResponseOutcome::Failed { .. }));
        assert!(failed.can_open_help());
        let early = failed.process_early_input(&f1, ms(12), &ctx);
        assert!(early.blocking);
        assert!(failed.help_modal.is_some());

        install_viewer_geometry(&mut app, 300.0, 400.0);
        if let ViewState::Directory(directory) = &mut app.state {
            directory.shown = Some(LoadedView {
                frame: FrameState::new(),
                texture: ctx.load_texture(
                    "help-directory-test",
                    gray_image(&FrameState::new()),
                    egui::TextureOptions::LINEAR,
                ),
            });
        }
        assert!(app.can_open_help());
        app.process_early_input(&f1, ms(12), &ctx);
        assert!(app.help_modal.is_some());
    }

    #[test]
    fn help_and_settings_modals_never_stack_and_esc_closes_only_the_modal() {
        let ctx = egui::Context::default();
        let mut app = directory_app(4);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        let f1 = [press(egui::Key::F1, Some(egui::Key::F1))];
        let f12 = [press(egui::Key::F12, Some(egui::Key::F12))];
        let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];

        let early = app.process_early_input(&f12, ms(0), &ctx);
        assert!(early.blocking);
        assert!(app.settings_modal.is_some());
        assert!(app.help_modal.is_none());

        // F1 is swallowed by the open settings modal and does not stack.
        let early = app.process_early_input(&f1, ms(1), &ctx);
        assert!(early.blocking);
        assert!(app.settings_modal.is_some());
        assert!(app.help_modal.is_none());

        let early = app.process_early_input(&esc, ms(2), &ctx);
        assert!(early.blocking);
        assert!(!early.close_window);
        assert!(app.settings_modal.is_none());
        assert!(app.help_modal.is_none());

        let early = app.process_early_input(&f1, ms(3), &ctx);
        assert!(early.blocking);
        assert!(app.help_modal.is_some());
        assert!(app.settings_modal.is_none());

        // F12 is swallowed by the open help modal and does not stack.
        let early = app.process_early_input(&f12, ms(4), &ctx);
        assert!(early.blocking);
        assert!(app.help_modal.is_some());
        assert!(app.settings_modal.is_none());

        let early = app.process_early_input(&esc, ms(5), &ctx);
        assert!(early.blocking);
        assert!(!early.close_window);
        assert!(app.help_modal.is_none());
        assert!(app.settings_modal.is_none());

        // With no modal, Esc returns to the normal close-window path.
        let early = app.process_early_input(&esc, ms(6), &ctx);
        assert!(early.blocking);
        assert!(early.close_window);
    }

    #[test]
    fn help_modal_blocks_input_stops_gestures_and_finishes_trace() {
        let ctx = egui::Context::default();
        let mut app = directory_app(16);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        let area_min = app.view_geometry.unwrap().area.min;
        let centre = egui::pos2(area_min.x + 400.0, area_min.y + 300.0);

        let early =
            app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(0), &ctx);
        assert!(!early.blocking);
        assert_eq!(requested_position(&app).slice, 1);
        assert!(app.gestures.is_active());
        let outstanding = match &app.state {
            ViewState::Directory(directory) => {
                directory.session.outstanding_id().expect("initial request")
            }
            _ => panic!("not in directory"),
        };
        app.process_pointer_events(
            &[pointer_button(centre, egui::PointerButton::Secondary, true)],
            ms(1),
        );
        assert!(app.pointer_gesture.is_some());

        // Opening help stops the hold and pointer capture like F12, while the
        // in-flight request can finish in diagnostics.
        let f1 = [press(egui::Key::F1, Some(egui::Key::F1))];
        let early = app.process_early_input(&f1, ms(2), &ctx);
        assert!(early.blocking);
        assert!(app.help_modal.is_some());
        assert!(!app.gestures.is_active());
        assert!(app.pointer_gesture.is_none());
        assert!(app.scroll_trace.flush().is_empty());

        let preset_before = app.window_slot;
        let slice_before = requested_position(&app).slice;
        let camera_before = app.camera;
        let blocked_events = [
            press(egui::Key::J, Some(egui::Key::J)),
            press(egui::Key::K, Some(egui::Key::K)),
            press(egui::Key::ArrowDown, Some(egui::Key::ArrowDown)),
            press(egui::Key::Num1, Some(egui::Key::Num1)),
            press(egui::Key::Num2, Some(egui::Key::Num2)),
            press(egui::Key::Space, Some(egui::Key::Space)),
            press(egui::Key::Enter, Some(egui::Key::Enter)),
            press(egui::Key::F5, Some(egui::Key::F5)),
            wheel(-1.0, egui::Modifiers::NONE),
            pointer_button(centre, egui::PointerButton::Secondary, true),
            pointer_moved(egui::pos2(centre.x, centre.y - 100.0)),
        ];
        let early = app.process_early_input(&blocked_events, ms(3), &ctx);
        assert!(early.blocking);
        assert!(!early.close_window);
        assert!(matches!(app.state, ViewState::Directory(_)));
        assert_eq!(requested_position(&app).slice, slice_before);
        assert_eq!(app.window_slot, preset_before);
        assert_eq!(app.camera, camera_before);
        assert!(app.pointer_gesture.is_none());
        assert!(!app.gestures.is_active());
        assert!(app.help_modal.is_some());

        // Esc closes only help; old holds are not resumed after closing.
        let early = app.process_early_input(
            &[press(egui::Key::Escape, Some(egui::Key::Escape))],
            ms(4),
            &ctx,
        );
        assert!(early.blocking);
        assert!(!early.close_window);
        assert!(app.help_modal.is_none());
        assert!(app.pointer_gesture.is_none());
        assert!(!app.gestures.is_active());
        assert!(app.auto_scroll_step(ms(120)).is_none());
        assert_eq!(requested_position(&app).slice, slice_before);

        app.scroll_trace.response(outstanding, true, ms(30));
        let summaries = app.scroll_trace.flush();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].steps, 1);
        assert_eq!(summaries[0].prepared_images, 1);

        // A fresh press after closing works normally.
        let early =
            app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(40), &ctx);
        assert!(!early.blocking);
        assert_eq!(requested_position(&app).slice, slice_before + 1);
        assert!(app.gestures.is_active());
    }

    #[test]
    fn help_modal_focuses_search_types_and_releases_focus_on_close() {
        let ctx = egui::Context::default();
        let mut app = directory_app(8);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 720.0));
        let f1 = [press(egui::Key::F1, Some(egui::Key::F1))];
        app.process_early_input(&f1, ms(0), &ctx);
        assert!(app.help_modal.is_some());

        let draw = |events: Vec<egui::Event>, app: &mut KddvApp| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let action = match app.help_modal.as_mut() {
                        Some(dialog) => draw_help_modal(ui.ctx(), dialog),
                        None => HelpModalAction::None,
                    };
                    assert_eq!(action, HelpModalAction::None);
                },
            );
            output.textures_delta.clear();
        };
        // First frame requests focus for the search field.
        draw(Vec::new(), &mut app);
        assert!(ctx.memory(|memory| memory.has_focus(help_search_id())));

        // Keys that normally navigate or set W/C are swallowed by help.
        let slice_before = requested_position(&app).slice;
        let preset_before = app.window_slot;
        let keys = [
            press(egui::Key::J, Some(egui::Key::J)),
            press(egui::Key::K, Some(egui::Key::K)),
            press(egui::Key::Num1, Some(egui::Key::Num1)),
            press(egui::Key::Num2, Some(egui::Key::Num2)),
            press(egui::Key::Space, Some(egui::Key::Space)),
            press(egui::Key::Enter, Some(egui::Key::Enter)),
        ];
        let early = app.process_early_input(&keys, ms(1), &ctx);
        assert!(early.blocking);
        assert_eq!(requested_position(&app).slice, slice_before);
        assert_eq!(app.window_slot, preset_before);

        // Text typed goes into the search field, not the viewer.
        let text = vec![egui::Event::Text("jk12".into())];
        assert!(app.process_early_input(&text, ms(2), &ctx).blocking);
        draw(text, &mut app);
        assert_eq!(app.help_modal.as_ref().unwrap().query, "jk12");
        assert!(help::filter("jk12").is_empty());
        assert_eq!(requested_position(&app).slice, slice_before);
        assert_eq!(app.window_slot, preset_before);

        // Clearing via Backspace returns the full list.
        for step in 0..4 {
            let backspace = vec![egui::Event::Key {
                key: egui::Key::Backspace,
                physical_key: Some(egui::Key::Backspace),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }];
            assert!(
                app.process_early_input(&backspace, ms(3 + step), &ctx)
                    .blocking
            );
            draw(backspace, &mut app);
        }
        assert_eq!(app.help_modal.as_ref().unwrap().query, "");
        assert_eq!(help::filter("").len(), help::HELP_ENTRIES.len());

        // Closing releases focus, resets the draft and lets navigation resume.
        let early = app.process_early_input(
            &[press(egui::Key::Escape, Some(egui::Key::Escape))],
            ms(10),
            &ctx,
        );
        assert!(early.blocking);
        assert!(!early.close_window);
        assert!(app.help_modal.is_none());
        assert!(!ctx.memory(|memory| memory.has_focus(help_search_id())));
        let early =
            app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(11), &ctx);
        assert!(!early.blocking);
        assert_eq!(requested_position(&app).slice, slice_before + 1);

        // Reopening starts with an empty query and focus requested again.
        app.process_early_input(&f1, ms(12), &ctx);
        let dialog = app.help_modal.as_ref().expect("help reopens");
        assert_eq!(dialog.query, "");
        assert!(dialog.focus_search);
    }

    #[test]
    fn help_modal_blocks_picker_navigation_and_search_types_over_picker() {
        let ctx = egui::Context::default();
        let dir = TestDir::new("help-picker");
        let one = dir.path().join("one.dcm");
        let two = dir.path().join("two.dcm");
        std::fs::write(&one, b"not a dicom, only a listing entry").expect("write one");
        std::fs::write(&two, b"not a dicom, only a listing entry").expect("write two");
        let mut app = directory_app(2);
        app.state = ViewState::Picker;
        app.picker = PickerModel::new(dir.path().clone());
        let id = app.picker.request(dir.path().clone());
        assert!(app.picker.apply_result(
            id,
            Ok(vec![
                kddv_native::picker::Entry {
                    name: "one.dcm".into(),
                    path: one,
                    kind: kddv_native::picker::EntryKind::File,
                },
                kddv_native::picker::Entry {
                    name: "two.dcm".into(),
                    path: two,
                    kind: kddv_native::picker::EntryKind::File,
                },
            ])
        ));
        app.picker.select(0);
        assert_eq!(app.picker.selected(), Some(0));

        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 480.0));
        app.process_early_input(&[press(egui::Key::F1, Some(egui::Key::F1))], ms(0), &ctx);
        assert!(app.help_modal.is_some());
        let draw = |events: Vec<egui::Event>, app: &mut KddvApp| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let action = match app.help_modal.as_mut() {
                        Some(dialog) => draw_help_modal(ui.ctx(), dialog),
                        None => HelpModalAction::None,
                    };
                    assert_eq!(action, HelpModalAction::None);
                },
            );
            output.textures_delta.clear();
        };
        draw(Vec::new(), &mut app);
        assert!(ctx.memory(|memory| memory.has_focus(help_search_id())));

        let path_before = app.picker.current_path().to_path_buf();
        let blocked = [
            press(egui::Key::J, Some(egui::Key::J)),
            press(egui::Key::K, Some(egui::Key::K)),
            press(egui::Key::Num1, Some(egui::Key::Num1)),
            press(egui::Key::Num2, Some(egui::Key::Num2)),
            press(egui::Key::Enter, Some(egui::Key::Enter)),
        ];
        let early = app.process_early_input(&blocked, ms(1), &ctx);
        assert!(early.blocking);
        assert!(matches!(app.state, ViewState::Picker));
        assert_eq!(app.picker.selected(), Some(0));
        assert_eq!(app.picker.current_path(), path_before.as_path());

        let text = vec![egui::Event::Text("jk12".into())];
        assert!(app.process_early_input(&text, ms(2), &ctx).blocking);
        draw(text, &mut app);
        assert_eq!(app.help_modal.as_ref().unwrap().query, "jk12");
        assert_eq!(app.picker.selected(), Some(0));
        assert_eq!(app.picker.current_path(), path_before.as_path());

        app.process_early_input(
            &[press(egui::Key::Escape, Some(egui::Key::Escape))],
            ms(3),
            &ctx,
        );
        assert!(app.help_modal.is_none());
        assert!(matches!(app.state, ViewState::Picker));
        let early =
            app.process_early_input(&[press(egui::Key::J, Some(egui::Key::J))], ms(4), &ctx);
        assert!(!early.blocking);
        assert_eq!(app.picker.selected(), Some(1));
    }

    #[test]
    fn help_table_uses_available_glyphs() {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let font = egui::TextStyle::Body.resolve(ui.style());
            ui.fonts_mut(|fonts| {
                for entry in help::HELP_ENTRIES {
                    for text in [entry.section, entry.action, entry.keys] {
                        for c in text.chars() {
                            assert!(fonts.has_glyph(&font, c), "Missing glyph {c} in {text}");
                        }
                    }
                }
            });
        });
        output.textures_delta.clear();
    }

    #[test]
    fn help_modal_renders_in_small_window_and_high_dpi() {
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(1.5);
        let mut dialog = HelpDialog::new();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 260.0));
        let input = || egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        for _ in 0..2 {
            let mut output = ctx.run_ui(input(), |ui| {
                assert_eq!(
                    draw_help_modal(ui.ctx(), &mut dialog),
                    HelpModalAction::None
                );
            });
            output.textures_delta.clear();
        }
        assert!(ctx.memory(|memory| memory.has_focus(help_search_id())));
        assert!(help_modal_width(screen) <= screen.width());
        assert!(help_modal_list_height(screen) > 0.0);
        // An empty result still draws without panicking and shows the message.
        dialog.query = "нет-такого-сочетания".into();
        dialog.scroll_to_top = true;
        let mut output = ctx.run_ui(input(), |ui| {
            assert_eq!(
                draw_help_modal(ui.ctx(), &mut dialog),
                HelpModalAction::None
            );
        });
        output.textures_delta.clear();
        assert!(!dialog.query.is_empty());
    }

    #[test]
    fn zoom_and_pan_key_parsing_uses_physical_positions() {
        assert_eq!(
            parsed_viewer_events(&[key_event(
                egui::Key::A,
                Some(egui::Key::H),
                true,
                egui::Modifiers::CTRL
            )]),
            vec![ViewerEvent::Press {
                key: ViewerKey::H,
                shift: false,
                ctrl: true,
                blocked: false
            }]
        );
        assert_eq!(
            parsed_viewer_events(&[press(egui::Key::A, Some(egui::Key::J))]),
            vec![ViewerEvent::Press {
                key: ViewerKey::J,
                shift: false,
                ctrl: false,
                blocked: false
            }]
        );
        assert_eq!(
            parsed_viewer_events(&[press(egui::Key::A, Some(egui::Key::Z))]),
            vec![ViewerEvent::Press {
                key: ViewerKey::Z,
                shift: false,
                ctrl: false,
                blocked: false
            }]
        );
        assert_eq!(
            parsed_viewer_events(&[press(egui::Key::Plus, Some(egui::Key::Equals))]),
            vec![ViewerEvent::Press {
                key: ViewerKey::ZoomIn,
                shift: false,
                ctrl: false,
                blocked: false
            }]
        );
        assert_eq!(
            parsed_viewer_events(&[press(egui::Key::Minus, Some(egui::Key::Minus))]),
            vec![ViewerEvent::Press {
                key: ViewerKey::ZoomOut,
                shift: false,
                ctrl: false,
                blocked: false
            }]
        );
        // System repeat never starts or resumes a zoom/pan hold.
        assert!(
            parsed_viewer_events(&[repeat_key_event(egui::Key::Z, Some(egui::Key::Z))]).is_empty()
        );
        assert!(
            parsed_viewer_events(&[repeat_key_event(egui::Key::J, Some(egui::Key::J))]).is_empty()
        );
    }

    #[test]
    fn z_and_ctrl_gestures_change_camera_but_never_slices_or_trace() {
        let mut app = directory_app(8);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        let slice_before = requested_position(&app).slice;
        let fit = Camera::fit_scale(800.0, 600.0, 300.0, 400.0).unwrap();
        assert!(close(fit, 1.5));

        // Z + J zooms in immediately around the viewport centre.
        let events = parsed_viewer_events(&[
            press(egui::Key::Z, Some(egui::Key::Z)),
            press(egui::Key::J, Some(egui::Key::J)),
        ]);
        let (changed, owner) = app.process_viewer_events(&events, ms(0));
        assert!(!changed);
        assert!(owner.is_none());
        assert_eq!(requested_position(&app).slice, slice_before);
        assert!(app.gestures.z_held());
        assert_eq!(app.gestures.active_key(), Some(ViewerKey::J));
        assert!(matches!(
            app.gestures.active_action(),
            Some(GestureAction::Zoom(1))
        ));
        assert!(close(app.camera.zoom(), 1.0 / 0.98));
        assert_eq!(app.camera.center(), [150.0, 200.0]);

        // Automatic repeat zooms further, still without touching slices.
        let due = app.auto_scroll_step(ms(15)).expect("repeat scheduled");
        assert!(due > Duration::ZERO);
        assert!(close(app.camera.zoom(), (1.0_f64 / 0.98).powi(2)));
        assert_eq!(requested_position(&app).slice, slice_before);

        // Releasing keys leaves no hold and no slice step.
        let events = parsed_viewer_events(&[
            key_event(
                egui::Key::J,
                Some(egui::Key::J),
                false,
                egui::Modifiers::NONE,
            ),
            key_event(
                egui::Key::Z,
                Some(egui::Key::Z),
                false,
                egui::Modifiers::NONE,
            ),
        ]);
        app.process_viewer_events(&events, ms(20));
        assert!(!app.gestures.is_active());
        assert!(!app.gestures.z_held());
        assert_eq!(requested_position(&app).slice, slice_before);

        // Ctrl + J pans the image down by 24 logical points, not slices.
        let camera_before = app.camera;
        let events = parsed_viewer_events(&[
            key_event(
                egui::Key::J,
                Some(egui::Key::J),
                true,
                egui::Modifiers::CTRL,
            ),
            key_event(
                egui::Key::J,
                Some(egui::Key::J),
                false,
                egui::Modifiers::CTRL,
            ),
        ]);
        let (changed, owner) = app.process_viewer_events(&events, ms(30));
        assert!(!changed);
        assert!(owner.is_none());
        assert_eq!(requested_position(&app).slice, slice_before);
        let scale = fit * camera_before.zoom();
        assert!(close(
            app.camera.center()[1],
            camera_before.center()[1] - 24.0 / scale
        ));
        assert_eq!(app.camera.center()[0], camera_before.center()[0]);

        // Plain +/- zoom without Z and without changing slices.
        let zoom_before = app.camera.zoom();
        let events = parsed_viewer_events(&[press(egui::Key::Equals, Some(egui::Key::Equals))]);
        app.process_viewer_events(&events, ms(40));
        assert!(close(app.camera.zoom(), zoom_before / 0.98));
        let events = parsed_viewer_events(&[key_event(
            egui::Key::Equals,
            Some(egui::Key::Equals),
            false,
            egui::Modifiers::NONE,
        )]);
        app.process_viewer_events(&events, ms(41));
        let events = parsed_viewer_events(&[press(egui::Key::Minus, Some(egui::Key::Minus))]);
        app.process_viewer_events(&events, ms(42));
        assert!(close(app.camera.zoom(), zoom_before));
        assert_eq!(requested_position(&app).slice, slice_before);
        assert!(app.scroll_trace.flush().is_empty());
    }

    #[test]
    fn mode_switch_resets_slice_hold_without_stray_step() {
        let mut app = directory_app(8);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        let events = parsed_viewer_events(&[press(egui::Key::K, Some(egui::Key::K))]);
        app.process_viewer_events(&events, ms(0));
        assert_eq!(requested_position(&app).slice, 1);
        assert!(app.gestures.is_slice_active());

        // Z changes the mode: old slice gesture is cancelled immediately.
        let events = parsed_viewer_events(&[press(egui::Key::Z, Some(egui::Key::Z))]);
        app.process_viewer_events(&events, ms(2));
        assert!(!app.gestures.is_active());
        let events = parsed_viewer_events(&[
            key_event(
                egui::Key::K,
                Some(egui::Key::K),
                false,
                egui::Modifiers::NONE,
            ),
            key_event(
                egui::Key::Z,
                Some(egui::Key::Z),
                false,
                egui::Modifiers::NONE,
            ),
        ]);
        app.process_viewer_events(&events, ms(4));
        assert!(app.auto_scroll_step(ms(100)).is_none());
        assert_eq!(requested_position(&app).slice, 1);

        // Same when Ctrl arrives during a zoom hold.
        let events = parsed_viewer_events(&[
            press(egui::Key::Z, Some(egui::Key::Z)),
            press(egui::Key::J, Some(egui::Key::J)),
        ]);
        app.process_viewer_events(&events, ms(10));
        assert!(app.gestures.is_active());
        let events = parsed_viewer_events(&[egui::Event::ModifiersChanged(egui::Modifiers::CTRL)]);
        app.process_viewer_events(&events, ms(12));
        assert!(!app.gestures.is_active());
        let events = parsed_viewer_events(&[
            key_event(
                egui::Key::J,
                Some(egui::Key::J),
                false,
                egui::Modifiers::CTRL,
            ),
            key_event(
                egui::Key::Z,
                Some(egui::Key::Z),
                false,
                egui::Modifiers::CTRL,
            ),
            egui::Event::ModifiersChanged(egui::Modifiers::NONE),
        ]);
        app.process_viewer_events(&events, ms(14));
        assert!(!app.gestures.is_active());
        assert!(app.auto_scroll_step(ms(200)).is_none());
        assert_eq!(requested_position(&app).slice, 1);
    }

    #[test]
    fn right_drag_zooms_about_start_anchor_and_middle_drag_pans_from_start() {
        let mut app = directory_app(8);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        let area_min = app.view_geometry.unwrap().area.min;
        let centre = egui::pos2(area_min.x + 400.0, area_min.y + 300.0);
        let start_camera = app.camera;
        let slice_before = requested_position(&app).slice;

        app.process_pointer_events(
            &[pointer_button(centre, egui::PointerButton::Secondary, true)],
            ms(0),
        );
        assert!(matches!(
            app.pointer_gesture,
            Some(PointerGesture::Zoom { .. })
        ));
        // Drag 100 points up: one keyboard step, anchor at the centre.
        app.process_pointer_events(
            &[pointer_moved(egui::pos2(centre.x, centre.y - 100.0))],
            ms(1),
        );
        assert!(close(app.camera.zoom(), 1.0 / 0.9));
        assert_eq!(app.camera.center(), start_camera.center());
        assert_eq!(requested_position(&app).slice, slice_before);

        // Dragging back to the start restores the start camera, not a sum.
        app.process_pointer_events(&[pointer_moved(centre)], ms(2));
        assert_eq!(app.camera, start_camera);

        // Downward drag zooms out from the original gesture anchor.
        app.process_pointer_events(
            &[pointer_moved(egui::pos2(centre.x, centre.y + 100.0))],
            ms(3),
        );
        assert!(close(app.camera.zoom(), 0.9));
        assert_eq!(app.camera.center(), start_camera.center());
        app.process_pointer_events(
            &[
                pointer_moved(centre),
                pointer_button(centre, egui::PointerButton::Secondary, false),
            ],
            ms(4),
        );
        assert!(app.pointer_gesture.is_none());
        assert_eq!(requested_position(&app).slice, slice_before);

        // Middle drag moves the image with the cursor by exactly 24 points.
        app.camera.reset_fit(300.0, 400.0);
        let pan_start = app.camera;
        let pan_rect = pan_start.screen_rect(800.0, 600.0, 300.0, 400.0).unwrap();
        app.process_pointer_events(
            &[pointer_button(centre, egui::PointerButton::Middle, true)],
            ms(10),
        );
        app.process_pointer_events(
            &[pointer_moved(egui::pos2(centre.x + 24.0, centre.y))],
            ms(11),
        );
        let once = app.camera;
        let once_rect = once.screen_rect(800.0, 600.0, 300.0, 400.0).unwrap();
        assert!(close(once_rect.min[0], pan_rect.min[0] + 24.0));
        assert!(close(once_rect.min[1], pan_rect.min[1]));

        // Move further and back to +24: recomputed from start, same camera.
        app.process_pointer_events(
            &[pointer_moved(egui::pos2(centre.x + 48.0, centre.y))],
            ms(12),
        );
        app.process_pointer_events(
            &[pointer_moved(egui::pos2(centre.x + 24.0, centre.y))],
            ms(13),
        );
        assert_eq!(app.camera, once);
        app.process_pointer_events(
            &[
                pointer_moved(egui::pos2(centre.x + 24.0, centre.y)),
                pointer_button(
                    egui::pos2(centre.x + 24.0, centre.y),
                    egui::PointerButton::Middle,
                    false,
                ),
            ],
            ms(14),
        );
        assert!(app.pointer_gesture.is_none());
        assert_eq!(requested_position(&app).slice, slice_before);

        // Left click and horizontal drag neither scroll nor move the camera.
        let before_left = app.camera;
        let before_left_slice = requested_position(&app).slice;
        app.process_pointer_events(
            &[
                pointer_button(centre, egui::PointerButton::Primary, true),
                pointer_button(centre, egui::PointerButton::Primary, false),
                pointer_button(centre, egui::PointerButton::Primary, true),
                pointer_moved(egui::pos2(centre.x + 40.0, centre.y + 10.0)),
                pointer_button(
                    egui::pos2(centre.x + 40.0, centre.y + 10.0),
                    egui::PointerButton::Primary,
                    false,
                ),
            ],
            ms(15),
        );
        assert_eq!(app.camera, before_left);
        assert_eq!(requested_position(&app).slice, before_left_slice);
        assert!(app.pointer_gesture.is_none());

        // Gestures started above the image (on controls) are not captured.
        app.process_pointer_events(
            &[
                pointer_button(egui::pos2(20.0, 10.0), egui::PointerButton::Secondary, true),
                pointer_moved(egui::pos2(20.0, -50.0)),
            ],
            ms(16),
        );
        assert_eq!(app.camera, before_left);
        assert!(app.pointer_gesture.is_none());
    }

    #[test]
    fn slice_drag_threshold_and_remainder_match_ohif_example() {
        assert_eq!(slice_drag_threshold(640.0, 64), 10.0);
        assert_eq!(slice_drag_threshold(640.0, 4), 80.0);
        assert_eq!(slice_drag_threshold(10.0, 4), 2.0);
        assert_eq!(slice_drag_threshold(0.0, 4), 2.0);
        assert_eq!(slice_drag_threshold(f64::NAN, 4), 2.0);
        assert_eq!(accumulate_slice_drag(0.0, 12.0, 10.0), (1, 2.0));
        assert_eq!(accumulate_slice_drag(-8.0, -3.0, 10.0), (-1, -1.0));
        assert_eq!(accumulate_slice_drag(0.0, -12.0, 10.0), (-1, -2.0));

        let mut app = directory_app(64);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        set_view_area_height(&mut app, 640.0);
        let start = drag_start(&app);
        let camera_before = app.camera;
        app.process_pointer_events(
            &[pointer_button(start, egui::PointerButton::Primary, true)],
            ms(0),
        );
        assert!(matches!(
            app.pointer_gesture,
            Some(PointerGesture::Scroll { .. })
        ));
        // +6, +6: one step and remainder 2; +18 adds two steps.
        app.process_pointer_events(&[pointer_moved(egui::pos2(start.x, start.y + 6.0))], ms(1));
        assert_eq!(requested_position(&app).slice, 0);
        assert!(matches!(
            app.pointer_gesture,
            Some(PointerGesture::Scroll { remainder, .. }) if close(remainder, 6.0)
        ));
        app.process_pointer_events(&[pointer_moved(egui::pos2(start.x, start.y + 12.0))], ms(2));
        assert_eq!(requested_position(&app).slice, 1);
        assert!(matches!(
            app.pointer_gesture,
            Some(PointerGesture::Scroll { remainder, .. }) if close(remainder, 2.0)
        ));
        app.process_pointer_events(&[pointer_moved(egui::pos2(start.x, start.y + 30.0))], ms(3));
        assert_eq!(requested_position(&app).slice, 3);
        assert!(matches!(
            app.pointer_gesture,
            Some(PointerGesture::Scroll { remainder, .. }) if close(remainder, 0.0)
        ));
        app.process_pointer_events(
            &[
                pointer_moved(egui::pos2(start.x, start.y + 30.0)),
                pointer_button(
                    egui::pos2(start.x, start.y + 30.0),
                    egui::PointerButton::Primary,
                    false,
                ),
            ],
            ms(4),
        );
        assert!(app.pointer_gesture.is_none());
        assert_eq!(app.camera, camera_before);
        // Dragging is not a keyboard hold and is not reported by scroll trace.
        assert!(!app.gestures.is_active());
        app.reset_scroll_abort(ms(5));
        assert!(app.scroll_trace.flush().is_empty());
    }

    #[test]
    fn slice_drag_path_splitting_and_reversal_use_one_request_per_frame() {
        let mut app = directory_app(64);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        set_view_area_height(&mut app, 640.0);
        if let ViewState::Directory(directory) = &mut app.state {
            assert!(directory.session.navigate_slice(10));
        }
        let start = drag_start(&app);
        let mut events = vec![pointer_button(start, egui::PointerButton::Primary, true)];
        // The same 100-point path split into many small events (threshold 10).
        for step in 1..=40 {
            events.push(pointer_moved(egui::pos2(
                start.x,
                start.y + f32::from(step as u16) * 2.5,
            )));
        }
        events.push(pointer_button(
            egui::pos2(start.x, start.y + 100.0),
            egui::PointerButton::Primary,
            false,
        ));
        app.process_pointer_events(&events, ms(0));
        assert_eq!(requested_position(&app).slice, 20);
        assert!(app.pointer_gesture.is_none());
        let first_id = match &app.state {
            ViewState::Directory(directory) => directory
                .session
                .outstanding_id()
                .expect("one final request submitted"),
            _ => panic!("not in directory"),
        };
        assert_eq!(first_id, 1, "all drag events coalesce into one request");

        // Reversing within one drag subtracts the unused remainder first.
        if let ViewState::Directory(directory) = &mut app.state {
            assert!(directory.session.navigate_slice(-5));
        }
        app.process_pointer_events(
            &[
                pointer_button(start, egui::PointerButton::Primary, true),
                pointer_moved(egui::pos2(start.x, start.y + 6.0)),
                pointer_button(
                    egui::pos2(start.x, start.y + 6.0),
                    egui::PointerButton::Primary,
                    false,
                ),
            ],
            ms(1),
        );
        assert_eq!(requested_position(&app).slice, 15);
        app.process_pointer_events(
            &[
                pointer_button(start, egui::PointerButton::Primary, true),
                pointer_moved(egui::pos2(start.x, start.y - 6.0)),
                pointer_moved(egui::pos2(start.x, start.y - 12.0)),
                pointer_button(
                    egui::pos2(start.x, start.y - 12.0),
                    egui::PointerButton::Primary,
                    false,
                ),
            ],
            ms(2),
        );
        // The +6 remainder from the previous frame does not leak across a
        // new press; -12 gives one backward step and remainder -2.
        assert_eq!(requested_position(&app).slice, 14);
    }

    #[test]
    fn slice_drag_bounds_keep_no_debt_and_reverse_after_one_threshold() {
        let mut app = directory_app(10);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        // 10 slices, height 200 -> max(2, 200/10) = 20 points per slice.
        set_view_area_height(&mut app, 200.0);
        if let ViewState::Directory(directory) = &mut app.state {
            assert!(directory.session.navigate_slice(100));
        }
        assert_eq!(requested_position(&app).slice, 9);
        let start = drag_start(&app);

        app.process_pointer_events(
            &[
                pointer_button(start, egui::PointerButton::Primary, true),
                pointer_moved(egui::pos2(start.x, start.y + 6.0)),
                pointer_moved(egui::pos2(start.x, start.y + 12.0)),
                pointer_moved(egui::pos2(start.x, start.y + 27.0)),
            ],
            ms(0),
        );
        assert_eq!(requested_position(&app).slice, 9);
        assert!(matches!(
            app.pointer_gesture,
            Some(PointerGesture::Scroll { remainder, .. }) if close(remainder, 0.0)
        ));
        // Reversing after dragging beyond the last slice takes one threshold.
        app.process_pointer_events(&[pointer_moved(egui::pos2(start.x, start.y + 7.0))], ms(1));
        assert_eq!(requested_position(&app).slice, 8);
        app.process_pointer_events(
            &[
                pointer_moved(egui::pos2(start.x, start.y + 7.0)),
                pointer_button(
                    egui::pos2(start.x, start.y + 7.0),
                    egui::PointerButton::Primary,
                    false,
                ),
            ],
            ms(2),
        );

        // At the first slice outward movement also accumulates no debt.
        if let ViewState::Directory(directory) = &mut app.state {
            assert!(directory.session.navigate_slice(-100));
        }
        assert_eq!(requested_position(&app).slice, 0);
        app.process_pointer_events(
            &[
                pointer_button(start, egui::PointerButton::Primary, true),
                pointer_moved(egui::pos2(start.x, start.y - 6.0)),
                pointer_moved(egui::pos2(start.x, start.y - 27.0)),
                pointer_moved(egui::pos2(start.x, start.y - 7.0)),
            ],
            ms(3),
        );
        assert_eq!(requested_position(&app).slice, 1);
        let _ = start;
    }

    #[test]
    fn slice_drag_minimum_step_single_slice_and_single_file() {
        let mut app = directory_app_with_series(&[4, 1]);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        // Height 4 with 4 slices -> raw 0.5, clamped to the 2-point minimum.
        set_view_area_height(&mut app, 4.0);
        let start = drag_start(&app);
        app.process_pointer_events(
            &[
                pointer_button(start, egui::PointerButton::Primary, true),
                pointer_moved(egui::pos2(start.x, start.y + 1.5)),
            ],
            ms(0),
        );
        assert_eq!(requested_position(&app).slice, 0);
        app.process_pointer_events(
            &[
                pointer_moved(egui::pos2(start.x, start.y + 2.0)),
                pointer_button(
                    egui::pos2(start.x, start.y + 2.0),
                    egui::PointerButton::Primary,
                    false,
                ),
            ],
            ms(1),
        );
        assert_eq!(requested_position(&app).slice, 1);

        // A one-slice series never moves and submits no request.
        if let ViewState::Directory(directory) = &mut app.state {
            assert!(directory.session.navigate_series(1));
        }
        assert_eq!(requested_position(&app).slice, 0);
        let mut one_slice = directory_app_with_series(&[1]);
        install_viewer_geometry(&mut one_slice, 300.0, 400.0);
        set_view_area_height(&mut one_slice, 640.0);
        let start = drag_start(&one_slice);
        one_slice.process_pointer_events(
            &[
                pointer_button(start, egui::PointerButton::Primary, true),
                pointer_moved(egui::pos2(start.x, start.y + 200.0)),
                pointer_button(
                    egui::pos2(start.x, start.y + 200.0),
                    egui::PointerButton::Primary,
                    false,
                ),
            ],
            ms(0),
        );
        assert_eq!(requested_position(&one_slice).slice, 0);
        let outstanding = match &one_slice.state {
            ViewState::Directory(directory) => directory.session.outstanding_id(),
            _ => panic!("not in directory"),
        };
        assert!(outstanding.is_none());

        // A single CT file uses the existing single-image view: no capture.
        let ctx = egui::Context::default();
        let mut single = directory_app(4);
        let image = kddv_native::frame::Image::new(40, 30, [1.0, 1.0], vec![0.0; 1200]).unwrap();
        single.apply_loaded_target(&ctx, LoadedTarget::File(Ok(image)));
        single.view_geometry = Some(ViewGeometry {
            area: egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0)),
            image_width: 40.0,
            image_height: 30.0,
        });
        let start = drag_start(&single);
        single.process_pointer_events(
            &[
                pointer_button(start, egui::PointerButton::Primary, true),
                pointer_moved(egui::pos2(start.x, start.y + 500.0)),
                pointer_button(
                    egui::pos2(start.x, start.y + 500.0),
                    egui::PointerButton::Primary,
                    false,
                ),
            ],
            ms(0),
        );
        assert!(single.pointer_gesture.is_none());
    }

    #[test]
    fn fast_drag_shows_progress_without_chasing_every_pointer_event() {
        let mut app = directory_app(64);
        let ctx = egui::Context::default();
        let response = |id| DecodeResponse {
            generation: 0,
            id,
            result: Ok(kddv_native::frame::Image::new(1, 1, [1.0, 1.0], vec![0.0]).unwrap()),
        };
        let state = |app: &KddvApp| {
            let ViewState::Directory(d) = &app.state else {
                unreachable!()
            };
            (
                d.session.shown().unwrap().position.slice,
                d.session.outstanding_id(),
                d.session.requested_position().slice,
            )
        };
        app.sync_directory_now(ms(0), None);
        app.finish_decode(&ctx, ms(1), response(1));
        install_viewer_geometry(&mut app, 300.0, 400.0);
        set_view_area_height(&mut app, 640.0);
        let start = drag_start(&app);
        let pos = |slice: u32| start + egui::vec2(0.0, slice as f32 * 10.0);
        app.process_pointer_events(
            &[pointer_button(start, egui::PointerButton::Primary, true)],
            ms(2),
        );
        // Ten separate UI frames arrive before a single decode completes.
        for slice in 1..=10 {
            app.process_pointer_events(&[pointer_moved(pos(slice))], ms(2 + u64::from(slice)));
            assert_eq!(state(&app), (0, Some(2), slice as usize));
        }
        app.finish_decode(&ctx, ms(13), response(2));
        assert_eq!(state(&app), (1, Some(3), 10));
        app.process_pointer_events(&[pointer_moved(pos(20))], ms(14));
        app.finish_decode(&ctx, ms(15), response(3));
        assert_eq!(state(&app), (10, Some(4), 20));
        // Reverse past the pending frame: it is no longer useful.
        app.process_pointer_events(&[pointer_moved(pos(6))], ms(16));
        app.finish_decode(&ctx, ms(17), response(4));
        assert_eq!(state(&app), (10, Some(5), 6));
        app.process_pointer_events(&[pointer_moved(pos(4))], ms(18));
        app.finish_decode(&ctx, ms(19), response(5));
        assert_eq!(state(&app), (6, Some(6), 4));
        // Release without further motion must commit the exact final target.
        app.process_pointer_events(&[pointer_moved(pos(2))], ms(20));
        app.process_pointer_events(
            &[pointer_button(pos(2), egui::PointerButton::Primary, false)],
            ms(21),
        );
        app.finish_decode(&ctx, ms(22), response(6));
        assert_eq!(state(&app), (6, Some(7), 2));
        app.finish_decode(&ctx, ms(23), response(7));
        assert_eq!(state(&app), (2, None, 2));
    }

    #[test]
    fn slice_drag_starts_from_requested_frame_and_replaces_pending_request() {
        let mut app = directory_app(64);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        set_view_area_height(&mut app, 640.0);
        if let ViewState::Directory(directory) = &mut app.state {
            // Shown is absent and requested is already ahead of slice 0.
            assert!(directory.session.navigate_slice(5));
        }
        let start = drag_start(&app);
        app.process_pointer_events(
            &[
                pointer_button(start, egui::PointerButton::Primary, true),
                pointer_moved(egui::pos2(start.x, start.y + 12.0)),
                pointer_moved(egui::pos2(start.x, start.y + 40.0)),
                pointer_button(
                    egui::pos2(start.x, start.y + 40.0),
                    egui::PointerButton::Primary,
                    false,
                ),
            ],
            ms(0),
        );
        assert_eq!(requested_position(&app).slice, 9);
        let first_id = match &app.state {
            ViewState::Directory(directory) => {
                let id = directory.session.outstanding_id().expect("pending request");
                assert_eq!(id, 1);
                id
            }
            _ => panic!("not in directory"),
        };

        // Another drag frame replaces the waiting target instead of queuing.
        let start = drag_start(&app);
        app.process_pointer_events(
            &[
                pointer_button(start, egui::PointerButton::Primary, true),
                pointer_moved(egui::pos2(start.x, start.y + 10.0)),
                pointer_moved(egui::pos2(start.x, start.y + 10.0)),
                pointer_button(
                    egui::pos2(start.x, start.y + 10.0),
                    egui::PointerButton::Primary,
                    false,
                ),
            ],
            ms(1),
        );
        assert_eq!(requested_position(&app).slice, 10);
        let second_id = match &mut app.state {
            ViewState::Directory(directory) => directory
                .session
                .outstanding_id()
                .expect("replacement request"),
            _ => panic!("not in directory"),
        };
        assert!(second_id > first_id);
        // The displaced response is stale and cannot move the shown frame.
        let image = kddv_native::frame::Image::new(1, 1, [1.0, 1.0], vec![0.0]).unwrap();
        if let ViewState::Directory(directory) = &mut app.state {
            let outcome = directory.session.handle_response(
                DecodeResponse {
                    generation: directory.session.generation(),
                    id: first_id,
                    result: Ok(image),
                },
                8192,
            );
            assert!(matches!(outcome, ResponseOutcome::Stale));
        }
    }

    #[test]
    fn slice_drag_rejects_modifiers_panels_and_resets_capture() {
        let ctx = egui::Context::default();
        let mut app = directory_app(64);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        set_view_area_height(&mut app, 640.0);
        let start = drag_start(&app);
        let slice_before = requested_position(&app).slice;

        // Any modifier at press rejects capture; horizontal motion and clicks
        // never scroll.
        for modifiers in [
            egui::Modifiers::SHIFT,
            egui::Modifiers::CTRL,
            egui::Modifiers::ALT,
        ] {
            app.process_pointer_events(
                &[
                    pointer_button_with_modifiers(
                        start,
                        egui::PointerButton::Primary,
                        true,
                        modifiers,
                    ),
                    pointer_moved(egui::pos2(start.x, start.y + 100.0)),
                    pointer_button_with_modifiers(
                        egui::pos2(start.x, start.y + 100.0),
                        egui::PointerButton::Primary,
                        false,
                        modifiers,
                    ),
                ],
                ms(0),
            );
            assert!(app.pointer_gesture.is_none());
            assert_eq!(requested_position(&app).slice, slice_before);
        }
        let outside = egui::pos2(2.0, 2.0);
        app.process_pointer_events(
            &[
                pointer_button(outside, egui::PointerButton::Primary, true),
                pointer_moved(egui::pos2(outside.x, outside.y + 200.0)),
            ],
            ms(1),
        );
        assert!(app.pointer_gesture.is_none());
        assert_eq!(requested_position(&app).slice, slice_before);

        // Release outside the image still finishes the drag; later moves do
        // nothing without a new press.
        app.process_pointer_events(
            &[
                pointer_button(start, egui::PointerButton::Primary, true),
                pointer_moved(egui::pos2(start.x, start.y + 10.0)),
            ],
            ms(2),
        );
        assert_eq!(requested_position(&app).slice, slice_before + 1);
        assert!(app.pointer_gesture.is_some());
        app.process_pointer_events(
            &[pointer_button(
                egui::pos2(start.x, start.y + 400.0),
                egui::PointerButton::Primary,
                false,
            )],
            ms(3),
        );
        assert!(app.pointer_gesture.is_none());
        app.process_pointer_events(
            &[pointer_moved(egui::pos2(start.x, start.y + 500.0))],
            ms(4),
        );
        assert_eq!(requested_position(&app).slice, slice_before + 1);

        // Pointer leaving the window and focus loss both end capture.
        for (at, reset_event) in [
            (5, egui::Event::PointerGone),
            (6, egui::Event::WindowFocused(false)),
        ] {
            app.process_pointer_events(
                &[
                    pointer_button(start, egui::PointerButton::Primary, true),
                    pointer_moved(egui::pos2(start.x, start.y + 10.0)),
                ],
                ms(at),
            );
            assert!(app.pointer_gesture.is_some());
            let len_before = requested_position(&app).slice;
            app.process_pointer_events(&[reset_event], ms(at));
            assert!(app.pointer_gesture.is_none());
            app.process_pointer_events(
                &[pointer_moved(egui::pos2(start.x, start.y + 100.0))],
                ms(at),
            );
            assert_eq!(requested_position(&app).slice, len_before);
        }

        // F12, F1 and F5 also drop a left-drag capture.
        for (at, key) in [
            (10, egui::Key::F12),
            (11, egui::Key::F1),
            (12, egui::Key::F5),
        ] {
            if matches!(app.state, ViewState::Picker) {
                break;
            }
            app.process_pointer_events(
                &[
                    pointer_button(start, egui::PointerButton::Primary, true),
                    pointer_moved(egui::pos2(start.x, start.y + 10.0)),
                ],
                ms(at),
            );
            assert!(app.pointer_gesture.is_some());
            let slice_before_key = requested_position(&app).slice;
            let key_events = [press(key, Some(key))];
            let early = app.process_early_input(&key_events, ms(at), &ctx);
            assert_eq!(early.blocking, key != egui::Key::F5);
            assert!(app.pointer_gesture.is_none());
            if key != egui::Key::F5 {
                let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];
                app.process_early_input(&esc, ms(at), &ctx);
                assert_eq!(requested_position(&app).slice, slice_before_key);
            } else {
                assert!(matches!(app.state, ViewState::Picker));
            }
        }
    }

    #[test]
    fn slice_drag_does_not_touch_camera_and_left_drag_resets_on_series_change() {
        let mut app = directory_app_with_series(&[64, 8]);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        set_view_area_height(&mut app, 640.0);
        let start = drag_start(&app);
        let camera_before = app.camera;

        // Left drag scrolls without changing the camera.
        app.process_pointer_events(
            &[
                pointer_button(start, egui::PointerButton::Primary, true),
                pointer_moved(egui::pos2(start.x, start.y + 10.0)),
                pointer_button(
                    egui::pos2(start.x, start.y + 10.0),
                    egui::PointerButton::Primary,
                    false,
                ),
            ],
            ms(0),
        );
        assert_eq!(requested_position(&app).slice, 1);
        assert_eq!(app.camera, camera_before);

        // Right-button zoom and middle-button pan still work and keep slices.
        let slice_before = requested_position(&app).slice;
        app.process_pointer_events(
            &[
                pointer_button(start, egui::PointerButton::Secondary, true),
                pointer_moved(egui::pos2(start.x, start.y - 100.0)),
                pointer_button(
                    egui::pos2(start.x, start.y - 100.0),
                    egui::PointerButton::Secondary,
                    false,
                ),
            ],
            ms(1),
        );
        assert_ne!(app.camera.zoom(), camera_before.zoom());
        assert_eq!(requested_position(&app).slice, slice_before);
        let zoomed = app.camera;
        app.process_pointer_events(
            &[
                pointer_button(start, egui::PointerButton::Middle, true),
                pointer_moved(egui::pos2(start.x + 24.0, start.y)),
                pointer_button(
                    egui::pos2(start.x + 24.0, start.y),
                    egui::PointerButton::Middle,
                    false,
                ),
            ],
            ms(2),
        );
        assert_ne!(app.camera.center(), zoomed.center());
        assert_eq!(requested_position(&app).slice, slice_before);

        // A series-change key ends an active left drag.
        app.process_pointer_events(
            &[
                pointer_button(start, egui::PointerButton::Primary, true),
                pointer_moved(egui::pos2(start.x, start.y + 10.0)),
            ],
            ms(3),
        );
        assert!(app.pointer_gesture.is_some());
        let series_events = parsed_viewer_events(&[key_event(
            egui::Key::Period,
            Some(egui::Key::Period),
            true,
            egui::Modifiers::SHIFT,
        )]);
        let (changed, _) = app.process_viewer_events(&series_events, ms(4));
        assert!(changed);
        assert!(app.pointer_gesture.is_none());
        assert_eq!(requested_position(&app).slice, 0);
        assert_eq!(requested_position(&app).series, 1);

        // An unfinished series switch (old frame still shown) cannot start a
        // drag on the old series.
        let mut pending = directory_app_with_series(&[64, 8]);
        install_viewer_geometry(&mut pending, 300.0, 400.0);
        set_view_area_height(&mut pending, 640.0);
        if let ViewState::Directory(directory) = &mut pending.state {
            let request = directory.session.sync().expect("initial request");
            let image = kddv_native::frame::Image::new(4, 4, [1.0, 1.0], vec![0.0; 16]).unwrap();
            let outcome = directory.session.handle_response(
                DecodeResponse {
                    generation: request.generation,
                    id: request.id,
                    result: Ok(image),
                },
                8192,
            );
            assert!(matches!(outcome, ResponseOutcome::Shown { .. }));
            assert!(directory.session.navigate_series(1));
        }
        let start = drag_start(&pending);
        pending.process_pointer_events(
            &[
                pointer_button(start, egui::PointerButton::Primary, true),
                pointer_moved(egui::pos2(start.x, start.y + 100.0)),
                pointer_button(
                    egui::pos2(start.x, start.y + 100.0),
                    egui::PointerButton::Primary,
                    false,
                ),
            ],
            ms(10),
        );
        assert!(pending.pointer_gesture.is_none());
        assert_eq!(requested_position(&pending).series, 1);
        assert_eq!(requested_position(&pending).slice, 0);
    }

    #[test]
    fn middle_double_click_resets_fit_and_centre() {
        let mut app = directory_app(8);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        let area_min = app.view_geometry.unwrap().area.min;
        let centre = egui::pos2(area_min.x + 400.0, area_min.y + 300.0);
        assert!(app.zoom_camera(1, 3));
        assert!(app.pan_camera(1, 1, 2));
        assert_ne!(app.camera.zoom(), 1.0);

        // First middle click (press+release without movement) prepares double.
        app.process_pointer_events(
            &[
                pointer_button(centre, egui::PointerButton::Middle, true),
                pointer_button(centre, egui::PointerButton::Middle, false),
            ],
            ms(100),
        );
        assert_ne!(app.camera.zoom(), 1.0);
        assert!(app.last_middle_click.is_some());

        // Second press within the double-click window resets fit and centre.
        app.process_pointer_events(
            &[pointer_button(centre, egui::PointerButton::Middle, true)],
            ms(200),
        );
        assert!(close(app.camera.zoom(), 1.0));
        assert_eq!(app.camera.center(), [150.0, 200.0]);
        assert!(app.pointer_gesture.is_none());
        app.process_pointer_events(
            &[pointer_button(centre, egui::PointerButton::Middle, false)],
            ms(201),
        );
        assert!(app.last_middle_click.is_none());

        // A double click on a control outside the image does nothing.
        assert!(app.zoom_camera(1, 2));
        let outside = egui::pos2(20.0, 10.0);
        for at in [300, 350] {
            app.process_pointer_events(
                &[
                    pointer_button(outside, egui::PointerButton::Middle, true),
                    pointer_button(outside, egui::PointerButton::Middle, false),
                ],
                ms(at),
            );
        }
        assert_ne!(app.camera.zoom(), 1.0);
    }

    #[test]
    fn pointer_capture_resets_on_focus_loss_f12_and_f5() {
        let mut app = directory_app(8);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        let area_min = app.view_geometry.unwrap().area.min;
        let centre = egui::pos2(area_min.x + 400.0, area_min.y + 300.0);
        let ctx = egui::Context::default();

        // Focus loss clears a drag started on the image.
        app.process_pointer_events(
            &[pointer_button(centre, egui::PointerButton::Secondary, true)],
            ms(0),
        );
        assert!(app.pointer_gesture.is_some());
        let focus_lost = parsed_viewer_events(&[egui::Event::WindowFocused(false)]);
        app.process_viewer_events(&focus_lost, ms(1));
        assert!(app.pointer_gesture.is_none());
        let camera_after_loss = app.camera;
        app.process_pointer_events(
            &[pointer_moved(egui::pos2(centre.x, centre.y - 100.0))],
            ms(2),
        );
        assert_eq!(app.camera, camera_after_loss);

        // Opening F12 drops both pointer capture and held keyboard gestures.
        let events = parsed_viewer_events(&[
            pointer_button(centre, egui::PointerButton::Middle, true),
            press(egui::Key::Z, Some(egui::Key::Z)),
            press(egui::Key::J, Some(egui::Key::J)),
        ]);
        app.process_viewer_events(&events, ms(3));
        app.process_pointer_events(
            &[pointer_button(centre, egui::PointerButton::Middle, true)],
            ms(3),
        );
        assert!(app.pointer_gesture.is_some());
        let camera_before_modal = app.camera;
        app.open_scroll_settings(ms(4));
        assert!(app.pointer_gesture.is_none());
        assert!(!app.gestures.is_active());
        assert!(!app.gestures.z_held());
        // While F12 is open, keyboard and mouse events cannot move the camera.
        let blocked = [
            pointer_button(centre, egui::PointerButton::Secondary, true),
            pointer_moved(egui::pos2(centre.x, centre.y - 200.0)),
            press(egui::Key::Z, Some(egui::Key::Z)),
            press(egui::Key::J, Some(egui::Key::J)),
        ];
        let early = app.process_early_input(&blocked, ms(5), &ctx);
        assert!(early.blocking);
        assert_eq!(app.camera, camera_before_modal);
        assert!(app.pointer_gesture.is_none());
        let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];
        app.process_early_input(&esc, ms(6), &ctx);

        // F5 drops capture, camera identity and returns to the picker.
        app.process_pointer_events(
            &[pointer_button(centre, egui::PointerButton::Middle, true)],
            ms(7),
        );
        assert!(app.pointer_gesture.is_some());
        let f5 = [press(egui::Key::F5, Some(egui::Key::F5))];
        app.process_early_input(&f5, ms(8), &ctx);
        assert!(matches!(app.state, ViewState::Picker));
        assert!(app.pointer_gesture.is_none());
        assert!(app.camera_key.is_none());
        assert!(app.view_geometry.is_none());
    }

    #[test]
    fn synthetic_and_single_file_support_zoom_and_pan_without_slices() {
        let ctx = egui::Context::default();
        let mut synthetic = directory_app(4);
        let frame = FrameState::new();
        let width = frame.image().display_width();
        let height = frame.image().display_height();
        let texture = ctx.load_texture(
            "synthetic-camera-test",
            gray_image(&frame),
            egui::TextureOptions::LINEAR,
        );
        synthetic.state = ViewState::Synthetic(LoadedView { frame, texture });
        synthetic.camera.reset_fit(width, height);
        synthetic.camera_key = Some(CameraKey::Synthetic);
        synthetic.view_geometry = Some(ViewGeometry {
            area: egui::Rect::from_min_size(egui::pos2(0.0, 40.0), egui::vec2(800.0, 600.0)),
            image_width: width,
            image_height: height,
        });

        // Plain slice key does nothing in a synthetic view and leaves no hold.
        let events = parsed_viewer_events(&[press(egui::Key::J, Some(egui::Key::J))]);
        let (changed, _) = synthetic.process_viewer_events(&events, ms(0));
        assert!(!changed);
        assert!(!synthetic.gestures.is_active());
        let events = parsed_viewer_events(&[key_event(
            egui::Key::J,
            Some(egui::Key::J),
            false,
            egui::Modifiers::NONE,
        )]);
        synthetic.process_viewer_events(&events, ms(1));

        // Z+J and Ctrl+K work on the synthetic camera.
        let zoom_before = synthetic.camera.zoom();
        let events = parsed_viewer_events(&[
            press(egui::Key::Z, Some(egui::Key::Z)),
            press(egui::Key::J, Some(egui::Key::J)),
        ]);
        synthetic.process_viewer_events(&events, ms(2));
        assert!(close(synthetic.camera.zoom(), zoom_before / 0.98));
        let events = parsed_viewer_events(&[
            key_event(
                egui::Key::J,
                Some(egui::Key::J),
                false,
                egui::Modifiers::NONE,
            ),
            key_event(
                egui::Key::Z,
                Some(egui::Key::Z),
                false,
                egui::Modifiers::NONE,
            ),
        ]);
        synthetic.process_viewer_events(&events, ms(3));
        let center_before = synthetic.camera.center();
        let events = parsed_viewer_events(&[key_event(
            egui::Key::K,
            Some(egui::Key::K),
            true,
            egui::Modifiers::CTRL,
        )]);
        synthetic.process_viewer_events(&events, ms(4));
        assert_ne!(synthetic.camera.center(), center_before);

        // Single file: apply_loaded_target fits the camera, keys still move it.
        let mut single = directory_app(4);
        let image = kddv_native::frame::Image::new(40, 30, [1.0, 1.0], vec![0.0; 1200]).unwrap();
        single.apply_loaded_target(&ctx, LoadedTarget::File(Ok(image)));
        assert!(matches!(single.state, ViewState::Image(_)));
        assert!(close(single.camera.zoom(), 1.0));
        assert_eq!(single.camera.center(), [20.0, 15.0]);
        assert_eq!(single.camera_key, Some(CameraKey::File(single.generation)));
    }

    #[test]
    fn camera_survives_slices_and_wc_but_resets_on_new_shown_series_only() {
        let ctx = egui::Context::default();
        let mut app = directory_app(4);
        install_viewer_geometry(&mut app, 30.0, 40.0);

        let outcome = |series: usize, slice: usize, width: usize, height: usize| {
            let image = kddv_native::frame::Image::new(
                width,
                height,
                [1.0, 1.0],
                vec![0.0; width * height],
            )
            .unwrap();
            ResponseOutcome::Shown {
                image,
                position: kddv_native::session::Position { series, slice },
                sop_instance_uid: format!("sop-{series}-{slice}"),
            }
        };

        // First actually shown frame: fit, camera key tied to this series.
        app.apply_decode_outcome(
            &ctx,
            1,
            outcome(0, 0, 30, 40),
            WindowSlot::One,
            default_window_values(WindowSlot::One),
            ms(0),
        );
        assert!(close(app.camera.zoom(), 1.0));
        assert_eq!(app.camera.center(), [15.0, 20.0]);
        assert_eq!(
            app.camera_key,
            Some(CameraKey::Series {
                generation: 0,
                series: 0
            })
        );

        // Zoom + pan, then a later slice of the same series preserves both.
        assert!(app.zoom_camera(1, 2));
        assert!(app.pan_camera(1, 0, 2));
        let moved = app.camera;
        assert_ne!(moved.zoom(), 1.0);
        app.apply_decode_outcome(
            &ctx,
            2,
            outcome(0, 1, 30, 40),
            WindowSlot::Two,
            default_window_values(WindowSlot::Two),
            ms(1),
        );
        assert_eq!(app.camera, moved);

        // An error and a stale response leave the old frame camera untouched.
        app.apply_decode_outcome(
            &ctx,
            3,
            ResponseOutcome::Failed {
                position: kddv_native::session::Position {
                    series: 0,
                    slice: 2,
                },
                message: LoadError::Corrupt.message(),
            },
            WindowSlot::One,
            default_window_values(WindowSlot::One),
            ms(2),
        );
        assert_eq!(app.camera, moved);
        app.apply_decode_outcome(
            &ctx,
            4,
            ResponseOutcome::Stale,
            WindowSlot::One,
            default_window_values(WindowSlot::One),
            ms(3),
        );
        assert_eq!(app.camera, moved);

        // A frame of another series that is actually shown fits anew.
        app.apply_decode_outcome(
            &ctx,
            5,
            outcome(1, 0, 60, 30),
            WindowSlot::One,
            default_window_values(WindowSlot::One),
            ms(4),
        );
        assert!(close(app.camera.zoom(), 1.0));
        assert_eq!(app.camera.center(), [30.0, 15.0]);
        assert_eq!(
            app.camera_key,
            Some(CameraKey::Series {
                generation: 0,
                series: 1
            })
        );
    }

    fn dispatch_viewer_events(
        app: &mut KddvApp,
        events: &[egui::Event],
        now: Duration,
    ) -> (bool, Option<u64>) {
        let parsed = parsed_viewer_events(events);
        let (changed, owner) = app.process_viewer_events(&parsed, now);
        if changed && matches!(app.state, ViewState::Directory(_)) {
            app.sync_directory_now(now, owner);
        }
        (changed, owner)
    }

    fn complete_directory_decode(app: &mut KddvApp) {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not a directory view");
        };
        let id = directory
            .session
            .outstanding_id()
            .expect("an outstanding request");
        let image = kddv_native::frame::Image::new(2, 2, [1.0, 1.0], vec![0.0; 4]).unwrap();
        let outcome = directory.session.handle_response(
            DecodeResponse {
                generation: directory.session.generation(),
                id,
                result: Ok(image),
            },
            8192,
        );
        assert!(matches!(outcome, ResponseOutcome::Shown { .. }));
    }

    fn outstanding_id(app: &KddvApp) -> Option<u64> {
        match &app.state {
            ViewState::Directory(directory) => directory.session.outstanding_id(),
            _ => None,
        }
    }

    #[test]
    fn gg_and_shift_g_jump_boundaries_in_one_request_and_keep_view_state() {
        let mut app = directory_app(5);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        if let ViewState::Directory(directory) = &mut app.state {
            assert!(directory.session.navigate_slice(3));
        }
        app.sync_directory_now(ms(0), None);
        let initial_id = outstanding_id(&app).expect("initial in-flight request");
        assert!(app.zoom_camera(1, 2));
        assert!(app.pan_camera(1, 0, 1));
        let camera = app.camera;
        app.set_window_slot(WindowSlot::Two);
        app.show_info = false;

        // One G does nothing and creates no request.
        let (changed, owner) = dispatch_viewer_events(
            &mut app,
            &[press(egui::Key::G, Some(egui::Key::G))],
            ms(100),
        );
        assert!(!changed);
        assert!(owner.is_none());
        assert_eq!(requested_position(&app).slice, 3);
        assert_eq!(outstanding_id(&app), Some(initial_id));
        assert!(app.scroll_trace.flush().is_empty());

        // A second G exactly 700 ms later jumps to the first slice in one
        // Session request, without stepping through the interim slices.
        let (changed, owner) = dispatch_viewer_events(
            &mut app,
            &[press(egui::Key::G, Some(egui::Key::G))],
            ms(800),
        );
        assert!(changed);
        assert!(owner.is_none());
        assert_eq!(requested_position(&app).slice, 0);
        assert_eq!(outstanding_id(&app), Some(initial_id + 1));
        assert_eq!(app.camera, camera);
        assert_eq!(app.window_slot, WindowSlot::Two);
        assert!(!app.show_info);
        assert!(!app.gestures.is_active());

        // Shift+G jumps to the last slice immediately and replaces the one
        // in-flight request with one more.
        let (changed, _) = dispatch_viewer_events(
            &mut app,
            &[key_event(
                egui::Key::G,
                Some(egui::Key::G),
                true,
                egui::Modifiers::SHIFT,
            )],
            ms(900),
        );
        assert!(changed);
        assert_eq!(requested_position(&app).slice, 4);
        assert_eq!(outstanding_id(&app), Some(initial_id + 2));
        complete_directory_decode(&mut app);
        assert_eq!(outstanding_id(&app), None);
        // Already on the boundary: another Shift+G does not request anything.
        let (changed, _) = dispatch_viewer_events(
            &mut app,
            &[key_event(
                egui::Key::G,
                Some(egui::Key::G),
                true,
                egui::Modifiers::SHIFT,
            )],
            ms(1000),
        );
        assert!(!changed);
        assert_eq!(outstanding_id(&app), None);
        assert_eq!(requested_position(&app).slice, 4);
        assert_eq!(app.camera, camera);
        assert_eq!(app.window_slot, WindowSlot::Two);
        assert!(!app.show_info);
    }

    #[test]
    fn gg_expires_after_window_ignores_repeat_and_physical_layout() {
        let mut app = directory_app(6);
        if let ViewState::Directory(directory) = &mut app.state {
            assert!(directory.session.navigate_slice(3));
        }
        dispatch_viewer_events(
            &mut app,
            &[key_event(
                egui::Key::J,
                Some(egui::Key::G),
                true,
                egui::Modifiers::NONE,
            )],
            ms(0),
        );
        // Physical G with another logical key, then a system repeat, then G at
        // 701 ms: expired pair starts anew instead of jumping.
        assert!(
            !dispatch_viewer_events(
                &mut app,
                &[repeat_key_event(egui::Key::G, Some(egui::Key::G))],
                ms(100)
            )
            .0
        );
        let (changed, _) = dispatch_viewer_events(
            &mut app,
            &[press(egui::Key::J, Some(egui::Key::G))],
            ms(701),
        );
        assert!(!changed);
        assert_eq!(requested_position(&app).slice, 3);
        let (changed, _) = dispatch_viewer_events(
            &mut app,
            &[key_event(
                egui::Key::G,
                Some(egui::Key::G),
                true,
                egui::Modifiers::NONE,
            )],
            ms(800),
        );
        assert!(changed);
        assert_eq!(requested_position(&app).slice, 0);

        // A repeat never counts as the second press.
        let mut app = directory_app(6);
        if let ViewState::Directory(directory) = &mut app.state {
            assert!(directory.session.navigate_slice(3));
        }
        dispatch_viewer_events(&mut app, &[press(egui::Key::G, Some(egui::Key::G))], ms(0));
        dispatch_viewer_events(
            &mut app,
            &[repeat_key_event(egui::Key::G, Some(egui::Key::G))],
            ms(100),
        );
        let (changed, _) = dispatch_viewer_events(
            &mut app,
            &[press(egui::Key::G, Some(egui::Key::G))],
            ms(200),
        );
        assert!(changed);
        assert_eq!(requested_position(&app).slice, 0);

        // A standalone repeat does not start a pair either.
        let mut app = directory_app(6);
        if let ViewState::Directory(directory) = &mut app.state {
            assert!(directory.session.navigate_slice(3));
        }
        dispatch_viewer_events(
            &mut app,
            &[repeat_key_event(egui::Key::G, Some(egui::Key::G))],
            ms(0),
        );
        let (changed, _) = dispatch_viewer_events(
            &mut app,
            &[press(egui::Key::G, Some(egui::Key::G))],
            ms(100),
        );
        assert!(!changed);
        assert_eq!(requested_position(&app).slice, 3);
    }

    #[test]
    fn gg_respects_pointer_order_within_one_frame() {
        for event in [
            wheel(-1.0, egui::Modifiers::NONE),
            pointer_button(egui::Pos2::ZERO, egui::PointerButton::Primary, true),
        ] {
            let mut app = directory_app(8);
            let g = press(egui::Key::G, Some(egui::Key::G));
            let events = [g.clone(), event, g.clone()];
            dispatch_viewer_events(&mut app, &events, ms(10));
            app.process_pointer_events(&events, ms(10));
            // The pointer interrupts the old pair, not the new one.
            assert_eq!(app.gg_prefix, Some(ms(10)));
            dispatch_viewer_events(&mut app, &[g], ms(50));
            assert_eq!(app.gg_prefix, None);
            assert_eq!(requested_position(&app).slice, 0);
        }
    }

    #[test]
    fn gg_prefix_breaks_on_other_key_wheel_click_focus_series_and_modal() {
        let g = press(egui::Key::G, Some(egui::Key::G));

        // Other key press.
        let mut app = directory_app(6);
        if let ViewState::Directory(directory) = &mut app.state {
            assert!(directory.session.navigate_slice(3));
        }
        dispatch_viewer_events(&mut app, &[g.clone()], ms(0));
        dispatch_viewer_events(&mut app, &[press(egui::Key::K, Some(egui::Key::K))], ms(10));
        assert_eq!(requested_position(&app).slice, 4);
        let (changed, _) = dispatch_viewer_events(&mut app, &[g.clone()], ms(20));
        assert!(!changed);
        assert_eq!(requested_position(&app).slice, 4);
        dispatch_viewer_events(&mut app, &[g.clone()], ms(30));
        assert_eq!(requested_position(&app).slice, 0);

        // Wheel.
        let mut app = directory_app(6);
        if let ViewState::Directory(directory) = &mut app.state {
            assert!(directory.session.navigate_slice(3));
        }
        dispatch_viewer_events(&mut app, &[g.clone()], ms(0));
        dispatch_viewer_events(&mut app, &[wheel(-1.0, egui::Modifiers::NONE)], ms(10));
        assert_eq!(requested_position(&app).slice, 4);
        let (changed, _) = dispatch_viewer_events(&mut app, &[g.clone()], ms(20));
        assert!(!changed);
        assert_eq!(requested_position(&app).slice, 4);
        dispatch_viewer_events(&mut app, &[g.clone()], ms(30));
        assert_eq!(requested_position(&app).slice, 0);

        // Click.
        let mut app = directory_app(6);
        if let ViewState::Directory(directory) = &mut app.state {
            assert!(directory.session.navigate_slice(3));
        }
        dispatch_viewer_events(&mut app, &[g.clone()], ms(0));
        dispatch_viewer_events(
            &mut app,
            &[pointer_button(
                egui::pos2(20.0, 20.0),
                egui::PointerButton::Primary,
                true,
            )],
            ms(10),
        );
        let (changed, _) = dispatch_viewer_events(&mut app, &[g.clone()], ms(20));
        assert!(!changed);
        assert_eq!(requested_position(&app).slice, 3);
        dispatch_viewer_events(&mut app, &[g.clone()], ms(30));
        assert_eq!(requested_position(&app).slice, 0);

        // Focus loss.
        let mut app = directory_app(6);
        if let ViewState::Directory(directory) = &mut app.state {
            assert!(directory.session.navigate_slice(3));
        }
        dispatch_viewer_events(&mut app, &[g.clone()], ms(0));
        dispatch_viewer_events(&mut app, &[egui::Event::WindowFocused(false)], ms(10));
        let (changed, _) = dispatch_viewer_events(&mut app, &[g.clone()], ms(20));
        assert!(!changed);
        assert_eq!(requested_position(&app).slice, 3);
        dispatch_viewer_events(&mut app, &[g.clone()], ms(30));
        assert_eq!(requested_position(&app).slice, 0);

        // Series switch resets the prefix; a later pair works in the new series.
        let mut app = directory_app_with_series(&[5, 4]);
        if let ViewState::Directory(directory) = &mut app.state {
            assert!(directory.session.navigate_slice(3));
        }
        dispatch_viewer_events(&mut app, &[g.clone()], ms(0));
        dispatch_viewer_events(
            &mut app,
            &[key_event(
                egui::Key::Period,
                Some(egui::Key::Period),
                true,
                egui::Modifiers::SHIFT,
            )],
            ms(10),
        );
        if let ViewState::Directory(directory) = &mut app.state {
            assert!(directory.session.navigate_slice(1));
        }
        let (changed, _) = dispatch_viewer_events(&mut app, &[g.clone()], ms(20));
        assert!(!changed);
        assert_eq!(requested_position(&app).series, 1);
        assert_eq!(requested_position(&app).slice, 1);
        let (changed, _) = dispatch_viewer_events(&mut app, &[g.clone()], ms(30));
        assert!(changed);
        assert_eq!(requested_position(&app).series, 1);
        assert_eq!(requested_position(&app).slice, 0);

        // Modal opening resets the prefix and blocks g/G while open.
        let ctx = egui::Context::default();
        for (open_key, close_key) in [
            (egui::Key::F12, egui::Key::Escape),
            (egui::Key::F1, egui::Key::F1),
        ] {
            let mut app = directory_app(6);
            install_viewer_geometry(&mut app, 300.0, 400.0);
            if let ViewState::Directory(directory) = &mut app.state {
                assert!(directory.session.navigate_slice(3));
            }
            let early = app.process_early_input(&[g.clone()], ms(0), &ctx);
            assert!(!early.blocking);
            assert_eq!(app.gg_prefix, Some(ms(0)));
            let open = [press(open_key, Some(open_key))];
            let early = app.process_early_input(&open, ms(10), &ctx);
            assert!(early.blocking);
            assert!(app.gg_prefix.is_none());
            let g_with_shift = [key_event(
                egui::Key::G,
                Some(egui::Key::G),
                true,
                egui::Modifiers::NONE,
            )];
            let early = app.process_early_input(&[g_with_shift[0].clone()], ms(20), &ctx);
            assert!(early.blocking);
            assert_eq!(app.gg_prefix, None);
            let close = [press(close_key, Some(close_key))];
            app.process_early_input(&close, ms(30), &ctx);
            assert!(app.help_modal.is_none());
            assert!(app.settings_modal.is_none());
            app.process_early_input(&[g.clone()], ms(40), &ctx);
            assert_eq!(requested_position(&app).slice, 3);
            app.process_early_input(&[g.clone()], ms(50), &ctx);
            app.sync_directory_now(ms(50), None);
            assert_eq!(requested_position(&app).slice, 0);
        }
    }

    #[test]
    fn gg_on_single_slice_single_file_and_unfinished_request_does_not_flood() {
        // One-slice series: the boundary is already requested, so no new id.
        let mut app = directory_app(1);
        app.sync_directory_now(ms(0), None);
        let id = outstanding_id(&app).expect("initial request");
        let (changed, _) =
            dispatch_viewer_events(&mut app, &[press(egui::Key::G, Some(egui::Key::G))], ms(0));
        assert!(!changed);
        let (changed, _) =
            dispatch_viewer_events(&mut app, &[press(egui::Key::G, Some(egui::Key::G))], ms(10));
        assert!(!changed);
        assert_eq!(requested_position(&app).slice, 0);
        assert_eq!(outstanding_id(&app), Some(id));

        // Single file and synthetic views never track gg at all.
        let ctx = egui::Context::default();
        let frame = FrameState::new();
        let texture = ctx.load_texture(
            "gg-single-test",
            gray_image(&frame),
            egui::TextureOptions::LINEAR,
        );
        app.state = ViewState::Image(LoadedView { frame, texture });
        let parsed = parsed_viewer_events(&[press(egui::Key::G, Some(egui::Key::G))]);
        app.process_viewer_events(&parsed, ms(20));
        assert!(app.gg_prefix.is_none());
        app.process_viewer_events(&parsed, ms(30));
        assert!(app.gg_prefix.is_none());

        // An in-flight request is replaced by exactly one boundary request.
        let mut app = directory_app(6);
        if let ViewState::Directory(directory) = &mut app.state {
            assert!(directory.session.navigate_slice(2));
        }
        app.sync_directory_now(ms(0), None);
        let old_id = outstanding_id(&app).expect("old request");
        let (changed, _) =
            dispatch_viewer_events(&mut app, &[press(egui::Key::G, Some(egui::Key::G))], ms(0));
        assert!(!changed);
        let (changed, _) =
            dispatch_viewer_events(&mut app, &[press(egui::Key::G, Some(egui::Key::G))], ms(10));
        assert!(changed);
        let new_id = outstanding_id(&app).expect("boundary request");
        assert_eq!(new_id, old_id + 1);
        assert_eq!(requested_position(&app).slice, 0);
        let image = kddv_native::frame::Image::new(2, 2, [1.0, 1.0], vec![1.0; 4]).unwrap();
        if let ViewState::Directory(directory) = &mut app.state {
            let stale = directory.session.handle_response(
                DecodeResponse {
                    generation: 0,
                    id: old_id,
                    result: Ok(image.clone()),
                },
                8192,
            );
            assert!(matches!(stale, ResponseOutcome::Stale));
            let shown = directory.session.handle_response(
                DecodeResponse {
                    generation: 0,
                    id: new_id,
                    result: Ok(image.clone()),
                },
                8192,
            );
            assert!(matches!(
                shown,
                ResponseOutcome::Shown { position, .. } if position == kddv_native::session::Position { series: 0, slice: 0 }
            ));
            // A late old frame cannot replace the shown target.
            let stale = directory.session.handle_response(
                DecodeResponse {
                    generation: 0,
                    id: old_id,
                    result: Ok(image.clone()),
                },
                8192,
            );
            assert!(matches!(stale, ResponseOutcome::Stale));
            assert_eq!(
                directory.session.shown().map(|shown| shown.position.slice),
                Some(0)
            );
        }

        // A late old success also cannot overwrite a target error.
        let mut app = directory_app(6);
        if let ViewState::Directory(directory) = &mut app.state {
            assert!(directory.session.navigate_slice(2));
        }
        app.sync_directory_now(ms(0), None);
        let old_id = outstanding_id(&app).expect("old request");
        dispatch_viewer_events(&mut app, &[press(egui::Key::G, Some(egui::Key::G))], ms(0));
        dispatch_viewer_events(&mut app, &[press(egui::Key::G, Some(egui::Key::G))], ms(10));
        let new_id = outstanding_id(&app).expect("boundary request");
        if let ViewState::Directory(directory) = &mut app.state {
            let failed = directory.session.handle_response(
                DecodeResponse {
                    generation: 0,
                    id: new_id,
                    result: Err(LoadError::Corrupt),
                },
                8192,
            );
            assert!(matches!(failed, ResponseOutcome::Failed { .. }));
            let stale = directory.session.handle_response(
                DecodeResponse {
                    generation: 0,
                    id: old_id,
                    result: Ok(image),
                },
                8192,
            );
            assert!(matches!(stale, ResponseOutcome::Stale));
            assert_eq!(directory.session.requested_position().slice, 0);
            assert!(directory.session.error_message().is_some());
        }
    }

    #[test]
    fn gg_jump_cancels_autoscroll_and_pointer_capture_and_finishes_trace() {
        let mut app = directory_app(8);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        if let ViewState::Directory(directory) = &mut app.state {
            assert!(directory.session.navigate_slice(3));
        }
        app.sync_directory_now(ms(0), None);
        let parsed = parsed_viewer_events(&[press(egui::Key::J, Some(egui::Key::J))]);
        let (changed, owner) = app.process_viewer_events(&parsed, ms(0));
        assert!(changed);
        app.sync_directory_now(ms(0), owner);
        assert!(app.gestures.is_slice_active());
        let start = drag_start(&app);
        app.process_pointer_events(
            &[pointer_button(start, egui::PointerButton::Primary, true)],
            ms(1),
        );
        assert!(app.pointer_gesture.is_some());
        assert!(app.zoom_camera(1, 2));
        assert!(app.pan_camera(1, 0, 1));
        let camera = app.camera;
        app.set_window_slot(WindowSlot::Two);
        app.show_info = false;
        let slice_before_first_g = requested_position(&app).slice;

        dispatch_viewer_events(&mut app, &[press(egui::Key::G, Some(egui::Key::G))], ms(10));
        // A single g changes nothing: hold, capture, camera and slice stay.
        assert!(app.gestures.is_active());
        assert!(app.pointer_gesture.is_some());
        assert_eq!(requested_position(&app).slice, slice_before_first_g);
        assert!(app.scroll_trace.flush().is_empty());

        let (changed, _) =
            dispatch_viewer_events(&mut app, &[press(egui::Key::G, Some(egui::Key::G))], ms(20));
        assert!(changed);
        assert_eq!(requested_position(&app).slice, 0);
        assert!(!app.gestures.is_active());
        assert!(app.gestures.next_due().is_none());
        assert!(app.pointer_gesture.is_none());
        assert_eq!(app.camera, camera);
        assert_eq!(app.window_slot, WindowSlot::Two);
        assert!(!app.show_info);
        let summaries = app.scroll_trace.flush();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].steps, 1);
    }

    #[test]
    fn a_accelerates_slice_hold_in_both_orders_and_releases_to_normal_speed() {
        // A pressed before the direction key.
        let mut app = directory_app(10);
        if let ViewState::Directory(directory) = &mut app.state {
            assert!(directory.session.navigate_slice(5));
        }
        let parsed = parsed_viewer_events(&[
            press(egui::Key::A, Some(egui::Key::A)),
            press(egui::Key::J, Some(egui::Key::J)),
        ]);
        let (changed, _) = app.process_viewer_events(&parsed, ms(0));
        assert!(changed);
        assert!(app.gestures.accelerated());
        assert_eq!(requested_position(&app).slice, 4);
        assert_eq!(app.auto_scroll_step(ms(7)), Some(ms(1)));
        assert!(app.auto_scroll_step(ms(8)).is_none());
        assert_eq!(requested_position(&app).slice, 3);
        complete_directory_decode(&mut app);
        let release_a = parsed_viewer_events(&[key_event(
            egui::Key::A,
            Some(egui::Key::A),
            false,
            egui::Modifiers::NONE,
        )]);
        app.process_viewer_events(&release_a, ms(10));
        assert!(!app.gestures.accelerated());
        assert_eq!(app.auto_scroll_step(ms(23)), Some(ms(2)));
        assert_eq!(requested_position(&app).slice, 3);
        assert!(app.auto_scroll_step(ms(25)).is_none());
        assert_eq!(requested_position(&app).slice, 2);

        // A pressed while the direction hold is already running.
        let mut app = directory_app(10);
        if let ViewState::Directory(directory) = &mut app.state {
            assert!(directory.session.navigate_slice(5));
        }
        let parsed = parsed_viewer_events(&[press(egui::Key::K, Some(egui::Key::K))]);
        let (changed, _) = app.process_viewer_events(&parsed, ms(0));
        assert!(changed);
        assert_eq!(requested_position(&app).slice, 6);
        let parsed = parsed_viewer_events(&[press(egui::Key::A, Some(egui::Key::A))]);
        app.process_viewer_events(&parsed, ms(5));
        assert!(app.gestures.accelerated());
        assert_eq!(app.auto_scroll_step(ms(12)), Some(ms(1)));
        assert_eq!(requested_position(&app).slice, 6);
        assert!(app.auto_scroll_step(ms(13)).is_none());
        assert_eq!(requested_position(&app).slice, 7);
    }

    #[test]
    fn a_works_in_zoom_and_pan_with_ctrl_and_z_and_alone_does_nothing() {
        // Z + A + J zooms and A speeds up the hold; slice never changes.
        let mut app = directory_app(4);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        // Physical A on another layout still selects the accelerator.
        let parsed = parsed_viewer_events(&[
            key_event(
                egui::Key::J,
                Some(egui::Key::A),
                true,
                egui::Modifiers::NONE,
            ),
            key_event(
                egui::Key::Z,
                Some(egui::Key::Z),
                true,
                egui::Modifiers::NONE,
            ),
            key_event(
                egui::Key::J,
                Some(egui::Key::J),
                true,
                egui::Modifiers::NONE,
            ),
        ]);
        let (changed, _) = app.process_viewer_events(&parsed, ms(0));
        assert!(!changed);
        assert_eq!(requested_position(&app).slice, 0);
        assert!(app.camera.zoom() > 1.0);
        let after_press = app.camera;
        assert_eq!(app.auto_scroll_step(ms(7)), Some(ms(1)));
        assert_eq!(app.camera, after_press);
        assert!(app.auto_scroll_step(ms(8)).is_some());
        assert_ne!(app.camera, after_press);
        assert_eq!(requested_position(&app).slice, 0);

        // Ctrl + A + H pans and A accelerates; Ctrl+A alone does nothing.
        let mut ctrl = directory_app(4);
        install_viewer_geometry(&mut ctrl, 300.0, 400.0);
        let before = ctrl.camera;
        let parsed = parsed_viewer_events(&[key_event(
            egui::Key::A,
            Some(egui::Key::A),
            true,
            egui::Modifiers::CTRL,
        )]);
        let (changed, _) = ctrl.process_viewer_events(&parsed, ms(0));
        assert!(!changed);
        assert!(ctrl.gestures.accelerated());
        assert!(!ctrl.gestures.is_active());
        assert_eq!(ctrl.camera, before);
        assert_eq!(requested_position(&ctrl).slice, 0);
        let parsed = parsed_viewer_events(&[key_event(
            egui::Key::H,
            Some(egui::Key::H),
            true,
            egui::Modifiers::CTRL,
        )]);
        let (changed, _) = ctrl.process_viewer_events(&parsed, ms(1));
        assert!(!changed);
        assert_ne!(ctrl.camera.center(), before.center());
        assert_eq!(requested_position(&ctrl).slice, 0);
        assert_eq!(ctrl.auto_scroll_step(ms(8)), Some(ms(1)));

        // Z + A alone does not zoom or slice, and A survives Ctrl mode change.
        let mut z = directory_app(4);
        install_viewer_geometry(&mut z, 300.0, 400.0);
        let before = z.camera;
        let parsed = parsed_viewer_events(&[
            key_event(
                egui::Key::Z,
                Some(egui::Key::Z),
                true,
                egui::Modifiers::NONE,
            ),
            key_event(
                egui::Key::A,
                Some(egui::Key::A),
                true,
                egui::Modifiers::NONE,
            ),
        ]);
        let (changed, _) = z.process_viewer_events(&parsed, ms(0));
        assert!(!changed);
        assert!(z.gestures.z_held());
        assert!(z.gestures.accelerated());
        assert!(!z.gestures.is_active());
        assert_eq!(z.camera, before);
        let parsed = parsed_viewer_events(&[egui::Event::ModifiersChanged(egui::Modifiers::CTRL)]);
        z.process_viewer_events(&parsed, ms(1));
        assert!(z.gestures.accelerated());
        assert!(z.gestures.z_held(), "Z stays physically held across Ctrl");
    }

    #[test]
    fn shift_h_j_k_l_are_free_and_shift_no_longer_accelerates_others() {
        let mut app = directory_app(8);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        if let ViewState::Directory(directory) = &mut app.state {
            assert!(directory.session.navigate_slice(4));
        }
        let fit = app.camera;
        for (at, key) in [
            (0, egui::Key::H),
            (1, egui::Key::J),
            (2, egui::Key::K),
            (3, egui::Key::L),
        ] {
            let events = [
                key_event(key, Some(key), true, egui::Modifiers::SHIFT),
                key_event(key, Some(key), false, egui::Modifiers::SHIFT),
            ];
            let (changed, _) = app.process_viewer_events(&parsed_viewer_events(&events), ms(at));
            assert!(!changed, "{key:?}");
            assert_eq!(requested_position(&app).slice, 4, "{key:?}");
            assert_eq!(app.camera, fit, "{key:?}");
            assert!(!app.gestures.is_active(), "{key:?}");
        }

        // Shift+ArrowDown still slices, but at the normal 15 ms interval.
        let parsed = parsed_viewer_events(&[key_event(
            egui::Key::ArrowDown,
            Some(egui::Key::ArrowDown),
            true,
            egui::Modifiers::SHIFT,
        )]);
        let (changed, _) = app.process_viewer_events(&parsed, ms(10));
        assert!(changed);
        assert_eq!(requested_position(&app).slice, 5);
        assert_eq!(app.auto_scroll_step(ms(17)), Some(ms(8)));
        assert_eq!(requested_position(&app).slice, 5);
        assert!(app.auto_scroll_step(ms(25)).is_none());
        assert_eq!(requested_position(&app).slice, 6);

        // Shift+= (producing `+`) still zooms; a held + uses the normal rate
        // until A is also held.
        let mut zoom = directory_app(4);
        install_viewer_geometry(&mut zoom, 300.0, 400.0);
        let parsed = parsed_viewer_events(&[key_event(
            egui::Key::Plus,
            Some(egui::Key::Equals),
            true,
            egui::Modifiers::SHIFT,
        )]);
        let (changed, _) = zoom.process_viewer_events(&parsed, ms(0));
        assert!(!changed);
        assert!(zoom.camera.zoom() > 1.0);
        assert_eq!(zoom.auto_scroll_step(ms(8)), Some(ms(7)));
        assert_eq!(requested_position(&zoom).slice, 0);

        // Shift+. / Shift+, still switch series with one request.
        let mut series = directory_app_with_series(&[5, 4]);
        if let ViewState::Directory(directory) = &mut series.state {
            assert!(directory.session.navigate_slice(3));
        }
        let events = [key_event(
            egui::Key::Period,
            Some(egui::Key::Period),
            true,
            egui::Modifiers::SHIFT,
        )];
        let (changed, _) = dispatch_viewer_events(&mut series, &events, ms(0));
        assert!(changed);
        assert_eq!(requested_position(&series).series, 1);
        assert_eq!(requested_position(&series).slice, 0);
        let events = [key_event(
            egui::Key::Comma,
            Some(egui::Key::Comma),
            true,
            egui::Modifiers::SHIFT,
        )];
        let (changed, _) = dispatch_viewer_events(&mut series, &events, ms(10));
        assert!(changed);
        assert_eq!(requested_position(&series).series, 0);
        assert_eq!(requested_position(&series).slice, 0);
    }

    #[test]
    fn a_resets_on_focus_loss_modals_series_and_study_change_but_release_always_clears() {
        let ctx = egui::Context::default();
        let mut app = directory_app_with_series(&[6, 6]);
        install_viewer_geometry(&mut app, 300.0, 400.0);

        let press_a = [press(egui::Key::A, Some(egui::Key::A))];
        let release_a = [key_event(
            egui::Key::A,
            Some(egui::Key::A),
            false,
            egui::Modifiers::NONE,
        )];
        app.process_viewer_events(&parsed_viewer_events(&press_a), ms(0));
        assert!(app.gestures.accelerated());

        // Opening F12 resets A; input while it is open does not set it.
        let f12 = [press(egui::Key::F12, Some(egui::Key::F12))];
        app.process_early_input(&f12, ms(1), &ctx);
        assert!(app.settings_modal.is_some());
        assert!(!app.gestures.accelerated());
        app.process_early_input(&press_a, ms(2), &ctx);
        assert!(!app.gestures.accelerated());
        let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];
        app.process_early_input(&esc, ms(3), &ctx);
        assert!(app.settings_modal.is_none());

        // F1 behaves the same.
        app.process_viewer_events(&parsed_viewer_events(&press_a), ms(4));
        assert!(app.gestures.accelerated());
        let f1 = [press(egui::Key::F1, Some(egui::Key::F1))];
        app.process_early_input(&f1, ms(5), &ctx);
        assert!(app.help_modal.is_some());
        assert!(!app.gestures.accelerated());
        app.process_early_input(&f1, ms(6), &ctx);
        assert!(app.help_modal.is_none());

        // Focus loss resets A, and later releases cannot stick.
        app.process_viewer_events(&parsed_viewer_events(&press_a), ms(7));
        assert!(app.gestures.accelerated());
        app.process_viewer_events(
            &parsed_viewer_events(&[egui::Event::WindowFocused(false)]),
            ms(8),
        );
        assert!(!app.gestures.accelerated());
        app.process_viewer_events(&parsed_viewer_events(&release_a), ms(9));
        assert!(!app.gestures.accelerated());

        // Series switch and returning to picker reset A too.
        app.process_viewer_events(&parsed_viewer_events(&press_a), ms(10));
        assert!(app.gestures.accelerated());
        let next = [key_event(
            egui::Key::Period,
            Some(egui::Key::Period),
            true,
            egui::Modifiers::SHIFT,
        )];
        dispatch_viewer_events(&mut app, &next, ms(11));
        assert!(!app.gestures.accelerated());
        app.process_viewer_events(&parsed_viewer_events(&press_a), ms(12));
        assert!(app.gestures.accelerated());
        app.return_to_picker(&ctx);
        assert!(!app.gestures.accelerated());
    }

    #[test]
    fn windows_dialog_validates_all_cells_and_resets_draft_only() {
        let defaults = WindowLevels::default();
        let mut dialog = WindowsDialog::new(&defaults);
        assert_eq!(dialog.parsed(), Ok(defaults.clone()));

        // Width bounds and temporary empty/minus input.
        for bad in ["", " ", "-", "-1", "0", "32001", "+10", "1.5"] {
            dialog.rows[1].width = bad.into();
            let issue = dialog.parsed().expect_err(bad);
            assert_eq!(issue.slot, WindowSlot::Two);
            assert_eq!(issue.field, WindowField::Width);
            assert!(dialog.rows[1]
                .cell_issue(WindowSlot::Two, WindowField::Width)
                .is_some());
        }
        for good in ["1", "32000", " 400 "] {
            dialog.rows[1].width = good.into();
            assert!(dialog.parsed().is_ok(), "{good:?}");
        }

        // Center bounds including W=1, C<0.
        dialog.rows[0].width = "1".into();
        for bad in ["", " ", "-", "--1", "32001", "-32001", "+5", "1.5"] {
            dialog.rows[0].center = bad.into();
            let issue = dialog.parsed().expect_err(bad);
            assert_eq!(issue.slot, WindowSlot::One);
            assert_eq!(issue.field, WindowField::Center);
        }
        for good in ["-32000", "32000", "-1", "-2", "0"] {
            dialog.rows[0].center = good.into();
            let parsed = dialog.parsed().expect(good);
            assert_eq!(parsed.level(WindowSlot::One).width(), 1);
            assert_eq!(
                parsed.level(WindowSlot::One).center(),
                good.trim().parse::<i32>().unwrap()
            );
        }

        // Names: trimmed non-empty, at most 40 Unicode chars, single line,
        // no control characters; spaces and punctuation stay inside.
        dialog.rows[0].name = "  Мягкие ткани, 1/2 = тест  ".into();
        dialog.rows[0].width = "400".into();
        dialog.rows[0].center = "40".into();
        assert_eq!(
            dialog.parsed().unwrap().level(WindowSlot::One).name(),
            "Мягкие ткани, 1/2 = тест"
        );
        dialog.rows[0].name = "ж".repeat(40);
        assert!(dialog.parsed().is_ok());
        for bad in [
            String::new(),
            "   ".into(),
            "ж".repeat(41),
            "две\nстроки".into(),
            "\r".into(),
            "таб\tвнутри".into(),
            "звонок\u{0007}".into(),
        ] {
            dialog.rows[0].name = bad.clone();
            let issue = dialog.parsed().expect_err(&bad);
            assert_eq!(issue.field, WindowField::Name);
            assert_eq!(issue.slot, WindowSlot::One);
            assert!(issue.text().contains("Строка 1"));
        }

        // "По умолчанию" replaces only the draft; no partial apply happens.
        dialog.rows[0].name = "ошибка\n".into();
        dialog.rows[1].width = "0".into();
        dialog.rows[2].center = "-".into();
        assert!(dialog.parsed().is_err());
        assert!(dialog
            .cell_issue(WindowSlot::One, WindowField::Name)
            .is_some());
        assert!(dialog
            .cell_issue(WindowSlot::Two, WindowField::Width)
            .is_some());
        assert!(dialog
            .cell_issue(WindowSlot::Three, WindowField::Center)
            .is_some());
        dialog.reset_defaults();
        assert_eq!(dialog.parsed(), Ok(defaults.clone()));

        let custom = WindowLevels::from_array([
            WindowLevel::new("Своё окно", 1600, -550).unwrap(),
            defaults.level(WindowSlot::Two).clone(),
            defaults.level(WindowSlot::Three).clone(),
            defaults.level(WindowSlot::Four).clone(),
        ]);
        dialog = WindowsDialog::new(&custom);
        dialog.reset_defaults();
        assert_eq!(dialog.parsed(), Ok(defaults));
        assert_ne!(dialog.parsed(), Ok(custom));
    }

    #[test]
    fn f2_opens_in_allowed_states_ignores_repeat_and_not_loading() {
        let ctx = egui::Context::default();
        let f2 = [press(egui::Key::F2, Some(egui::Key::F2))];
        let repeat_f2 = [repeat_key_event(egui::Key::F2, Some(egui::Key::F2))];

        let mut pending = directory_app(2);
        // Directory with only a pending first slice is loading-like: no F2.
        assert!(!pending.can_open_windows());
        let early = pending.process_early_input(&f2, ms(0), &ctx);
        assert!(!early.blocking);
        assert!(pending.windows_modal.is_none());

        // Shown series opens, repeat neither opens nor closes, press toggles.
        let mut app = directory_app(2);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        assert!(app.can_open_windows());
        let early = app.process_early_input(&repeat_f2, ms(1), &ctx);
        assert!(!early.blocking);
        assert!(app.windows_modal.is_none());
        let early = app.process_early_input(&f2, ms(2), &ctx);
        assert!(early.blocking);
        assert!(app.windows_modal.is_some());
        let early = app.process_early_input(&repeat_f2, ms(3), &ctx);
        assert!(early.blocking);
        assert!(app.windows_modal.is_some());
        let early = app.process_early_input(&f2, ms(4), &ctx);
        assert!(early.blocking);
        assert!(!early.close_window);
        assert!(app.windows_modal.is_none());

        // Picker, synthetic and single CT open F2; loading and error do not.
        app.state = ViewState::Picker;
        assert!(app.can_open_windows());
        app.process_early_input(&f2, ms(5), &ctx);
        assert!(app.windows_modal.is_some());
        app.close_windows_dialog(&ctx);

        let frame = FrameState::new();
        let width = frame.image().display_width();
        let height = frame.image().display_height();
        app.state = ViewState::Synthetic(LoadedView {
            frame: frame.clone(),
            texture: ctx.load_texture("f2-syn", gray_image(&frame), egui::TextureOptions::LINEAR),
        });
        app.camera.reset_fit(width, height);
        assert!(app.can_open_windows());
        app.process_early_input(&f2, ms(6), &ctx);
        assert!(app.windows_modal.is_some());
        app.close_windows_dialog(&ctx);

        let image = kddv_native::frame::Image::new(2, 2, [1.0, 1.0], vec![0.0; 4]).unwrap();
        app.apply_loaded_target(&ctx, LoadedTarget::File(Ok(image)));
        assert!(matches!(app.state, ViewState::Image(_)));
        app.process_early_input(&f2, ms(7), &ctx);
        assert!(app.windows_modal.is_some());
        app.close_windows_dialog(&ctx);

        app.state = ViewState::Loading;
        assert!(!app.can_open_windows());
        let early = app.process_early_input(&f2, ms(8), &ctx);
        assert!(!early.blocking);
        assert!(app.windows_modal.is_none());
        app.state = ViewState::Error {
            message: LoadError::Io.message(),
            skipped: None,
        };
        assert!(!app.can_open_windows());
        let early = app.process_early_input(&f2, ms(9), &ctx);
        assert!(!early.blocking);
        assert!(app.windows_modal.is_none());
    }

    #[test]
    fn windows_modal_blocks_viewer_and_picker_input_and_never_stacks() {
        let ctx = egui::Context::default();
        let mut app = directory_app(16);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        let frame = FrameState::new();
        if let ViewState::Directory(directory) = &mut app.state {
            directory.shown = Some(LoadedView {
                frame: frame.clone(),
                texture: ctx.load_texture(
                    "f2-block-dir",
                    gray_image(&frame),
                    egui::TextureOptions::LINEAR,
                ),
            });
        }
        let area_min = app.view_geometry.unwrap().area.min;
        let centre = egui::pos2(area_min.x + 400.0, area_min.y + 300.0);

        let press_k = [press(egui::Key::K, Some(egui::Key::K))];
        let early = app.process_early_input(&press_k, ms(0), &ctx);
        assert!(!early.blocking);
        assert_eq!(requested_position(&app).slice, 1);
        assert!(app.gestures.is_active());
        app.process_pointer_events(
            &[pointer_button(centre, egui::PointerButton::Secondary, true)],
            ms(1),
        );
        assert!(app.pointer_gesture.is_some());

        let f2 = [press(egui::Key::F2, Some(egui::Key::F2))];
        let early = app.process_early_input(&f2, ms(2), &ctx);
        assert!(early.blocking);
        assert!(app.windows_modal.is_some());
        assert!(!app.gestures.is_active());
        assert!(app.pointer_gesture.is_none());
        assert!(app.scroll_trace.flush().is_empty());

        let slot_before = app.window_slot;
        let slice_before = requested_position(&app).slice;
        let camera_before = app.camera;
        let blocked = [
            press(egui::Key::J, Some(egui::Key::J)),
            press(egui::Key::K, Some(egui::Key::K)),
            press(egui::Key::ArrowDown, Some(egui::Key::ArrowDown)),
            press(egui::Key::Num1, Some(egui::Key::Num1)),
            press(egui::Key::Num2, Some(egui::Key::Num2)),
            press(egui::Key::Num3, Some(egui::Key::Num3)),
            press(egui::Key::Num4, Some(egui::Key::Num4)),
            press(egui::Key::F1, Some(egui::Key::F1)),
            press(egui::Key::F12, Some(egui::Key::F12)),
            press(egui::Key::F5, Some(egui::Key::F5)),
            wheel(-1.0, egui::Modifiers::NONE),
            pointer_button(centre, egui::PointerButton::Secondary, true),
            pointer_moved(egui::pos2(centre.x, centre.y - 100.0)),
        ];
        let early = app.process_early_input(&blocked, ms(3), &ctx);
        assert!(early.blocking);
        assert!(!early.close_window);
        assert_eq!(requested_position(&app).slice, slice_before);
        assert_eq!(app.window_slot, slot_before);
        assert_eq!(app.camera, camera_before);
        assert!(app.pointer_gesture.is_none());
        assert!(!app.gestures.is_active());
        assert!(app.windows_modal.is_some());
        assert!(app.help_modal.is_none());
        assert!(app.settings_modal.is_none());
        assert_eq!(app.auto_scroll_step(ms(120)), None);

        // Closing via F2 still blocks the closing frame and does not exit.
        let early = app.process_early_input(&f2, ms(4), &ctx);
        assert!(early.blocking);
        assert!(!early.close_window);
        assert!(app.windows_modal.is_none());
        assert_eq!(requested_position(&app).slice, slice_before);
        assert!(!app.gestures.is_active());

        // F2 is swallowed while F1/F12 is open, and F1/F12 are swallowed by F2.
        let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];
        for opener in [egui::Key::F1, egui::Key::F12] {
            let event = [press(opener, Some(opener))];
            let early = app.process_early_input(&event, ms(5), &ctx);
            assert!(early.blocking);
            let early = app.process_early_input(&f2, ms(6), &ctx);
            assert!(early.blocking);
            assert!(app.windows_modal.is_none());
            if opener == egui::Key::F1 {
                assert!(app.help_modal.is_some());
                assert!(app.settings_modal.is_none());
            } else {
                assert!(app.settings_modal.is_some());
                assert!(app.help_modal.is_none());
            }
            app.process_early_input(&esc, ms(7), &ctx);
            assert!(app.help_modal.is_none());
            assert!(app.settings_modal.is_none());

            let early = app.process_early_input(&f2, ms(8), &ctx);
            assert!(early.blocking);
            assert!(app.windows_modal.is_some());
            let other = if opener == egui::Key::F1 {
                [press(egui::Key::F12, Some(egui::Key::F12))]
            } else {
                [press(egui::Key::F1, Some(egui::Key::F1))]
            };
            let early = app.process_early_input(&other, ms(9), &ctx);
            assert!(early.blocking);
            assert!(app.windows_modal.is_some());
            assert!(app.help_modal.is_none());
            assert!(app.settings_modal.is_none());
            app.process_early_input(&esc, ms(10), &ctx);
            assert!(app.windows_modal.is_none());
        }
        assert!(!matches!(app.state, ViewState::Picker));
        assert_eq!(requested_position(&app).slice, slice_before);
    }

    #[test]
    fn f2_in_picker_blocks_digits_and_enter_without_opening_files() {
        let ctx = egui::Context::default();
        let dir = TestDir::new("windows-picker");
        let file = dir.path().join("one.dcm");
        std::fs::write(&file, b"not a dicom, only a listing entry").expect("write file");
        let mut app = directory_app(2);
        app.state = ViewState::Picker;
        app.picker = PickerModel::new(dir.path().clone());
        let id = app.picker.request(dir.path().clone());
        assert!(app.picker.apply_result(
            id,
            Ok(vec![kddv_native::picker::Entry {
                name: "one.dcm".into(),
                path: file,
                kind: kddv_native::picker::EntryKind::File,
            }])
        ));
        assert_eq!(app.picker.selected(), Some(0));
        let windows_file = dir.path().join("windows.conf");
        app.windows_path = Some(windows_file.clone());

        let f2 = [press(egui::Key::F2, Some(egui::Key::F2))];
        let early = app.process_early_input(&f2, ms(0), &ctx);
        assert!(early.blocking);
        assert!(app.windows_modal.is_some());

        for digit in [
            egui::Key::Num1,
            egui::Key::Num2,
            egui::Key::Num3,
            egui::Key::Num4,
        ] {
            let events = [press(digit, Some(digit))];
            let early = app.process_early_input(&events, ms(1), &ctx);
            assert!(early.blocking);
            assert!(!early.close_window);
            assert!(matches!(app.state, ViewState::Picker));
            assert_eq!(app.picker.current_path(), dir.path());
            assert!(app.windows_modal.is_some());
        }

        // Enter is saved as an apply flag, not as picker activation, and the
        // post-draw apply includes the last draft edit.
        let enter = [press(egui::Key::Enter, Some(egui::Key::Enter))];
        let early = app.process_early_input(&enter, ms(2), &ctx);
        assert!(early.blocking);
        assert!(early.apply_windows);
        assert!(!early.apply_settings);
        {
            let dialog = app.windows_modal.as_mut().expect("dialog open");
            dialog.rows[1].width = "1600".into();
            dialog.rows[1].center = "-550".into();
        }
        assert!(app.try_apply_windows());
        assert!(matches!(app.state, ViewState::Picker));
        assert_eq!(app.picker.current_path(), dir.path());
        assert!(app.windows_modal.is_none());
        let saved = settings::load_windows_from(&windows_file);
        assert_eq!(saved.level(WindowSlot::Two).width(), 1600);
        assert_eq!(saved.level(WindowSlot::Two).center(), -550);

        // Invalid draft is rejected as a whole: no file write, old values stay.
        let previous = app.window_levels.clone();
        let before = std::fs::read(&windows_file).expect("saved file");
        app.process_early_input(&f2, ms(3), &ctx);
        {
            let dialog = app.windows_modal.as_mut().expect("dialog open");
            dialog.rows[0].name = "новое имя".into();
            dialog.rows[2].width = "0".into();
        }
        let early = app.process_early_input(&enter, ms(4), &ctx);
        assert!(early.apply_windows);
        assert!(!app.try_apply_windows());
        assert!(app.windows_modal.is_some());
        let error = app.windows_modal.as_ref().unwrap().error.unwrap();
        assert!(
            matches!(error, WindowsDialogError::Field(issue) if issue.slot == WindowSlot::Three && issue.field == WindowField::Width)
        );
        assert_eq!(app.window_levels, previous);
        assert_eq!(std::fs::read(&windows_file).expect("file"), before);
        app.process_early_input(
            &[press(egui::Key::Escape, Some(egui::Key::Escape))],
            ms(5),
            &ctx,
        );
        assert!(app.windows_modal.is_none());
    }

    #[test]
    fn windows_apply_edit_rules_preserve_camera_and_late_frames() {
        let ctx = egui::Context::default();
        let dir = TestDir::new("windows-apply");
        let windows_file = dir.path().join("windows.conf");
        let scroll_file = dir.path().join("scroll.conf");
        let mut app = directory_app_with_series(&[4, 3]);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        app.windows_path = Some(windows_file.clone());
        app.settings_path = Some(scroll_file.clone());

        let image =
            kddv_native::frame::Image::new(4, 1, [1.0, 1.0], vec![-1000.0, -2.5, 40.0, 500.0])
                .unwrap();
        let one = default_window_values(WindowSlot::One);
        let frame = FrameState::from_image_with_window(image.clone(), WindowSlot::One, one);
        let pixels_one = frame.pixels().to_vec();
        if let ViewState::Directory(directory) = &mut app.state {
            directory.shown = Some(LoadedView {
                frame,
                texture: ctx.load_texture(
                    "windows-apply-dir",
                    egui::ColorImage::from_gray([4, 1], &pixels_one),
                    egui::TextureOptions::LINEAR,
                ),
            });
        }
        let request = match &mut app.state {
            ViewState::Directory(directory) => directory.session.sync().expect("initial request"),
            _ => panic!("not directory"),
        };
        let outstanding = match &app.state {
            ViewState::Directory(directory) => directory.session.outstanding_id(),
            _ => None,
        };
        assert!(outstanding.is_some());
        if let ViewState::Directory(directory) = &mut app.state {
            // Keep the session from being touched by window edits.
            assert!(directory.session.is_loading());
        }

        // Camera is not fit; applying W/C must not reset it.
        app.camera.reset_fit(4.0, 1.0);
        app.view_geometry = Some(ViewGeometry {
            area: egui::Rect::from_min_size(egui::pos2(0.0, 40.0), egui::vec2(800.0, 600.0)),
            image_width: 4.0,
            image_height: 1.0,
        });
        assert!(app.zoom_camera(1, 2));
        assert!(app.pan_camera(1, 0, 1));
        let camera = app.camera;
        assert_eq!(app.current_window_display(), "Мягкие ткани 400/40");

        // Active slot edit on Enter: post-draw last edit is applied and all
        // rows are saved; shown pixels are recomputed from cached HU.
        let f2 = [press(egui::Key::F2, Some(egui::Key::F2))];
        app.process_early_input(&f2, ms(0), &ctx);
        let enter = [press(egui::Key::Enter, Some(egui::Key::Enter))];
        let early = app.process_early_input(&enter, ms(1), &ctx);
        assert!(early.apply_windows);
        {
            let dialog = app.windows_modal.as_mut().expect("dialog open");
            dialog.rows[0].name = "  Моё окно W=1,C<0  ".into();
            dialog.rows[0].width = "1".into();
            dialog.rows[0].center = "-2".into();
            dialog.rows[1].name = "Лёгкие 2".into();
            dialog.rows[1].width = "1600".into();
            dialog.rows[1].center = "-550".into();
        }
        assert!(app.try_apply_windows());
        assert!(app.windows_modal.is_none());
        assert_eq!(app.window_slot, WindowSlot::One);
        assert_eq!(
            app.window_levels.level(WindowSlot::One).name(),
            "Моё окно W=1,C<0"
        );
        assert_eq!(app.window_levels.level(WindowSlot::Two).width(), 1600);
        assert_eq!(app.window_levels.level(WindowSlot::Two).center(), -550);
        assert_eq!(
            settings::load_windows_from(&windows_file),
            app.window_levels
        );
        assert!(!scroll_file.exists(), "F2 must not touch scroll.conf");
        assert_eq!(app.camera, camera);
        assert_eq!(app.current_window_display(), "Моё окно W=1,C<0 1/-2");
        let expected_pixels = image.render(WindowValues::new(1, -2).unwrap().window());
        if let ViewState::Directory(directory) = &app.state {
            let shown = directory.shown.as_ref().unwrap();
            assert_eq!(shown.frame.slot(), WindowSlot::One);
            assert_eq!(shown.frame.values(), WindowValues::new(1, -2).unwrap());
            assert_eq!(shown.frame.pixels(), expected_pixels.as_slice());
            assert_ne!(shown.frame.pixels(), pixels_one.as_slice());
            assert_eq!(directory.session.outstanding_id(), outstanding);
            assert_eq!(directory.session.requested_position().slice, 0);
        }
        assert_eq!(
            match &app.state {
                ViewState::Directory(directory) => directory.session.generation(),
                _ => 0,
            },
            request.generation
        );

        // Changing only a name does not re-render the active frame.
        let pixels_before = match &app.state {
            ViewState::Directory(directory) => {
                directory.shown.as_ref().unwrap().frame.pixels().to_vec()
            }
            _ => panic!("directory"),
        };
        app.process_early_input(&f2, ms(2), &ctx);
        {
            let dialog = app.windows_modal.as_mut().expect("dialog open");
            dialog.rows[0].name = "Только имя".into();
        }
        let early = app.process_early_input(&enter, ms(3), &ctx);
        assert!(early.apply_windows);
        assert!(app.try_apply_windows());
        assert_eq!(app.current_window_display(), "Только имя 1/-2");
        if let ViewState::Directory(directory) = &app.state {
            let shown = directory.shown.as_ref().unwrap();
            assert_eq!(shown.frame.pixels(), pixels_before.as_slice());
            assert!(!app.apply_window_to_views(WindowSlot::One, app.current_window_values()));
        }

        // Changing only an inactive slot also leaves the active frame alone.
        app.process_early_input(&f2, ms(4), &ctx);
        {
            let dialog = app.windows_modal.as_mut().expect("dialog open");
            dialog.rows[2].width = "2600".into();
            dialog.rows[2].center = "400".into();
        }
        let early = app.process_early_input(&enter, ms(5), &ctx);
        assert!(early.apply_windows);
        assert!(app.try_apply_windows());
        if let ViewState::Directory(directory) = &app.state {
            let shown = directory.shown.as_ref().unwrap();
            assert_eq!(shown.frame.slot(), WindowSlot::One);
            assert_eq!(shown.frame.pixels(), pixels_before.as_slice());
        }

        // A pending late frame arrives with the currently active slot/numbers,
        // and selecting another slot recomputes from cached HU without decode.
        app.set_window_slot(WindowSlot::Three);
        assert_eq!(app.window_slot, WindowSlot::Three);
        assert_eq!(app.camera, camera);
        if let ViewState::Directory(directory) = &app.state {
            let shown = directory.shown.as_ref().unwrap();
            assert_eq!(shown.frame.slot(), WindowSlot::Three);
            assert_eq!(shown.frame.values(), WindowValues::new(2600, 400).unwrap());
            assert_eq!(directory.session.outstanding_id(), outstanding);
        }
        let response = DecodeResponse {
            generation: request.generation,
            id: request.id,
            result: Ok(image.clone()),
        };
        app.finish_decode(&ctx, ms(6), response);
        let three_values = WindowValues::new(2600, 400).unwrap();
        if let ViewState::Directory(directory) = &app.state {
            let shown = directory.shown.as_ref().unwrap();
            assert_eq!(shown.frame.slot(), WindowSlot::Three);
            assert_eq!(shown.frame.values(), three_values);
            assert_eq!(
                shown.frame.pixels(),
                image.render(three_values.window()).as_slice()
            );
        }
        assert_eq!(app.camera, camera);

        // A series switch keeps the slot and numbers; camera resets only for
        // the new shown series as before.
        let next = parsed_viewer_events(&[key_event(
            egui::Key::Period,
            Some(egui::Key::Period),
            true,
            egui::Modifiers::SHIFT,
        )]);
        let (changed, _) = app.process_viewer_events(&next, ms(7));
        assert!(changed);
        assert_eq!(requested_position(&app).series, 1);
        assert_eq!(app.window_slot, WindowSlot::Three);
        app.set_window_slot(WindowSlot::Three);
        if let ViewState::Directory(directory) = &app.state {
            assert_eq!(
                directory.shown.as_ref().unwrap().frame.slot(),
                WindowSlot::Three
            );
            assert_eq!(
                directory.shown.as_ref().unwrap().frame.values(),
                three_values
            );
        }

        // "По умолчанию" changes only the draft; cancel leaves the file alone.
        let saved_custom = app.window_levels.clone();
        let file_before = std::fs::read(&windows_file).expect("file");
        app.process_early_input(&f2, ms(8), &ctx);
        app.windows_modal.as_mut().unwrap().reset_defaults();
        assert_eq!(
            app.windows_modal.as_ref().unwrap().parsed(),
            Ok(WindowLevels::default())
        );
        assert_eq!(app.window_levels, saved_custom);
        app.process_early_input(
            &[press(egui::Key::Escape, Some(egui::Key::Escape))],
            ms(9),
            &ctx,
        );
        assert!(app.windows_modal.is_none());
        assert_eq!(app.window_levels, saved_custom);
        assert_eq!(std::fs::read(&windows_file).expect("file"), file_before);

        // Reset + Apply writes defaults and updates the active frame.
        app.process_early_input(&f2, ms(10), &ctx);
        app.windows_modal.as_mut().unwrap().reset_defaults();
        let early = app.process_early_input(&enter, ms(11), &ctx);
        assert!(early.apply_windows);
        assert!(app.try_apply_windows());
        assert_eq!(app.window_levels, WindowLevels::default());
        assert_eq!(
            settings::load_windows_from(&windows_file),
            WindowLevels::default()
        );
        assert_eq!(app.window_slot, WindowSlot::Three);
        assert_eq!(
            app.current_window_values(),
            default_window_values(WindowSlot::Three)
        );

        // Write failure keeps the existing file and active values, shows a
        // path-free error and keeps the modal open; F12 config is independent.
        let saved = app.window_levels.clone();
        let file_before = std::fs::read(&windows_file).expect("file");
        save_scroll_only(&scroll_file);
        let blocker = dir.path().join("blocker");
        std::fs::write(&blocker, b"x").expect("blocker");
        app.process_early_input(&f2, ms(12), &ctx);
        {
            let dialog = app.windows_modal.as_mut().expect("dialog open");
            dialog.rows[0].width = "500".into();
        }
        app.windows_path = Some(blocker.join("windows.conf"));
        let early = app.process_early_input(&enter, ms(13), &ctx);
        assert!(early.apply_windows);
        assert!(!app.try_apply_windows());
        let dialog = app.windows_modal.as_ref().expect("still open");
        let error = dialog.error.expect("save error").text();
        assert_eq!(error, WINDOWS_SAVE_ERROR);
        assert!(!error.contains('/'));
        assert!(!error.contains('\\'));
        assert_eq!(app.window_levels, saved);
        assert_eq!(std::fs::read(&windows_file).expect("old file"), file_before);
        assert_eq!(settings::load_from(&scroll_file), ViewerSettings::default());
    }

    fn save_scroll_only(path: &std::path::Path) {
        settings::save_to(path, ViewerSettings::default()).expect("save scroll");
    }

    fn w_press_on_physical_key() -> egui::Event {
        // Logical key from another layout, physical position is W.
        key_event(
            egui::Key::Z,
            Some(egui::Key::W),
            true,
            egui::Modifiers::NONE,
        )
    }

    fn w_release_on_physical_key() -> egui::Event {
        key_event(
            egui::Key::Z,
            Some(egui::Key::W),
            false,
            egui::Modifiers::NONE,
        )
    }

    fn w_repeat_on_physical_key() -> egui::Event {
        repeat_key_event(egui::Key::W, Some(egui::Key::W))
    }

    fn shown_frame(app: &KddvApp) -> &FrameState {
        match &app.state {
            ViewState::Directory(directory) => {
                &directory.shown.as_ref().expect("shown frame").frame
            }
            ViewState::Synthetic(view) | ViewState::Image(view) => &view.frame,
            _ => panic!("no shown frame"),
        }
    }

    fn shown_pixels(app: &KddvApp) -> Vec<u8> {
        shown_frame(app).pixels().to_vec()
    }

    fn current_outstanding(app: &KddvApp) -> Option<u64> {
        match &app.state {
            ViewState::Directory(directory) => directory.session.outstanding_id(),
            _ => None,
        }
    }

    fn sync_current_request(app: &mut KddvApp, now: Duration) {
        app.sync_directory_now(now, None);
    }

    #[test]
    fn w_held_drag_changes_window_from_anchor_and_repeat_or_release_stops_it() {
        let mut app = directory_app(4);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        let request = match &mut app.state {
            ViewState::Directory(directory) => directory.session.sync().expect("initial request"),
            _ => panic!("not directory"),
        };
        let outstanding = current_outstanding(&app);
        assert_eq!(outstanding, Some(request.id));
        let area = app.view_geometry.unwrap().area;
        let start = egui::pos2(area.min.x + 100.0, area.min.y + 100.0);
        let right = egui::pos2(start.x + 10.0, start.y);
        let diagonal = egui::pos2(start.x + 10.0, start.y + 5.0);
        let camera = app.camera;
        let slice_before = requested_position(&app).slice;
        let pixels_before = shown_pixels(&app);
        let generation_before = app.generation;

        // The pointer is known before W is pressed; pressing W alone only
        // anchors the gesture and changes neither numbers nor pixels.
        app.process_pointer_events(&[pointer_moved(start)], ms(0));
        app.process_pointer_events(&[w_press_on_physical_key()], ms(1));
        assert!(app.w_held);
        assert_eq!(
            app.w_anchor,
            Some(WindowDragAnchor {
                pointer: [f64::from(start.x), f64::from(start.y)],
                base: default_window_values(WindowSlot::One),
            })
        );
        assert_eq!(
            app.current_window_values(),
            default_window_values(WindowSlot::One)
        );
        assert_eq!(app.manual_window, None);
        assert_eq!(shown_pixels(&app), pixels_before);
        assert_eq!(app.current_window_display(), "Мягкие ткани 400/40");

        // Horizontal motion widens, vertical raises center: 4 units per point.
        app.process_pointer_events(&[pointer_moved(right)], ms(2));
        let widened = WindowValues::new(440, 40).unwrap();
        assert_eq!(app.current_window_values(), widened);
        assert_eq!(app.manual_window, Some(widened));
        assert_eq!(app.current_window_display(), "Мягкие ткани 440/40");
        assert_eq!(shown_frame(&app).slot(), WindowSlot::One);
        assert_eq!(shown_frame(&app).values(), widened);
        let expected = frame::synthetic_image().render(widened.window());
        assert_eq!(shown_pixels(&app), expected);
        assert_ne!(shown_pixels(&app), pixels_before);
        assert!(!app.gestures.is_active());
        assert!(app.gestures.next_due().is_none());
        assert_eq!(app.camera, camera);
        assert_eq!(requested_position(&app).slice, slice_before);
        assert_eq!(current_outstanding(&app), outstanding);
        assert_eq!(app.generation, generation_before);
        assert!(app.auto_scroll_step(ms(100)).is_none());
        assert!(app.scroll_trace.flush().is_empty());

        app.process_pointer_events(&[pointer_moved(diagonal)], ms(3));
        let diagonal_values = WindowValues::new(440, 60).unwrap();
        assert_eq!(app.current_window_values(), diagonal_values);
        assert_eq!(
            shown_pixels(&app),
            frame::synthetic_image().render(diagonal_values.window())
        );

        // A movement that rounds to the same integers changes nothing and
        // does not touch the cached frame or presets.
        let pixels_440_60 = shown_pixels(&app);
        app.process_pointer_events(
            &[pointer_moved(egui::pos2(
                diagonal.x + 0.1,
                diagonal.y + 0.1,
            ))],
            ms(4),
        );
        assert_eq!(app.current_window_values(), diagonal_values);
        assert_eq!(app.manual_window, Some(diagonal_values));
        assert_eq!(shown_pixels(&app), pixels_440_60);
        assert_eq!(app.window_levels, WindowLevels::default());

        // Releasing W ends the gesture; later mouse movement changes nothing.
        app.process_pointer_events(&[w_release_on_physical_key()], ms(5));
        assert!(!app.w_held);
        assert!(app.w_anchor.is_none());
        app.process_pointer_events(
            &[pointer_moved(egui::pos2(start.x - 50.0, start.y - 50.0))],
            ms(6),
        );
        assert_eq!(app.current_window_values(), diagonal_values);

        // A fresh press anchors from the current manual values, not presets.
        app.process_pointer_events(&[pointer_moved(start)], ms(7));
        app.process_pointer_events(&[w_press_on_physical_key()], ms(8));
        app.process_pointer_events(&[pointer_moved(right)], ms(9));
        let from_manual = WindowValues::new(480, 60).unwrap();
        assert_eq!(app.current_window_values(), from_manual);
        assert_eq!(app.manual_window, Some(from_manual));
        assert_eq!(app.current_window_display(), "Мягкие ткани 480/60");

        // System repeat W never starts or re-anchors the gesture.
        app.process_pointer_events(&[w_release_on_physical_key()], ms(10));
        app.process_pointer_events(&[w_repeat_on_physical_key()], ms(11));
        assert!(!app.w_held);
        assert!(app.w_anchor.is_none());
        app.process_pointer_events(
            &[pointer_moved(egui::pos2(start.x + 30.0, start.y + 30.0))],
            ms(12),
        );
        assert_eq!(app.current_window_values(), from_manual);
        assert_eq!(app.window_levels, WindowLevels::default());
        assert_eq!(current_outstanding(&app), outstanding);
    }

    #[test]
    fn w_held_owns_mouse_buttons_and_wheel_and_cancels_started_capture() {
        let ctx = egui::Context::default();
        let mut app = directory_app(4);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        let area = app.view_geometry.unwrap().area;
        let start = egui::pos2(area.min.x + 100.0, area.min.y + 100.0);
        app.process_pointer_events(&[pointer_moved(start)], ms(0));

        // Begin a right-button zoom capture, then press W: capture is dropped.
        app.process_pointer_events(
            &[pointer_button(start, egui::PointerButton::Secondary, true)],
            ms(1),
        );
        assert!(matches!(
            app.pointer_gesture,
            Some(PointerGesture::Zoom { .. })
        ));
        app.process_pointer_events(&[w_press_on_physical_key()], ms(2));
        assert!(app.w_held);
        assert!(app.pointer_gesture.is_none());
        let camera_initial = app.camera;
        app.process_pointer_events(&[pointer_moved(egui::pos2(start.x + 10.0, start.y))], ms(3));
        assert_eq!(
            app.current_window_values(),
            WindowValues::new(440, 40).unwrap()
        );
        assert_eq!(app.camera, camera_initial, "W drag must not zoom");

        // Left and right buttons, middle drag/double click and wheel do not
        // slice, zoom, pan or reset the camera while W is held.
        let camera_before_buttons = app.camera;
        let slice_before = requested_position(&app).slice;
        app.process_pointer_events(
            &[
                pointer_button(start, egui::PointerButton::Primary, true),
                pointer_moved(egui::pos2(start.x, start.y + 200.0)),
                pointer_button(
                    egui::pos2(start.x, start.y + 200.0),
                    egui::PointerButton::Primary,
                    false,
                ),
                pointer_button(start, egui::PointerButton::Secondary, true),
                pointer_moved(egui::pos2(start.x, start.y - 100.0)),
                pointer_button(
                    egui::pos2(start.x, start.y - 100.0),
                    egui::PointerButton::Secondary,
                    false,
                ),
                pointer_button(start, egui::PointerButton::Middle, true),
                pointer_moved(egui::pos2(start.x + 30.0, start.y)),
                pointer_button(
                    egui::pos2(start.x + 30.0, start.y),
                    egui::PointerButton::Middle,
                    false,
                ),
            ],
            ms(4),
        );
        assert_eq!(requested_position(&app).slice, slice_before);
        assert_eq!(app.camera, camera_before_buttons);
        assert!(app.pointer_gesture.is_none());
        assert!(app.last_middle_click.is_none());
        // Moves still update W/C from the original anchor; buttons never
        // started gestures and the final pointer position is start + 30 in X.
        assert_eq!(
            app.current_window_values(),
            WindowValues::new(520, 40).unwrap()
        );

        let slice_with_w = requested_position(&app).slice;
        let early = app.process_early_input(&[wheel(-1.0, egui::Modifiers::NONE)], ms(5), &ctx);
        assert!(!early.blocking);
        assert_eq!(requested_position(&app).slice, slice_with_w);
        assert_eq!(app.camera, camera_before_buttons);

        // After W is released ordinary wheel, right-button zoom and left drag
        // continue to work; none changes W/C.
        app.process_pointer_events(&[w_release_on_physical_key()], ms(6));
        let values_after_w = app.current_window_values();
        let early = app.process_early_input(&[wheel(-1.0, egui::Modifiers::NONE)], ms(7), &ctx);
        assert!(!early.blocking);
        assert_eq!(requested_position(&app).slice, slice_with_w + 1);
        assert_eq!(app.current_window_values(), values_after_w);

        let camera_before_zoom = app.camera;
        app.process_pointer_events(
            &[
                pointer_button(start, egui::PointerButton::Secondary, true),
                pointer_moved(egui::pos2(start.x, start.y - 100.0)),
                pointer_button(
                    egui::pos2(start.x, start.y - 100.0),
                    egui::PointerButton::Secondary,
                    false,
                ),
            ],
            ms(8),
        );
        assert_ne!(app.camera, camera_before_zoom, "right zoom works after W");
        assert_eq!(app.current_window_values(), values_after_w);

        let slice_before_drag = requested_position(&app).slice;
        app.process_pointer_events(
            &[
                pointer_button(start, egui::PointerButton::Primary, true),
                pointer_moved(egui::pos2(start.x, start.y + 100.0)),
                pointer_button(
                    egui::pos2(start.x, start.y + 100.0),
                    egui::PointerButton::Primary,
                    false,
                ),
            ],
            ms(9),
        );
        assert!(
            requested_position(&app).slice > slice_before_drag,
            "left click drag scrolls after W release"
        );
        assert_eq!(app.current_window_values(), values_after_w);
    }

    #[test]
    fn w_drag_outside_area_pauses_and_returning_reanchors_without_jump() {
        let mut app = directory_app(4);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        let area = app.view_geometry.unwrap().area;
        let outside = egui::pos2(area.min.x - 5.0, area.min.y - 5.0);
        let inside_a = egui::pos2(area.min.x + 100.0, area.min.y + 100.0);
        let inside_b = egui::pos2(area.min.x + 300.0, area.min.y + 300.0);

        app.process_pointer_events(&[pointer_moved(outside)], ms(0));
        app.process_pointer_events(&[w_press_on_physical_key()], ms(1));
        assert!(app.w_held);
        assert!(app.w_anchor.is_none());
        assert_eq!(
            app.current_window_values(),
            default_window_values(WindowSlot::One)
        );

        // First point inside becomes the anchor without a jump.
        app.process_pointer_events(&[pointer_moved(inside_a)], ms(2));
        assert_eq!(
            app.w_anchor,
            Some(WindowDragAnchor {
                pointer: [f64::from(inside_a.x), f64::from(inside_a.y)],
                base: default_window_values(WindowSlot::One),
            })
        );
        assert_eq!(
            app.current_window_values(),
            default_window_values(WindowSlot::One)
        );
        app.process_pointer_events(
            &[pointer_moved(egui::pos2(
                inside_a.x + 10.0,
                inside_a.y + 5.0,
            ))],
            ms(3),
        );
        let corrected = WindowValues::new(440, 60).unwrap();
        assert_eq!(app.current_window_values(), corrected);

        // Leaving the image pauses without changing numbers; returning creates
        // a new anchor from the current values, so there is no jump.
        app.process_pointer_events(&[pointer_moved(outside)], ms(4));
        assert!(app.w_anchor.is_none());
        assert_eq!(app.current_window_values(), corrected);
        app.process_pointer_events(&[pointer_moved(inside_b)], ms(5));
        assert_eq!(
            app.w_anchor,
            Some(WindowDragAnchor {
                pointer: [f64::from(inside_b.x), f64::from(inside_b.y)],
                base: corrected,
            })
        );
        assert_eq!(app.current_window_values(), corrected);
        app.process_pointer_events(
            &[pointer_moved(egui::pos2(inside_b.x + 5.0, inside_b.y))],
            ms(6),
        );
        assert_eq!(
            app.current_window_values(),
            WindowValues::new(460, 60).unwrap()
        );

        // PointerGone also clears the anchor; returning inside re-anchors.
        app.process_pointer_events(&[egui::Event::PointerGone], ms(7));
        assert!(app.w_anchor.is_none());
        app.process_pointer_events(&[pointer_moved(inside_a)], ms(8));
        assert!(app.w_anchor.is_some());
        assert_eq!(
            app.current_window_values(),
            WindowValues::new(460, 60).unwrap()
        );
        app.process_pointer_events(&[w_release_on_physical_key()], ms(9));
    }

    #[test]
    fn without_w_mouse_gestures_and_shift_lmb_leave_window_unchanged() {
        let ctx = egui::Context::default();
        let mut app = directory_app(4);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        let area = app.view_geometry.unwrap().area;
        let start = egui::pos2(area.min.x + 100.0, area.min.y + 100.0);
        let values = default_window_values(WindowSlot::One);
        let pixels = shown_pixels(&app);

        // Shift + LMB deliberately does not start slice dragging or W/C.
        app.process_pointer_events(
            &[
                pointer_button_with_modifiers(
                    start,
                    egui::PointerButton::Primary,
                    true,
                    egui::Modifiers::SHIFT,
                ),
                pointer_moved(egui::pos2(start.x + 100.0, start.y + 200.0)),
                pointer_button_with_modifiers(
                    egui::pos2(start.x + 100.0, start.y + 200.0),
                    egui::PointerButton::Primary,
                    false,
                    egui::Modifiers::SHIFT,
                ),
            ],
            ms(0),
        );
        assert_eq!(app.current_window_values(), values);
        assert!(app.manual_window.is_none());
        assert_eq!(requested_position(&app).slice, 0);

        // Plain right zoom and middle pan still work and never touch W/C.
        let camera_before = app.camera;
        app.process_pointer_events(
            &[
                pointer_button(start, egui::PointerButton::Secondary, true),
                pointer_moved(egui::pos2(start.x, start.y - 100.0)),
                pointer_button(
                    egui::pos2(start.x, start.y - 100.0),
                    egui::PointerButton::Secondary,
                    false,
                ),
            ],
            ms(1),
        );
        assert_ne!(app.camera, camera_before);
        let camera_after_zoom = app.camera;
        app.process_pointer_events(
            &[
                pointer_button(start, egui::PointerButton::Middle, true),
                pointer_moved(egui::pos2(start.x + 24.0, start.y)),
                pointer_button(
                    egui::pos2(start.x + 24.0, start.y),
                    egui::PointerButton::Middle,
                    false,
                ),
            ],
            ms(2),
        );
        assert_ne!(app.camera, camera_after_zoom);
        assert_eq!(app.current_window_values(), values);
        assert_eq!(shown_pixels(&app), pixels);

        // Plain left drag scrolls and wheel scrolls; W/C stays put.
        app.process_pointer_events(
            &[
                pointer_button(start, egui::PointerButton::Primary, true),
                pointer_moved(egui::pos2(start.x, start.y + 100.0)),
                pointer_button(
                    egui::pos2(start.x, start.y + 100.0),
                    egui::PointerButton::Primary,
                    false,
                ),
            ],
            ms(3),
        );
        assert_eq!(requested_position(&app).slice, 1);
        app.process_early_input(&[wheel(-1.0, egui::Modifiers::NONE)], ms(4), &ctx);
        assert_eq!(requested_position(&app).slice, 2);
        assert_eq!(app.current_window_values(), values);
        assert!(app.manual_window.is_none());
        assert_eq!(app.window_levels, WindowLevels::default());
    }

    #[test]
    fn w_gesture_is_unavailable_without_frame_and_resets_on_focus_f5_series_and_modals() {
        let ctx = egui::Context::default();
        let mut app = directory_app_with_series(&[4, 3]);

        // No shown frame (loading / error / picker): W does nothing.
        let area = egui::Rect::from_min_size(egui::pos2(10.0, 40.0), egui::vec2(800.0, 600.0));
        let centre = area.center();
        app.process_pointer_events(&[pointer_moved(centre)], ms(0));
        app.process_pointer_events(
            &[
                w_press_on_physical_key(),
                pointer_moved(egui::pos2(centre.x + 20.0, centre.y)),
                w_release_on_physical_key(),
            ],
            ms(1),
        );
        assert!(!app.w_held);
        assert_eq!(
            app.current_window_values(),
            default_window_values(WindowSlot::One)
        );

        install_viewer_geometry(&mut app, 300.0, 400.0);
        let area = app.view_geometry.unwrap().area;
        let start = egui::pos2(area.min.x + 100.0, area.min.y + 100.0);
        let right = egui::pos2(start.x + 10.0, start.y);
        app.process_pointer_events(&[pointer_moved(start)], ms(2));
        app.process_pointer_events(&[w_press_on_physical_key()], ms(3));
        app.process_pointer_events(&[pointer_moved(right)], ms(4));
        let corrected = WindowValues::new(440, 40).unwrap();
        assert_eq!(app.current_window_values(), corrected);
        assert!(app.w_anchor.is_some());

        // Focus loss resets held W and anchor; repeats cannot resume it.
        app.process_pointer_events(&[egui::Event::WindowFocused(false)], ms(5));
        assert!(!app.w_held);
        assert!(app.w_anchor.is_none());
        app.process_pointer_events(&[w_repeat_on_physical_key()], ms(6));
        app.process_pointer_events(&[pointer_moved(egui::pos2(start.x + 20.0, start.y))], ms(7));
        assert_eq!(app.current_window_values(), corrected);
        app.process_pointer_events(&[w_release_on_physical_key()], ms(8));

        // Opening each modal stops W capture; the closing frame still blocks
        // input and the still-held physical W does not resume until a new press.
        for (at, opener) in [
            (10, egui::Key::F1),
            (20, egui::Key::F12),
            (30, egui::Key::F2),
        ] {
            app.process_pointer_events(&[pointer_moved(start)], ms(at));
            app.process_pointer_events(&[w_press_on_physical_key()], ms(at + 1));
            app.process_pointer_events(
                &[pointer_moved(egui::pos2(start.x + 5.0, start.y))],
                ms(at + 2),
            );
            let before_modal = app.current_window_values();
            app.process_pointer_events(
                &[pointer_moved(egui::pos2(start.x + 5.0, start.y))],
                ms(at + 3),
            );
            let slice_before = requested_position(&app).slice;
            let camera_before = app.camera;
            let early = app.process_early_input(&[press(opener, Some(opener))], ms(at + 4), &ctx);
            assert!(early.blocking);
            assert!(!app.w_held);
            assert!(app.w_anchor.is_none());
            assert!(app.pointer_gesture.is_none());
            let blocked = [
                w_press_on_physical_key(),
                pointer_moved(egui::pos2(start.x + 100.0, start.y + 100.0)),
                pointer_button(start, egui::PointerButton::Secondary, true),
                pointer_moved(egui::pos2(start.x + 100.0, start.y - 100.0)),
                wheel(-1.0, egui::Modifiers::NONE),
                press(egui::Key::K, Some(egui::Key::K)),
            ];
            let early = app.process_early_input(&blocked, ms(at + 5), &ctx);
            assert!(early.blocking);
            assert_eq!(app.current_window_values(), before_modal);
            assert_eq!(requested_position(&app).slice, slice_before);
            assert_eq!(app.camera, camera_before);
            assert!(app.pointer_gesture.is_none());
            assert!(app.w_anchor.is_none());
            let close = if opener == egui::Key::F2 {
                [press(egui::Key::Escape, Some(egui::Key::Escape))]
            } else {
                [press(egui::Key::Escape, Some(egui::Key::Escape))]
            };
            let early = app.process_early_input(&close, ms(at + 6), &ctx);
            assert!(early.blocking);
            // Held W from before opening does not resume after closing.
            app.process_pointer_events(
                &[pointer_moved(egui::pos2(start.x + 40.0, start.y))],
                ms(at + 7),
            );
            assert_eq!(app.current_window_values(), before_modal);
            assert!(app.w_anchor.is_none());
            app.process_pointer_events(&[w_release_on_physical_key()], ms(at + 8));
        }

        // A fresh press works after the modal cycle; series change keeps the
        // manual numbers but resets W so an old hold cannot continue.
        app.process_pointer_events(&[pointer_moved(start)], ms(40));
        app.process_pointer_events(&[w_press_on_physical_key()], ms(41));
        app.process_pointer_events(
            &[pointer_moved(egui::pos2(start.x + 15.0, start.y + 5.0))],
            ms(42),
        );
        let before_series = app.current_window_values();
        assert_ne!(before_series, default_window_values(WindowSlot::One));
        let next = parsed_viewer_events(&[key_event(
            egui::Key::Period,
            Some(egui::Key::Period),
            true,
            egui::Modifiers::SHIFT,
        )]);
        let (changed, _) = app.process_viewer_events(&next, ms(43));
        assert!(changed);
        assert_eq!(requested_position(&app).series, 1);
        assert_eq!(app.current_window_values(), before_series);
        assert!(!app.w_held);
        assert!(app.w_anchor.is_none());
        app.process_pointer_events(
            &[pointer_moved(egui::pos2(start.x + 100.0, start.y))],
            ms(44),
        );
        assert_eq!(app.current_window_values(), before_series);
        app.process_pointer_events(&[w_release_on_physical_key()], ms(45));

        // F5 clears the manual window as well as the gesture and picks the
        // active slot's preset again.
        let f5 = [press(egui::Key::F5, Some(egui::Key::F5))];
        app.process_early_input(&f5, ms(46), &ctx);
        assert!(matches!(app.state, ViewState::Picker));
        assert!(app.manual_window.is_none());
        assert_eq!(
            app.current_window_values(),
            default_window_values(WindowSlot::One)
        );
        assert!(!app.w_held);
    }

    #[test]
    fn w_drag_works_on_synthetic_and_single_file_and_not_in_picker_loading_or_error() {
        let ctx = egui::Context::default();
        let mut app = directory_app(4);
        let frame = FrameState::new();
        let width = frame.image().display_width();
        let height = frame.image().display_height();
        app.state = ViewState::Synthetic(LoadedView {
            frame: frame.clone(),
            texture: ctx.load_texture(
                "w-synthetic",
                gray_image(&frame),
                egui::TextureOptions::LINEAR,
            ),
        });
        app.camera.reset_fit(width, height);
        let area = egui::Rect::from_min_size(egui::pos2(10.0, 40.0), egui::vec2(800.0, 600.0));
        app.view_geometry = Some(ViewGeometry {
            area,
            image_width: width,
            image_height: height,
        });
        let start = egui::pos2(area.min.x + 100.0, area.min.y + 100.0);
        app.process_pointer_events(&[pointer_moved(start)], ms(0));
        app.process_pointer_events(&[w_press_on_physical_key()], ms(1));
        app.process_pointer_events(
            &[pointer_moved(egui::pos2(start.x + 10.0, start.y + 5.0))],
            ms(2),
        );
        let manual = WindowValues::new(440, 60).unwrap();
        assert_eq!(app.current_window_values(), manual);
        assert_eq!(shown_frame(&app).values(), manual);
        assert_eq!(app.manual_window, Some(manual));
        app.process_pointer_events(&[w_release_on_physical_key()], ms(3));

        // Single CT file also supports held-W correction.
        let image = kddv_native::frame::Image::new(2, 1, [1.0, 1.0], vec![0.0, 100.0]).unwrap();
        app.apply_loaded_target(&ctx, LoadedTarget::File(Ok(image)));
        assert!(matches!(app.state, ViewState::Image(_)));
        assert_eq!(app.manual_window, None);
        let width = shown_frame(&app).image().display_width();
        let height = shown_frame(&app).image().display_height();
        app.view_geometry = Some(ViewGeometry {
            area,
            image_width: width,
            image_height: height,
        });
        app.process_pointer_events(&[pointer_moved(start)], ms(4));
        app.process_pointer_events(&[w_press_on_physical_key()], ms(5));
        app.process_pointer_events(&[pointer_moved(egui::pos2(start.x, start.y + 10.0))], ms(6));
        assert_eq!(
            app.current_window_values(),
            WindowValues::new(400, 80).unwrap()
        );
        assert_eq!(
            shown_frame(&app).values(),
            WindowValues::new(400, 80).unwrap()
        );
        app.process_pointer_events(&[w_release_on_physical_key()], ms(7));

        // Picker, loading and error screens never start the gesture.
        for state in [
            ViewState::Picker,
            ViewState::Loading,
            ViewState::Error {
                message: LoadError::Io.message(),
                skipped: None,
            },
        ] {
            app.state = state;
            app.view_geometry = Some(ViewGeometry {
                area,
                image_width: width,
                image_height: height,
            });
            app.apply_manual_window(WindowValues::new(500, 50).unwrap());
            let before = app.current_window_values();
            app.process_pointer_events(
                &[
                    pointer_moved(start),
                    w_press_on_physical_key(),
                    pointer_moved(egui::pos2(start.x + 30.0, start.y)),
                    w_release_on_physical_key(),
                ],
                ms(8),
            );
            assert!(!app.w_held);
            assert_eq!(app.current_window_values(), before);
        }
    }

    #[test]
    fn manual_window_survives_navigation_late_frames_and_errors_and_resets_by_rules() {
        let ctx = egui::Context::default();
        let dir = TestDir::new("manual-window");
        let windows_file = dir.path().join("windows.conf");
        let scroll_file = dir.path().join("scroll.conf");
        let mut app = directory_app_with_series(&[4, 3]);
        install_viewer_geometry(&mut app, 300.0, 400.0);
        app.windows_path = Some(windows_file.clone());
        app.settings_path = Some(scroll_file.clone());
        let image =
            kddv_native::frame::Image::new(4, 1, [1.0, 1.0], vec![-1000.0, 40.0, 200.0, 500.0])
                .unwrap();
        let request = match &mut app.state {
            ViewState::Directory(directory) => directory.session.sync().expect("initial request"),
            _ => panic!("not directory"),
        };
        let area = app.view_geometry.unwrap().area;
        let start = egui::pos2(area.min.x + 100.0, area.min.y + 100.0);
        app.process_pointer_events(&[pointer_moved(start)], ms(0));
        app.process_pointer_events(&[w_press_on_physical_key()], ms(1));
        app.process_pointer_events(
            &[pointer_moved(egui::pos2(start.x + 10.0, start.y + 5.0))],
            ms(2),
        );
        app.process_pointer_events(&[w_release_on_physical_key()], ms(3));
        let manual = WindowValues::new(440, 60).unwrap();
        assert_eq!(app.current_window_values(), manual);
        assert_eq!(app.manual_window, Some(manual));
        assert_eq!(app.current_window_display(), "Мягкие ткани 440/60");
        assert_eq!(app.window_levels, WindowLevels::default());
        assert!(!windows_file.exists(), "W drag must not write windows.conf");
        assert!(!scroll_file.exists(), "W drag must not write scroll.conf");

        // Camera and resize do not drop the manual window.
        app.camera.reset_fit(4.0, 1.0);
        app.view_geometry = Some(ViewGeometry {
            area: egui::Rect::from_min_size(egui::pos2(0.0, 40.0), egui::vec2(700.0, 500.0)),
            image_width: 4.0,
            image_height: 1.0,
        });
        assert!(app.zoom_camera(1, 2));
        assert!(app.pan_camera(1, 0, 1));
        let camera = app.camera;
        set_view_area_height(&mut app, 420.0);
        assert_eq!(app.current_window_values(), manual);
        assert_eq!(app.manual_window, Some(manual));

        // The already requested late frame renders with the manual values.
        app.finish_decode(
            &ctx,
            ms(4),
            DecodeResponse {
                generation: request.generation,
                id: request.id,
                result: Ok(image.clone()),
            },
        );
        assert_eq!(shown_frame(&app).values(), manual);
        assert_eq!(shown_pixels(&app), image.render(manual.window()).as_slice());

        // Slice navigation keeps the manual window; the next frame uses it.
        let press_k = [press(egui::Key::K, Some(egui::Key::K))];
        let release_k = [key_event(
            egui::Key::K,
            Some(egui::Key::K),
            false,
            egui::Modifiers::NONE,
        )];
        app.process_early_input(&press_k, ms(5), &ctx);
        app.process_early_input(&release_k, ms(6), &ctx);
        assert_eq!(requested_position(&app).slice, 1);
        assert_eq!(app.current_window_values(), manual);
        sync_current_request(&mut app, ms(7));
        let (generation, id) = match &app.state {
            ViewState::Directory(directory) => (
                directory.session.generation(),
                directory.session.outstanding_id().expect("slice request"),
            ),
            _ => panic!("not directory"),
        };
        app.finish_decode(
            &ctx,
            ms(8),
            DecodeResponse {
                generation,
                id,
                result: Ok(image.clone()),
            },
        );
        assert_eq!(shown_frame(&app).values(), manual);
        assert_eq!(app.camera, camera);

        // A decode error keeps the manual window and presets.
        let press_k = [press(egui::Key::K, Some(egui::Key::K))];
        let release_k = [key_event(
            egui::Key::K,
            Some(egui::Key::K),
            false,
            egui::Modifiers::NONE,
        )];
        app.process_early_input(&press_k, ms(9), &ctx);
        app.process_early_input(&release_k, ms(10), &ctx);
        sync_current_request(&mut app, ms(11));
        let (generation, id) = match &app.state {
            ViewState::Directory(directory) => (
                directory.session.generation(),
                directory.session.outstanding_id().expect("slice request"),
            ),
            _ => panic!("not directory"),
        };
        app.finish_decode(
            &ctx,
            ms(12),
            DecodeResponse {
                generation,
                id,
                result: Err(LoadError::Corrupt),
            },
        );
        assert!(match &app.state {
            ViewState::Directory(directory) => directory.shown.is_none(),
            _ => false,
        });
        assert_eq!(app.current_window_values(), manual);
        assert_eq!(app.manual_window, Some(manual));
        assert_eq!(app.window_levels, WindowLevels::default());

        // Series change keeps the manual window and renders the new series
        // with it; the next response is not reset to the preset.
        let next = parsed_viewer_events(&[key_event(
            egui::Key::Period,
            Some(egui::Key::Period),
            true,
            egui::Modifiers::SHIFT,
        )]);
        let (changed, _) = app.process_viewer_events(&next, ms(13));
        assert!(changed);
        assert_eq!(requested_position(&app).series, 1);
        assert_eq!(app.current_window_values(), manual);
        sync_current_request(&mut app, ms(14));
        let (generation, id) = match &app.state {
            ViewState::Directory(directory) => (
                directory.session.generation(),
                directory.session.outstanding_id().expect("series request"),
            ),
            _ => panic!("not directory"),
        };
        app.finish_decode(
            &ctx,
            ms(15),
            DecodeResponse {
                generation,
                id,
                result: Ok(image.clone()),
            },
        );
        assert_eq!(shown_frame(&app).values(), manual);
        assert_eq!(app.window_levels, WindowLevels::default());
        assert!(!windows_file.exists());
        assert!(!scroll_file.exists());

        // A digit selects its slot, clears manual values, and even a repeated
        // press on the active slot restores the saved preset.
        let press2 = [press(egui::Key::Num2, Some(egui::Key::Num2))];
        app.process_early_input(&press2, ms(16), &ctx);
        assert_eq!(app.window_slot, WindowSlot::Two);
        assert_eq!(app.manual_window, None);
        assert_eq!(
            app.current_window_values(),
            default_window_values(WindowSlot::Two)
        );
        assert_eq!(app.current_window_display(), "Лёгкие 1500/-600");
        assert_eq!(
            shown_frame(&app).values(),
            default_window_values(WindowSlot::Two)
        );
        app.apply_manual_window(WindowValues::new(1600, -550).unwrap());
        assert_eq!(
            app.manual_window,
            Some(WindowValues::new(1600, -550).unwrap())
        );
        app.process_early_input(&press2, ms(17), &ctx);
        assert_eq!(app.manual_window, None);
        assert_eq!(
            app.current_window_values(),
            default_window_values(WindowSlot::Two)
        );
        assert_eq!(
            shown_frame(&app).values(),
            default_window_values(WindowSlot::Two)
        );
        app.process_early_input(
            &[press(egui::Key::Num1, Some(egui::Key::Num1))],
            ms(18),
            &ctx,
        );
        assert_eq!(app.window_slot, WindowSlot::One);
        assert_eq!(
            app.current_window_values(),
            default_window_values(WindowSlot::One)
        );

        // F2 opens with saved presets, not the manual window; cancel leaves
        // the manual window untouched, apply clears it and shows the preset.
        app.apply_manual_window(manual);
        let f2 = [press(egui::Key::F2, Some(egui::Key::F2))];
        app.process_early_input(&f2, ms(19), &ctx);
        assert_eq!(
            app.windows_modal.as_ref().expect("F2 open").parsed(),
            Ok(app.window_levels.clone())
        );
        assert_eq!(app.current_window_values(), manual);
        app.process_early_input(
            &[press(egui::Key::Escape, Some(egui::Key::Escape))],
            ms(20),
            &ctx,
        );
        assert_eq!(app.manual_window, Some(manual));
        assert_eq!(app.current_window_values(), manual);
        app.process_early_input(&f2, ms(21), &ctx);
        app.process_early_input(&f2, ms(22), &ctx);
        assert!(app.windows_modal.is_none());
        assert_eq!(app.manual_window, Some(manual));
        assert_eq!(app.current_window_values(), manual);
        app.process_early_input(&f2, ms(23), &ctx);
        app.close_windows_dialog(&ctx);
        assert_eq!(app.manual_window, Some(manual));

        app.process_early_input(&f2, ms(24), &ctx);
        {
            let dialog = app.windows_modal.as_mut().expect("dialog open");
            dialog.rows[0].name = "Мягкие ткани 2".into();
        }
        let enter = [press(egui::Key::Enter, Some(egui::Key::Enter))];
        let early = app.process_early_input(&enter, ms(25), &ctx);
        assert!(early.apply_windows);
        assert!(app.try_apply_windows());
        assert!(app.windows_modal.is_none());
        assert_eq!(app.manual_window, None);
        assert_eq!(
            app.current_window_values(),
            default_window_values(WindowSlot::One)
        );
        assert_eq!(app.current_window_display(), "Мягкие ткани 2 400/40");
        assert_eq!(
            shown_frame(&app).values(),
            default_window_values(WindowSlot::One)
        );
        assert_eq!(
            settings::load_windows_from(&windows_file)
                .level(WindowSlot::One)
                .name(),
            "Мягкие ткани 2"
        );
        assert!(!scroll_file.exists());

        // New study resets manual as well; F5 already covers picker return.
        app.apply_manual_window(manual);
        app.open_study(PathBuf::from("/tmp/new-study"));
        assert_eq!(app.manual_window, None);
        assert_eq!(
            app.current_window_values(),
            default_window_values(WindowSlot::One)
        );
        assert!(!matches!(app.state, ViewState::Directory(_)));
    }

    #[test]
    fn windows_modal_renders_in_small_window() {
        let ctx = egui::Context::default();
        let mut dialog = WindowsDialog::new(&WindowLevels::default());
        let input = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(320.0, 260.0),
            )),
            ..Default::default()
        };
        for _ in 0..2 {
            let mut output = ctx.run_ui(input(), |ui| {
                let action = draw_windows_modal(ui.ctx(), &mut dialog);
                assert_eq!(action, WindowsModalAction::None);
            });
            output.textures_delta.clear();
        }
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 260.0));
        assert!(windows_modal_width(screen) <= screen.width());
        assert!(windows_modal_body_height(screen) > 0.0);
        let columns = windows_columns(240.0);
        assert!(columns.name > 0.0);
        assert!(columns.width > 0.0);
        assert!(columns.center > 0.0);
        assert!(columns.key + columns.name + columns.width + columns.center + 18.0 <= 240.0 + 0.01);
    }

    fn measurement_app(columns: usize, rows: usize, spacing: [f64; 2]) -> KddvApp {
        let mut app = directory_app(1);
        let image =
            kddv_native::frame::Image::new(columns, rows, spacing, vec![0.0; columns * rows])
                .expect("valid synthetic image");
        let (width, height) = (image.display_width(), image.display_height());
        let ctx = egui::Context::default();
        let frame = FrameState::from_image(image.clone());
        let texture = ctx.load_texture(
            "measurement-test-frame",
            gray_image(&frame),
            egui::TextureOptions::LINEAR,
        );
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not a directory");
        };
        let request = directory.session.sync().expect("initial request");
        let outcome = directory.session.handle_response(
            DecodeResponse {
                generation: directory.session.generation(),
                id: request.id,
                result: Ok(image),
            },
            8192,
        );
        assert!(matches!(outcome, ResponseOutcome::Shown { .. }));
        directory.shown = Some(LoadedView { frame, texture });
        app.view_geometry = Some(ViewGeometry {
            area: egui::Rect::from_min_size(egui::pos2(10.0, 40.0), egui::vec2(800.0, 600.0)),
            image_width: width,
            image_height: height,
        });
        app.camera.reset_fit(width, height);
        app.camera_key = Some(CameraKey::Series {
            generation: app.generation,
            series: 0,
        });
        app
    }

    fn active_ruler(app: &KddvApp) -> LineDraft {
        let tool = app.active_tool.expect("active tool");
        match tool.draft {
            ToolDraft::Ruler(draft) => draft,
            ToolDraft::Ellipse(_) | ToolDraft::CrossRuler(_) => panic!("expected ruler"),
        }
    }

    fn active_ellipse(app: &KddvApp) -> EllipseMeasurement {
        let tool = app.active_tool.expect("active tool");
        match tool.draft {
            ToolDraft::Ellipse(ellipse) => ellipse,
            ToolDraft::Ruler(_) | ToolDraft::CrossRuler(_) => panic!("expected ellipse"),
        }
    }

    fn release_key(key: egui::Key) -> egui::Event {
        key_event(key, Some(key), false, egui::Modifiers::NONE)
    }

    #[test]
    fn n09a_ruler_keyboard_moves_switches_and_commits_on_shown_frame() {
        let ctx = egui::Context::default();
        let mut app = measurement_app(64, 64, [1.0, 1.0]);
        let key = FrameKey::Series {
            generation: 0,
            series: 0,
            slice: 0,
        };
        assert_eq!(app.current_frame_key(), Some(key));
        let slice_before = requested_position(&app).slice;

        let shift_d = key_event(
            egui::Key::D,
            Some(egui::Key::D),
            true,
            egui::Modifiers::SHIFT,
        );
        app.process_early_input(&[shift_d], ms(0), &ctx);
        let tool = app.active_tool.expect("ruler started");
        assert_eq!(tool.kind, ToolKind::Ruler);
        assert_eq!(tool.key, key);
        let draft = active_ruler(&app);
        assert_eq!(draft.active_end, 1);
        assert!(draft.line.a[1] == draft.line.b[1]);
        assert!(draft.line.is_non_degenerate());

        let before = active_ruler(&app).line;
        let h = [press(egui::Key::H, Some(egui::Key::H))];
        app.process_early_input(&h, ms(1), &ctx);
        assert_eq!(active_ruler(&app).line.a, before.a);
        assert_eq!(active_ruler(&app).line.b, [before.b[0] - 1.0, before.b[1]]);
        app.process_early_input(&[release_key(egui::Key::H)], ms(2), &ctx);

        let space = [press(egui::Key::Space, Some(egui::Key::Space))];
        app.process_early_input(&space, ms(3), &ctx);
        assert_eq!(active_ruler(&app).active_end, 0);
        let j = [press(egui::Key::J, Some(egui::Key::J))];
        app.process_early_input(&j, ms(4), &ctx);
        assert_eq!(active_ruler(&app).line.a, [before.a[0], before.a[1] + 1.0]);
        app.process_early_input(&[release_key(egui::Key::J)], ms(5), &ctx);
        assert_eq!(requested_position(&app).slice, slice_before);

        let enter = [press(egui::Key::Enter, Some(egui::Key::Enter))];
        app.process_early_input(&enter, ms(6), &ctx);
        assert!(app.active_tool.is_none());
        assert!(!app.gestures.tool_mode());
        let fixed = app.measurements.get(key);
        assert_eq!(fixed.len(), 1);
        assert_eq!(
            fixed[0],
            Measurement::Line(LineMeasurement {
                a: [before.a[0], before.a[1] + 1.0],
                b: [before.b[0] - 1.0, before.b[1]],
            })
        );
        assert_eq!(requested_position(&app).slice, slice_before);
    }

    #[test]
    fn n09a_repeat_and_esc_cancel_without_closing_or_double_action() {
        let ctx = egui::Context::default();
        let mut app = measurement_app(32, 32, [1.0, 1.0]);
        let key = FrameKey::Series {
            generation: 0,
            series: 0,
            slice: 0,
        };
        let shift_d = key_event(
            egui::Key::D,
            Some(egui::Key::D),
            true,
            egui::Modifiers::SHIFT,
        );
        app.process_early_input(&[shift_d.clone()], ms(0), &ctx);
        assert!(app.active_tool.is_some());
        app.process_early_input(&[shift_d], ms(1), &ctx);
        assert!(app.active_tool.is_none());
        assert!(app.measurements.get(key).is_empty());
        assert!(matches!(app.state, ViewState::Directory(_)));

        let shift_d = key_event(
            egui::Key::D,
            Some(egui::Key::D),
            true,
            egui::Modifiers::SHIFT,
        );
        app.process_early_input(&[shift_d], ms(2), &ctx);
        assert!(app.active_tool.is_some());
        let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];
        let early = app.process_early_input(&esc, ms(3), &ctx);
        assert!(early.blocking);
        assert!(!early.close_window);
        assert!(app.active_tool.is_none());
        assert!(app.measurements.get(key).is_empty());
        assert!(matches!(app.state, ViewState::Directory(_)));
        assert!(!app.gestures.tool_mode());
    }

    #[test]
    fn n09a_two_commits_and_delete_last_one_per_press() {
        let ctx = egui::Context::default();
        let mut app = measurement_app(64, 64, [0.8, 0.6]);
        let key = FrameKey::Series {
            generation: 0,
            series: 0,
            slice: 0,
        };
        let shift_d = || {
            key_event(
                egui::Key::D,
                Some(egui::Key::D),
                true,
                egui::Modifiers::SHIFT,
            )
        };
        let enter = || press(egui::Key::Enter, Some(egui::Key::Enter));
        app.process_early_input(&[shift_d()], ms(0), &ctx);
        app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(1), &ctx);
        app.process_early_input(&[release_key(egui::Key::K)], ms(2), &ctx);
        app.process_early_input(&[enter()], ms(3), &ctx);
        app.process_early_input(&[shift_d()], ms(4), &ctx);
        app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(5), &ctx);
        app.process_early_input(&[release_key(egui::Key::L)], ms(6), &ctx);
        app.process_early_input(&[enter()], ms(7), &ctx);
        assert_eq!(app.measurements.get(key).len(), 2);
        assert!(app.active_tool.is_none());

        let delete = [press(egui::Key::Delete, Some(egui::Key::Delete))];
        app.process_early_input(&delete, ms(8), &ctx);
        assert_eq!(app.measurements.get(key).len(), 1);
        app.process_early_input(&delete, ms(9), &ctx);
        assert_eq!(app.measurements.get(key).len(), 0);
        app.process_early_input(&delete, ms(10), &ctx);
        assert!(app.measurements.get(key).is_empty());
    }

    #[test]
    fn n09a_hold_and_accelerator_move_without_slicing_and_mouse_drag_does_not_commit() {
        let ctx = egui::Context::default();
        let mut app = measurement_app(64, 64, [1.0, 1.0]);
        let slice_before = requested_position(&app).slice;
        let shift_d = key_event(
            egui::Key::D,
            Some(egui::Key::D),
            true,
            egui::Modifiers::SHIFT,
        );
        app.process_early_input(&[shift_d], ms(0), &ctx);
        let initial = active_ruler(&app).line;
        app.process_early_input(
            &[
                press(egui::Key::A, Some(egui::Key::A)),
                press(egui::Key::L, Some(egui::Key::L)),
            ],
            ms(1),
            &ctx,
        );
        assert_eq!(active_ruler(&app).line.b[0], initial.b[0] + 1.0);
        assert!(app.gestures.accelerated());
        let due = app.auto_scroll_step(ms(2)).expect("tool repeat scheduled");
        assert!(due > Duration::ZERO);
        app.auto_scroll_step(ms(2) + due);
        assert_eq!(active_ruler(&app).line.b[0], initial.b[0] + 2.0);
        app.process_early_input(
            &[release_key(egui::Key::L), release_key(egui::Key::A)],
            ms(3),
            &ctx,
        );
        assert!(!app.gestures.is_active());
        assert_eq!(requested_position(&app).slice, slice_before);

        let geometry = app.view_geometry.unwrap();
        let draft = active_ruler(&app);
        let endpoint = app
            .pixel_screen_pos(draft.line.b, geometry)
            .expect("screen endpoint");
        app.process_pointer_events(
            &[
                pointer_button(endpoint, egui::PointerButton::Primary, true),
                pointer_moved(endpoint + egui::vec2(10.0, 5.0)),
            ],
            ms(4),
        );
        assert!(matches!(
            app.pointer_gesture,
            Some(PointerGesture::ToolDrag)
        ));
        assert!(active_ruler(&app).line.b != draft.line.b);
        app.process_pointer_events(
            &[pointer_button(
                endpoint + egui::vec2(10.0, 5.0),
                egui::PointerButton::Primary,
                false,
            )],
            ms(5),
        );
        assert!(app.pointer_gesture.is_none());
        assert!(app.active_tool.is_some());
        assert!(app
            .measurements
            .get(FrameKey::Series {
                generation: 0,
                series: 0,
                slice: 0
            })
            .is_empty());
        assert_eq!(requested_position(&app).slice, slice_before);

        // A drag from free image space replaces only the draft.
        let free = geometry.area.min + egui::vec2(300.0, 200.0);
        app.process_pointer_events(
            &[
                pointer_button(free, egui::PointerButton::Primary, true),
                pointer_moved(free + egui::vec2(25.0, 0.0)),
                pointer_button(
                    free + egui::vec2(25.0, 0.0),
                    egui::PointerButton::Primary,
                    false,
                ),
            ],
            ms(6),
        );
        assert_eq!(app.active_tool.unwrap().kind, ToolKind::Ruler);
        assert_eq!(
            app.measurements
                .get(FrameKey::Series {
                    generation: 0,
                    series: 0,
                    slice: 0
                })
                .len(),
            0
        );
    }

    #[test]
    fn n09a_measurements_stay_with_their_frame_and_draft_cancels_on_change() {
        let mut app = directory_app_with_series(&[2, 2]);
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        // Show series 0, slice 0.
        let request = directory.session.sync().expect("initial request");
        let image = kddv_native::frame::Image::new(32, 32, [1.0, 1.0], vec![0.0; 32 * 32]).unwrap();
        let outcome = directory.session.handle_response(
            DecodeResponse {
                generation: directory.session.generation(),
                id: request.id,
                result: Ok(image.clone()),
            },
            8192,
        );
        assert!(matches!(outcome, ResponseOutcome::Shown { .. }));
        let ctx = egui::Context::default();
        let frame = FrameState::from_image(image);
        let texture = ctx.load_texture(
            "n09a-frame",
            gray_image(&frame),
            egui::TextureOptions::LINEAR,
        );
        directory.shown = Some(LoadedView { frame, texture });
        app.view_geometry = Some(ViewGeometry {
            area: egui::Rect::from_min_size(egui::pos2(10.0, 40.0), egui::vec2(800.0, 600.0)),
            image_width: 32.0,
            image_height: 32.0,
        });
        app.camera.reset_fit(32.0, 32.0);
        app.camera_key = Some(CameraKey::Series {
            generation: 0,
            series: 0,
        });
        let key0 = FrameKey::Series {
            generation: 0,
            series: 0,
            slice: 0,
        };
        assert_eq!(app.current_frame_key(), Some(key0));

        let shift_d = key_event(
            egui::Key::D,
            Some(egui::Key::D),
            true,
            egui::Modifiers::SHIFT,
        );
        app.process_early_input(&[shift_d], ms(0), &ctx);
        app.process_early_input(
            &[press(egui::Key::Enter, Some(egui::Key::Enter))],
            ms(1),
            &ctx,
        );
        assert_eq!(app.measurements.get(key0).len(), 1);

        // Start a draft, then switch to the next slice: shown change cancels it.
        let shift_d = key_event(
            egui::Key::D,
            Some(egui::Key::D),
            true,
            egui::Modifiers::SHIFT,
        );
        app.process_early_input(&[shift_d], ms(2), &ctx);
        assert!(app.active_tool.is_some());
        if let ViewState::Directory(directory) = &mut app.state {
            assert!(directory.session.navigate_slice(1));
            let request = directory.session.sync().expect("next request");
            let outcome = directory.session.handle_response(
                DecodeResponse {
                    generation: directory.session.generation(),
                    id: request.id,
                    result: Ok(kddv_native::frame::Image::new(
                        32,
                        32,
                        [1.0, 1.0],
                        vec![0.0; 32 * 32],
                    )
                    .unwrap()),
                },
                8192,
            );
            app.apply_decode_outcome(
                &ctx,
                request.id,
                outcome,
                WindowSlot::One,
                default_window_values(WindowSlot::One),
                ms(3),
            );
        }
        assert_eq!(
            app.current_frame_key(),
            Some(FrameKey::Series {
                generation: 0,
                series: 0,
                slice: 1
            })
        );
        assert!(app.active_tool.is_none());
        assert!(app
            .measurements
            .get(app.current_frame_key().unwrap())
            .is_empty());

        // Return to slice 0: the fixed measurement is visible again.
        if let ViewState::Directory(directory) = &mut app.state {
            assert!(directory.session.navigate_slice(-1));
            let request = directory.session.sync().expect("return request");
            let outcome = directory.session.handle_response(
                DecodeResponse {
                    generation: directory.session.generation(),
                    id: request.id,
                    result: Ok(kddv_native::frame::Image::new(
                        32,
                        32,
                        [1.0, 1.0],
                        vec![0.0; 32 * 32],
                    )
                    .unwrap()),
                },
                8192,
            );
            app.apply_decode_outcome(
                &ctx,
                request.id,
                outcome,
                WindowSlot::One,
                default_window_values(WindowSlot::One),
                ms(4),
            );
        }
        assert_eq!(app.current_frame_key(), Some(key0));
        assert_eq!(app.measurements.get(key0).len(), 1);

        // Focus loss and a modal cancel the draft without committing.
        let mut app = measurement_app(32, 32, [1.0, 1.0]);
        app.process_early_input(
            &[key_event(
                egui::Key::D,
                Some(egui::Key::D),
                true,
                egui::Modifiers::SHIFT,
            )],
            ms(0),
            &ctx,
        );
        let focus_loss = parsed_viewer_events(&[egui::Event::WindowFocused(false)]);
        app.process_viewer_events(&focus_loss, ms(1));
        assert!(app.active_tool.is_none());
        assert!(!app.gestures.tool_mode());

        app.process_early_input(
            &[key_event(
                egui::Key::D,
                Some(egui::Key::D),
                true,
                egui::Modifiers::SHIFT,
            )],
            ms(2),
            &ctx,
        );
        app.open_scroll_settings(ms(3));
        assert!(app.active_tool.is_none());
        assert!(app.measurements.get(key0).is_empty());

        // F5 clears fixed measurements from the previous study.
        app.settings_modal = None;
        if let ViewState::Directory(directory) = &mut app.state {
            let _ = directory.session.navigate_slice(-1);
        }
        app.process_early_input(&[press(egui::Key::F5, Some(egui::Key::F5))], ms(4), &ctx);
        assert!(app.measurements.is_empty());
        assert!(matches!(app.state, ViewState::Picker));
    }

    #[test]
    fn n09a_zoom_and_pan_keep_tool_anchor_and_inverse_mapping() {
        let mut app = measurement_app(300, 400, [0.8, 0.6]);
        let ctx = egui::Context::default();
        let shift_d = key_event(
            egui::Key::D,
            Some(egui::Key::D),
            true,
            egui::Modifiers::SHIFT,
        );
        app.process_early_input(&[shift_d], ms(0), &ctx);
        let before = active_ruler(&app).line;
        // Move one endpoint so the midpoint is not the viewport centre.
        app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(1), &ctx);
        app.process_early_input(&[release_key(egui::Key::L)], ms(2), &ctx);
        let draft = active_ruler(&app);
        let geometry = app.view_geometry.unwrap();
        let midpoint_screen = app
            .pixel_screen_pos(draft.line.midpoint(), geometry)
            .unwrap();

        // Zoom around the tool anchor: the midpoint stays on the same screen point.
        assert!(app.zoom_camera(1, 3));
        let after_zoom = app
            .pixel_screen_pos(
                active_ruler(&app).line.midpoint(),
                app.view_geometry.unwrap(),
            )
            .unwrap();
        assert!(close(f64::from(after_zoom.x), f64::from(midpoint_screen.x)));
        assert!(close(f64::from(after_zoom.y), f64::from(midpoint_screen.y)));

        // Pan and map the point back through the same camera: same pixel, new screen point.
        let moved_px = active_ruler(&app).line.b;
        assert!(app.pan_camera(1, 1, 2));
        let geometry = app.view_geometry.unwrap();
        let moved_screen = app.pixel_screen_pos(moved_px, geometry).unwrap();
        let local = [
            f64::from(moved_screen.x - geometry.area.min.x),
            f64::from(moved_screen.y - geometry.area.min.y),
        ];
        let physical = app
            .camera
            .image_point_at(
                local,
                geometry.viewport_width(),
                geometry.viewport_height(),
                geometry.image_width,
                geometry.image_height,
            )
            .unwrap();
        let back = measure::physical_to_pixel(physical, [0.8, 0.6]);
        assert!((back[0] - moved_px[0]).abs() < 1e-3);
        assert!((back[1] - moved_px[1]).abs() < 1e-3);
        assert_eq!(active_ruler(&app).line.midpoint(), draft.line.midpoint());
        assert_eq!(active_ruler(&app).line.b, draft.line.b);
        assert_eq!(before.a, active_ruler(&app).line.a);
    }

    #[test]
    fn n09b_ellipse_starts_keyboard_moves_resizes_scales_and_commits() {
        let ctx = egui::Context::default();
        let mut app = measurement_app(64, 64, [1.0, 2.0]);
        let key = FrameKey::Series {
            generation: 0,
            series: 0,
            slice: 0,
        };
        let slice_before = requested_position(&app).slice;
        app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(0), &ctx);
        let tool = app.active_tool.expect("ellipse started");
        assert_eq!(tool.kind, ToolKind::Ellipse);
        let initial = active_ellipse(&app);
        assert!((initial.radii_mm[0] - initial.radii_mm[1]).abs() < 1e-12);
        assert!(initial.radii_mm[0] * 2.0 <= 10.0 + 1e-9);
        assert_eq!(requested_position(&app).slice, slice_before);

        let center0 = initial.center;
        app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(1), &ctx);
        app.process_early_input(&[release_key(egui::Key::H)], ms(2), &ctx);
        let moved = active_ellipse(&app);
        assert!((moved.center[0] - (center0[0] - 1.0)).abs() < 1e-9);
        assert_eq!(moved.center[1], center0[1]);
        assert_eq!(moved.radii_mm, initial.radii_mm);

        let shift_h = key_event(
            egui::Key::H,
            Some(egui::Key::H),
            true,
            egui::Modifiers::SHIFT,
        );
        app.process_early_input(&[shift_h], ms(3), &ctx);
        app.process_early_input(&[release_key(egui::Key::H)], ms(4), &ctx);
        let narrower = active_ellipse(&app);
        assert!(narrower.radii_mm[0] < moved.radii_mm[0]);
        assert_eq!(narrower.radii_mm[1], moved.radii_mm[1]);

        let shift_l = key_event(
            egui::Key::L,
            Some(egui::Key::L),
            true,
            egui::Modifiers::SHIFT,
        );
        app.process_early_input(&[shift_l], ms(5), &ctx);
        app.process_early_input(&[release_key(egui::Key::L)], ms(6), &ctx);
        let wider = active_ellipse(&app);
        assert!(wider.radii_mm[0] > narrower.radii_mm[0]);
        assert_eq!(wider.radii_mm[1], narrower.radii_mm[1]);

        let shift_j = key_event(
            egui::Key::J,
            Some(egui::Key::J),
            true,
            egui::Modifiers::SHIFT,
        );
        app.process_early_input(&[shift_j], ms(7), &ctx);
        app.process_early_input(&[release_key(egui::Key::J)], ms(8), &ctx);
        let taller = active_ellipse(&app);
        assert!(taller.radii_mm[1] > wider.radii_mm[1]);
        assert_eq!(taller.radii_mm[0], wider.radii_mm[0]);

        let shift_k = key_event(
            egui::Key::K,
            Some(egui::Key::K),
            true,
            egui::Modifiers::SHIFT,
        );
        app.process_early_input(&[shift_k], ms(9), &ctx);
        app.process_early_input(&[release_key(egui::Key::K)], ms(10), &ctx);
        let shorter = active_ellipse(&app);
        assert!(shorter.radii_mm[1] < taller.radii_mm[1]);
        assert_eq!(shorter.radii_mm[0], taller.radii_mm[0]);

        // Plain +/- scale the ellipse, not the camera; Z+J zooms around its center.
        let camera_before = app.camera;
        app.process_early_input(
            &[press(egui::Key::Equals, Some(egui::Key::Equals))],
            ms(11),
            &ctx,
        );
        app.process_early_input(&[release_key(egui::Key::Equals)], ms(12), &ctx);
        let plus = active_ellipse(&app);
        assert!(
            (plus.radii_mm[0] / plus.radii_mm[1] - shorter.radii_mm[0] / shorter.radii_mm[1]).abs()
                < 1e-9
        );
        assert!(plus.radii_mm[0] > shorter.radii_mm[0]);
        assert_eq!(app.camera, camera_before);

        app.process_early_input(
            &[press(egui::Key::Minus, Some(egui::Key::Minus))],
            ms(13),
            &ctx,
        );
        app.process_early_input(&[release_key(egui::Key::Minus)], ms(14), &ctx);
        let minus = active_ellipse(&app);
        assert!(minus.radii_mm[0] < plus.radii_mm[0]);
        assert_eq!(app.camera, camera_before);

        let geometry = app.view_geometry.unwrap();
        let center_screen = app.pixel_screen_pos(minus.center, geometry).unwrap();
        app.process_early_input(
            &[
                press(egui::Key::Z, Some(egui::Key::Z)),
                press(egui::Key::J, Some(egui::Key::J)),
            ],
            ms(15),
            &ctx,
        );
        assert!(app.camera.zoom() > camera_before.zoom());
        let after_zoom_screen = app
            .pixel_screen_pos(active_ellipse(&app).center, app.view_geometry.unwrap())
            .unwrap();
        assert!(close(
            f64::from(after_zoom_screen.x),
            f64::from(center_screen.x)
        ));
        assert!(close(
            f64::from(after_zoom_screen.y),
            f64::from(center_screen.y)
        ));
        app.process_early_input(
            &[release_key(egui::Key::J), release_key(egui::Key::Z)],
            ms(16),
            &ctx,
        );
        assert_eq!(active_ellipse(&app), minus);

        app.process_early_input(
            &[press(egui::Key::Enter, Some(egui::Key::Enter))],
            ms(17),
            &ctx,
        );
        assert!(app.active_tool.is_none());
        let fixed = app.measurements.get(key);
        assert_eq!(fixed.len(), 1);
        assert_eq!(fixed[0], Measurement::Ellipse(minus));
        let zoom_after_commit = app.camera.zoom();
        app.process_early_input(
            &[press(egui::Key::Equals, Some(egui::Key::Equals))],
            ms(18),
            &ctx,
        );
        assert!(app.camera.zoom() > zoom_after_commit);
        assert!(close(
            f64::from(app.camera.zoom()),
            zoom_after_commit / 0.98
        ));
    }

    #[test]
    fn n09b_empty_ellipse_is_shown_as_dash_and_not_committed() {
        let ctx = egui::Context::default();
        let mut app = measurement_app(64, 64, [1.0, 1.0]);
        let key = FrameKey::Series {
            generation: 0,
            series: 0,
            slice: 0,
        };
        app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(0), &ctx);
        if let Some(tool) = app.active_tool.as_mut() {
            tool.draft =
                ToolDraft::Ellipse(EllipseMeasurement::new([10.5, 10.5], [0.1, 0.1]).unwrap());
        }
        let overlay = app.prepare_tool_overlay();
        let draft = overlay.draft.expect("draft overlay");
        let stats = draft.ellipse_stats.expect("draft stats");
        assert_eq!(stats.count, 0);
        assert_eq!(stats.mean, None);
        assert!(stats.area_mm2 > 0.0);
        assert_eq!(
            ellipse_label(draft.ellipse_stats, DensityMetrics::default()),
            "—"
        );
        app.process_early_input(
            &[press(egui::Key::Enter, Some(egui::Key::Enter))],
            ms(1),
            &ctx,
        );
        assert!(app.active_tool.is_some());
        assert!(app.measurements.get(key).is_empty());

        if let Some(tool) = app.active_tool.as_mut() {
            tool.draft =
                ToolDraft::Ellipse(EllipseMeasurement::new([10.0, 10.0], [1.0, 1.0]).unwrap());
        }
        app.process_early_input(
            &[press(egui::Key::Enter, Some(egui::Key::Enter))],
            ms(2),
            &ctx,
        );
        assert!(app.active_tool.is_none());
        assert_eq!(app.measurements.get(key).len(), 1);
    }

    #[test]
    fn n09b_mouse_moves_inside_resizes_markers_and_never_commits_or_slices() {
        let ctx = egui::Context::default();
        let mut app = measurement_app(64, 64, [1.0, 1.0]);
        let slice_before = requested_position(&app).slice;
        app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(0), &ctx);
        let geometry = app.view_geometry.unwrap();
        let initial = active_ellipse(&app);
        let center_screen = app.pixel_screen_pos(initial.center, geometry).unwrap();
        let target_pixel = [initial.center[0] + 4.0, initial.center[1] + 3.0];
        let target_screen = app.pixel_screen_pos(target_pixel, geometry).unwrap();
        app.process_pointer_events(
            &[
                pointer_button(center_screen, egui::PointerButton::Primary, true),
                pointer_moved(target_screen),
                pointer_button(target_screen, egui::PointerButton::Primary, false),
            ],
            ms(1),
        );
        let moved = active_ellipse(&app);
        assert!((moved.center[0] - target_pixel[0]).abs() < 0.01);
        assert!((moved.center[1] - target_pixel[1]).abs() < 0.01);
        assert_eq!(moved.radii_mm, initial.radii_mm);
        assert!(app.tool_drag.is_none());
        assert_eq!(requested_position(&app).slice, slice_before);
        assert!(app
            .measurements
            .get(FrameKey::Series {
                generation: 0,
                series: 0,
                slice: 0
            })
            .is_empty());

        // Drag the right-axis marker: width grows, height stays.
        let right_pixel = [moved.center[0] + moved.radii_mm[0], moved.center[1]];
        let right_screen = app.pixel_screen_pos(right_pixel, geometry).unwrap();
        let wider_pixel = [right_pixel[0] + 3.0, right_pixel[1]];
        let wider_screen = app.pixel_screen_pos(wider_pixel, geometry).unwrap();
        app.process_pointer_events(
            &[
                pointer_button(right_screen, egui::PointerButton::Primary, true),
                pointer_moved(wider_screen),
                pointer_button(wider_screen, egui::PointerButton::Primary, false),
            ],
            ms(2),
        );
        let wider = active_ellipse(&app);
        assert!(wider.radii_mm[0] > moved.radii_mm[0] + 2.0);
        assert!((wider.radii_mm[1] - moved.radii_mm[1]).abs() < 1e-9);
        assert!(app
            .measurements
            .get(FrameKey::Series {
                generation: 0,
                series: 0,
                slice: 0
            })
            .is_empty());

        // Drag the top-axis marker: height grows, width stays.
        let top_pixel = [wider.center[0], wider.center[1] - wider.radii_mm[1]];
        let top_screen = app.pixel_screen_pos(top_pixel, geometry).unwrap();
        let taller_pixel = [top_pixel[0], top_pixel[1] - 2.0];
        let taller_screen = app.pixel_screen_pos(taller_pixel, geometry).unwrap();
        app.process_pointer_events(
            &[
                pointer_button(top_screen, egui::PointerButton::Primary, true),
                pointer_moved(taller_screen),
                pointer_button(taller_screen, egui::PointerButton::Primary, false),
            ],
            ms(3),
        );
        let taller = active_ellipse(&app);
        assert!(taller.radii_mm[1] > wider.radii_mm[1] + 1.0);
        assert!((taller.radii_mm[0] - wider.radii_mm[0]).abs() < 1e-9);

        // LMB outside the ellipse in tool mode neither moves it nor starts scrolling.
        let corner = geometry.area.min + egui::vec2(2.0, 2.0);
        app.process_pointer_events(
            &[pointer_button(corner, egui::PointerButton::Primary, true)],
            ms(4),
        );
        assert!(app.pointer_gesture.is_none());
        assert_eq!(requested_position(&app).slice, slice_before);
        assert_eq!(active_ellipse(&app), taller);
    }

    #[test]
    fn n09b_stats_cache_is_stable_across_repaints_and_wc_and_updates_on_geometry() {
        let ctx = egui::Context::default();
        let mut app = measurement_app(64, 64, [1.0, 1.0]);
        let key = FrameKey::Series {
            generation: 0,
            series: 0,
            slice: 0,
        };
        app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(0), &ctx);
        app.process_early_input(
            &[press(egui::Key::Enter, Some(egui::Key::Enter))],
            ms(1),
            &ctx,
        );
        let overlay1 = app.prepare_tool_overlay();
        assert_eq!(overlay1.fixed.len(), 1);
        let stats1 = overlay1.fixed[0]
            .ellipse_stats
            .expect("fixed ellipse stats");
        assert!(stats1.count > 0);
        let cache_len = app.ellipse_cache.len();
        let overlay2 = app.prepare_tool_overlay();
        assert_eq!(overlay2.fixed[0].ellipse_stats, Some(stats1));
        assert_eq!(app.ellipse_cache.len(), cache_len);

        app.set_window_slot(WindowSlot::Two);
        let overlay3 = app.prepare_tool_overlay();
        assert_eq!(overlay3.fixed[0].ellipse_stats, Some(stats1));
        assert_eq!(app.ellipse_cache.len(), cache_len);

        // Start an ellipse next to the fixed one; changing its geometry adds a
        // new cache entry, and a repeated prepare reuses it.
        app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(2), &ctx);
        app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(3), &ctx);
        app.process_early_input(&[release_key(egui::Key::L)], ms(4), &ctx);
        let overlay4 = app.prepare_tool_overlay();
        assert!(overlay4.draft.is_some());
        let after_move_len = app.ellipse_cache.len();
        assert_eq!(after_move_len, 2);
        let draft_stats = overlay4.draft.as_ref().unwrap().ellipse_stats;
        app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(5), &ctx);
        app.process_early_input(&[release_key(egui::Key::L)], ms(6), &ctx);
        let before_new = app.ellipse_cache.len();
        let overlay5 = app.prepare_tool_overlay();
        assert_eq!(app.ellipse_cache.len(), before_new);
        assert_eq!(overlay5.draft.as_ref().unwrap().ellipse_stats, draft_stats);
        // Mixed measurements are stored in one list; Delete removes the last.
        app.process_early_input(
            &[press(egui::Key::Enter, Some(egui::Key::Enter))],
            ms(7),
            &ctx,
        );
        assert_eq!(app.measurements.get(key).len(), 2);
        let shift_d = key_event(
            egui::Key::D,
            Some(egui::Key::D),
            true,
            egui::Modifiers::SHIFT,
        );
        app.process_early_input(&[shift_d], ms(8), &ctx);
        app.process_early_input(
            &[press(egui::Key::Enter, Some(egui::Key::Enter))],
            ms(9),
            &ctx,
        );
        assert_eq!(app.measurements.get(key).len(), 3);
        let delete = [press(egui::Key::Delete, Some(egui::Key::Delete))];
        app.process_early_input(&delete, ms(10), &ctx);
        assert_eq!(app.measurements.get(key).len(), 2);
        assert!(matches!(
            app.measurements.get(key)[1],
            Measurement::Ellipse(_)
        ));
    }

    #[test]
    fn n09b1_ellipse_label_formats_single_and_multiple_metrics() {
        let stats = EllipseStats {
            count: 5,
            mean: Some(4.0),
            min: Some(1.0),
            max: Some(7.0),
            sd: Some(2.0),
            area_mm2: 6.0 * std::f64::consts::PI,
        };
        assert_eq!(
            ellipse_label(Some(stats), DensityMetrics::default()),
            "4.0 HU"
        );
        assert_eq!(
            ellipse_label(
                Some(stats),
                DensityMetrics {
                    mean: false,
                    min: true,
                    max: false,
                    sd: false,
                    area: false,
                }
            ),
            "мин 1.0 HU"
        );
        assert_eq!(
            ellipse_label(
                Some(stats),
                DensityMetrics {
                    mean: true,
                    min: true,
                    max: true,
                    sd: true,
                    area: true,
                }
            ),
            "ср 4.0 HU · мин 1.0 HU · макс 7.0 HU · SD 2.0 HU · площадь 18.8 мм²"
        );
        let empty = EllipseStats {
            count: 0,
            mean: None,
            min: None,
            max: None,
            sd: None,
            area_mm2: 6.0 * std::f64::consts::PI,
        };
        assert_eq!(ellipse_label(Some(empty), DensityMetrics::default()), "—");
        assert_eq!(
            ellipse_label(
                Some(empty),
                DensityMetrics {
                    mean: true,
                    min: true,
                    max: false,
                    sd: false,
                    area: true,
                }
            ),
            "ср — · мин — · площадь 18.8 мм²"
        );
        let negative = EllipseStats {
            count: 1,
            mean: Some(-12.5),
            min: Some(-12.5),
            max: Some(-12.5),
            sd: Some(0.0),
            area_mm2: 0.0,
        };
        assert_eq!(
            ellipse_label(Some(negative), DensityMetrics::default()),
            "-12.5 HU"
        );
    }

    #[test]
    fn n09b1_f12_density_draft_validation_apply_cancel_reset_and_write_failure() {
        let ctx = egui::Context::default();
        let dir = TestDir::new("n09b1-f12");
        let settings_file = dir.path().join("scroll.conf");
        let mut app = measurement_app(64, 64, [1.0, 1.0]);
        app.settings_path = Some(settings_file.clone());
        let key = FrameKey::Series {
            generation: 0,
            series: 0,
            slice: 0,
        };
        app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(0), &ctx);
        app.process_early_input(
            &[press(egui::Key::Enter, Some(egui::Key::Enter))],
            ms(1),
            &ctx,
        );
        let geometry_before = match app.measurements.get(key) {
            [Measurement::Ellipse(ellipse)] => *ellipse,
            _ => panic!("committed ellipse"),
        };
        let stats_before = app
            .prepare_tool_overlay()
            .fixed
            .first()
            .and_then(|entry| entry.ellipse_stats)
            .expect("top-level ellipse stats");

        let f12 = [press(egui::Key::F12, Some(egui::Key::F12))];
        let enter = [press(egui::Key::Enter, Some(egui::Key::Enter))];
        let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];

        // All checkboxes off: clear validation error, nothing applied or saved.
        app.process_early_input(&f12, ms(2), &ctx);
        {
            let dialog = app.settings_modal.as_mut().expect("F12 open");
            dialog.density_mean = false;
            dialog.density_min = false;
            dialog.density_max = false;
            dialog.density_sd = false;
            dialog.density_area = false;
            assert_eq!(dialog.parsed(), Err(SETTINGS_DENSITY_ERROR));
        }
        let early = app.process_early_input(&enter, ms(3), &ctx);
        assert!(early.blocking);
        assert!(early.apply_settings);
        assert!(!app.try_apply_scroll_settings(ms(3)));
        assert_eq!(
            app.settings_modal.as_ref().unwrap().error,
            Some(SETTINGS_DENSITY_ERROR)
        );
        assert_eq!(app.viewer_settings, ViewerSettings::default());
        assert!(!settings_file.exists());

        // A non-default mixed set applies, persists and relabels the fixed
        // ellipse without touching its geometry or cached statistics.
        {
            let dialog = app.settings_modal.as_mut().expect("still open");
            dialog.density_mean = false;
            dialog.density_min = true;
            dialog.density_max = true;
            dialog.density_sd = true;
            dialog.density_area = true;
        }
        let early = app.process_early_input(&enter, ms(4), &ctx);
        assert!(early.apply_settings);
        assert!(app.try_apply_scroll_settings(ms(4)));
        assert!(app.settings_modal.is_none());
        let expected_density = DensityMetrics {
            mean: false,
            min: true,
            max: true,
            sd: true,
            area: true,
        };
        assert_eq!(app.viewer_settings.density, expected_density);
        assert_eq!(app.gestures.timing(), ScrollTiming::default());
        assert_eq!(
            settings::load_from(&settings_file).density,
            expected_density
        );
        let reopened = ScrollSettingsDialog::new(settings::load_from(&settings_file));
        assert!(!reopened.density_mean);
        assert!(
            reopened.density_min
                && reopened.density_max
                && reopened.density_sd
                && reopened.density_area
        );
        assert_eq!(
            std::fs::read_to_string(&settings_file)
                .expect("saved config")
                .lines()
                .filter(|line| line.starts_with("density_"))
                .collect::<Vec<_>>(),
            vec![
                "density_mean=0",
                "density_min=1",
                "density_max=1",
                "density_sd=1",
                "density_area=1"
            ]
        );
        assert_eq!(
            app.measurements.get(key),
            &[Measurement::Ellipse(geometry_before)]
        );
        let overlay = app.prepare_tool_overlay();
        assert_eq!(
            overlay.fixed.first().and_then(|entry| entry.ellipse_stats),
            Some(stats_before)
        );
        let label = ellipse_label(
            overlay.fixed.first().and_then(|entry| entry.ellipse_stats),
            overlay.density,
        );
        assert!(label.contains("мин 0.0 HU"));
        assert!(label.contains("макс 0.0 HU"));
        assert!(label.contains("SD 0.0 HU"));
        assert!(label.contains("площадь 78.5 мм²"));
        assert!(!label.contains("ср"));

        // Single non-standard metric still carries its name.
        app.process_early_input(&f12, ms(5), &ctx);
        {
            let dialog = app.settings_modal.as_mut().expect("F12 reopen");
            dialog.density_mean = false;
            dialog.density_min = true;
            dialog.density_max = false;
            dialog.density_sd = false;
            dialog.density_area = false;
        }
        let early = app.process_early_input(&enter, ms(6), &ctx);
        assert!(early.apply_settings);
        assert!(app.try_apply_scroll_settings(ms(6)));
        let overlay = app.prepare_tool_overlay();
        assert_eq!(
            ellipse_label(
                overlay.fixed.first().and_then(|entry| entry.ellipse_stats),
                overlay.density
            ),
            "мин 0.0 HU"
        );

        // Draft changes and cancel do not apply or write.
        let saved_file = std::fs::read_to_string(&settings_file).expect("read saved");
        app.process_early_input(&f12, ms(7), &ctx);
        {
            let dialog = app.settings_modal.as_mut().expect("F12 open for cancel");
            dialog.density_min = false;
            dialog.density_area = true;
        }
        app.process_early_input(&esc, ms(8), &ctx);
        assert!(app.settings_modal.is_none());
        assert_eq!(
            app.viewer_settings.density,
            DensityMetrics {
                mean: false,
                min: true,
                max: false,
                sd: false,
                area: false,
            }
        );
        assert_eq!(
            std::fs::read_to_string(&settings_file).expect("unchanged saved"),
            saved_file
        );

        // Reset restores only mean + the old numeric defaults.
        app.process_early_input(&f12, ms(9), &ctx);
        {
            let dialog = app.settings_modal.as_mut().expect("F12 open for reset");
            dialog.density_area = true;
            dialog.density_min = false;
            dialog.density_sd = true;
            dialog.reset_defaults();
            assert_eq!(dialog.parsed(), Ok(ViewerSettings::default()));
        }
        let early = app.process_early_input(&enter, ms(10), &ctx);
        assert!(early.apply_settings);
        assert!(app.try_apply_scroll_settings(ms(10)));
        assert_eq!(app.viewer_settings, ViewerSettings::default());
        assert_eq!(
            settings::load_from(&settings_file),
            ViewerSettings::default()
        );

        // Save failure leaves the active set and file/geometry untouched.
        let blocker = dir.path().join("blocker");
        std::fs::write(&blocker, b"x").expect("write blocker");
        app.settings_path = Some(blocker.join("scroll.conf"));
        app.process_early_input(&f12, ms(11), &ctx);
        {
            let dialog = app.settings_modal.as_mut().expect("F12 open for failure");
            dialog.density_mean = false;
            dialog.density_max = true;
        }
        let early = app.process_early_input(&enter, ms(12), &ctx);
        assert!(early.apply_settings);
        assert!(!app.try_apply_scroll_settings(ms(12)));
        assert_eq!(
            app.settings_modal.as_ref().unwrap().error,
            Some(SETTINGS_SAVE_ERROR)
        );
        assert_eq!(app.viewer_settings, ViewerSettings::default());
        assert_eq!(
            app.measurements.get(key),
            &[Measurement::Ellipse(geometry_before)]
        );
        assert_eq!(
            settings::load_from(&settings_file),
            ViewerSettings::default()
        );
    }

    fn measurement_app_series(
        series_frames: &[usize],
        columns: usize,
        rows: usize,
        spacing: [f64; 2],
    ) -> KddvApp {
        let mut app = directory_app_with_series(series_frames);
        let image =
            kddv_native::frame::Image::new(columns, rows, spacing, vec![0.0; columns * rows])
                .expect("valid synthetic image");
        let (width, height) = (image.display_width(), image.display_height());
        let ctx = egui::Context::default();
        let frame = FrameState::from_image(image.clone());
        let texture = ctx.load_texture(
            "measurement-series-test-frame",
            gray_image(&frame),
            egui::TextureOptions::LINEAR,
        );
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not a directory");
        };
        let request = directory.session.sync().expect("initial request");
        let outcome = directory.session.handle_response(
            DecodeResponse {
                generation: directory.session.generation(),
                id: request.id,
                result: Ok(image),
            },
            8192,
        );
        assert!(matches!(outcome, ResponseOutcome::Shown { .. }));
        directory.shown = Some(LoadedView { frame, texture });
        app.view_geometry = Some(ViewGeometry {
            area: egui::Rect::from_min_size(egui::pos2(10.0, 40.0), egui::vec2(800.0, 600.0)),
            image_width: width,
            image_height: height,
        });
        app.camera.reset_fit(width, height);
        app.camera_key = Some(CameraKey::Series {
            generation: app.generation,
            series: 0,
        });
        app
    }

    fn complete_pending_directory_frame(app: &mut KddvApp, ctx: &egui::Context, now: Duration) {
        let (id, generation) = match &app.state {
            ViewState::Directory(directory) => (
                directory
                    .session
                    .outstanding_id()
                    .expect("pending directory request"),
                directory.session.generation(),
            ),
            _ => panic!("not a directory"),
        };
        let outcome = {
            let ViewState::Directory(directory) = &mut app.state else {
                panic!("not a directory");
            };
            let image = kddv_native::frame::Image::new(32, 32, [1.0, 1.0], vec![0.0; 1024])
                .expect("frame image");
            directory.session.handle_response(
                DecodeResponse {
                    generation,
                    id,
                    result: Ok(image),
                },
                8192,
            )
        };
        app.apply_decode_outcome(
            ctx,
            id,
            outcome,
            WindowSlot::One,
            default_window_values(WindowSlot::One),
            now,
        );
    }

    fn active_cross(app: &KddvApp) -> CrossRulerMeasurement {
        let tool = app.active_tool.expect("active tool");
        match tool.draft {
            ToolDraft::CrossRuler(ruler) => ruler,
            _ => panic!("expected cross ruler"),
        }
    }

    #[test]
    fn n09c_d_shift_d_start_distinct_tools_and_cancel_without_double_esc() {
        let ctx = egui::Context::default();
        let mut app = measurement_app(64, 64, [1.0, 1.0]);
        let key = FrameKey::Series {
            generation: 0,
            series: 0,
            slice: 0,
        };
        app.process_early_input(&[press(egui::Key::D, Some(egui::Key::D))], ms(0), &ctx);
        assert_eq!(
            app.active_tool.expect("cross started").kind,
            ToolKind::CrossRuler
        );
        let cross = active_cross(&app);
        assert_eq!(cross.angle_deg, 0.0);
        assert!(app.gestures.tool_mode());
        assert!(app.measurements.get(key).is_empty());

        let shift_d = key_event(
            egui::Key::D,
            Some(egui::Key::D),
            true,
            egui::Modifiers::SHIFT,
        );
        app.process_early_input(&[shift_d], ms(1), &ctx);
        assert_eq!(
            app.active_tool.expect("ruler replaced").kind,
            ToolKind::Ruler
        );
        assert!(app.measurements.get(key).is_empty());

        app.process_early_input(&[press(egui::Key::D, Some(egui::Key::D))], ms(2), &ctx);
        assert_eq!(
            app.active_tool.expect("cross replaced").kind,
            ToolKind::CrossRuler
        );
        app.process_early_input(&[press(egui::Key::D, Some(egui::Key::D))], ms(3), &ctx);
        assert!(app.active_tool.is_none());
        assert!(app.prepare_tool_overlay().draft.is_none());

        app.process_early_input(&[press(egui::Key::D, Some(egui::Key::D))], ms(4), &ctx);
        let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];
        let early = app.process_early_input(&esc, ms(5), &ctx);
        assert!(early.blocking);
        assert!(!early.close_window);
        assert!(app.active_tool.is_none());
        assert!(matches!(app.state, ViewState::Directory(_)));
        assert!(app.measurements.get(key).is_empty());
    }

    #[test]
    fn n09c_keyboard_moves_rotates_holds_zooms_and_commits_about_center() {
        let ctx = egui::Context::default();
        let mut app = measurement_app(64, 64, [0.8, 0.6]);
        let key = FrameKey::Series {
            generation: 0,
            series: 0,
            slice: 0,
        };
        let slice_before = requested_position(&app).slice;
        app.process_early_input(&[press(egui::Key::D, Some(egui::Key::D))], ms(0), &ctx);
        let initial = active_cross(&app);
        app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(1), &ctx);
        app.process_early_input(&[release_key(egui::Key::H)], ms(2), &ctx);
        let moved = active_cross(&app);
        assert!((moved.center[0] - (initial.center[0] - 1.0)).abs() < 1e-9);
        assert_eq!(moved.center[1], initial.center[1]);
        assert_eq!(moved.angle_deg, 0.0);

        let shift_l = key_event(
            egui::Key::L,
            Some(egui::Key::L),
            true,
            egui::Modifiers::SHIFT,
        );
        app.process_early_input(&[shift_l], ms(3), &ctx);
        app.process_early_input(&[release_key(egui::Key::L)], ms(4), &ctx);
        assert_eq!(active_cross(&app).angle_deg, 1.0);
        assert_eq!(active_cross(&app).center, moved.center);

        let shift_h = key_event(
            egui::Key::H,
            Some(egui::Key::H),
            true,
            egui::Modifiers::SHIFT,
        );
        app.process_early_input(&[shift_h], ms(5), &ctx);
        app.process_early_input(&[release_key(egui::Key::H)], ms(6), &ctx);
        assert_eq!(active_cross(&app).angle_deg, 0.0);

        // Hold with A repeats rotation without touching slices.
        let shift_l = key_event(
            egui::Key::L,
            Some(egui::Key::L),
            true,
            egui::Modifiers::SHIFT,
        );
        app.process_early_input(
            &[press(egui::Key::A, Some(egui::Key::A)), shift_l],
            ms(7),
            &ctx,
        );
        assert_eq!(active_cross(&app).angle_deg, 1.0);
        let due = app
            .auto_scroll_step(ms(8))
            .expect("rotation repeat scheduled");
        app.auto_scroll_step(ms(8) + due);
        assert_eq!(active_cross(&app).angle_deg, 2.0);
        app.process_early_input(
            &[release_key(egui::Key::L), release_key(egui::Key::A)],
            ms(9),
            &ctx,
        );
        assert_eq!(requested_position(&app).slice, slice_before);

        let geometry = app.view_geometry.unwrap();
        let center_before = app
            .pixel_screen_pos(active_cross(&app).center, geometry)
            .unwrap();
        let camera_before = app.camera;
        app.process_early_input(
            &[
                press(egui::Key::Z, Some(egui::Key::Z)),
                press(egui::Key::J, Some(egui::Key::J)),
            ],
            ms(10),
            &ctx,
        );
        assert!(app.camera.zoom() > camera_before.zoom());
        let center_after = app
            .pixel_screen_pos(active_cross(&app).center, app.view_geometry.unwrap())
            .unwrap();
        assert!(close(f64::from(center_after.x), f64::from(center_before.x)));
        assert!(close(f64::from(center_after.y), f64::from(center_before.y)));
        app.process_early_input(
            &[release_key(egui::Key::J), release_key(egui::Key::Z)],
            ms(11),
            &ctx,
        );

        // Plain +/- also zoom about the cross center.
        let zoom_before = app.camera.zoom();
        let center_before = app
            .pixel_screen_pos(active_cross(&app).center, app.view_geometry.unwrap())
            .unwrap();
        app.process_early_input(
            &[press(egui::Key::Equals, Some(egui::Key::Equals))],
            ms(12),
            &ctx,
        );
        app.process_early_input(&[release_key(egui::Key::Equals)], ms(13), &ctx);
        assert!(app.camera.zoom() > zoom_before);
        let center_after = app
            .pixel_screen_pos(active_cross(&app).center, app.view_geometry.unwrap())
            .unwrap();
        assert!(close(f64::from(center_after.x), f64::from(center_before.x)));
        assert!(close(f64::from(center_after.y), f64::from(center_before.y)));

        // RMB drag zoom keeps the same image point under the cross center.
        let geometry = app.view_geometry.unwrap();
        let center_before = app
            .pixel_screen_pos(active_cross(&app).center, geometry)
            .unwrap();
        let pointer = geometry.area.min + egui::vec2(120.0, 140.0);
        let camera_before = app.camera;
        app.process_pointer_events(
            &[
                pointer_button(pointer, egui::PointerButton::Secondary, true),
                pointer_moved(pointer - egui::vec2(0.0, 90.0)),
                pointer_button(
                    pointer - egui::vec2(0.0, 90.0),
                    egui::PointerButton::Secondary,
                    false,
                ),
            ],
            ms(14),
        );
        assert!(app.camera.zoom() > camera_before.zoom());
        let center_after = app
            .pixel_screen_pos(active_cross(&app).center, app.view_geometry.unwrap())
            .unwrap();
        assert!((f64::from(center_after.x) - f64::from(center_before.x)).abs() < 0.1);
        assert!((f64::from(center_after.y) - f64::from(center_before.y)).abs() < 0.1);

        let committed = active_cross(&app);
        app.process_early_input(
            &[press(egui::Key::Enter, Some(egui::Key::Enter))],
            ms(15),
            &ctx,
        );
        assert!(app.active_tool.is_none());
        assert_eq!(
            app.measurements.get(key),
            &[Measurement::CrossRuler(committed)]
        );
        // Delete removes the fixed cross ruler.
        app.process_early_input(
            &[press(egui::Key::Delete, Some(egui::Key::Delete))],
            ms(16),
            &ctx,
        );
        assert!(app.measurements.get(key).is_empty());
    }

    #[test]
    fn n09c_shift_jk_scroll_preserves_temp_scale_and_fixed_stays_on_own_frame() {
        let ctx = egui::Context::default();
        let mut app = measurement_app_series(&[3, 2], 32, 32, [1.0, 1.0]);
        let key0 = FrameKey::Series {
            generation: 0,
            series: 0,
            slice: 0,
        };
        let key1 = FrameKey::Series {
            generation: 0,
            series: 0,
            slice: 1,
        };
        app.process_early_input(&[press(egui::Key::D, Some(egui::Key::D))], ms(0), &ctx);
        let shift_l = key_event(
            egui::Key::L,
            Some(egui::Key::L),
            true,
            egui::Modifiers::SHIFT,
        );
        app.process_early_input(&[shift_l], ms(1), &ctx);
        app.process_early_input(&[release_key(egui::Key::L)], ms(2), &ctx);
        app.process_early_input(
            &[press(egui::Key::Enter, Some(egui::Key::Enter))],
            ms(3),
            &ctx,
        );
        let fixed = match app.measurements.get(key0) {
            [Measurement::CrossRuler(ruler)] => *ruler,
            _ => panic!("fixed cross ruler on slice 0"),
        };
        assert_eq!(fixed.angle_deg, 1.0);

        // Temporary scale that will follow Shift+J/K scrolling in one series.
        app.process_early_input(&[press(egui::Key::D, Some(egui::Key::D))], ms(4), &ctx);
        app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(5), &ctx);
        app.process_early_input(&[release_key(egui::Key::L)], ms(6), &ctx);
        let temp = active_cross(&app);

        let shift_k = key_event(
            egui::Key::K,
            Some(egui::Key::K),
            true,
            egui::Modifiers::SHIFT,
        );
        app.process_early_input(&[shift_k], ms(7), &ctx);
        app.process_early_input(
            &[key_event(
                egui::Key::K,
                Some(egui::Key::K),
                false,
                egui::Modifiers::SHIFT,
            )],
            ms(8),
            &ctx,
        );
        assert_eq!(requested_position(&app).slice, 1);
        assert_eq!(app.active_tool.expect("temp still active").key, key0);
        complete_pending_directory_frame(&mut app, &ctx, ms(9));
        assert_eq!(app.current_frame_key(), Some(key1));
        let preserved = app.active_tool.expect("temp preserved after scroll");
        assert_eq!(preserved.key, key1);
        assert_eq!(preserved.kind, ToolKind::CrossRuler);
        let preserved_ruler = active_cross(&app);
        assert_eq!(preserved_ruler.center, temp.center);
        assert_eq!(preserved_ruler.angle_deg, temp.angle_deg);
        assert!(app.measurements.get(key1).is_empty());
        let overlay = app.prepare_tool_overlay();
        assert!(overlay.fixed.is_empty());
        assert!(overlay.draft.is_some());
        assert!(!app.preserve_cross_scroll);

        let shift_j = key_event(
            egui::Key::J,
            Some(egui::Key::J),
            true,
            egui::Modifiers::SHIFT,
        );
        app.process_early_input(&[shift_j], ms(10), &ctx);
        app.process_early_input(
            &[key_event(
                egui::Key::J,
                Some(egui::Key::J),
                false,
                egui::Modifiers::SHIFT,
            )],
            ms(11),
            &ctx,
        );
        assert_eq!(requested_position(&app).slice, 0);
        complete_pending_directory_frame(&mut app, &ctx, ms(12));
        assert_eq!(app.current_frame_key(), Some(key0));
        assert_eq!(active_cross(&app), temp);
        assert_eq!(
            app.measurements.get(key0),
            &[Measurement::CrossRuler(fixed)]
        );
        let overlay = app.prepare_tool_overlay();
        assert_eq!(overlay.fixed.len(), 1);
        assert!(matches!(
            overlay.fixed[0].measurement,
            Measurement::CrossRuler(ruler) if ruler == fixed
        ));
        assert!(overlay.draft.is_some());

        // Switching series cancels the temporary scale and never copies fixed
        // measurements to the new series frame.
        let shift_period = key_event(
            egui::Key::Period,
            Some(egui::Key::Period),
            true,
            egui::Modifiers::SHIFT,
        );
        app.process_early_input(&[shift_period], ms(13), &ctx);
        assert!(app.active_tool.is_none());
        assert_eq!(requested_position(&app).series, 1);
        complete_pending_directory_frame(&mut app, &ctx, ms(14));
        assert_eq!(
            app.current_frame_key(),
            Some(FrameKey::Series {
                generation: 0,
                series: 1,
                slice: 0,
            })
        );
        assert!(app.prepare_tool_overlay().fixed.is_empty());
        assert!(app
            .measurements
            .get(app.current_frame_key().unwrap())
            .is_empty());
    }

    #[test]
    fn n09d_info_prefix_formats_im_for_directory_and_single_file_without_synthetic() {
        assert_eq!(
            directory_info_prefix(1, 1, 1, 64, Some(1)),
            "Серия 1/1 · Срез 1/64 · Im 1"
        );
        assert_eq!(
            directory_info_prefix(1, 1, 64, 64, Some(64)),
            "Серия 1/1 · Срез 64/64 · Im 64"
        );
        assert_eq!(
            directory_info_prefix(1, 1, 1, 64, Some(64)),
            "Серия 1/1 · Срез 1/64 · Im 64"
        );
        assert_eq!(
            directory_info_prefix(1, 1, 64, 64, Some(1)),
            "Серия 1/1 · Срез 64/64 · Im 1"
        );
        assert_eq!(
            directory_info_prefix(3, 7, 137, 341, Some(205)),
            "Серия 3/7 · Срез 137/341 · Im 205"
        );
        assert_eq!(
            directory_info_prefix(1, 1, 1, 1, None),
            "Серия 1/1 · Срез 1/1 · Im —"
        );
        let file = frame::Image::new(2, 2, [1.0, 1.0], vec![0.0; 4])
            .unwrap()
            .with_instance_number(Some(205));
        assert_eq!(single_file_info_prefix(&file), "Im 205");
        let missing = frame::Image::new(2, 2, [1.0, 1.0], vec![0.0; 4]).unwrap();
        assert_eq!(single_file_info_prefix(&missing), "Im —");
        assert_eq!(frame::synthetic_image().instance_number(), None);
        assert_eq!(im_label(Some(-3)), "Im -3");
        assert_eq!(im_label(Some(0)), "Im 0");
    }

    #[test]
    fn n09d_im_updates_with_shown_image_and_ignores_stale_or_failed_frames() {
        let ctx = egui::Context::default();
        let mut app = directory_app_with_series(&[2]);
        let image0 = frame::Image::new(32, 32, [1.0, 1.0], vec![0.0; 1024])
            .unwrap()
            .with_instance_number(Some(10));
        let image1 = frame::Image::new(32, 32, [1.0, 1.0], vec![0.0; 1024])
            .unwrap()
            .with_instance_number(Some(20));
        let (id0, outcome0) = {
            let ViewState::Directory(directory) = &mut app.state else {
                panic!("not directory");
            };
            let request = directory.session.sync().expect("initial request");
            let outcome = directory.session.handle_response(
                DecodeResponse {
                    generation: directory.session.generation(),
                    id: request.id,
                    result: Ok(image0.clone()),
                },
                8192,
            );
            (request.id, outcome)
        };
        assert!(matches!(outcome0, ResponseOutcome::Shown { .. }));
        let frame_state = FrameState::from_image(image0);
        let texture = ctx.load_texture(
            "im-frame-0",
            gray_image(&frame_state),
            egui::TextureOptions::LINEAR,
        );
        if let ViewState::Directory(directory) = &mut app.state {
            directory.shown = Some(LoadedView {
                frame: frame_state,
                texture,
            });
        }
        app.view_geometry = Some(ViewGeometry {
            area: egui::Rect::from_min_size(egui::pos2(10.0, 40.0), egui::vec2(800.0, 600.0)),
            image_width: 32.0,
            image_height: 32.0,
        });
        app.camera.reset_fit(32.0, 32.0);
        app.camera_key = Some(CameraKey::Series {
            generation: 0,
            series: 0,
        });
        assert_eq!(
            app.current_info_prefix().as_deref(),
            Some("Серия 1/1 · Срез 1/2 · Im 10")
        );

        // A pending request for slice 2 exists; an old response must not change
        // the visible image or its Im label.
        let id1 = {
            let ViewState::Directory(directory) = &mut app.state else {
                panic!("not directory");
            };
            assert!(directory.session.navigate_slice(1));
            directory.session.sync().expect("slice 2 request").id
        };
        {
            let ViewState::Directory(directory) = &mut app.state else {
                panic!("not directory");
            };
            assert!(matches!(
                directory.session.handle_response(
                    DecodeResponse {
                        generation: directory.session.generation(),
                        id: id0,
                        result: Ok(frame::Image::new(32, 32, [1.0, 1.0], vec![0.0; 1024])
                            .unwrap()
                            .with_instance_number(Some(99))),
                    },
                    8192,
                ),
                ResponseOutcome::Stale
            ));
        }
        assert_eq!(
            app.current_info_prefix().as_deref(),
            Some("Серия 1/1 · Срез 1/2 · Im 10")
        );

        // The matching response updates image and Im together.
        let outcome1 = {
            let ViewState::Directory(directory) = &mut app.state else {
                panic!("not directory");
            };
            directory.session.handle_response(
                DecodeResponse {
                    generation: directory.session.generation(),
                    id: id1,
                    result: Ok(image1),
                },
                8192,
            )
        };
        app.apply_decode_outcome(
            &ctx,
            id1,
            outcome1,
            WindowSlot::One,
            default_window_values(WindowSlot::One),
            ms(1),
        );
        assert_eq!(
            app.current_info_prefix().as_deref(),
            Some("Серия 1/1 · Срез 2/2 · Im 20")
        );

        // Failure clears the old pixels and therefore the old Im label too.
        let id2 = {
            let ViewState::Directory(directory) = &mut app.state else {
                panic!("not directory");
            };
            assert!(directory.session.navigate_slice(-1));
            directory.session.sync().expect("slice 1 request").id
        };
        let failed = {
            let ViewState::Directory(directory) = &mut app.state else {
                panic!("not directory");
            };
            directory.session.handle_response(
                DecodeResponse {
                    generation: directory.session.generation(),
                    id: id2,
                    result: Err(LoadError::Corrupt),
                },
                8192,
            )
        };
        app.apply_decode_outcome(
            &ctx,
            id2,
            failed,
            WindowSlot::One,
            default_window_values(WindowSlot::One),
            ms(2),
        );
        assert_eq!(app.current_info_prefix(), None);
        if let ViewState::Directory(directory) = &app.state {
            assert!(directory.shown.is_none());
            assert!(directory.session.shown().is_none());
        }
    }
}
