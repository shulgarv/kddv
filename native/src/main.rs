use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use kddv_native::dicom::{self, LoadError};
use kddv_native::frame::{FrameState, WindowPreset};
use kddv_native::loader::{self, LoadingVisual};
use kddv_native::open::{LoadedTarget, OpenPool, OpenProgressSnapshot};
use kddv_native::picker::{self, ListPool, PickerActivate, PickerModel};
use kddv_native::scroll::{ScrollController, ScrollInput, ScrollKey, ScrollTiming, ScrollTrace};
use kddv_native::series::NO_SERIES_MESSAGE;
use kddv_native::session::{fits_texture, DecodeRequest, DecodeResponse, ResponseOutcome, Session};

const WINDOW_TITLE: &str = "KDDV Native";
const BACKGROUND: egui::Color32 = egui::Color32::from_rgb(20, 20, 22);
const PICKER_BUTTON_BG: egui::Color32 = egui::Color32::from_rgb(46, 52, 64);
// `--background: 160 25% 6%` and `--primary: 150 52% 67%` from kddv-theme.css.
const LOADER_BACKGROUND: egui::Color32 = egui::Color32::from_rgb(11, 19, 17);
const LOADER_PRIMARY: egui::Color32 = egui::Color32::from_rgb(127, 215, 171);
const LOADER_REPAINT: Duration = Duration::from_millis(33);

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

                let result = dicom::load_path(&request.path);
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

struct KddvApp {
    state: ViewState,
    picker: PickerModel,
    picker_fallback: Option<PathBuf>,
    open_pool: Option<OpenPool>,
    list_pool: Option<ListPool>,
    decode_worker: Option<DecodeWorker>,
    generation: u64,
    preset: WindowPreset,
    trace_start: Option<Instant>,
    first_frame_logged: bool,
    scroll_to_selection: bool,
    animation_clock: Instant,
    loader_visual: Option<LoadingVisual>,
    scroll: ScrollController,
    scroll_trace: ScrollTrace,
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
        let mut app = Self {
            state: ViewState::Picker,
            picker: PickerModel::new(start_dir.clone()),
            picker_fallback: fallback,
            open_pool,
            list_pool,
            decode_worker,
            generation: 0,
            preset: WindowPreset::default(),
            trace_start,
            first_frame_logged: false,
            scroll_to_selection: false,
            animation_clock: Instant::now(),
            loader_visual: None,
            scroll: ScrollController::new(ScrollTiming::default()),
            scroll_trace: ScrollTrace::new(scroll_trace_enabled),
        };

        match startup {
            Startup::Picker => {
                app.submit_picker_request(start_dir, true);
            }
            Startup::Synthetic => {
                let frame = FrameState::new();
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

    fn reset_scroll_abort(&mut self, now: Duration) {
        let was_active = self.scroll.is_active();
        self.scroll.reset();
        if was_active {
            self.scroll_trace.end_hold(now, false);
        }
        self.scroll_trace.discard_pending();
    }

    fn flush_scroll_trace(&mut self) {
        for summary in self.scroll_trace.flush() {
            eprintln!("{summary}");
        }
    }

    fn return_to_picker(&mut self, ctx: &egui::Context) {
        let now = self.animation_clock.elapsed();
        self.reset_scroll_abort(now);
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

    fn set_preset(&mut self, preset: WindowPreset) {
        if self.preset == preset {
            return;
        }
        self.preset = preset;
        match &mut self.state {
            ViewState::Synthetic(view) | ViewState::Image(view) => {
                if view.frame.set_preset(preset) {
                    view.texture
                        .set(gray_image(&view.frame), egui::TextureOptions::LINEAR);
                }
            }
            ViewState::Directory(directory) => {
                if let Some(view) = &mut directory.shown {
                    if view.frame.set_preset(preset) {
                        view.texture
                            .set(gray_image(&view.frame), egui::TextureOptions::LINEAR);
                    }
                }
            }
            ViewState::Picker | ViewState::Loading | ViewState::Error { .. } => {}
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

    fn process_viewer_events(
        &mut self,
        events: &[ViewerEvent],
        now: Duration,
    ) -> (bool, Option<u64>) {
        let mut changed = false;
        let mut owner = None;
        for event in events {
            match *event {
                ViewerEvent::Modifiers { shift, blocked } => {
                    let was_active = self.scroll.is_active();
                    self.scroll
                        .handle(ScrollInput::Modifiers { shift, blocked }, now);
                    if was_active && !self.scroll.is_active() {
                        self.scroll_trace.end_hold(now, true);
                    }
                }
                ViewerEvent::Press {
                    key,
                    shift,
                    blocked,
                } => {
                    let was_active = self.scroll.is_active();
                    let step = self.scroll.handle(
                        ScrollInput::Press {
                            key,
                            shift,
                            blocked,
                        },
                        now,
                    );
                    if !was_active && self.scroll.is_active() {
                        self.scroll_trace.begin_hold(now);
                    }
                    if let Some(step) = step {
                        let delta = step.direction * step.steps as i32;
                        let moved = self.navigate_slice_requested(delta);
                        if moved != 0 {
                            changed = true;
                            let actual = moved.unsigned_abs();
                            if let Some(seq) = self.scroll_trace.record_step(actual, 0) {
                                owner = Some(seq);
                            }
                        } else if self.scroll.is_active() {
                            // Boundary: stop the repeat instead of spinning a
                            // repaint timer that can never move the target.
                            self.scroll.clear_active();
                            self.scroll_trace.end_hold(now, true);
                        }
                    } else if was_active && !self.scroll.is_active() {
                        self.scroll_trace.end_hold(now, true);
                    }
                }
                ViewerEvent::Release(key) => {
                    let was_active = self.scroll.is_active();
                    self.scroll.handle(ScrollInput::Release(key), now);
                    if was_active && !self.scroll.is_active() {
                        self.scroll_trace.end_hold(now, true);
                    }
                }
                ViewerEvent::FocusLost => {
                    let was_active = self.scroll.is_active();
                    self.scroll.handle(ScrollInput::FocusLost, now);
                    if was_active && !self.scroll.is_active() {
                        self.scroll_trace.end_hold(now, true);
                    }
                }
                ViewerEvent::Series(delta) => {
                    if self.navigate_series_requested(delta) {
                        changed = true;
                        owner = None;
                        let was_active = self.scroll.is_active();
                        self.scroll.reset();
                        if was_active {
                            self.scroll_trace.end_hold(now, false);
                        }
                    }
                }
                ViewerEvent::WheelSlice(delta) => {
                    if self.navigate_slice_requested(delta) != 0 {
                        changed = true;
                    }
                }
            }
        }
        (changed, owner)
    }

    /// Automatic scrolling runs after a ready decode response has been shown.
    /// While a decode is in flight no timer repaint is scheduled, so slow
    /// decoding is not flooded with target changes or replacement requests.
    fn auto_scroll_step(&mut self, now: Duration) -> Option<Duration> {
        if !self.scroll.is_active() {
            return None;
        }
        let (is_directory, ready) = match &self.state {
            ViewState::Directory(directory) => (true, !directory.session.is_loading()),
            _ => (false, false),
        };
        if !is_directory {
            self.scroll.clear_active();
            self.scroll_trace.end_hold(now, true);
            return None;
        }
        if !ready {
            return None;
        }
        let Some(step) = self.scroll.poll(now) else {
            return self.scroll.next_due().map(|due| due.saturating_sub(now));
        };
        let requested = step.direction * step.steps as i32;
        let moved = self.navigate_slice_requested(requested);
        if moved == 0 {
            self.scroll.clear_active();
            self.scroll_trace.end_hold(now, true);
            return None;
        }
        let actual = moved.unsigned_abs();
        let owner = self
            .scroll_trace
            .record_step(actual, actual.saturating_sub(1));
        self.sync_directory_now(now, owner);
        let loading = match &self.state {
            ViewState::Directory(directory) => directory.session.is_loading(),
            _ => false,
        };
        if loading {
            None
        } else {
            self.scroll.next_due().map(|due| due.saturating_sub(now))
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
        match target {
            LoadedTarget::File(Ok(image)) => {
                if !fits_texture(image.columns(), image.rows(), max_side) {
                    self.state = ViewState::Error {
                        message: "Image exceeds GPU texture size limit",
                        skipped: None,
                    };
                } else {
                    let frame = FrameState::from_image_with_preset(image, self.preset);
                    let texture =
                        ctx.load_texture("frame", gray_image(&frame), egui::TextureOptions::LINEAR);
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
        if response.generation != self.generation {
            return;
        }
        let response_id = response.id;
        let max_side = ctx.input(|input| input.max_texture_side);
        let preset = self.preset;

        let ViewState::Directory(directory) = &mut self.state else {
            return;
        };
        let outcome = directory.session.handle_response(response, max_side);
        let shown = matches!(outcome, ResponseOutcome::Shown { .. });
        self.scroll_trace.response(response_id, shown, now);
        match outcome {
            ResponseOutcome::Stale => {}
            ResponseOutcome::Shown { image, .. } => {
                let frame = FrameState::from_image_with_preset(image, preset);
                let colors = gray_image(&frame);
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
            ResponseOutcome::Failed { .. } => {
                // Old pixels must not be presented as the failed slice.
                directory.shown = None;
            }
        }
    }
}

fn gray_image(frame: &FrameState) -> egui::ColorImage {
    let image = frame.image();
    egui::ColorImage::from_gray([image.columns(), image.rows()], frame.pixels())
}

fn draw_image(ui: &mut egui::Ui, view: &LoadedView) -> bool {
    let available = ui.available_size();
    let (area, _) = ui.allocate_exact_size(available, egui::Sense::hover());
    let image = view.frame.image();
    let width = image.display_width();
    let height = image.display_height();
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return false;
    }
    let scale = (f64::from(area.width()) / width).min(f64::from(area.height()) / height);
    if !scale.is_finite() || scale <= 0.0 {
        return false;
    }
    let size = egui::vec2((width * scale) as f32, (height * scale) as f32);
    let rect = egui::Rect::from_center_size(area.center(), size);
    ui.painter().image(
        view.texture.id(),
        rect,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        egui::Color32::WHITE,
    );
    true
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
            "↑/↓ или J/K — выбор · Enter — открыть · Backspace — наверх · 1 — файл · 2 — текущая папка · Esc — выход",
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
            .add_enabled(file_enabled, egui::Button::new("Открыть файл (1)"))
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
        _ => None,
    }
}

/// Pick the preset from key events only, using the state carried by each event.
///
/// Physical key position wins; the logical key is a fallback only when the
/// event has no physical key. Modifiers are taken from the event, not from the
/// frame's current input state, so a modifier released in the same frame cannot
/// turn a modified press into a preset switch. The last matching press in the
/// frame wins. Release events and key numbers without a preset are ignored.
fn preset_from_events(events: &[egui::Event]) -> Option<WindowPreset> {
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
        if let Some(preset) = effective_key
            .and_then(digit_for_key)
            .and_then(WindowPreset::for_key_number)
        {
            selected = Some(preset);
        }
    }
    selected
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ViewerEvent {
    Press {
        key: ScrollKey,
        shift: bool,
        blocked: bool,
    },
    Release(ScrollKey),
    Modifiers {
        shift: bool,
        blocked: bool,
    },
    FocusLost,
    Series(i32),
    WheelSlice(i32),
}

fn scroll_key_from_key(key: egui::Key) -> Option<ScrollKey> {
    match key {
        egui::Key::J => Some(ScrollKey::J),
        egui::Key::ArrowDown => Some(ScrollKey::ArrowDown),
        egui::Key::K => Some(ScrollKey::K),
        egui::Key::ArrowUp => Some(ScrollKey::ArrowUp),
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

fn blocked_modifiers(modifiers: egui::Modifiers) -> bool {
    modifiers.ctrl || modifiers.alt || modifiers.mac_cmd || modifiers.command
}

/// Parse viewer input in event order. Slice keys become press/release input
/// for the hold controller with system repeats removed; Ctrl/Alt/Command are
/// carried as a blocked flag so they stop an active hold. Series switching and
/// wheel navigation keep their existing behaviour.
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
                let blocked = blocked_modifiers(*modifiers);
                if let Some(scroll_key) = effective_key.and_then(scroll_key_from_key) {
                    if *repeat {
                        continue;
                    }
                    if *pressed {
                        parsed.push(ViewerEvent::Press {
                            key: scroll_key,
                            shift: modifiers.shift,
                            blocked,
                        });
                    } else {
                        parsed.push(ViewerEvent::Release(scroll_key));
                    }
                    continue;
                }
                if *pressed && *modifiers == egui::Modifiers::SHIFT {
                    if let Some(delta) = effective_key.and_then(series_delta_for_key) {
                        parsed.push(ViewerEvent::Series(delta));
                    }
                }
            }
            egui::Event::ModifiersChanged(modifiers) => {
                parsed.push(ViewerEvent::Modifiers {
                    shift: modifiers.shift,
                    blocked: blocked_modifiers(*modifiers),
                });
            }
            egui::Event::WindowFocused(false) => parsed.push(ViewerEvent::FocusLost),
            egui::Event::MouseWheel {
                delta, modifiers, ..
            } => {
                if modifiers.is_none() && delta.y != 0.0 {
                    let direction = if delta.y < 0.0 { 1 } else { -1 };
                    parsed.push(ViewerEvent::WheelSlice(direction));
                }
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

        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        let now = self.animation_clock.elapsed();
        let initial_picker = matches!(self.state, ViewState::Picker);
        if initial_picker {
            let inputs = ctx.input(|input| picker_inputs_from_events(&input.events));
            for input in inputs {
                if !matches!(self.state, ViewState::Picker) {
                    break;
                }
                self.apply_picker_input(input);
            }
        } else {
            let f5 = ctx.input(|input| input.key_pressed(egui::Key::F5));
            if f5 {
                self.return_to_picker(&ctx);
            } else {
                if let Some(preset) = ctx.input(|input| preset_from_events(&input.events)) {
                    self.set_preset(preset);
                }
                if matches!(self.state, ViewState::Directory(_)) {
                    let events = ctx.input(|input| parsed_viewer_events(&input.events));
                    let (changed, owner) = self.process_viewer_events(&events, now);
                    if changed {
                        self.sync_directory_now(now, owner);
                    }
                }
            }
        }

        // Explicit input and any new request are processed before applying
        // worker responses, so stale results can never overwrite newer
        // targets. The automatic scroll step comes after a ready response has
        // reached the screen.
        self.poll_list();
        self.poll_open(&ctx);
        self.poll_decode(&ctx, now);
        let scroll_repaint = self.auto_scroll_step(now);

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
        let mut showed_image = false;
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(BACKGROUND))
            .show(ui, |ui| match &self.state {
                ViewState::Picker => {
                    draw_picker(ui, &self.picker, scroll_to_selection, &mut ui_actions);
                }
                ViewState::Synthetic(view) => {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new("SYNTHETIC").strong());
                        ui.label(format!("W/C {}", view.frame.preset().label()));
                        change_study_button(ui, &mut ui_actions);
                    });
                    ui.add_space(6.0);
                    showed_image = draw_image(ui, view);
                }
                ViewState::Image(view) => {
                    let image = view.frame.image();
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new("CT").strong());
                        ui.label(format!("{}×{}", image.columns(), image.rows()));
                        ui.label(format!("W/C {}", view.frame.preset().label()));
                        change_study_button(ui, &mut ui_actions);
                    });
                    ui.add_space(6.0);
                    showed_image = draw_image(ui, view);
                }
                ViewState::Directory(directory) => {
                    let series_count = directory.session.series_count();
                    if let (Some(view), Some(shown)) = (&directory.shown, directory.session.shown())
                    {
                        let image = view.frame.image();
                        let slice_count =
                            directory.session.series_frame_count(shown.position.series);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(egui::RichText::new("CT").strong());
                            ui.label(format!(
                                "Series {}/{} · Slice {}/{}",
                                shown.position.series + 1,
                                series_count,
                                shown.position.slice + 1,
                                slice_count
                            ));
                            ui.label(format!("{}×{}", image.columns(), image.rows()));
                            ui.label(format!("W/C {}", view.frame.preset().label()));
                            ui.label(format!("Пропущено: {}", directory.skipped));
                            if directory.session.is_loading() {
                                ui.label("Загрузка...");
                            }
                            change_study_button(ui, &mut ui_actions);
                        });
                        ui.add_space(6.0);
                        showed_image = draw_image(ui, view);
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

        if rendered_picker {
            self.scroll_to_selection = false;
        }
        for action in ui_actions {
            self.apply_ui_action(action, &ctx);
        }
        if loader_animating && self.loader_visual.is_some() {
            ctx.request_repaint_after(LOADER_REPAINT);
        }
        if self.scroll.is_active() {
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
    fn physical_num2_with_logical_num1_selects_wide() {
        let events = [press(egui::Key::Num1, Some(egui::Key::Num2))];
        assert_eq!(preset_from_events(&events), Some(WindowPreset::Wide));
    }

    #[test]
    fn physical_a_with_logical_num2_selects_nothing() {
        let events = [press(egui::Key::Num2, Some(egui::Key::A))];
        assert_eq!(preset_from_events(&events), None);
    }

    #[test]
    fn missing_physical_key_falls_back_to_logical_digit() {
        let events = [press(egui::Key::Num2, None)];
        assert_eq!(preset_from_events(&events), Some(WindowPreset::Wide));
    }

    #[test]
    fn release_selects_nothing() {
        let events = [key_event(
            egui::Key::Num1,
            Some(egui::Key::Num1),
            false,
            egui::Modifiers::NONE,
        )];
        assert_eq!(preset_from_events(&events), None);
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
            assert_eq!(preset_from_events(&events), None);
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
        assert_eq!(preset_from_events(&events), None);
    }

    #[test]
    fn last_matching_press_in_frame_wins() {
        let events = [
            press(egui::Key::Num2, Some(egui::Key::Num2)),
            press(egui::Key::Num1, Some(egui::Key::Num1)),
        ];
        assert_eq!(preset_from_events(&events), Some(WindowPreset::SoftTissue));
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
                    key: ScrollKey::J,
                    shift: false,
                    blocked: false
                },
                ViewerEvent::Press {
                    key: ScrollKey::ArrowDown,
                    shift: false,
                    blocked: false
                },
                ViewerEvent::Press {
                    key: ScrollKey::K,
                    shift: false,
                    blocked: false
                },
                ViewerEvent::Press {
                    key: ScrollKey::ArrowUp,
                    shift: false,
                    blocked: false
                },
            ]
        );

        // Physical position wins over logical key (including other layouts).
        assert_eq!(
            parsed_viewer_events(&[press(egui::Key::K, Some(egui::Key::J))]),
            vec![ViewerEvent::Press {
                key: ScrollKey::J,
                shift: false,
                blocked: false
            }]
        );
        assert!(parsed_viewer_events(&[press(egui::Key::J, Some(egui::Key::A))]).is_empty());
        assert_eq!(
            parsed_viewer_events(&[press(egui::Key::J, None)]),
            vec![ViewerEvent::Press {
                key: ScrollKey::J,
                shift: false,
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
            vec![ViewerEvent::Release(ScrollKey::J)]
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

        // Shift accelerates scrolling; Ctrl/Alt/Command block it.
        assert_eq!(
            parsed_viewer_events(&[key_event(
                egui::Key::J,
                Some(egui::Key::J),
                true,
                egui::Modifiers::SHIFT
            )]),
            vec![ViewerEvent::Press {
                key: ScrollKey::J,
                shift: true,
                blocked: false
            }]
        );
        for modifiers in [
            egui::Modifiers::CTRL,
            egui::Modifiers::ALT,
            egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
        ] {
            let events = [key_event(egui::Key::J, Some(egui::Key::J), true, modifiers)];
            assert_eq!(
                parsed_viewer_events(&events),
                vec![ViewerEvent::Press {
                    key: ScrollKey::J,
                    shift: modifiers.shift,
                    blocked: true
                }]
            );
        }
        assert_eq!(
            parsed_viewer_events(&[egui::Event::ModifiersChanged(egui::Modifiers::CTRL)]),
            vec![ViewerEvent::Modifiers {
                shift: false,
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
            assert!(parsed_viewer_events(&events).is_empty());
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
        assert!(parsed_viewer_events(&[wheel(-1.0, egui::Modifiers::CTRL)]).is_empty());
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
                    key: ScrollKey::J,
                    shift: false,
                    blocked: false
                },
                ViewerEvent::Press {
                    key: ScrollKey::J,
                    shift: false,
                    blocked: false
                },
                ViewerEvent::Press {
                    key: ScrollKey::K,
                    shift: false,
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

    fn directory_app(frames: usize) -> KddvApp {
        use kddv_native::series::{Catalog, FrameRef, Series};

        let catalog = Catalog {
            series: vec![Series {
                study_instance_uid: "study.1".into(),
                series_instance_uid: "series.1".into(),
                series_number: Some(1),
                frames: (0..frames)
                    .map(|index| FrameRef {
                        path: PathBuf::from(format!("frame-{index}.dcm")),
                        sop_instance_uid: format!("sop.{index}"),
                        projection_mm: index as f64,
                    })
                    .collect(),
            }],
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
            preset: WindowPreset::default(),
            trace_start: None,
            first_frame_logged: false,
            scroll_to_selection: false,
            animation_clock: Instant::now(),
            loader_visual: None,
            scroll: ScrollController::default(),
            scroll_trace: ScrollTrace::new(true),
        }
    }

    fn requested_position(app: &KddvApp) -> kddv_native::session::Position {
        match &app.state {
            ViewState::Directory(directory) => directory.session.requested_position(),
            _ => panic!("not in a directory view"),
        }
    }

    #[test]
    fn press_and_release_in_one_frame_give_one_step_and_no_repeat() {
        let mut app = directory_app(4);
        let parsed = parsed_viewer_events(&[
            key_event(
                egui::Key::J,
                Some(egui::Key::J),
                true,
                egui::Modifiers::NONE,
            ),
            key_event(
                egui::Key::J,
                Some(egui::Key::J),
                false,
                egui::Modifiers::NONE,
            ),
        ]);
        let (changed, owner) = app.process_viewer_events(&parsed, Duration::ZERO);
        assert!(changed);
        assert!(owner.is_some());
        assert!(!app.scroll.is_active());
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
    fn boundary_hold_stops_without_repaint_timer() {
        let mut app = directory_app(3);
        if let ViewState::Directory(directory) = &mut app.state {
            assert!(directory.session.navigate_slice(10));
        }
        assert_eq!(requested_position(&app).slice, 2);
        let parsed = parsed_viewer_events(&[press(egui::Key::J, Some(egui::Key::J))]);
        let (changed, owner) = app.process_viewer_events(&parsed, Duration::ZERO);
        assert!(!changed);
        assert!(owner.is_none());
        assert!(!app.scroll.is_active());
        assert!(app.scroll.next_due().is_none());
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
                    .map(|i| FrameRef {
                        path: PathBuf::from(format!("frame-{i}.dcm")),
                        sop_instance_uid: format!("sop.{i}"),
                        projection_mm: f64::from(i),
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
}
