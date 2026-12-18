//! F12 settings dialog model and rendering, separate from the main loop.
//! The persisted format stays in `kddv_native::settings`.

use super::*;

pub(super) const LINE_COLOR_ERROR: &str =
    "Отрезок (Shift+D): цвет в виде #RRGGBB, RRGGBB или R,G,B (0…255).";
pub(super) const RULER_COLOR_ERROR: &str =
    "Линейка (D): цвет в виде #RRGGBB, RRGGBB или R,G,B (0…255).";
pub(super) const ELLIPSE_COLOR_ERROR: &str =
    "Эллипс (E): цвет в виде #RRGGBB, RRGGBB или R,G,B (0…255).";
pub(super) const ELLIPSE_MOVE_ERROR: &str = "Смещение центра эллипса: число от 0,1 до 5 px.";
pub(super) const ELLIPSE_RESIZE_ERROR: &str = "Изменение полуоси эллипса: число от 0,1 до 5 мм.";
pub(super) const ELLIPSE_SCALE_ERROR: &str =
    "Пропорциональное изменение эллипса: число от 1 до 50 %.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ColorField {
    Line,
    Ruler,
    Ellipse,
}

impl ColorField {
    fn default_color(self) -> settings::RgbColor {
        match self {
            Self::Line => settings::DEFAULT_LINE_COLOR,
            Self::Ruler => settings::DEFAULT_RULER_COLOR,
            Self::Ellipse => settings::DEFAULT_ELLIPSE_COLOR,
        }
    }

    fn error(self) -> &'static str {
        match self {
            Self::Line => LINE_COLOR_ERROR,
            Self::Ruler => RULER_COLOR_ERROR,
            Self::Ellipse => ELLIPSE_COLOR_ERROR,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ScrollSettingsDialog {
    pub(super) start_text: String,
    pub(super) interval_text: String,
    pub(super) zoom_text: String,
    pub(super) invert_pan: bool,
    pub(super) hide_cursor: bool,
    pub(super) density_mean: bool,
    pub(super) density_min: bool,
    pub(super) density_max: bool,
    pub(super) density_sd: bool,
    pub(super) density_area: bool,
    pub(super) line_color_text: String,
    pub(super) ruler_color_text: String,
    pub(super) ellipse_color_text: String,
    pub(super) ellipse_move_text: String,
    pub(super) ellipse_resize_text: String,
    pub(super) ellipse_scale_text: String,
    pub(super) last_ellipse_move: f64,
    pub(super) last_ellipse_resize: f64,
    pub(super) last_ellipse_scale: f64,
    pub(super) last_start: u32,
    pub(super) last_interval: u32,
    pub(super) last_zoom: u32,
    pub(super) error: Option<&'static str>,
}

impl ScrollSettingsDialog {
    pub(super) fn new(settings: ViewerSettings) -> Self {
        Self {
            start_text: settings.timing.start_ms.to_string(),
            interval_text: settings.timing.interval_ms.to_string(),
            zoom_text: settings.zoom_step_percent.to_string(),
            invert_pan: settings.invert_pan,
            hide_cursor: settings.hide_cursor,
            density_mean: settings.density.mean,
            density_min: settings.density.min,
            density_max: settings.density.max,
            density_sd: settings.density.sd,
            density_area: settings.density.area,
            line_color_text: settings.colors.line_color().to_hex(),
            ruler_color_text: settings.colors.ruler_color().to_hex(),
            ellipse_color_text: settings.colors.ellipse_color().to_hex(),
            ellipse_move_text: format_float_setting(settings.ellipse_speed.move_px),
            ellipse_resize_text: format_float_setting(settings.ellipse_speed.resize_mm),
            ellipse_scale_text: format_float_setting(settings.ellipse_speed.scale_percent),
            last_ellipse_move: settings.ellipse_speed.move_px,
            last_ellipse_resize: settings.ellipse_speed.resize_mm,
            last_ellipse_scale: settings.ellipse_speed.scale_percent,
            last_start: settings.timing.start_ms,
            last_interval: settings.timing.interval_ms,
            last_zoom: settings.zoom_step_percent,
            error: None,
        }
    }

    pub(super) fn reset_defaults(&mut self) {
        let defaults = ViewerSettings::default();
        self.start_text = defaults.timing.start_ms.to_string();
        self.interval_text = defaults.timing.interval_ms.to_string();
        self.zoom_text = defaults.zoom_step_percent.to_string();
        self.invert_pan = defaults.invert_pan;
        self.hide_cursor = defaults.hide_cursor;
        self.density_mean = defaults.density.mean;
        self.density_min = defaults.density.min;
        self.density_max = defaults.density.max;
        self.density_sd = defaults.density.sd;
        self.density_area = defaults.density.area;
        self.line_color_text = defaults.colors.line_color().to_hex();
        self.ruler_color_text = defaults.colors.ruler_color().to_hex();
        self.ellipse_color_text = defaults.colors.ellipse_color().to_hex();
        self.ellipse_move_text = format_float_setting(defaults.ellipse_speed.move_px);
        self.ellipse_resize_text = format_float_setting(defaults.ellipse_speed.resize_mm);
        self.ellipse_scale_text = format_float_setting(defaults.ellipse_speed.scale_percent);
        self.last_ellipse_move = defaults.ellipse_speed.move_px;
        self.last_ellipse_resize = defaults.ellipse_speed.resize_mm;
        self.last_ellipse_scale = defaults.ellipse_speed.scale_percent;
        self.last_start = defaults.timing.start_ms;
        self.last_interval = defaults.timing.interval_ms;
        self.last_zoom = defaults.zoom_step_percent;
        self.error = None;
    }

    pub(super) fn parsed(&self) -> Result<ViewerSettings, &'static str> {
        let start_ms = parse_setting_value(
            &self.start_text,
            settings::START_MIN_MS,
            settings::START_MAX_MS,
        )
        .ok_or(SETTINGS_VALIDATION_ERROR)?;
        let interval_ms = parse_setting_value(
            &self.interval_text,
            settings::INTERVAL_MIN_MS,
            settings::INTERVAL_MAX_MS,
        )
        .ok_or(SETTINGS_VALIDATION_ERROR)?;
        let zoom_step_percent = parse_setting_value(
            &self.zoom_text,
            settings::ZOOM_STEP_MIN_PERCENT,
            settings::ZOOM_STEP_MAX_PERCENT,
        )
        .ok_or(SETTINGS_VALIDATION_ERROR)?;
        let density = DensityMetrics {
            mean: self.density_mean,
            min: self.density_min,
            max: self.density_max,
            sd: self.density_sd,
            area: self.density_area,
        };
        if !density.any_enabled() {
            return Err(SETTINGS_DENSITY_ERROR);
        }
        let parse_field =
            |text: &str, field: ColorField| -> Result<settings::RgbColor, &'static str> {
                settings::parse_rgb(text).ok_or(field.error())
            };
        let line = parse_field(&self.line_color_text, ColorField::Line)?;
        let ruler = parse_field(&self.ruler_color_text, ColorField::Ruler)?;
        let ellipse = parse_field(&self.ellipse_color_text, ColorField::Ellipse)?;
        let custom = |color: settings::RgbColor, field: ColorField| {
            (color != field.default_color()).then_some(color)
        };
        let move_px = parse_float_in_range(
            &self.ellipse_move_text,
            settings::ELLIPSE_MOVE_MIN_PX,
            settings::ELLIPSE_MOVE_MAX_PX,
        )
        .ok_or(ELLIPSE_MOVE_ERROR)?;
        let resize_mm = parse_float_in_range(
            &self.ellipse_resize_text,
            settings::ELLIPSE_RESIZE_MIN_MM,
            settings::ELLIPSE_RESIZE_MAX_MM,
        )
        .ok_or(ELLIPSE_RESIZE_ERROR)?;
        let scale_percent = parse_float_in_range(
            &self.ellipse_scale_text,
            settings::ELLIPSE_SCALE_MIN_PERCENT,
            settings::ELLIPSE_SCALE_MAX_PERCENT,
        )
        .ok_or(ELLIPSE_SCALE_ERROR)?;
        Ok(ViewerSettings {
            timing: ScrollTiming {
                start_ms,
                interval_ms,
            },
            zoom_step_percent,
            invert_pan: self.invert_pan,
            density,
            colors: settings::MeasurementColors {
                line: custom(line, ColorField::Line),
                ruler: custom(ruler, ColorField::Ruler),
                ellipse: custom(ellipse, ColorField::Ellipse),
            },
            ellipse_speed: settings::EllipseSpeed {
                move_px,
                resize_mm,
                scale_percent,
            },
            hide_cursor: self.hide_cursor,
        })
    }
}

pub(super) fn parse_float_in_range(text: &str, min: f64, max: f64) -> Option<f64> {
    let value = settings::parse_decimal(text)?;
    (value.is_finite() && value >= min && value <= max).then_some(value)
}

pub(super) fn format_float_setting(value: f64) -> String {
    if !value.is_finite() {
        return String::new();
    }
    let rounded = (value * 1000.0).round() / 1000.0;
    format!("{rounded}")
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_float_setting_row(
    ui: &mut egui::Ui,
    label: &str,
    unit: &str,
    char_limit: usize,
    hint: &str,
    text: &mut String,
    last_valid: &mut f64,
    min: f64,
    max: f64,
    step: f64,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(label).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(unit);
            let edit = ui.add(
                egui::TextEdit::singleline(text)
                    .desired_width(52.0)
                    .char_limit(char_limit)
                    .align(egui::Align2::RIGHT_CENTER)
                    .text_color(egui::Color32::from_rgb(232, 240, 236)),
            );
            if edit.changed() {
                changed = true;
            }
        });
    });

    let parsed = parse_float_in_range(text, min, max);
    if let Some(value) = parsed {
        *last_valid = value;
    }
    let mut slider_value = parsed.unwrap_or(*last_valid).clamp(min, max);
    ui.spacing_mut().slider_width = ui.available_width();
    let slider = ui.add(
        egui::Slider::new(&mut slider_value, min..=max)
            .step_by(step)
            .show_value(false)
            .trailing_fill(true),
    );
    if slider.changed() {
        *text = format_float_setting(slider_value);
        *last_valid = slider_value;
        changed = true;
    }
    ui.label(egui::RichText::new(hint).small().weak());
    changed
}

pub(super) fn parse_setting_value(text: &str, min: u32, max: u32) -> Option<u32> {
    let text = text.trim();
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let value: u32 = text.parse().ok()?;
    (min..=max).contains(&value).then_some(value)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SettingsModalAction {
    None,
    Apply,
    Cancel,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_setting_row(
    ui: &mut egui::Ui,
    label: &str,
    unit: &str,
    char_limit: usize,
    hint: &str,
    text: &mut String,
    last_valid: &mut u32,
    min: u32,
    max: u32,
    step: u32,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(label).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(unit);
            let edit = ui.add(
                egui::TextEdit::singleline(text)
                    .desired_width(52.0)
                    .char_limit(char_limit)
                    .align(egui::Align2::RIGHT_CENTER)
                    .text_color(egui::Color32::from_rgb(232, 240, 236)),
            );
            if edit.changed() {
                changed = true;
            }
        });
    });

    let parsed = parse_setting_value(text, min, max);
    if let Some(value) = parsed {
        *last_valid = value;
    }
    let mut slider_value = parsed.unwrap_or(*last_valid).clamp(min, max);
    ui.spacing_mut().slider_width = ui.available_width();
    let slider = ui.add(
        egui::Slider::new(&mut slider_value, min..=max)
            .integer()
            .step_by(f64::from(step))
            .show_value(false)
            .trailing_fill(true),
    );
    if slider.changed() {
        *text = slider_value.to_string();
        *last_valid = slider_value;
        changed = true;
    }
    ui.label(egui::RichText::new(hint).small().weak());
    changed
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_color_row(
    ui: &mut egui::Ui,
    label: &str,
    text: &mut String,
    field: ColorField,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(label).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let parsed = settings::parse_rgb(text);
            let sample = parsed.unwrap_or_else(|| field.default_color());
            let (rect, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
            ui.painter().rect_filled(
                rect,
                2.0,
                egui::Color32::from_rgb(sample.r, sample.g, sample.b),
            );
            ui.painter().rect_stroke(
                rect,
                2.0,
                egui::Stroke::new(1.0, primary_with_alpha(0.65)),
                egui::StrokeKind::Inside,
            );
            let edit = ui.add(
                egui::TextEdit::singleline(text)
                    .desired_width(104.0)
                    .char_limit(20)
                    .align(egui::Align2::RIGHT_CENTER)
                    .text_color(egui::Color32::from_rgb(232, 240, 236)),
            );
            if parsed.is_none() {
                ui.painter().rect_stroke(
                    edit.rect.expand(1.0),
                    2.0,
                    egui::Stroke::new(1.0, SETTINGS_ERROR_COLOR),
                    egui::StrokeKind::Inside,
                );
            }
            if edit.changed() {
                changed = true;
            }
        });
    });
    ui.label(
        egui::RichText::new("Цвет: #RRGGBB, RRGGBB или R,G,B (0…255).")
            .small()
            .weak(),
    );
    changed
}

pub(super) fn scroll_settings_modal_width(screen: egui::Rect) -> f32 {
    (screen.width() - 24.0).clamp(260.0, 340.0)
}

pub(super) fn scroll_settings_modal_body_height(screen: egui::Rect) -> f32 {
    (screen.height() - 170.0).max(72.0)
}

pub(super) fn draw_scroll_settings_modal(
    ctx: &egui::Context,
    dialog: &mut ScrollSettingsDialog,
) -> SettingsModalAction {
    // Full-window backdrop on the middle layer blocks pointers to the picker
    // or image underneath; the window itself sits on the foreground layer.
    let screen = ctx.content_rect();
    egui::Area::new(egui::Id::unique("kddv-settings-backdrop"))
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

    let modal_width = scroll_settings_modal_width(screen);
    let max_body_height = scroll_settings_modal_body_height(screen);
    let mut action = SettingsModalAction::None;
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

    egui::Window::new("Управление")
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
            ui.visuals_mut().selection.bg_fill = LOADER_PRIMARY;
            ui.visuals_mut().selection.stroke = egui::Stroke::new(1.0, LOADER_BACKGROUND);
            ui.visuals_mut().extreme_bg_color = egui::Color32::from_rgb(7, 12, 11);
            ui.visuals_mut().widgets.inactive.bg_fill = PICKER_BUTTON_BG;
            ui.visuals_mut().widgets.hovered.bg_fill = egui::Color32::from_rgb(57, 71, 66);
            ui.visuals_mut().widgets.active.bg_fill = egui::Color32::from_rgb(48, 84, 71);

            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Управление")
                        .heading()
                        .color(LOADER_PRIMARY),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::click());
                    let color = if response.hovered() {
                        LOADER_PRIMARY
                    } else {
                        egui::Color32::from_gray(155)
                    };
                    let stroke = egui::Stroke::new(1.5, color);
                    let cross = rect.shrink(5.0);
                    ui.painter()
                        .line_segment([cross.left_top(), cross.right_bottom()], stroke);
                    ui.painter()
                        .line_segment([cross.right_top(), cross.left_bottom()], stroke);
                    let clicked = response.clicked();
                    response.on_hover_text("Отменить (Esc)");
                    if clicked {
                        action = SettingsModalAction::Cancel;
                    }
                });
            });
            ui.add_space(4.0);

            let changed = egui::ScrollArea::vertical()
                .id_salt("kddv-settings-body")
                .max_height(max_body_height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let mut changed = false;
                    changed |= draw_setting_row(
                        ui,
                        "Задержка повтора",
                        "мс",
                        3,
                        "Первый шаг — сразу; при 0 повтор через один интервал.",
                        &mut dialog.start_text,
                        &mut dialog.last_start,
                        settings::START_MIN_MS,
                        settings::START_MAX_MS,
                        settings::START_SLIDER_STEP_MS,
                    );
                    ui.add_space(4.0);
                    changed |= draw_setting_row(
                        ui,
                        "Интервал между срезами",
                        "мс",
                        3,
                        "Меньше интервал — быстрее смена срезов.",
                        &mut dialog.interval_text,
                        &mut dialog.last_interval,
                        settings::INTERVAL_MIN_MS,
                        settings::INTERVAL_MAX_MS,
                        settings::INTERVAL_SLIDER_STEP_MS,
                    );
                    ui.add_space(4.0);
                    changed |= draw_setting_row(
                        ui,
                        "Шаг зума",
                        "%",
                        2,
                        "Только Z+J/K, Z+стрелки и +/−. Меньше шаг — медленнее изменение масштаба; 10% возвращают прежнюю скорость. Зум ПКМ не зависит от шага (0,9 на 100 точек).",
                        &mut dialog.zoom_text,
                        &mut dialog.last_zoom,
                        settings::ZOOM_STEP_MIN_PERCENT,
                        settings::ZOOM_STEP_MAX_PERCENT,
                        settings::ZOOM_STEP_SLIDER_STEP,
                    );
                    ui.add_space(4.0);
                    ui.separator();
                    if ui
                        .checkbox(
                            &mut dialog.invert_pan,
                            "Инвертировать Q+H/J/K/L (или Ctrl)",
                        )
                        .changed()
                    {
                        changed = true;
                    }
                    ui.label(
                        egui::RichText::new(
                            "H двигает изображение вправо вместо влево; средняя кнопка мыши и зум не меняются.",
                        )
                        .small()
                        .weak(),
                    );
                    ui.add_space(4.0);
                    ui.separator();
                    ui.label(egui::RichText::new("Интерфейс").strong());
                    if ui
                        .checkbox(
                            &mut dialog.hide_cursor,
                            "Скрывать курсор после 1 с бездействия",
                        )
                        .changed()
                    {
                        changed = true;
                    }
                    ui.label(
                        egui::RichText::new(
                            "Только над областью просмотра и без зажатой кнопки или ручного жеста; клавиатура отсчёт не сбрасывает.",
                        )
                        .small()
                        .weak(),
                    );
                    ui.add_space(4.0);
                    ui.separator();
                    ui.label(egui::RichText::new("Измерения").strong());
                    ui.label(egui::RichText::new("Показатели эллипса").small().weak());
                    for (flag, label) in [
                        (&mut dialog.density_mean, "Среднее (HU)"),
                        (&mut dialog.density_min, "Минимум (HU)"),
                        (&mut dialog.density_max, "Максимум (HU)"),
                        (&mut dialog.density_sd, "Стандартное отклонение (HU)"),
                        (&mut dialog.density_area, "Площадь (мм²)"),
                    ] {
                        if ui.checkbox(flag, label).changed() {
                            changed = true;
                        }
                    }
                    ui.label(
                        egui::RichText::new(
                            "Минимум, максимум и SD используют один набор пикселей эллипса; SD — генеральная совокупность (делитель N), площадь — π·rx·ry по полуосям.",
                        )
                        .small()
                        .weak(),
                    );
                    ui.add_space(4.0);
                    ui.separator();
                    ui.label(egui::RichText::new("Цвета измерений").strong());
                    changed |= draw_color_row(
                        ui,
                        "Отрезок (Shift+D)",
                        &mut dialog.line_color_text,
                        ColorField::Line,
                    );
                    changed |= draw_color_row(
                        ui,
                        "Линейка (D)",
                        &mut dialog.ruler_color_text,
                        ColorField::Ruler,
                    );
                    changed |= draw_color_row(
                        ui,
                        "Эллипс (E)",
                        &mut dialog.ellipse_color_text,
                        ColorField::Ellipse,
                    );

                    ui.add_space(4.0);
                    ui.separator();
                    ui.label(egui::RichText::new("Эллипс").strong());
                    changed |= draw_float_setting_row(
                        ui,
                        "Смещение центра H/J/K/L",
                        "px",
                        6,
                        "Шаг смещения центра эллипса за шаг удержания, в пикселях изображения.",
                        &mut dialog.ellipse_move_text,
                        &mut dialog.last_ellipse_move,
                        settings::ELLIPSE_MOVE_MIN_PX,
                        settings::ELLIPSE_MOVE_MAX_PX,
                        settings::ELLIPSE_MOVE_STEP_PX,
                    );
                    ui.add_space(4.0);
                    changed |= draw_float_setting_row(
                        ui,
                        "Изменение полуоси Shift+H/J/K/L",
                        "мм",
                        6,
                        "Изменяется одна полуось (радиус), а не диаметр; шаг в миллиметрах.",
                        &mut dialog.ellipse_resize_text,
                        &mut dialog.last_ellipse_resize,
                        settings::ELLIPSE_RESIZE_MIN_MM,
                        settings::ELLIPSE_RESIZE_MAX_MM,
                        settings::ELLIPSE_RESIZE_STEP_MM,
                    );
                    ui.add_space(4.0);
                    changed |= draw_float_setting_row(
                        ui,
                        "Пропорциональное изменение +/−",
                        "%",
                        6,
                        "Обе полуоси (радиусы): для + множитель 1+p/100, для − обратный.",
                        &mut dialog.ellipse_scale_text,
                        &mut dialog.last_ellipse_scale,
                        settings::ELLIPSE_SCALE_MIN_PERCENT,
                        settings::ELLIPSE_SCALE_MAX_PERCENT,
                        settings::ELLIPSE_SCALE_STEP_PERCENT,
                    );
                    ui.add_space(4.0);
                    ui.separator();

                    let accelerated_interval = parse_setting_value(
                        &dialog.interval_text,
                        settings::INTERVAL_MIN_MS,
                        settings::INTERVAL_MAX_MS,
                    )
                    .unwrap_or(dialog.last_interval);
                    let accelerated_start = parse_setting_value(
                        &dialog.start_text,
                        settings::START_MIN_MS,
                        settings::START_MAX_MS,
                    )
                    .unwrap_or(dialog.last_start);
                    let accelerated = ScrollTiming {
                        start_ms: accelerated_start,
                        interval_ms: accelerated_interval,
                    }
                    .effective(true);
                    ui.label(
                        egui::RichText::new(format!(
                            "С A интервал: {} мс",
                            accelerated.interval.as_millis()
                        ))
                        .color(LOADER_PRIMARY),
                    );
                    changed
                })
                .inner;
            if changed {
                dialog.error = None;
            }

            ui.add_space(6.0);
            ui.separator();
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::Button::new("По умолчанию")
                            .fill(PICKER_BUTTON_BG)
                            .stroke(egui::Stroke::new(1.0, primary_with_alpha(0.35))),
                    )
                    .clicked()
                {
                    dialog.reset_defaults();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let apply = egui::Button::new(
                        egui::RichText::new("Применить")
                            .strong()
                            .color(LOADER_BACKGROUND),
                    )
                    .fill(LOADER_PRIMARY)
                    .stroke(egui::Stroke::new(1.0, LOADER_PRIMARY));
                    if ui.add(apply).clicked() {
                        match dialog.parsed() {
                            Ok(_) => {
                                dialog.error = None;
                                action = SettingsModalAction::Apply;
                            }
                            Err(message) => dialog.error = Some(message),
                        }
                    }
                });
            });
            if let Some(error) = dialog.error {
                ui.add_space(4.0);
                ui.colored_label(SETTINGS_ERROR_COLOR, error);
            }
        });
    action
}
