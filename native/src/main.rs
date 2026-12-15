use std::time::Instant;

use eframe::egui;
use kddv_native::frame::{FrameState, WindowPreset, FRAME_SIDE};

const WINDOW_TITLE: &str = "KDDV Native";
const BACKGROUND: egui::Color32 = egui::Color32::from_rgb(20, 20, 22);

struct KddvApp {
    frame: FrameState,
    texture: egui::TextureHandle,
    trace_start: Option<Instant>,
    first_frame_logged: bool,
}

impl KddvApp {
    fn new(cc: &eframe::CreationContext<'_>, trace_start: Option<Instant>) -> Self {
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        let frame = FrameState::new();
        let texture = cc.egui_ctx.load_texture(
            "synthetic-frame",
            gray_image(&frame),
            egui::TextureOptions::LINEAR,
        );
        Self {
            frame,
            texture,
            trace_start,
            first_frame_logged: false,
        }
    }

    fn set_preset(&mut self, preset: WindowPreset) {
        if self.frame.set_preset(preset) {
            self.texture
                .set(gray_image(&self.frame), egui::TextureOptions::LINEAR);
        }
    }
}

fn gray_image(frame: &FrameState) -> egui::ColorImage {
    egui::ColorImage::from_gray([FRAME_SIDE, FRAME_SIDE], frame.pixels())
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

        if let Some(preset) = ctx.input(|input| preset_from_events(&input.events)) {
            self.set_preset(preset);
        }

        let mut showed_image = false;
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(BACKGROUND))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("SYNTHETIC").strong());
                    ui.label(format!("W/C {}", self.frame.preset().label()));
                });
                ui.add_space(6.0);

                let available = ui.available_size();
                let (area, _) = ui.allocate_exact_size(available, egui::Sense::hover());
                let side = FRAME_SIDE as f32;
                let scale = (area.width() / side).min(area.height() / side);
                if scale > 0.0 {
                    let rect = egui::Rect::from_center_size(
                        area.center(),
                        egui::vec2(side * scale, side * scale),
                    );
                    ui.painter().image(
                        self.texture.id(),
                        rect,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        egui::Color32::WHITE,
                    );
                    showed_image = true;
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
    let trace_start = std::env::args()
        .skip(1)
        .any(|arg| arg == "--startup-trace")
        .then_some(start);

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
            Ok(Box::new(KddvApp::new(cc, trace_start)))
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
}
