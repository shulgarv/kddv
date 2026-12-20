//! Compact grid controls and the temporary layout chooser.
//!
//! Input routing itself lives in `kddv_native::view_route`; this module only
//! paints the controls and lets egui report hover/click for the chooser.

use super::*;
use kddv_native::view_route::layout_for_choice_key;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LayoutChooserModalAction {
    None,
    Cancel,
    Choose(Layout),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LayoutChooserGeometry {
    pub(super) panel: egui::Rect,
    pub(super) buttons: [(Layout, egui::Rect); 3],
}

/// Layout digits are read only while the temporary chooser is open; outside
/// it the same unmodified digits remain W/C preset keys.
pub(super) fn layout_choice_from_events(events: &[egui::Event]) -> Option<Layout> {
    let mut selected = None;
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
        if !*pressed || *repeat || *modifiers != egui::Modifiers::NONE {
            continue;
        }
        let effective = physical_key.unwrap_or(*key);
        let digit = match effective {
            egui::Key::Num1 => Some(1),
            egui::Key::Num2 => Some(2),
            egui::Key::Num4 => Some(4),
            _ => None,
        };
        if let Some(layout) = digit.and_then(layout_for_choice_key) {
            selected = Some(layout);
        }
    }
    selected
}

fn layout_choice_label(layout: Layout) -> &'static str {
    match layout {
        Layout::Single => "1 — одно окно (1×1)",
        Layout::Pair => "2 — два окна (1×2)",
        Layout::Grid => "4 — сетка (2×2)",
    }
}

/// Deterministic geometry so mouse and keyboard reach the same chooser actions.
pub(super) fn layout_chooser_geometry(screen: egui::Rect) -> LayoutChooserGeometry {
    let width = (screen.width() - 32.0).clamp(220.0, 320.0);
    let height = 190.0_f32.min(screen.height().max(0.0));
    let panel = egui::Rect::from_center_size(screen.center(), egui::vec2(width, height));
    let pad = 14.0;
    let button_height = 36.0;
    let gap = 8.0;
    let top = panel.min.y + 44.0;
    let button_width = (panel.width() - pad * 2.0).max(1.0);
    let button = |index: usize| {
        let y = top + index as f32 * (button_height + gap);
        egui::Rect::from_min_size(
            egui::pos2(panel.min.x + pad, y),
            egui::vec2(button_width, button_height),
        )
    };
    LayoutChooserGeometry {
        panel,
        buttons: [
            (Layout::Single, button(0)),
            (Layout::Pair, button(1)),
            (Layout::Grid, button(2)),
        ],
    }
}

/// Temporary layout chooser. It blocks the viewer while open and returns one
/// action: a chosen layout or cancellation by Esc/background (Esc is handled
/// earlier in the input phase).
pub(super) fn draw_layout_chooser(
    ctx: &egui::Context,
    current: Layout,
) -> LayoutChooserModalAction {
    draw_layout_chooser_with_link(ctx, current, false)
}

pub(super) fn draw_layout_chooser_with_link(
    ctx: &egui::Context,
    current: Layout,
    linked: bool,
) -> LayoutChooserModalAction {
    let screen = ctx.content_rect();
    let geometry = layout_chooser_geometry(screen);
    let pointer = ctx.input(|input| input.pointer.hover_pos());
    let mut action = LayoutChooserModalAction::None;
    egui::Area::new(egui::Id::unique("kddv-layout-chooser"))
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
                egui::pos2(geometry.panel.center().x, geometry.panel.min.y + 18.0),
                egui::Align2::CENTER_CENTER,
                "Раскладка окон",
                egui::FontId::proportional(15.0),
                egui::Color32::from_gray(235),
            );
            if linked {
                painter.text(
                    egui::pos2(geometry.panel.center().x, geometry.panel.min.y + 34.0),
                    egui::Align2::CENTER_CENTER,
                    "Другая раскладка разорвёт связь",
                    egui::FontId::proportional(10.5),
                    SETTINGS_ERROR_COLOR,
                );
            }
            for (layout, rect) in geometry.buttons {
                let id = egui::Id::unique(("kddv-layout-choice", layout_choice_label(layout)));
                let response = ui.interact(rect, id, egui::Sense::click());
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
                if layout == current {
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
                    layout_choice_label(layout),
                    egui::FontId::proportional(14.0),
                    egui::Color32::from_gray(235),
                );
                if response.clicked() {
                    action = LayoutChooserModalAction::Choose(layout);
                }
            }
            if action == LayoutChooserModalAction::None && backdrop_response.clicked() {
                let outside = pointer.is_some_and(|pos| !geometry.panel.contains(pos));
                if outside {
                    action = LayoutChooserModalAction::Cancel;
                }
            }
        });
    action
}
