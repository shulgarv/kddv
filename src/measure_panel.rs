//! Saved measurement navigation, overlay list panel and bulk deletion.

use super::*;

const MEASUREMENT_PANEL_WIDTH: f32 = 250.0;
const MEASUREMENT_PANEL_MARGIN: f32 = 10.0;
const MEASUREMENT_PANEL_PADDING: f32 = 10.0;
const MEASUREMENT_HEADER_HEIGHT: f32 = 24.0;
const MEASUREMENT_ROW_HEIGHT: f32 = 36.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MeasurementNav {
    pub(super) key: FrameKey,
    pub(super) index: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct MeasurementPanelAction {
    pub(super) select: Option<MeasurementNav>,
    pub(super) open: Option<MeasurementNav>,
}

#[derive(Debug, Default)]
pub(super) struct MeasurementPanelOutput {
    pub(super) rect: Option<egui::Rect>,
    pub(super) action: MeasurementPanelAction,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) row_rects: Vec<(MeasurementNav, egui::Rect)>,
}

pub(super) struct MeasurementPanelRow {
    pub(super) nav: MeasurementNav,
    pub(super) title: String,
    pub(super) location: String,
    pub(super) current_frame: bool,
    pub(super) selected: bool,
}

impl KddvApp {
    /// Delete every saved measurement without confirmation. The active draft
    /// is temporary and is not part of the store, so it stays untouched.
    pub(super) fn clear_all_measurements(&mut self) -> bool {
        self.measurement_nav = None;
        self.measurement_panel_scroll = false;
        if self.measurements.is_empty() {
            return false;
        }
        self.measurements.clear();
        self.ellipse_cache.clear();
        true
    }

    fn measurement_entries(&self) -> Vec<MeasurementNav> {
        let mut entries = Vec::new();
        for (key, measurements) in self.measurements.frames() {
            for index in 0..measurements.len() {
                entries.push(MeasurementNav { key, index });
            }
        }
        entries
    }

    fn measurement_entry_is_navigable(&self, entry: MeasurementNav) -> bool {
        match entry.key {
            FrameKey::Series {
                generation,
                series,
                slice,
            } => {
                generation == self.generation
                    && matches!(&self.state, ViewState::Directory(directory)
                        if directory
                            .workspace
                            .catalog()
                            .series
                            .get(series)
                            .is_some_and(|series| slice < series.frames.len()))
            }
            _ => false,
        }
    }

    fn navigable_measurement_entries(&self) -> Vec<MeasurementNav> {
        self.measurement_entries()
            .into_iter()
            .filter(|entry| self.measurement_entry_is_navigable(*entry))
            .collect()
    }

    fn measurement_entry_targets_active_mpr(&self, entry: MeasurementNav) -> bool {
        match entry.key {
            FrameKey::Mpr { .. } => {
                if let Some(mpr) = self.mpr.as_ref() {
                    return matches!(
                        entry.key,
                        FrameKey::Mpr { generation, series, .. }
                            if generation == mpr.view.key.generation
                                && series == mpr.view.key.series
                    );
                }
                self.pair
                    .as_ref()
                    .is_some_and(|pair| pair.owns_measurement_key(entry.key))
            }
            _ => false,
        }
    }

    fn open_overlay_measurement_key(&mut self, key: FrameKey) -> bool {
        if self.mpr.is_some() {
            self.mpr_jump_to_measurement(key)
        } else if self.pair.is_some() {
            self.pair_jump_to_measurement(key)
        } else {
            false
        }
    }

    fn mpr_measurement_entries(&self) -> Vec<MeasurementNav> {
        self.measurement_entries()
            .into_iter()
            .filter(|entry| self.measurement_entry_targets_active_mpr(*entry))
            .collect()
    }

    fn measurement_entry_is_openable(&self, entry: MeasurementNav) -> bool {
        match entry.key {
            FrameKey::Series { .. } => self.measurement_entry_is_navigable(entry),
            FrameKey::Mpr { .. } => self.measurement_entry_targets_active_mpr(entry),
            _ => false,
        }
    }

    fn measurement_navigation_key(&self) -> Option<FrameKey> {
        if let Some(key) = self.mpr_frame_key() {
            return Some(key);
        }
        if self.pair.is_some() {
            return self.active_pair_frame_key();
        }
        match &self.state {
            ViewState::Directory(directory) => {
                let position = directory
                    .session()
                    .requested()
                    .or_else(|| directory.session().shown().map(|shown| shown.position))?;
                Some(FrameKey::Series {
                    generation: self.generation,
                    series: position.series,
                    slice: position.slice,
                })
            }
            _ => self.current_frame_key(),
        }
    }

    pub(super) fn close_measurements_panel(&mut self) {
        self.measurements_panel = false;
        self.measurement_nav = None;
        self.measurement_panel_scroll = false;
        self.measurements_panel_rect = None;
    }

    pub(super) fn toggle_measurements_panel(&mut self) -> bool {
        if self.measurements_panel {
            self.close_measurements_panel();
            false
        } else {
            self.measurements_panel = true;
            self.measurement_nav = self.measurement_entries().first().copied();
            self.measurement_panel_scroll = self.measurement_nav.is_some();
            true
        }
    }

    /// Move the panel highlight over every saved measurement without changing
    /// the shown slice. J moves forward, K moves backward; boundaries wrap.
    pub(super) fn step_measurement_selection(&mut self, direction: i32) -> bool {
        if direction == 0 {
            return false;
        }
        let entries = self.measurement_entries();
        if entries.is_empty() {
            let changed = self.measurement_nav.is_some();
            self.measurement_nav = None;
            return changed;
        }
        let next_index = match self
            .measurement_nav
            .and_then(|nav| entries.iter().position(|entry| *entry == nav))
        {
            Some(position) => {
                let len = entries.len() as i64;
                (position as i64 + i64::from(direction.signum())).rem_euclid(len) as usize
            }
            None => {
                if direction > 0 {
                    0
                } else {
                    entries.len() - 1
                }
            }
        };
        let target = entries[next_index];
        let changed = self.measurement_nav != Some(target);
        if changed {
            self.measurement_nav = Some(target);
            self.measurement_panel_scroll = true;
        }
        changed
    }

    pub(super) fn select_measurement_entry(&mut self, nav: MeasurementNav) -> bool {
        if !self.measurement_entries().contains(&nav) {
            return false;
        }
        let changed = self.measurement_nav != Some(nav);
        self.measurement_nav = Some(nav);
        changed
    }

    /// Open one saved measurement: select it and jump to its 2D series/slice
    /// or to its physical MPR plane. File/synthetic rows stay in the list but
    /// are not navigation targets.
    pub(super) fn open_measurement(&mut self, nav: MeasurementNav, now: Duration) -> bool {
        if !self.measurement_entry_is_openable(nav) {
            return false;
        }
        let cursor_changed = self.measurement_nav != Some(nav);
        self.measurement_nav = Some(nav);
        let frame_changed = match nav.key {
            FrameKey::Series { series, slice, .. } => {
                if !self.leave_mpr_or_pair_for_measurement() {
                    return cursor_changed;
                }
                self.navigate_to_series_slice(series, slice, now)
            }
            FrameKey::Mpr { .. } => self.open_overlay_measurement_key(nav.key),
            _ => false,
        };
        cursor_changed || frame_changed
    }

    pub(super) fn open_selected_measurement(&mut self, now: Duration) -> bool {
        let Some(nav) = self.measurement_nav else {
            return false;
        };
        self.open_measurement(nav, now)
    }

    fn navigate_mpr_measurement(&mut self, direction: i32) -> bool {
        let entries = self.mpr_measurement_entries();
        if entries.is_empty() {
            self.measurement_nav = None;
            return false;
        }
        let current_key = self.measurement_navigation_key();
        let selected = self
            .measurement_nav
            .filter(|nav| Some(nav.key) == current_key && entries.iter().any(|entry| entry == nav));
        let next_index = match selected {
            Some(nav) => {
                let Some(position) = entries.iter().position(|entry| *entry == nav) else {
                    return false;
                };
                let len = entries.len() as i64;
                (position as i64 + i64::from(direction.signum())).rem_euclid(len) as usize
            }
            None => {
                let Some(key) = current_key else {
                    return false;
                };
                if direction > 0 {
                    entries
                        .iter()
                        .position(|entry| entry.key > key)
                        .unwrap_or(0)
                } else {
                    entries
                        .iter()
                        .rposition(|entry| entry.key < key)
                        .unwrap_or(entries.len() - 1)
                }
            }
        };
        let target = entries[next_index];
        let cursor_changed = self.measurement_nav != Some(target);
        self.measurement_nav = Some(target);
        if cursor_changed {
            self.measurement_panel_scroll = true;
        }
        let frame_changed = match target.key {
            FrameKey::Mpr { .. } => self.open_overlay_measurement_key(target.key),
            _ => false,
        };
        cursor_changed || frame_changed
    }

    /// Move the saved-measurement cursor and jump to the target frame in 2D,
    /// or between saved planes of the current MPR volume/pair. File/synthetic
    /// measurements stay visible in the panel but are not navigation targets.
    pub(super) fn navigate_measurement(&mut self, direction: i32, now: Duration) -> bool {
        if direction == 0 || self.pair_pending.is_some() || self.sync_setup.is_some() {
            return false;
        }
        if self.mpr.is_some() || self.pair.is_some() {
            return self.navigate_mpr_measurement(direction);
        }
        let entries = self.navigable_measurement_entries();
        if entries.is_empty() {
            self.measurement_nav = None;
            return false;
        }
        let current_key = self.measurement_navigation_key();
        let selected = self
            .measurement_nav
            .filter(|nav| Some(nav.key) == current_key && entries.iter().any(|entry| entry == nav));
        let next_index = match selected {
            Some(nav) => {
                let Some(position) = entries.iter().position(|entry| *entry == nav) else {
                    return false;
                };
                let len = entries.len() as i64;
                (position as i64 + i64::from(direction.signum())).rem_euclid(len) as usize
            }
            None => {
                let Some(key) = current_key else {
                    return false;
                };
                if direction > 0 {
                    entries
                        .iter()
                        .position(|entry| entry.key > key)
                        .unwrap_or(0)
                } else {
                    entries
                        .iter()
                        .rposition(|entry| entry.key < key)
                        .unwrap_or(entries.len() - 1)
                }
            }
        };
        let target = entries[next_index];
        let cursor_changed = self.measurement_nav != Some(target);
        self.measurement_nav = Some(target);
        if cursor_changed {
            self.measurement_panel_scroll = true;
        }
        let frame_changed = match target.key {
            FrameKey::Series { series, slice, .. } => {
                self.navigate_to_series_slice(series, slice, now)
            }
            _ => false,
        };
        cursor_changed || frame_changed
    }

    pub(super) fn measurement_panel_rows(&self) -> Vec<MeasurementPanelRow> {
        let current_key = self.current_frame_key();
        let mut rows = Vec::new();
        for (key, measurements) in self.measurements.frames() {
            let location = self.measurement_location_label(key);
            let spacing = self.measurement_spacing(key);
            for (index, measurement) in measurements.iter().enumerate() {
                let nav = MeasurementNav { key, index };
                rows.push(MeasurementPanelRow {
                    nav,
                    title: measurement_summary(measurement, spacing),
                    location: location.clone(),
                    current_frame: Some(key) == current_key,
                    selected: self.measurement_nav == Some(nav),
                });
            }
        }
        rows
    }

    fn measurement_location_label(&self, key: FrameKey) -> String {
        match key {
            FrameKey::Synthetic => "Синтетика".to_string(),
            FrameKey::File(_) => "Файл".to_string(),
            FrameKey::Series {
                generation,
                series,
                slice,
            } => {
                if generation != self.generation {
                    return format!("Серия {}", series + 1);
                }
                let ViewState::Directory(directory) = &self.state else {
                    return format!("Серия {}", series + 1);
                };
                let Some(series_entry) = directory.workspace.catalog().series.get(series) else {
                    return format!("Серия {}", series + 1);
                };
                let im = series_entry.frames.get(slice).map_or_else(
                    || "Im —".to_string(),
                    |frame| im_label(frame.instance_number),
                );
                format!("Серия {} · {}", series + 1, im)
            }
            FrameKey::Mpr {
                series, geometry, ..
            }
            | FrameKey::MprSlab {
                series, geometry, ..
            } => {
                format!("Серия {} · MPR {}", series + 1, geometry.kind().label())
            }
        }
    }

    fn measurement_spacing(&self, key: FrameKey) -> Option<[f64; 2]> {
        match key {
            FrameKey::Series {
                generation,
                series,
                slice,
            } => {
                if generation != self.generation {
                    return None;
                }
                let ViewState::Directory(directory) = &self.state else {
                    return None;
                };
                directory
                    .workspace
                    .catalog()
                    .series
                    .get(series)?
                    .frames
                    .get(slice)
                    .map(|frame| frame.pixel_spacing)
            }
            FrameKey::Mpr { geometry, .. } | FrameKey::MprSlab { geometry, .. } => {
                Some(geometry.pixel_spacing_mm())
            }
            FrameKey::Synthetic | FrameKey::File(_) => None,
        }
    }
}

pub(super) fn measurement_summary(measurement: &Measurement, spacing: Option<[f64; 2]>) -> String {
    match measurement {
        Measurement::Line(line) => match spacing {
            Some(spacing) => format!("Отрезок {:.1} мм", line.length_mm(spacing)),
            None => "Отрезок".to_string(),
        },
        Measurement::Ellipse(ellipse) => format!("Эллипс {:.1} мм²", ellipse.area_mm2()),
        Measurement::CrossRuler(ruler) => {
            let width = f64::from(ruler.frame_tenths[0].abs()) / 10.0;
            let height = f64::from(ruler.frame_tenths[1].abs()) / 10.0;
            format!("Линейка {width:.1}×{height:.1} мм")
        }
        Measurement::CobbAngle(cobb) => match spacing.and_then(|spacing| cobb.angle_deg(spacing)) {
            Some(angle) => format!("Угол Кобба {angle:.1}°"),
            None => "Угол Кобба".to_string(),
        },
    }
}

/// Draw the measurements list as a fixed-width foreground overlay over the
/// right edge of the image. The central view keeps its full geometry; only
/// pointer presses and wheel events inside this panel are withheld from the
/// viewer.
pub(super) fn draw_measurement_panel(
    ctx: &egui::Context,
    rows: &[MeasurementPanelRow],
    scroll_to_selected: bool,
) -> MeasurementPanelOutput {
    let screen = ctx.content_rect();
    let panel_height = (screen.height() - 2.0 * MEASUREMENT_PANEL_MARGIN).max(80.0);
    let content_width = MEASUREMENT_PANEL_WIDTH - 2.0 * MEASUREMENT_PANEL_PADDING;
    let content_height = (panel_height - 2.0 * MEASUREMENT_PANEL_PADDING - 2.0).max(40.0);
    let list_max_height = (content_height - MEASUREMENT_HEADER_HEIGHT).max(40.0);
    let frame = egui::Frame::new()
        .fill(LOADER_BACKGROUND)
        .stroke(egui::Stroke::new(1.0, primary_with_alpha(0.55)))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::same(MEASUREMENT_PANEL_PADDING as i8));
    let mut output = MeasurementPanelOutput::default();
    egui::Area::new(egui::Id::unique("kddv-measurements"))
        .order(egui::Order::Foreground)
        .anchor(
            egui::Align2::RIGHT_TOP,
            egui::vec2(-MEASUREMENT_PANEL_MARGIN, MEASUREMENT_PANEL_MARGIN),
        )
        .default_size(egui::vec2(
            MEASUREMENT_PANEL_WIDTH + 2.0,
            panel_height + 2.0,
        ))
        .show(ctx, |ui| {
            let inner = frame.show(ui, |ui| {
                ui.set_width(content_width);
                ui.set_height(content_height);
                ui.spacing_mut().item_spacing.y = 0.0;
                let (header_rect, _) = ui.allocate_exact_size(
                    egui::vec2(content_width, MEASUREMENT_HEADER_HEIGHT),
                    egui::Sense::hover(),
                );
                ui.painter().text(
                    header_rect.left_center(),
                    egui::Align2::LEFT_CENTER,
                    "Измерения",
                    egui::FontId::proportional(14.0),
                    LOADER_PRIMARY,
                );
                ui.painter().text(
                    header_rect.right_center(),
                    egui::Align2::RIGHT_CENTER,
                    rows.len().to_string(),
                    egui::FontId::proportional(11.0),
                    egui::Color32::from_gray(145),
                );
                if rows.is_empty() {
                    let (empty_rect, _) = ui
                        .allocate_exact_size(egui::vec2(content_width, 22.0), egui::Sense::hover());
                    ui.painter().text(
                        empty_rect.left_center(),
                        egui::Align2::LEFT_CENTER,
                        "Нет сохранённых измерений",
                        egui::FontId::proportional(11.0),
                        egui::Color32::from_gray(145),
                    );
                    return;
                }
                ui.spacing_mut().scroll.floating = true;
                egui::ScrollArea::vertical()
                    .id_salt("kddv-measurements-list")
                    .auto_shrink([false, true])
                    .max_height(list_max_height)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for row in rows {
                            let (rect, response) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), MEASUREMENT_ROW_HEIGHT),
                                egui::Sense::click(),
                            );
                            output.row_rects.push((row.nav, response.rect));
                            if scroll_to_selected && row.selected {
                                ui.scroll_to_rect(rect, Some(egui::Align::Center));
                            }
                            if response.double_clicked() {
                                output.action.select = Some(row.nav);
                                output.action.open = Some(row.nav);
                            } else if response.clicked() {
                                output.action.select = Some(row.nav);
                            }
                            if !ui.is_rect_visible(rect) {
                                continue;
                            }
                            let bg = if row.selected {
                                egui::Color32::from_rgb(26, 48, 41)
                            } else if response.hovered() {
                                egui::Color32::from_rgb(22, 34, 30)
                            } else {
                                egui::Color32::TRANSPARENT
                            };
                            if bg != egui::Color32::TRANSPARENT {
                                ui.painter().rect_filled(rect, 3.0, bg);
                            }
                            if row.selected {
                                ui.painter().rect_stroke(
                                    rect,
                                    3.0,
                                    egui::Stroke::new(1.0, LOADER_PRIMARY),
                                    egui::StrokeKind::Inside,
                                );
                            }
                            let title_color = if row.selected {
                                LOADER_PRIMARY
                            } else if row.current_frame {
                                egui::Color32::from_rgb(225, 232, 228)
                            } else {
                                egui::Color32::from_rgb(190, 196, 206)
                            };
                            let painter = ui
                                .painter()
                                .with_clip_rect(rect.shrink2(egui::vec2(6.0, 2.0)));
                            let title_left = if row.selected {
                                let center = egui::pos2(rect.left() + 11.0, rect.top() + 10.0);
                                painter.add(egui::Shape::convex_polygon(
                                    vec![
                                        center + egui::vec2(-3.0, -4.0),
                                        center + egui::vec2(-3.0, 4.0),
                                        center + egui::vec2(4.0, 0.0),
                                    ],
                                    title_color,
                                    egui::Stroke::NONE,
                                ));
                                20.0
                            } else {
                                6.0
                            };
                            painter.text(
                                rect.left_top() + egui::vec2(title_left, 3.0),
                                egui::Align2::LEFT_TOP,
                                &row.title,
                                egui::FontId::proportional(12.0),
                                title_color,
                            );
                            painter.text(
                                rect.left_bottom() + egui::vec2(6.0, -3.0),
                                egui::Align2::LEFT_BOTTOM,
                                &row.location,
                                egui::FontId::proportional(10.5),
                                egui::Color32::from_gray(145),
                            );
                        }
                    });
            });
            output.rect = Some(inner.response.rect);
        });
    output
}
