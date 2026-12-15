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

impl eframe::App for KddvApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        let key_number = ctx.input(|input| {
            if input.modifiers.any() {
                return None;
            }
            if input.key_pressed(egui::Key::Num1) {
                Some(1)
            } else if input.key_pressed(egui::Key::Num2) {
                Some(2)
            } else {
                None
            }
        });
        if let Some(preset) = key_number.and_then(WindowPreset::for_key_number) {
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
