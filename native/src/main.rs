use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Instant;

use eframe::egui;
use kddv_native::dicom::{self, LoadError};
use kddv_native::frame::{FrameState, Image, WindowPreset};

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

struct LoadedView {
    frame: FrameState,
    texture: egui::TextureHandle,
}

enum ViewState {
    Synthetic(LoadedView),
    Image(LoadedView),
    Loading {
        receiver: Receiver<Result<Image, LoadError>>,
    },
    Error {
        message: &'static str,
    },
}

struct KddvApp {
    state: ViewState,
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
                    .name("kddv-dicom-load".to_string())
                    .spawn(move || {
                        let result = dicom::load_path(&path);
                        let _ = sender.send(result);
                        ctx.request_repaint();
                    });
                match spawned {
                    Ok(_) => ViewState::Loading { receiver },
                    Err(_) => ViewState::Error {
                        message: LoadError::Io.message(),
                    },
                }
            }
            Startup::Error(message) => ViewState::Error { message },
        };

        Self {
            state,
            trace_start,
            first_frame_logged: false,
        }
    }

    fn set_preset(&mut self, preset: WindowPreset) {
        let view = match &mut self.state {
            ViewState::Synthetic(view) | ViewState::Image(view) => view,
            ViewState::Loading { .. } | ViewState::Error { .. } => return,
        };
        if view.frame.set_preset(preset) {
            view.texture
                .set(gray_image(&view.frame), egui::TextureOptions::LINEAR);
        }
    }

    fn poll_load(&mut self, ctx: &egui::Context) {
        let result = match &mut self.state {
            ViewState::Loading { receiver } => match receiver.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err(LoadError::Io)),
            },
            _ => None,
        };
        let Some(result) = result else {
            return;
        };

        let max_side = ctx.input(|input| input.max_texture_side);
        match result {
            Ok(image) if !fits_texture(image.columns(), image.rows(), max_side) => {
                self.state = ViewState::Error {
                    message: "Image exceeds GPU texture size limit",
                };
            }
            Ok(image) => {
                let frame = FrameState::from_image(image);
                let texture =
                    ctx.load_texture("frame", gray_image(&frame), egui::TextureOptions::LINEAR);
                self.state = ViewState::Image(LoadedView { frame, texture });
            }
            Err(error) => {
                self.state = ViewState::Error {
                    message: error.message(),
                };
            }
        }
    }
}

// The decoder's pixel budget does not bound either GPU texture dimension.
fn fits_texture(columns: usize, rows: usize, max_side: usize) -> bool {
    columns <= max_side && rows <= max_side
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

impl eframe::App for KddvApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        self.poll_load(&ctx);

        if let Some(preset) = ctx.input(|input| preset_from_events(&input.events)) {
            self.set_preset(preset);
        }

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
                ViewState::Loading { .. } => {
                    ui.label("Загрузка...");
                }
                ViewState::Error { message } => {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Ошибка").strong());
                        ui.label(*message);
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

    fn press(key: egui::Key, physical_key: Option<egui::Key>) -> egui::Event {
        key_event(key, physical_key, true, egui::Modifiers::NONE)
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
