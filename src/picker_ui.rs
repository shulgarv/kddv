//! Source picker rendering; selection and marks live in PickerModel.

use std::path::Path;

use super::*;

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
        ui.label(egui::RichText::new("Выбор исследования").strong());
        ui.label(format!("Отмечено: {marked}"));
        if picker.is_loading() {
            ui.label("Загрузка...");
        }
        if ui
            .button(egui::RichText::new("Справка по выбору (F1)").strong())
            .clicked()
        {
            actions.push(UiAction::OpenHelp);
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label("Папка:");
        ui.label(picker.current_path().display().to_string());
    });
    ui.horizontal_wrapped(|ui| {
        ui.label("Рабочая:");
        match working_directory {
            Some(path) => ui.label(path.display().to_string()),
            None => ui.label("не задана"),
        };
        if ui.button("Сделать текущую рабочей").clicked() {
            actions.push(UiAction::PickerSetWorkingDirectory);
        }
        if working_directory.is_some() && ui.button("Сбросить рабочую").clicked() {
            actions.push(UiAction::PickerClearWorkingDirectory);
        }
        if let Some(notice) = working_notice {
            ui.label(notice);
        }
    });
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
        if ui
            .add_enabled(
                picker.selected_directory().is_some(),
                egui::Button::new("Войти в папку (Ctrl+Enter)"),
            )
            .clicked()
        {
            actions.push(UiAction::PickerInput(PickerInput::EnterDirectory));
        }
        if ui
            .add_enabled(
                marked > 0,
                egui::Button::new(format!("Открыть выбранные ({marked}) (Enter)")),
            )
            .clicked()
        {
            actions.push(UiAction::PickerInput(PickerInput::Activate));
        }
        if ui
            .add_enabled(marked > 0, egui::Button::new("Снять все (Delete)"))
            .clicked()
        {
            actions.push(UiAction::PickerInput(PickerInput::ClearMarks));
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
                    } else {
                        ui.painter().rect_stroke(
                            mark_rect,
                            1.5,
                            egui::Stroke::new(1.0, egui::Color32::from_gray(120)),
                            egui::StrokeKind::Inside,
                        );
                    }
                    // Draw the folder chevron independently of font coverage.
                    if entry.kind == picker::EntryKind::Directory {
                        let center = rect.left_center() + egui::vec2(27.0, 0.0);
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
