use super::*;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct HelpDialog {
    pub(super) query: String,
    pub(super) topic: help::HelpTopic,
    pub(super) focus_search: bool,
    pub(super) scroll_to_top: bool,
}

impl HelpDialog {
    pub(super) fn new(topic: help::HelpTopic) -> Self {
        Self {
            query: String::new(),
            topic,
            focus_search: true,
            scroll_to_top: true,
        }
    }

    pub(super) fn select_topic(&mut self, topic: help::HelpTopic) {
        self.topic = topic;
        self.query.clear();
        self.focus_search = true;
        self.scroll_to_top = true;
    }

    pub(super) fn clear_search(&mut self) {
        self.query.clear();
        self.focus_search = true;
        self.scroll_to_top = true;
    }

    pub(super) fn visible_entries(&self) -> Vec<&'static help::HelpEntry> {
        help::filter_for_topic(&self.query, self.topic)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HelpModalAction {
    None,
    Close,
}

pub(super) fn help_search_id() -> egui::Id {
    egui::Id::unique("kddv-help-search")
}

pub(super) fn help_clear_id() -> egui::Id {
    egui::Id::unique("kddv-help-clear")
}

pub(super) fn help_topic_id(topic: help::HelpTopic) -> egui::Id {
    egui::Id::unique(("kddv-help-topic", topic))
}

impl KddvApp {
    /// Start help on the topic of the screen currently in front of the user.
    pub(super) fn initial_help_topic(&self) -> help::HelpTopic {
        use help::HelpTopic;
        match &self.state {
            ViewState::Picker | ViewState::Error { .. } => HelpTopic::Opening,
            ViewState::Directory(_) if self.pair.is_some() || self.mpr.is_some() => HelpTopic::Mpr,
            ViewState::Directory(_) if self.active_tool.is_some() => HelpTopic::Measurement,
            ViewState::Directory(directory)
                if directory.workspace.layout() != Layout::Single
                    || directory.workspace.expanded()
                    || directory.workspace.has_sync()
                    || self.sync_route.menu_is_open()
                    || self.sync_route.correction_latched().is_some() =>
            {
                HelpTopic::WindowsLink
            }
            _ => HelpTopic::Viewing,
        }
    }

    pub(super) fn stop_gestures_for_modal(&mut self, now: Duration) {
        self.sync_route.close_menu();
        self.sync_route.clear_correction();
        self.sync_alt_active = false;
        let was_slice = self.gestures.is_slice_active();
        self.reset_gestures();
        self.end_pointer_capture();
        if was_slice {
            // Keep the last in-flight response in the trace and let it finish
            // normally; only the hold itself is stopped.
            self.scroll_trace.end_hold(now, true);
        }
    }

    pub(super) fn open_scroll_settings(&mut self, now: Duration) {
        if self.help_modal.is_some() || self.windows_modal.is_some() {
            return;
        }
        self.view_route.cancel_chooser();
        self.stop_gestures_for_modal(now);
        self.settings_modal = Some(ScrollSettingsDialog::new(self.viewer_settings));
    }

    pub(super) fn open_help(&mut self, now: Duration) {
        if self.settings_modal.is_some()
            || self.help_modal.is_some()
            || self.windows_modal.is_some()
        {
            return;
        }
        let topic = self.initial_help_topic();
        self.view_route.cancel_chooser();
        self.stop_gestures_for_modal(now);
        self.help_modal = Some(HelpDialog::new(topic));
    }

    pub(super) fn open_windows_dialog(&mut self, now: Duration) {
        if self.settings_modal.is_some()
            || self.help_modal.is_some()
            || self.windows_modal.is_some()
        {
            return;
        }
        self.view_route.cancel_chooser();
        self.stop_gestures_for_modal(now);
        self.windows_modal = Some(WindowsDialog::new(&self.window_levels));
    }

    pub(super) fn close_windows_dialog(&mut self, ctx: &egui::Context) {
        if self.windows_modal.take().is_some() {
            release_windows_focus(ctx);
        }
    }

    pub(super) fn close_help(&mut self, ctx: &egui::Context) {
        if self.help_modal.take().is_some() {
            self.reset_gestures();
            ctx.memory_mut(|memory| memory.surrender_focus(help_search_id()));
        }
    }

    pub(super) fn can_open_series_list(&self) -> bool {
        matches!(self.state, ViewState::Directory(_))
    }

    /// Stop held/pointer input for the list without dropping an open
    /// measurement tool; cancelling the list restores the previous view.
    pub(super) fn stop_gestures_for_series_list(&mut self, now: Duration) {
        self.sync_route.close_menu();
        self.sync_route.clear_correction();
        self.sync_alt_active = false;
        let was_slice = self.gestures.is_slice_active();
        let active_tool = self.active_tool.take();
        let tool_kind = active_tool.as_ref().map(|tool| tool.kind);
        self.reset_gestures();
        if let Some(kind) = tool_kind {
            self.gestures.set_tool_mode(true);
            self.gestures
                .set_tool_slice_keys(kind == ToolKind::CrossRuler);
        }
        self.active_tool = active_tool;
        self.end_pointer_capture();
        if was_slice {
            self.scroll_trace.end_hold(now, true);
        }
    }

    pub(super) fn open_series_list(&mut self, now: Duration) {
        let place = match &self.state {
            ViewState::Directory(directory) => directory.workspace.active(),
            _ => return,
        };
        self.open_series_list_for(place, now);
    }

    pub(super) fn open_series_list_for(&mut self, place: PlaceId, now: Duration) {
        if self.help_modal.is_some()
            || self.settings_modal.is_some()
            || self.windows_modal.is_some()
            || self.series_list_modal.is_some()
        {
            return;
        }
        self.view_route.cancel_chooser();
        let (model, target) = match &self.state {
            ViewState::Directory(directory) => {
                let current = directory.workspace.place(place).session().assigned_series();
                let model = SeriesListModel::for_assignment(directory.workspace.catalog(), current);
                let target = SeriesListTarget {
                    generation: directory.workspace.generation(),
                    place,
                    assignment_revision: directory.workspace.place(place).assignment_revision(),
                };
                (model, target)
            }
            _ => return,
        };
        if model.is_empty() {
            return;
        }
        self.stop_gestures_for_series_list(now);
        self.series_list_modal = Some(SeriesListDialog::new(model, target));
    }

    pub(super) fn shown_series_key_for(&self, place: PlaceId) -> Option<SeriesKey> {
        let ViewState::Directory(directory) = &self.state else {
            return None;
        };
        let owner = self
            .mpr_origin()
            .map(|origin| origin.place)
            .unwrap_or_else(|| directory.workspace.active());
        let series_index = if let Some(mpr) = &self.mpr {
            if place == owner {
                mpr.view.key.series
            } else {
                directory
                    .workspace
                    .place(place)
                    .session()
                    .shown()?
                    .position
                    .series
            }
        } else if self.pair.is_some() && place == directory.workspace.active() {
            directory
                .workspace
                .place(place)
                .session()
                .assigned_series()?
        } else {
            directory
                .workspace
                .place(place)
                .session()
                .shown()?
                .position
                .series
        };
        let series = directory.workspace.catalog().series.get(series_index)?;
        Some(SeriesKey::new(series))
    }

    pub(super) fn current_shown_series_key(&self) -> Option<SeriesKey> {
        let ViewState::Directory(directory) = &self.state else {
            return None;
        };
        self.shown_series_key_for(directory.workspace.active())
    }

    pub(super) fn apply_series_list_action(
        &mut self,
        action: SeriesListModalAction,
        now: Duration,
    ) {
        match action {
            SeriesListModalAction::None => {}
            SeriesListModalAction::Cancel => {
                self.series_list_modal = None;
                self.cancel_thumbnail_work();
            }
            SeriesListModalAction::Commit(key) => self.commit_series_list(&key, now),
        }
    }

    pub(super) fn cancel_thumbnail_work(&mut self) {
        self.thumbnails.cancel_work();
    }

    pub(super) fn reset_thumbnails(&mut self, generation: u64) {
        self.thumbnails.reset(generation);
        self.thumbnail_textures.clear();
    }

    pub(super) fn poll_thumbnails(&mut self, ctx: &egui::Context) {
        self.thumbnails.poll();
        sync_thumbnail_textures(ctx, &self.thumbnails, &mut self.thumbnail_textures);
    }

    pub(super) fn request_visible_thumbnails(&mut self, visible: &[SeriesKey]) {
        let generation = self.generation;
        let jobs: Vec<ThumbnailJob> = match &self.state {
            ViewState::Directory(directory) => {
                let catalog = directory.session().catalog();
                visible
                    .iter()
                    .filter_map(|key| {
                        let series = catalog
                            .series
                            .iter()
                            .find(|series| &SeriesKey::new(series) == key)?;
                        let frame_index = middle_frame_index(series.frames.len())?;
                        let source = series.frames.get(frame_index)?.source.clone();
                        Some(ThumbnailJob {
                            generation,
                            key: key.clone(),
                            frame_index,
                            source,
                        })
                    })
                    .collect()
            }
            _ => Vec::new(),
        };
        self.thumbnails.request_visible(&jobs);
    }

    pub(super) fn draw_series_list(&mut self, ctx: &egui::Context) -> SeriesListModalAction {
        let target_place = self
            .series_list_modal
            .as_ref()
            .map(|dialog| dialog.target.place);
        let shown_key = target_place.and_then(|place| self.shown_series_key_for(place));
        let link_warning = target_place.is_some_and(|place| self.link_warning_for_place(place));
        let mut output = SeriesListModalOutput {
            action: SeriesListModalAction::None,
            visible: Vec::new(),
        };
        if let Some(dialog) = self.series_list_modal.as_mut() {
            output = draw_series_list_modal(
                ctx,
                dialog,
                shown_key.as_ref(),
                link_warning,
                &self.thumbnails,
                &mut self.thumbnail_textures,
            );
        }
        if self.series_list_modal.is_some() && matches!(output.action, SeriesListModalAction::None)
        {
            self.request_visible_thumbnails(&output.visible);
        }
        output.action
    }

    pub(super) fn try_apply_scroll_settings(&mut self, now: Duration) -> bool {
        let parsed = match self.settings_modal.as_mut() {
            Some(dialog) => dialog.parsed(),
            None => return false,
        };
        let settings = match parsed {
            Ok(settings) => settings,
            Err(message) => {
                if let Some(dialog) = &mut self.settings_modal {
                    dialog.error = Some(message);
                }
                return false;
            }
        };
        let saved = match self.settings_path.as_deref() {
            Some(path) => settings::save_to(path, settings),
            None => Err(SaveError::Io),
        };
        match saved {
            Ok(()) => {
                self.settings_modal = None;
                self.viewer_settings = settings;
                self.gestures.set_timing(settings.timing, now);
                true
            }
            Err(_) => {
                if let Some(dialog) = &mut self.settings_modal {
                    dialog.error = Some(SETTINGS_SAVE_ERROR);
                }
                false
            }
        }
    }

    pub(super) fn try_apply_windows(&mut self) -> bool {
        let parsed = match self.windows_modal.as_ref() {
            Some(dialog) => dialog.parsed(),
            None => return false,
        };
        let levels = match parsed {
            Ok(levels) => levels,
            Err(issue) => {
                if let Some(dialog) = &mut self.windows_modal {
                    dialog.error = Some(WindowsDialogError::Field(issue));
                }
                return false;
            }
        };
        let saved = match self.windows_path.as_deref() {
            Some(path) => settings::save_windows_to(path, &levels),
            None => Err(SaveError::Io),
        };
        match saved {
            Ok(()) => {
                self.windows_modal = None;
                self.window_levels = levels;
                self.single_window.reconcile(&self.window_levels);
                if let ViewState::Directory(directory) = &mut self.state {
                    for place in PlaceId::ALL {
                        directory
                            .workspace
                            .place_mut(place)
                            .window_choice_mut()
                            .reconcile(&self.window_levels);
                    }
                }
                self.clear_manual_window();
                self.w_anchor = None;
                let slot = self.window_slot();
                let values = self.window_levels.level(slot).values();
                // Re-renders the shown frame from cached HU only if the active
                // slot's numbers actually changed; renaming or editing another
                // slot leaves the texture untouched.
                self.apply_window_to_views(slot, values);
                true
            }
            Err(_) => {
                if let Some(dialog) = &mut self.windows_modal {
                    dialog.error = Some(WindowsDialogError::Save);
                }
                false
            }
        }
    }
}

pub(super) fn help_modal_width(screen: egui::Rect) -> f32 {
    (screen.width() - 48.0).clamp(200.0, 640.0)
}

pub(super) fn help_modal_list_height(screen: egui::Rect) -> f32 {
    (screen.height() - 210.0).clamp(40.0, 560.0)
}

fn help_row(ui: &mut egui::Ui, action: &str, keys: &str, heading: bool) {
    let width = ui.available_width();
    let split = width * 0.63;
    let font = if heading {
        egui::TextStyle::Small
    } else {
        egui::TextStyle::Body
    }
    .resolve(ui.style());
    let muted = egui::Color32::from_gray(165);
    let left = if heading {
        muted
    } else {
        egui::Color32::from_rgb(232, 240, 236)
    };
    let right = if heading { muted } else { LOADER_PRIMARY };
    let action = ui.painter().layout(
        action.to_owned(),
        font.clone(),
        left,
        (split - 16.0).max(1.0),
    );
    let keys = ui.painter().layout(
        keys.to_owned(),
        font,
        right,
        (width - split - 16.0).max(1.0),
    );
    let height = action.size().y.max(keys.size().y) + 10.0;
    let (row, response) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let painter = ui.painter();
    if heading || response.hovered() {
        painter.rect_filled(row, 3.0, primary_with_alpha(0.07));
    }
    painter.hline(
        row.x_range(),
        row.bottom(),
        egui::Stroke::new(1.0, primary_with_alpha(0.12)),
    );
    painter.galley(
        row.left_top() + egui::vec2(8.0, (height - action.size().y) / 2.0),
        action,
        left,
    );
    painter.galley(
        row.left_top() + egui::vec2(split + 8.0, (height - keys.size().y) / 2.0),
        keys,
        right,
    );
}

fn draw_help_search(ui: &mut egui::Ui, dialog: &mut HelpDialog) {
    ui.horizontal(|ui| {
        // Keep the clear button slot reserved so showing it after the first
        // typed character does not reflow the search field.
        let clear_width = 26.0;
        let gap = 4.0;
        let width = (ui.available_width() - clear_width - gap).max(60.0);
        let search = ui.add(
            egui::TextEdit::singleline(&mut dialog.query)
                .id(help_search_id())
                .hint_text("Поиск по всем темам: действие, клавиша или сочетание")
                .desired_width(width)
                .text_color(egui::Color32::from_rgb(232, 240, 236)),
        );
        if dialog.focus_search {
            search.request_focus();
            dialog.focus_search = false;
        }
        if search.changed() {
            dialog.scroll_to_top = true;
        }
        if !dialog.query.is_empty() {
            let (_, rect) = ui.allocate_space(egui::vec2(clear_width, 22.0));
            let response = ui.interact(rect, help_clear_id(), egui::Sense::click());
            let hovered = response.hovered();
            if hovered {
                ui.painter().rect_filled(rect, 3.0, PICKER_BUTTON_BG);
            }
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "×",
                egui::FontId::proportional(16.0),
                if hovered {
                    LOADER_PRIMARY
                } else {
                    egui::Color32::from_gray(180)
                },
            );
            let response = response.on_hover_text("Очистить поиск");
            if response.clicked() {
                dialog.clear_search();
            }
        } else {
            let _ = ui.allocate_space(egui::vec2(clear_width, 22.0));
        }
    });
}

fn draw_help_topic_tabs(ui: &mut egui::Ui, selected: help::HelpTopic) -> Option<help::HelpTopic> {
    let mut chosen = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
        let font = egui::TextStyle::Small.resolve(ui.style());
        for topic in help::HelpTopic::ALL {
            let probe = ui.painter().layout_no_wrap(
                topic.title().to_owned(),
                font.clone(),
                egui::Color32::WHITE,
            );
            let size = probe.size() + egui::vec2(18.0, 8.0);
            let (_, rect) = ui.allocate_space(size);
            let response = ui.interact(rect, help_topic_id(topic), egui::Sense::click());
            let is_selected = topic == selected;
            let hovered = response.hovered();
            let fill = if is_selected {
                LOADER_PRIMARY
            } else if hovered {
                egui::Color32::from_rgb(57, 71, 66)
            } else {
                PICKER_BUTTON_BG
            };
            let color = if is_selected {
                LOADER_BACKGROUND
            } else if hovered {
                LOADER_PRIMARY
            } else {
                egui::Color32::from_rgb(232, 240, 236)
            };
            let painter = ui.painter();
            painter.rect_filled(rect, 4.0, fill);
            let galley = painter.layout_no_wrap(topic.title().to_owned(), font.clone(), color);
            painter.galley(
                egui::pos2(
                    rect.center().x - galley.size().x / 2.0,
                    rect.center().y - galley.size().y / 2.0,
                ),
                galley,
                color,
            );
            if response.clicked() {
                chosen = Some(topic);
            }
        }
    });
    chosen
}

pub(super) fn draw_help_modal(ctx: &egui::Context, dialog: &mut HelpDialog) -> HelpModalAction {
    // Full-window backdrop on the middle layer blocks pointers to the picker
    // or image underneath; the window itself sits on the foreground layer.
    let screen = ctx.content_rect();
    egui::Area::new(egui::Id::unique("kddv-help-backdrop"))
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

    let modal_width = help_modal_width(screen);
    let max_list_height = help_modal_list_height(screen);
    let mut action = HelpModalAction::None;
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
                    response.on_hover_text("Закрыть (F1 или Esc)");
                    if clicked {
                        action = HelpModalAction::Close;
                    }
                });
            });
            ui.add_space(6.0);

            draw_help_search(ui, dialog);
            ui.add_space(4.0);
            if let Some(topic) = draw_help_topic_tabs(ui, dialog.topic) {
                dialog.select_topic(topic);
            }
            ui.add_space(4.0);

            let matches = dialog.visible_entries();
            let searching = !dialog.query.trim().is_empty();
            let scroll_to_top = dialog.scroll_to_top;
            dialog.scroll_to_top = false;
            ui.spacing_mut().scroll.floating = true;
            help_row(ui, "Действие", "Клавиши / мышь", true);
            let mut area = egui::ScrollArea::vertical()
                .id_salt("kddv-help-list")
                .max_height(max_list_height)
                .auto_shrink([false, true]);
            if scroll_to_top {
                area = area.vertical_scroll_offset(0.0);
            }
            area.show(ui, |ui| {
                if matches.is_empty() {
                    ui.add_space(6.0);
                    ui.label("Ничего не найдено. Измените запрос или выберите тему.");
                    return;
                }
                ui.spacing_mut().item_spacing.y = 0.0;
                let mut last: Option<(help::HelpTopic, &str)> = None;
                for entry in matches {
                    let topic_changed = last.map(|(topic, _)| topic) != Some(entry.topic);
                    let section_changed = last.map(|(topic, section)| (topic, section))
                        != Some((entry.topic, entry.section));
                    if last.is_some() && (topic_changed || section_changed) {
                        ui.add_space(4.0);
                    }
                    if searching && topic_changed {
                        ui.label(
                            egui::RichText::new(entry.topic.title())
                                .strong()
                                .color(LOADER_PRIMARY),
                        );
                    }
                    if section_changed && (searching || entry.section != entry.topic.title()) {
                        let color = if searching && topic_changed {
                            egui::Color32::from_gray(205)
                        } else {
                            LOADER_PRIMARY
                        };
                        ui.label(
                            egui::RichText::new(entry.section)
                                .small()
                                .strong()
                                .color(color),
                        );
                    }
                    help_row(ui, entry.action, entry.keys, false);
                    last = Some((entry.topic, entry.section));
                }
            });
        });
    action
}
