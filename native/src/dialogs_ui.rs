use super::*;

impl KddvApp {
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
        self.view_route.cancel_chooser();
        self.stop_gestures_for_modal(now);
        self.help_modal = Some(HelpDialog::new());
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
            .mpr_origin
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
