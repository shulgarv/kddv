use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

use eframe::egui;
use kddv_native::dicom::{self, LoadError};
use kddv_native::frame::{FrameState, Image, WindowPreset};
use kddv_native::series::{self, Catalog, NO_SERIES_MESSAGE};
use kddv_native::session::{fits_texture, DecodeRequest, DecodeResponse, ResponseOutcome, Session};

const WINDOW_TITLE: &str = "KDDV Native";
const BACKGROUND: egui::Color32 = egui::Color32::from_rgb(20, 20, 22);

#[derive(Debug, PartialEq, Eq)]
enum Startup {
    Synthetic,
    File(PathBuf),
    Error(&'static str),
}

#[derive(Debug, PartialEq, Eq)]
struct CliArgs {
    startup: Startup,
    trace: bool,
}

fn parse_args<I>(args: I) -> CliArgs
where
    I: IntoIterator<Item = OsString>,
{
    let dashdash = OsStr::new("--");
    let trace_flag = OsStr::new("--startup-trace");
    let mut trace = false;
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
    } else if let Some(path) = path {
        Startup::File(path)
    } else {
        Startup::Synthetic
    };
    CliArgs { startup, trace }
}

/// Result of classifying and reading the startup path in the background thread.
enum Target {
    File(Result<Image, LoadError>),
    Directory(Catalog),
    Failed(LoadError),
}

fn open_target(path: &Path) -> Target {
    match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => Target::File(dicom::load_path(path)),
        Ok(metadata) if metadata.is_dir() => match series::index_directory(path) {
            Ok(catalog) => Target::Directory(catalog),
            Err(error) => Target::Failed(error),
        },
        _ => Target::Failed(LoadError::Io),
    }
}

/// Single-slot request/response mailbox shared with the decode worker.
struct MailboxState {
    pending: Option<DecodeRequest>,
    result: Option<DecodeResponse>,
    stop: bool,
}

struct DecodeMailbox {
    state: Mutex<MailboxState>,
    condvar: Condvar,
}

impl DecodeMailbox {
    fn submit(&self, request: DecodeRequest) {
        let mut state = self.state.lock().expect("decode mailbox lock");
        // Only the latest waiting request is kept.
        state.pending = Some(request);
        self.condvar.notify_one();
    }

    fn take_result(&self) -> Option<DecodeResponse> {
        self.state
            .lock()
            .expect("decode mailbox lock")
            .result
            .take()
    }
}

/// One persistent worker thread; never one thread per key press.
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
            }),
            condvar: Condvar::new(),
        });
        let worker_mailbox = Arc::clone(&mailbox);
        let spawned = std::thread::Builder::new()
            .name("kddv-decode".to_string())
            .spawn(move || loop {
                let request = {
                    let mut state = worker_mailbox.state.lock().expect("decode mailbox lock");
                    while state.pending.is_none() && !state.stop {
                        state = worker_mailbox
                            .condvar
                            .wait(state)
                            .expect("decode mailbox wait");
                    }
                    if state.stop && state.pending.is_none() {
                        break;
                    }
                    state.pending.take().expect("pending decode request")
                };

                let result = dicom::load_path(&request.path);
                {
                    let mut state = worker_mailbox.state.lock().expect("decode mailbox lock");
                    if state.stop {
                        break;
                    }
                    // Bounded response slot: an older result is replaced by a
                    // newer one instead of growing a queue.
                    state.result = Some(DecodeResponse {
                        id: request.id,
                        result,
                    });
                }
                ctx.request_repaint();
            });
        spawned.ok().map(|_| Self { mailbox })
    }

    fn submit(&self, request: DecodeRequest) {
        self.mailbox.submit(request);
    }

    fn take_result(&self) -> Option<DecodeResponse> {
        self.mailbox.take_result()
    }
}

impl Drop for DecodeWorker {
    fn drop(&mut self) {
        let mut state = self.mailbox.state.lock().expect("decode mailbox lock");
        state.stop = true;
        self.mailbox.condvar.notify_one();
    }
}

struct LoadedView {
    frame: FrameState,
    texture: egui::TextureHandle,
}

struct DirectoryView {
    session: Session,
    worker: DecodeWorker,
    shown: Option<LoadedView>,
    skipped: usize,
}

impl DirectoryView {
    fn submit_pending(&mut self) {
        if let Some(request) = self.session.sync() {
            self.worker.submit(request);
        }
    }
}

enum ViewState {
    Synthetic(LoadedView),
    Loading {
        receiver: Receiver<Target>,
    },
    Image(LoadedView),
    Directory(DirectoryView),
    Error {
        message: &'static str,
        skipped: Option<usize>,
    },
}

struct KddvApp {
    state: ViewState,
    preset: WindowPreset,
    trace_start: Option<Instant>,
    first_frame_logged: bool,
}

impl KddvApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
        startup: Startup,
        trace_start: Option<Instant>,
    ) -> Self {
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        let state = match startup {
            Startup::Synthetic => {
                let frame = FrameState::new();
                let texture = cc.egui_ctx.load_texture(
                    "synthetic-frame",
                    gray_image(&frame),
                    egui::TextureOptions::LINEAR,
                );
                ViewState::Synthetic(LoadedView { frame, texture })
            }
            Startup::File(path) => {
                let (sender, receiver) = mpsc::channel();
                let ctx = cc.egui_ctx.clone();
                let spawned = std::thread::Builder::new()
                    .name("kddv-target-load".to_string())
                    .spawn(move || {
                        let target = open_target(&path);
                        let _ = sender.send(target);
                        ctx.request_repaint();
                    });
                match spawned {
                    Ok(_) => ViewState::Loading { receiver },
                    Err(_) => ViewState::Error {
                        message: LoadError::Io.message(),
                        skipped: None,
                    },
                }
            }
            Startup::Error(message) => ViewState::Error {
                message,
                skipped: None,
            },
        };

        Self {
            state,
            preset: WindowPreset::default(),
            trace_start,
            first_frame_logged: false,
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
            ViewState::Loading { .. } | ViewState::Error { .. } => {}
        }
    }

    fn poll_startup(&mut self, ctx: &egui::Context) {
        let received = match &mut self.state {
            ViewState::Loading { receiver } => match receiver.try_recv() {
                Ok(target) => Some(target),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Target::Failed(LoadError::Io)),
            },
            _ => None,
        };
        let Some(target) = received else {
            return;
        };

        let max_side = ctx.input(|input| input.max_texture_side);
        match target {
            Target::File(Ok(image)) => {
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
            Target::File(Err(error)) => {
                self.state = ViewState::Error {
                    message: error.message(),
                    skipped: None,
                };
            }
            Target::Failed(error) => {
                self.state = ViewState::Error {
                    message: error.message(),
                    skipped: None,
                };
            }
            Target::Directory(catalog) => {
                if catalog.is_empty() {
                    self.state = ViewState::Error {
                        message: NO_SERIES_MESSAGE,
                        skipped: Some(catalog.skipped),
                    };
                } else {
                    let skipped = catalog.skipped;
                    let session = Session::new(catalog);
                    match DecodeWorker::spawn(ctx.clone()) {
                        Some(worker) => {
                            let mut directory = DirectoryView {
                                session,
                                worker,
                                shown: None,
                                skipped,
                            };
                            directory.submit_pending();
                            self.state = ViewState::Directory(directory);
                        }
                        None => {
                            self.state = ViewState::Error {
                                message: LoadError::Io.message(),
                                skipped: Some(skipped),
                            };
                        }
                    }
                }
            }
        }
    }

    fn apply_navigation(&mut self, actions: &[Navigation]) {
        let ViewState::Directory(directory) = &mut self.state else {
            return;
        };
        for action in actions {
            match *action {
                Navigation::Slice(delta) => {
                    directory.session.navigate_slice(delta);
                }
                Navigation::Series(delta) => {
                    directory.session.navigate_series(delta);
                }
            }
        }
        if !actions.is_empty() {
            directory.submit_pending();
        }
    }

    fn poll_decode(&mut self, ctx: &egui::Context) {
        let response = match &self.state {
            ViewState::Directory(directory) => directory.worker.take_result(),
            _ => None,
        };
        let Some(response) = response else {
            return;
        };
        let max_side = ctx.input(|input| input.max_texture_side);
        let preset = self.preset;

        let ViewState::Directory(directory) = &mut self.state else {
            return;
        };
        match directory.session.handle_response(response, max_side) {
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
enum Navigation {
    Slice(i32),
    Series(i32),
}

fn slice_delta_for_key(key: egui::Key) -> Option<i32> {
    match key {
        egui::Key::J | egui::Key::ArrowDown => Some(1),
        egui::Key::K | egui::Key::ArrowUp => Some(-1),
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

/// Parse slice/series navigation in event order. Repeats are accepted
/// (`repeat` is ignored); extra modifiers are rejected. Wheel down means next
/// slice, wheel up means previous slice.
fn nav_actions_from_events(events: &[egui::Event]) -> Vec<Navigation> {
    let mut actions = Vec::new();
    for event in events {
        match event {
            egui::Event::Key {
                key,
                physical_key,
                pressed,
                modifiers,
                ..
            } => {
                if !*pressed {
                    continue;
                }
                let effective_key = physical_key.or(Some(*key));
                if modifiers.is_none() {
                    if let Some(delta) = effective_key.and_then(slice_delta_for_key) {
                        actions.push(Navigation::Slice(delta));
                    }
                } else if *modifiers == egui::Modifiers::SHIFT {
                    if let Some(delta) = effective_key.and_then(series_delta_for_key) {
                        actions.push(Navigation::Series(delta));
                    }
                }
            }
            egui::Event::MouseWheel {
                delta, modifiers, ..
            } => {
                if modifiers.is_none() && delta.y != 0.0 {
                    if delta.y < 0.0 {
                        actions.push(Navigation::Slice(1));
                    } else {
                        actions.push(Navigation::Slice(-1));
                    }
                }
            }
            _ => {}
        }
    }
    actions
}

impl eframe::App for KddvApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        self.poll_startup(&ctx);

        if let Some(preset) = ctx.input(|input| preset_from_events(&input.events)) {
            self.set_preset(preset);
        }

        let actions = ctx.input(|input| nav_actions_from_events(&input.events));
        if !actions.is_empty() {
            self.apply_navigation(&actions);
        }

        // Input and any new request are processed before applying a worker
        // response, so a late result can never overwrite a newer target.
        self.poll_decode(&ctx);

        let mut showed_image = false;
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(BACKGROUND))
            .show(ui, |ui| match &self.state {
                ViewState::Synthetic(view) => {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("SYNTHETIC").strong());
                        ui.label(format!("W/C {}", view.frame.preset().label()));
                    });
                    ui.add_space(6.0);
                    showed_image = draw_image(ui, view);
                }
                ViewState::Image(view) => {
                    let image = view.frame.image();
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("CT").strong());
                        ui.label(format!("{}×{}", image.columns(), image.rows()));
                        ui.label(format!("W/C {}", view.frame.preset().label()));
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
                        ui.horizontal(|ui| {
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
                        });
                        ui.add_space(6.0);
                        showed_image = draw_image(ui, view);
                    } else if let Some(message) = directory.session.error_message() {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("Ошибка").strong());
                            ui.label(message);
                            ui.label(format!("Пропущено: {}", directory.skipped));
                        });
                    } else {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("CT").strong());
                            ui.label(format!("Пропущено: {}", directory.skipped));
                        });
                        ui.add_space(6.0);
                        ui.label("Загрузка...");
                    }
                }
                ViewState::Loading { .. } => {
                    ui.label("Загрузка...");
                }
                ViewState::Error { message, skipped } => {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Ошибка").strong());
                        ui.label(*message);
                        if let Some(skipped) = skipped {
                            ui.label(format!("Пропущено: {skipped}"));
                        }
                    });
                }
            });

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
    let CliArgs { startup, trace } = parse_args(std::env::args_os().skip(1));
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
            Ok(Box::new(KddvApp::new(cc, startup, trace_start)))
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
            nav_actions_from_events(&events),
            vec![
                Navigation::Slice(1),
                Navigation::Slice(1),
                Navigation::Slice(-1),
                Navigation::Slice(-1),
            ]
        );

        // Physical key wins over logical key.
        assert_eq!(
            nav_actions_from_events(&[press(egui::Key::K, Some(egui::Key::J))]),
            vec![Navigation::Slice(1)]
        );
        assert!(nav_actions_from_events(&[press(egui::Key::J, Some(egui::Key::A))]).is_empty());
        assert_eq!(
            nav_actions_from_events(&[press(egui::Key::J, None)]),
            vec![Navigation::Slice(1)]
        );
    }

    #[test]
    fn repeat_is_accepted_and_modifiers_are_ignored_for_slice_keys() {
        assert_eq!(
            nav_actions_from_events(&[repeat_key_event(egui::Key::J, Some(egui::Key::J))]),
            vec![Navigation::Slice(1)]
        );
        for modifiers in [
            egui::Modifiers::SHIFT,
            egui::Modifiers::CTRL,
            egui::Modifiers::ALT,
            egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
        ] {
            let events = [key_event(egui::Key::J, Some(egui::Key::J), true, modifiers)];
            assert!(nav_actions_from_events(&events).is_empty());
        }
        let release = [key_event(
            egui::Key::J,
            Some(egui::Key::J),
            false,
            egui::Modifiers::NONE,
        )];
        assert!(nav_actions_from_events(&release).is_empty());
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
        assert_eq!(nav_actions_from_events(&next), vec![Navigation::Series(1)]);
        assert_eq!(nav_actions_from_events(&prev), vec![Navigation::Series(-1)]);

        // Physical position wins; extra modifiers are rejected; no-Shift is not
        // a series switch.
        let physical = [key_event(
            egui::Key::Comma,
            Some(egui::Key::Period),
            true,
            egui::Modifiers::SHIFT,
        )];
        assert_eq!(
            nav_actions_from_events(&physical),
            vec![Navigation::Series(1)]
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
            assert!(nav_actions_from_events(&events).is_empty());
        }
    }

    #[test]
    fn wheel_down_is_next_slice_and_wheel_up_is_previous() {
        assert_eq!(
            nav_actions_from_events(&[wheel(-1.0, egui::Modifiers::NONE)]),
            vec![Navigation::Slice(1)]
        );
        assert_eq!(
            nav_actions_from_events(&[wheel(1.0, egui::Modifiers::NONE)]),
            vec![Navigation::Slice(-1)]
        );
        assert!(nav_actions_from_events(&[wheel(-1.0, egui::Modifiers::CTRL)]).is_empty());
        assert!(nav_actions_from_events(&[wheel(0.0, egui::Modifiers::NONE)]).is_empty());
    }

    #[test]
    fn rapid_sequence_is_kept_in_event_order() {
        let events = [
            press(egui::Key::J, Some(egui::Key::J)),
            press(egui::Key::J, Some(egui::Key::J)),
            press(egui::Key::K, Some(egui::Key::K)),
        ];
        assert_eq!(
            nav_actions_from_events(&events),
            vec![
                Navigation::Slice(1),
                Navigation::Slice(1),
                Navigation::Slice(-1),
            ]
        );
    }

    #[test]
    fn cli_no_arguments_keeps_synthetic() {
        assert_eq!(
            parse_args(args(&[])),
            CliArgs {
                startup: Startup::Synthetic,
                trace: false
            }
        );
    }

    #[test]
    fn cli_path_and_trace_flag() {
        assert_eq!(
            parse_args(args(&["--startup-trace", "scan.bin"])),
            CliArgs {
                startup: Startup::File(PathBuf::from("scan.bin")),
                trace: true
            }
        );
    }

    #[test]
    fn cli_double_dash_allows_flag_like_path() {
        assert_eq!(
            parse_args(args(&["--", "--startup-trace"])),
            CliArgs {
                startup: Startup::File(PathBuf::from("--startup-trace")),
                trace: false
            }
        );
    }

    #[test]
    fn cli_rejects_unknown_flags_and_extra_arguments() {
        assert_eq!(
            parse_args(args(&["--bogus"])),
            CliArgs {
                startup: Startup::Error("Неизвестный флаг"),
                trace: false
            }
        );
        assert_eq!(
            parse_args(args(&["first.dcm", "second.dcm"])),
            CliArgs {
                startup: Startup::Error("Лишние аргументы"),
                trace: false
            }
        );
        assert_eq!(
            parse_args(args(&["--startup-trace", "first.dcm", "--other"])),
            CliArgs {
                startup: Startup::Error("Неизвестный флаг"),
                trace: true
            }
        );
    }
}
