//! Temporary series-list dialog and modal key parsing (N13d).

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SeriesListInput {
    Move(i32),
    Commit,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct SeriesListDialog {
    pub(super) model: SeriesListModel,
    pub(super) scroll_to_focus: bool,
}

impl SeriesListDialog {
    pub(super) fn new(model: SeriesListModel) -> Self {
        Self {
            model,
            scroll_to_focus: true,
        }
    }

    pub(super) fn move_focus(&mut self, delta: i32) -> bool {
        let moved = self.model.move_focus(delta);
        if moved {
            self.scroll_to_focus = true;
        }
        moved
    }

    pub(super) fn focused_key(&self) -> Option<SeriesKey> {
        self.model.focused_key()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SeriesListModalAction {
    None,
    Cancel,
    Commit(SeriesKey),
}

pub(super) struct SeriesListModalOutput {
    pub(super) action: SeriesListModalAction,
    pub(super) visible: Vec<SeriesKey>,
}

fn series_list_modal_width(screen: egui::Rect) -> f32 {
    (screen.width() - 48.0).clamp(260.0, 620.0)
}

fn series_list_modal_list_height(screen: egui::Rect) -> f32 {
    (screen.height() - 220.0).clamp(80.0, 520.0)
}

pub(super) fn draw_series_list_modal(
    ctx: &egui::Context,
    dialog: &mut SeriesListDialog,
    shown_key: Option<&SeriesKey>,
    thumbnails: &Thumbnails,
    thumbnail_textures: &mut HashMap<SeriesKey, egui::TextureHandle>,
) -> SeriesListModalOutput {
    let screen = ctx.content_rect();
    egui::Area::new(egui::Id::unique("kddv-series-list-backdrop"))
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

    let modal_width = series_list_modal_width(screen);
    let max_list_height = series_list_modal_list_height(screen);
    let focus = dialog.model.focus();
    let total_rows = dialog.model.len();
    let scroll_to_focus = dialog.scroll_to_focus;
    let mut action = SeriesListModalAction::None;
    let mut visible = Vec::new();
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

    egui::Window::new("Серии")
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
            ui.visuals_mut().widgets.inactive.bg_fill = PICKER_BUTTON_BG;
            ui.visuals_mut().widgets.hovered.bg_fill = egui::Color32::from_rgb(57, 71, 66);
            ui.visuals_mut().widgets.active.bg_fill = egui::Color32::from_rgb(48, 84, 71);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Серии").heading().color(LOADER_PRIMARY));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(format!("Всего серий: {total_rows}"));
                });
            });
            ui.label(
                egui::RichText::new(
                    "J/K или колесо — прокрутка · Enter или клик — открыть · Esc — отмена",
                )
                .small()
                .weak(),
            );
            ui.add_space(4.0);
            ui.spacing_mut().scroll.floating = true;
            let mut clicked: Option<SeriesKey> = None;
            egui::ScrollArea::vertical()
                .id_salt("kddv-series-list")
                .max_height(max_list_height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    let row_height = 44.0;
                    let mut has_groups = false;
                    for (group_index, group) in dialog.model.groups().iter().enumerate() {
                        has_groups = true;
                        if group_index > 0 {
                            ui.add_space(4.0);
                        }
                        ui.label(
                            egui::RichText::new(&group.label)
                                .small()
                                .strong()
                                .color(LOADER_PRIMARY),
                        );
                        for (offset, row) in
                            dialog.model.rows_in_group(group_index).iter().enumerate()
                        {
                            let row_index = group.row_start + offset;
                            let is_focused = row_index == focus;
                            let is_shown = shown_key.is_some_and(|key| key == &row.key);
                            let width = ui.available_width();
                            let (rect, response) = ui.allocate_exact_size(
                                egui::vec2(width, row_height),
                                egui::Sense::click(),
                            );
                            if scroll_to_focus && is_focused {
                                ui.scroll_to_rect(rect, Some(egui::Align::Center));
                            }
                            if ui.is_rect_visible(rect) {
                                visible.push(row.key.clone());
                                let bg = if is_focused {
                                    PICKER_BUTTON_BG
                                } else if is_shown {
                                    egui::Color32::from_rgb(24, 38, 32)
                                } else if response.hovered() {
                                    egui::Color32::from_rgb(30, 32, 38)
                                } else {
                                    egui::Color32::TRANSPARENT
                                };
                                let title_font = egui::TextStyle::Body.resolve(ui.style());
                                let small_font = egui::TextStyle::Small.resolve(ui.style());
                                let painter = ui.painter();
                                if bg != egui::Color32::TRANSPARENT {
                                    painter.rect_filled(rect, 2.0, bg);
                                }
                                if is_shown {
                                    let stripe = egui::Rect::from_min_size(
                                        rect.min,
                                        egui::vec2(4.0, rect.height()),
                                    );
                                    painter.rect_filled(stripe, 0.0, LOADER_PRIMARY);
                                }
                                if is_focused {
                                    painter.rect_stroke(
                                        rect,
                                        2.0,
                                        egui::Stroke::new(
                                            1.0,
                                            egui::Color32::from_rgb(225, 232, 228),
                                        ),
                                        egui::StrokeKind::Inside,
                                    );
                                }
                                let thumb_rect = egui::Rect::from_center_size(
                                    rect.left_center() + egui::vec2(26.0, 0.0),
                                    egui::vec2(34.0, 32.0),
                                );
                                painter.rect_filled(
                                    thumb_rect,
                                    2.0,
                                    egui::Color32::from_rgb(14, 18, 20),
                                );
                                painter.rect_stroke(
                                    thumb_rect,
                                    2.0,
                                    egui::Stroke::new(1.0, egui::Color32::from_gray(90)),
                                    egui::StrokeKind::Inside,
                                );
                                if let Some(thumbnail) = thumbnails.peek(&row.key) {
                                    let texture = thumbnail_textures
                                        .entry(row.key.clone())
                                        .or_insert_with(|| {
                                            let image = egui::ColorImage::from_gray(
                                                [thumbnail.width(), thumbnail.height()],
                                                thumbnail.pixels(),
                                            );
                                            ctx.load_texture(
                                                "series-thumbnail",
                                                image,
                                                egui::TextureOptions::LINEAR,
                                            )
                                        });
                                    let inner = thumb_rect.shrink(2.0);
                                    let size = fit_rect_size(
                                        thumbnail.width() as f32,
                                        thumbnail.height() as f32,
                                        inner.width(),
                                        inner.height(),
                                    );
                                    let image_rect = egui::Rect::from_center_size(
                                        thumb_rect.center(),
                                        egui::vec2(size[0], size[1]),
                                    );
                                    painter.image(
                                        texture.id(),
                                        image_rect,
                                        egui::Rect::from_min_max(
                                            egui::pos2(0.0, 0.0),
                                            egui::pos2(1.0, 1.0),
                                        ),
                                        egui::Color32::WHITE,
                                    );
                                } else {
                                    let placeholder = if thumbnails.is_failed(&row.key) {
                                        "—"
                                    } else {
                                        "…"
                                    };
                                    painter.text(
                                        thumb_rect.center(),
                                        egui::Align2::CENTER_CENTER,
                                        placeholder,
                                        small_font.clone(),
                                        egui::Color32::from_gray(120),
                                    );
                                }
                                let mut title = row.number_label();
                                if let Some(description) = &row.description {
                                    title.push_str(" · ");
                                    title.push_str(description);
                                }
                                let subtitle = format!(
                                    "{} · {}",
                                    row.thickness_label(),
                                    row.frame_count_label()
                                );
                                let text_left = rect.left() + 50.0;
                                let title_color = if is_focused {
                                    egui::Color32::from_rgb(232, 240, 236)
                                } else {
                                    egui::Color32::from_rgb(190, 196, 206)
                                };
                                painter.text(
                                    egui::pos2(text_left, rect.center().y - 9.0),
                                    egui::Align2::LEFT_CENTER,
                                    title,
                                    title_font,
                                    title_color,
                                );
                                painter.text(
                                    egui::pos2(text_left, rect.center().y + 10.0),
                                    egui::Align2::LEFT_CENTER,
                                    subtitle,
                                    small_font.clone(),
                                    egui::Color32::from_gray(165),
                                );
                                if is_shown {
                                    painter.text(
                                        rect.right_center() - egui::vec2(10.0, 0.0),
                                        egui::Align2::RIGHT_CENTER,
                                        "показана",
                                        small_font,
                                        LOADER_PRIMARY,
                                    );
                                }
                            }
                            if response.clicked() {
                                clicked = Some(row.key.clone());
                            }
                        }
                    }
                    if !has_groups {
                        ui.label("Нет доступных серий");
                    }
                });
            if let Some(key) = clicked {
                action = SeriesListModalAction::Commit(key);
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button("Отмена (Esc)").clicked() {
                    action = SeriesListModalAction::Cancel;
                }
            });
        });
    if scroll_to_focus {
        dialog.scroll_to_focus = false;
    }
    SeriesListModalOutput { action, visible }
}

pub(super) fn unmodified_key_pressed_once(events: &[egui::Event], wanted: egui::Key) -> bool {
    events.iter().any(|event| {
        matches!(
            event,
            egui::Event::Key {
                key,
                physical_key,
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } if *modifiers == egui::Modifiers::NONE
                && physical_key.unwrap_or(*key) == wanted
        )
    })
}

/// Parse series-list modal keys in event order. Modified, repeated and
/// release events are ignored; every handled key is consumed by the modal.
pub(super) fn series_list_inputs_from_events(events: &[egui::Event]) -> Vec<SeriesListInput> {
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
        if !*pressed || *repeat || *modifiers != egui::Modifiers::NONE {
            continue;
        }
        let effective_key = physical_key.or(Some(*key));
        let input = match effective_key {
            Some(egui::Key::J) | Some(egui::Key::ArrowDown) => Some(SeriesListInput::Move(1)),
            Some(egui::Key::K) | Some(egui::Key::ArrowUp) => Some(SeriesListInput::Move(-1)),
            Some(egui::Key::Enter) => Some(SeriesListInput::Commit),
            _ => None,
        };
        if let Some(input) = input {
            inputs.push(input);
        }
    }
    inputs
}
