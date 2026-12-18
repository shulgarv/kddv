//! Temporary link menu drawn over the 2D grid.
//!
//! Keyboard input lives in the early router and this module paints the same
//! actions with deterministic geometry so pointer and keys reach one route.

use super::*;
use kddv_native::sync_route::{SyncMenuAction, SyncMenuState};

#[derive(Clone, Debug, PartialEq)]
pub(super) struct SyncMenuGeometry {
    pub(super) panel: egui::Rect,
    pub(super) buttons: Vec<(SyncMenuAction, egui::Rect)>,
}

fn sync_menu_width(screen: egui::Rect) -> f32 {
    (screen.width() - 32.0).clamp(260.0, 360.0)
}

pub(super) fn sync_menu_geometry(
    screen: egui::Rect,
    actions: &[SyncMenuAction],
) -> SyncMenuGeometry {
    let width = sync_menu_width(screen);
    let reserved_error = if actions.contains(&SyncMenuAction::ConfirmTilt) {
        40.0
    } else {
        20.0
    };
    let button_height = 34.0;
    let gap = 8.0;
    let top_pad = 76.0;
    let bottom_pad = 14.0;
    let wanted =
        top_pad + reserved_error + actions.len() as f32 * (button_height + gap) + bottom_pad;
    let height = wanted.min(screen.height().max(0.0));
    let panel = egui::Rect::from_center_size(screen.center(), egui::vec2(width, height));
    let pad = 14.0;
    let button_width = (panel.width() - pad * 2.0).max(1.0);
    let top = panel.min.y + top_pad + reserved_error;
    let buttons = actions
        .iter()
        .enumerate()
        .map(|(index, action)| {
            let y = top + index as f32 * (button_height + gap);
            let rect = egui::Rect::from_min_size(
                egui::pos2(panel.min.x + pad, y),
                egui::vec2(button_width, button_height),
            );
            (*action, rect)
        })
        .collect();
    SyncMenuGeometry { panel, buttons }
}

/// Draw the open link menu. The caller applies the returned action after the
/// frame; keyboard focus rows highlight exactly like mouse hover.
pub(super) fn draw_sync_menu(
    ctx: &egui::Context,
    state: &SyncMenuState,
    status_caption: &str,
) -> Option<SyncMenuAction> {
    let screen = ctx.content_rect();
    let geometry = sync_menu_geometry(screen, state.actions());
    let pointer = ctx.input(|input| input.pointer.hover_pos());
    let focus = state.focus_index();
    let linked = state.linked();
    let error = state.error();
    let mut action = None;
    let mut clicked = None;
    egui::Area::new(egui::Id::unique("kddv-sync-menu"))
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
                "Связь окон",
                egui::FontId::proportional(15.0),
                egui::Color32::from_gray(235),
            );
            let caption_wrap = (geometry.panel.width() - 28.0).max(1.0);
            let caption_galley = painter.layout(
                status_caption.to_owned(),
                egui::FontId::proportional(12.0),
                egui::Color32::from_gray(205),
                caption_wrap,
            );
            painter.galley(
                egui::pos2(geometry.panel.min.x + 14.0, geometry.panel.min.y + 34.0),
                caption_galley,
                egui::Color32::from_gray(205),
            );
            if let Some(error) = error.or_else(|| state.warning()) {
                let color = if state.error().is_some() {
                    SETTINGS_ERROR_COLOR
                } else {
                    egui::Color32::YELLOW
                };
                let galley = painter.layout(
                    error.to_owned(),
                    egui::FontId::proportional(11.0),
                    color,
                    caption_wrap,
                );
                painter.galley(
                    egui::pos2(geometry.panel.min.x + 14.0, geometry.panel.min.y + 58.0),
                    galley,
                    color,
                );
            }
            for (index, (row_action, rect)) in geometry.buttons.iter().enumerate() {
                let id = egui::Id::unique(("kddv-sync-menu-choice", index));
                let response = ui.interact(*rect, id, egui::Sense::click());
                let hovered = response.hovered() || pointer.is_some_and(|pos| rect.contains(pos));
                let focused = index == focus;
                painter.rect_filled(
                    *rect,
                    4.0,
                    if hovered || focused {
                        egui::Color32::from_rgb(57, 71, 66)
                    } else {
                        PICKER_BUTTON_BG
                    },
                );
                if focused {
                    painter.rect_stroke(
                        *rect,
                        4.0,
                        egui::Stroke::new(1.0, LOADER_PRIMARY),
                        egui::StrokeKind::Inside,
                    );
                }
                let enabled = match row_action {
                    SyncMenuAction::Disconnect | SyncMenuAction::Correction => linked,
                    _ => true,
                };
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    row_action.label(linked),
                    egui::FontId::proportional(13.0),
                    if enabled {
                        egui::Color32::from_gray(235)
                    } else {
                        egui::Color32::from_gray(120)
                    },
                );
                if response.clicked() {
                    clicked = Some(*row_action);
                }
            }
            if let Some(chosen) = clicked {
                action = Some(chosen);
            } else if backdrop_response.clicked() {
                let outside = pointer.is_some_and(|pos| !geometry.panel.contains(pos));
                if outside {
                    action = Some(SyncMenuAction::Cancel);
                }
            }
        });
    action
}

pub(super) fn sync_menu_button_center(
    screen: egui::Rect,
    state: &SyncMenuState,
    wanted: SyncMenuAction,
) -> Option<egui::Pos2> {
    sync_menu_geometry(screen, state.actions())
        .buttons
        .iter()
        .find(|(action, _)| *action == wanted)
        .map(|(_, rect)| rect.center())
}
