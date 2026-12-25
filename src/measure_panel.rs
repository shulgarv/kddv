//! Saved measurement navigation, list panel rows and bulk deletion.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MeasurementNav {
    pub(super) key: FrameKey,
    pub(super) index: usize,
}

pub(super) struct MeasurementPanelRow {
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

    fn navigable_measurement_entries(&self) -> Vec<MeasurementNav> {
        self.measurement_entries()
            .into_iter()
            .filter(|entry| match entry.key {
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
            })
            .collect()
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

    /// Move the saved-measurement cursor and jump to the target frame in 2D.
    /// MPR and file/synthetic measurements stay visible in the panel but are
    /// not navigation targets because their plane identity is not a slice.
    pub(super) fn navigate_measurement(&mut self, direction: i32, now: Duration) -> bool {
        if direction == 0
            || self.mpr.is_some()
            || self.pair.is_some()
            || self.pair_pending.is_some()
            || self.sync_setup.is_some()
        {
            return false;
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

pub(super) fn draw_measurement_panel(ui: &mut egui::Ui, rows: &[MeasurementPanelRow]) {
    egui::Panel::right("kddv-measurements")
        .resizable(false)
        .default_size(250.0)
        .frame(
            egui::Frame::NONE
                .fill(LOADER_BACKGROUND)
                .inner_margin(egui::Margin::same(10)),
        )
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Измерения")
                        .strong()
                        .color(LOADER_PRIMARY),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new(rows.len().to_string()).small().weak());
                });
            });
            ui.add_space(4.0);
            if rows.is_empty() {
                ui.label(
                    egui::RichText::new("Нет сохранённых измерений")
                        .small()
                        .weak(),
                );
                return;
            }
            ui.spacing_mut().scroll.floating = true;
            egui::ScrollArea::vertical()
                .id_salt("kddv-measurements-list")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    for row in rows {
                        let title_color = if row.selected {
                            LOADER_PRIMARY
                        } else if row.current_frame {
                            egui::Color32::from_rgb(225, 232, 228)
                        } else {
                            egui::Color32::from_rgb(190, 196, 206)
                        };
                        let title = if row.selected {
                            format!("▶ {}", row.title)
                        } else {
                            row.title.clone()
                        };
                        let title_text = egui::RichText::new(title).small().color(title_color);
                        ui.label(if row.selected {
                            title_text.strong()
                        } else {
                            title_text
                        });
                        ui.label(egui::RichText::new(&row.location).small().weak());
                    }
                });
        });
}
