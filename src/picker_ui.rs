//! Source picker rendering; selection and marks live in PickerModel.

use std::path::Path;

use super::*;

fn draw_entry_icon(painter: &egui::Painter, rect: egui::Rect, kind: picker::EntryKind) {
    // Keep the icon and name aligned when the checkbox appears.
    let center = rect.left_center() + egui::vec2(27.0, 0.0);
    if kind == picker::EntryKind::Directory {
        let tip = center + egui::vec2(2.0, 0.0);
        let stroke = egui::Stroke::new(1.5, egui::Color32::from_gray(170));
        for y in [-3.5, 3.5] {
            painter.line_segment([center + egui::vec2(-1.5, y), tip], stroke);
        }
    } else {
        let archive = egui::Rect::from_center_size(center, egui::vec2(10.0, 12.0));
        let stroke = egui::Stroke::new(1.0, egui::Color32::from_gray(150));
        painter.rect_stroke(archive, 1.5, stroke, egui::StrokeKind::Inside);
        for y in [-3.0, 0.0, 3.0] {
            painter.hline(center.x - 1.5..=center.x + 1.5, center.y + y, stroke);
        }
    }
}

pub(super) fn draw_picker(
    ui: &mut egui::Ui,
    picker: &PickerModel,
    working_directory: Option<&Path>,
    working_notice: Option<&'static str>,
    scroll_to_selection: bool,
    actions: &mut Vec<UiAction>,
) {
    let marked = picker.marked_count();
    ui.horizontal_wrapped(|ui| {
        if ui.button("Наверх").on_hover_text("Backspace").clicked() {
            actions.push(UiAction::PickerInput(PickerInput::Up));
        }
        ui.strong(picker.current_path().display().to_string());
    });
    ui.horizontal_wrapped(|ui| {
        if picker.selected_directory().is_some() {
            if ui.button("Войти").on_hover_text("Ctrl+Enter").clicked() {
                actions.push(UiAction::PickerInput(PickerInput::EnterDirectory));
            }
        } else if picker.selected_file().is_some()
            && ui.button("Открыть ZIP").on_hover_text("1").clicked()
        {
            actions.push(UiAction::PickerInput(PickerInput::OpenFile));
        }
        if ui
            .button("Открыть текущую папку")
            .on_hover_text("2")
            .clicked()
        {
            actions.push(UiAction::PickerInput(PickerInput::OpenFolder));
        }
        if marked > 0 {
            if ui
                .button(format!("Открыть отмеченные ({marked})"))
                .on_hover_text("Enter")
                .clicked()
            {
                actions.push(UiAction::PickerInput(PickerInput::Activate));
            }
            if ui.button("Снять все").on_hover_text("Delete").clicked() {
                actions.push(UiAction::PickerInput(PickerInput::ClearMarks));
            }
        }
        ui.menu_button("Рабочая папка", |ui| {
            if let Some(path) = working_directory {
                ui.label(path.display().to_string());
            } else {
                ui.label("Не задана");
            }
            if ui.button("Сделать текущую рабочей").clicked() {
                actions.push(UiAction::PickerSetWorkingDirectory);
                ui.close();
            }
            if working_directory.is_some() && ui.button("Сбросить").clicked() {
                actions.push(UiAction::PickerClearWorkingDirectory);
                ui.close();
            }
        });
        if ui.button("Справка (F1)").clicked() {
            actions.push(UiAction::OpenHelp);
        }
        if let Some(notice) = working_notice {
            ui.label(notice);
        }
    });
    ui.separator();

    if let Some(message) = picker.error_message() {
        ui.horizontal_wrapped(|ui| {
            ui.label(message);
            if picker.back_target().is_some() && ui.button("Назад").clicked() {
                actions.push(UiAction::PickerBack);
            }
        });
    }

    let entries = picker.entries();
    if entries.is_empty() {
        if picker.is_loading() {
            ui.label("Загрузка...");
        } else if picker.error_message().is_none() {
            ui.label("Папка пуста");
        }
        return;
    }

    let row_height = 20.0;
    let spacing = ui.spacing().item_spacing.y;
    let row_with_spacing = row_height + spacing;
    let selected = picker.selected();
    let ctrl_down = ui.input(|input| ctrl_modifier(input.modifiers));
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
                    } else if is_selected || response.hovered() {
                        ui.painter().rect_stroke(
                            mark_rect,
                            1.5,
                            egui::Stroke::new(1.0, egui::Color32::from_gray(120)),
                            egui::StrokeKind::Inside,
                        );
                    }
                    draw_entry_icon(ui.painter(), rect, entry.kind);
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
                if response.clicked() || response.double_clicked() {
                    let x = response
                        .interact_pointer_pos()
                        .map_or(-1.0, |p| p.x - rect.left());
                    actions.push(picker_row_action(
                        index,
                        ctrl_down,
                        response.double_clicked(),
                        x,
                    ));
                }
            }
        });
}
