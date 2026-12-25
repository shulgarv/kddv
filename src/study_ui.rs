//! Study selection, loading and publication of the opened view.

use super::*;

impl KddvApp {
    fn picker_return_folder(&self) -> PathBuf {
        if let Some(folder) = self.picker_history.preferred_usable() {
            return folder;
        }
        if let Some(folder) = self.workdir.directory() {
            if picker::usable_directory(folder) {
                return folder.to_path_buf();
            }
        }
        let current = self.picker.current_folder();
        if picker::usable_directory(&current) {
            return current;
        }
        picker::start_directories().0
    }

    pub(super) fn return_to_picker(&mut self, ctx: &egui::Context) {
        let now = self.animation_clock.elapsed();
        let target = self.picker_return_folder();
        self.series_list_modal = None;
        self.pending_picker_folder = None;
        self.sync_setup = None;
        self.reset_mpr();
        self.reset_scroll_abort(now);
        self.measurements.clear();
        self.measurement_nav = None;
        self.measurement_panel_scroll = false;
        self.measurements_panel_rect = None;
        self.ellipse_cache.clear();
        let preset = self.window_slot();
        self.single_window = WindowChoice::new(preset);
        self.single_camera = Camera::default();
        self.single_camera_key = None;
        if let ViewState::Directory(directory) = &mut self.state {
            directory.workspace.active_place_mut().reset_camera();
        }
        self.reset_view_geometry();
        self.view_route.reset();
        self.sync_route.reset();
        self.sync_alt_held = false;
        self.sync_alt_active = false;
        self.generation += 1;
        if let Some(pool) = &self.open_pool {
            pool.reset(self.generation);
        }
        if let Some(worker) = &self.decode_worker {
            worker.reset(self.generation);
        }
        self.reset_thumbnails(self.generation);
        self.state = ViewState::Picker;
        self.loader_visual = None;
        let same_folder = self.picker.current_path() == target;
        // Keep a usable listing only if the listing worker is unavailable.
        if self.list_pool.is_some() || !same_folder || !self.picker.is_listed() {
            self.submit_picker_request(target, same_folder);
        }
        ctx.request_repaint();
    }

    fn begin_study_open(&mut self) -> u64 {
        let now = self.animation_clock.elapsed();
        self.series_list_modal = None;
        self.pending_picker_folder = None;
        self.sync_setup = None;
        self.reset_mpr();
        self.reset_scroll_abort(now);
        self.measurements.clear();
        self.measurement_nav = None;
        self.measurement_panel_scroll = false;
        self.measurements_panel_rect = None;
        self.ellipse_cache.clear();
        let preset = self.window_slot();
        self.single_window = WindowChoice::new(preset);
        self.single_camera = Camera::default();
        self.single_camera_key = None;
        if let ViewState::Directory(directory) = &mut self.state {
            directory.workspace.active_place_mut().reset_camera();
        }
        self.reset_view_geometry();
        self.view_route.reset();
        self.sync_route.reset();
        self.sync_alt_held = false;
        self.sync_alt_active = false;
        self.generation += 1;
        let generation = self.generation;
        if let Some(worker) = &self.decode_worker {
            worker.reset(generation);
        }
        self.reset_thumbnails(generation);
        generation
    }

    pub(super) fn start_loading(&mut self) {
        self.loader_visual = Some(LoadingVisual::new(
            self.animation_clock.elapsed().as_secs_f64(),
        ));
        self.state = ViewState::Loading;
    }

    fn start_study_open(&mut self, path: PathBuf, folder: Option<PathBuf>) {
        self.picker.clear_marks();
        let generation = self.begin_study_open();
        if let Some(pool) = &self.open_pool {
            self.pending_picker_folder = folder;
            pool.submit(generation, path);
            self.start_loading();
        } else {
            self.state = ViewState::Error {
                message: LoadError::Io.message(),
                skipped: None,
                sources_total: 0,
                sources_failed: 0,
            };
        }
    }

    /// Explicit CLI or direct open: never counted as a picker session open.
    pub(super) fn open_study(&mut self, path: PathBuf) {
        self.start_study_open(path, None);
    }

    fn open_study_from_picker(&mut self, path: PathBuf) {
        let folder = self.picker.current_folder();
        self.start_study_open(path, Some(folder));
    }

    /// Open all marked sources as one batch/request of the current generation.
    /// Taking the marks clears them before the request so an open action never
    /// leaves hidden marks behind.
    fn open_selected_sources(&mut self) {
        let paths = self.picker.take_marked();
        if paths.is_empty() {
            return;
        }
        let folder = self.picker.current_folder();
        self.picker.clear_marks();
        let generation = self.begin_study_open();
        if let Some(pool) = &self.open_pool {
            self.pending_picker_folder = Some(folder);
            pool.submit_many(generation, paths);
            self.start_loading();
        } else {
            self.state = ViewState::Error {
                message: LoadError::Io.message(),
                skipped: None,
                sources_total: 0,
                sources_failed: 0,
            };
        }
    }

    fn activate_picker_entry(&mut self, activate: PickerActivate) {
        match activate {
            PickerActivate::OpenFile(path) => self.open_study_from_picker(path),
            PickerActivate::EnterDirectory(path) => self.request_picker_directory(path),
        }
    }

    pub(super) fn apply_picker_input(&mut self, input: PickerInput) {
        match input {
            PickerInput::Move(delta) => {
                if self.picker.move_selection(delta) {
                    self.scroll_to_selection = true;
                }
            }
            PickerInput::Activate => {
                if self.picker.has_marks() {
                    self.open_selected_sources();
                } else if let Some(activate) = self.picker.activate_selected() {
                    self.activate_picker_entry(activate);
                }
            }
            PickerInput::Up => {
                if let Some(parent) = self.picker.up_target() {
                    self.request_picker_directory(parent);
                }
            }
            PickerInput::Back => {
                if self.picker.error_message().is_some() {
                    if let Some(path) = self.picker.back_target() {
                        self.request_picker_directory(path);
                    }
                }
            }
            PickerInput::SetWorkingDirectory | PickerInput::ClearWorkingDirectory => {
                if input == PickerInput::SetWorkingDirectory {
                    self.workdir.set_current(self.picker.current_path());
                } else {
                    self.workdir.clear();
                }
                self.workdir_notice_until = self.animation_clock.elapsed() + Duration::from_secs(2);
            }
            PickerInput::OpenFile => {
                if let Some(path) = self.picker.selected_file() {
                    self.open_study_from_picker(path);
                }
            }
            PickerInput::OpenFolder => {
                let folder = self.picker.current_folder();
                self.open_study_from_picker(folder);
            }
            PickerInput::ToggleMark => {
                self.picker.toggle_mark_selected();
            }
            PickerInput::ClearMarks => {
                self.picker.clear_marks();
            }
            PickerInput::EnterDirectory => {
                if let Some(path) = self.picker.selected_directory() {
                    self.request_picker_directory(path);
                }
            }
        }
    }

    pub(super) fn apply_ui_action(&mut self, action: UiAction, ctx: &egui::Context) {
        match action {
            UiAction::ResetToPicker => {
                if !matches!(self.state, ViewState::Picker) {
                    self.return_to_picker(ctx);
                }
            }
            UiAction::PickerSelect(index) => {
                if matches!(self.state, ViewState::Picker) {
                    self.picker.select(index);
                }
            }
            UiAction::PickerActivate(index) => {
                if matches!(self.state, ViewState::Picker) {
                    self.picker.select(index);
                    if let Some(activate) = self.picker.activate_selected() {
                        self.activate_picker_entry(activate);
                    }
                }
            }
            UiAction::PickerToggleMark(index) => {
                if matches!(self.state, ViewState::Picker) {
                    if let Some(path) = self
                        .picker
                        .entries()
                        .get(index)
                        .map(|entry| entry.path.clone())
                    {
                        self.picker.toggle_mark(&path);
                    }
                }
            }
            UiAction::OpenLayer => {
                self.open_layer_menu(self.animation_clock.elapsed());
            }
            UiAction::OpenSeriesList => {
                let now = self.animation_clock.elapsed();
                self.open_series_list(now);
            }
            UiAction::OpenSeriesListAt(place) => {
                let now = self.animation_clock.elapsed();
                self.open_series_list_for(place, now);
            }
        }
    }

    pub(super) fn update_picker_listing(&mut self, ctx: &egui::Context, now: Duration) {
        // Don't move a row between pointer press and activation.
        if self.picker.is_loading()
            && self.picker.is_listed()
            && ctx.input(|i| i.pointer.any_down() || i.pointer.any_released())
        {
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        self.poll_list();
        if !matches!(self.state, ViewState::Picker)
            || !self.picker.is_listed()
            || self.picker.is_loading()
            || self.picker.error_message().is_some()
        {
            self.picker_refresh_at = None;
            return;
        }
        let Some(pool) = &self.list_pool else {
            return;
        };
        let due = *self
            .picker_refresh_at
            .get_or_insert(now + Duration::from_secs(1));
        if now < due {
            ctx.request_repaint_after(due - now);
        } else if let Some(id) = self.picker.request_refresh() {
            self.picker_refresh_at = None;
            pool.submit(id, self.picker.current_path().to_path_buf());
        }
    }

    pub(super) fn poll_list(&mut self) {
        loop {
            let received = self.list_pool.as_ref().and_then(|pool| pool.take_result());
            let Some((id, result)) = received else {
                break;
            };
            if !self.picker.is_pending(id) {
                continue;
            }
            if result.is_err() {
                if let Some(fallback) = self.picker_fallback.take() {
                    if fallback.as_path() != self.picker.current_path() {
                        let new_id = self.picker.request(fallback.clone());
                        if let Some(pool) = &self.list_pool {
                            pool.submit(new_id, fallback);
                        } else {
                            self.picker.apply_result(new_id, Err(LoadError::Io));
                        }
                        self.scroll_to_selection = true;
                        continue;
                    }
                }
            }
            let refreshing = self.picker.is_listed();
            if self.picker.apply_result(id, result) {
                self.picker_fallback = None;
                self.scroll_to_selection |= !refreshing;
            }
        }
    }

    pub(super) fn poll_open(&mut self, ctx: &egui::Context) {
        let received = self.open_pool.as_ref().and_then(|pool| pool.take_result());
        let Some(outcome) = received else {
            return;
        };
        if outcome.generation != self.generation || !matches!(self.state, ViewState::Loading) {
            return;
        }
        self.apply_loaded_target(ctx, outcome.target);
    }

    pub(super) fn apply_loaded_target(&mut self, ctx: &egui::Context, target: LoadedTarget) {
        let pending_folder = self.pending_picker_folder.take();
        let max_side = ctx.input(|input| input.max_texture_side);
        // A new study starts with the active slot's preset, never with a
        // manual window left from the previous study.
        self.series_list_modal = None;
        self.reset_thumbnails(self.generation);
        self.reset_mpr();
        self.measurements.clear();
        self.measurement_nav = None;
        self.measurement_panel_scroll = false;
        self.measurements_panel_rect = None;
        self.active_tool = None;
        self.tool_drag = None;
        self.ellipse_cache.clear();
        let preset = self.window_slot();
        self.clear_manual_window();
        self.single_window = WindowChoice::new(preset);
        self.reset_w_gesture();
        let mut opened = false;
        match target {
            LoadedTarget::File(Ok(image)) => {
                if !fits_texture(image.columns(), image.rows(), max_side) {
                    self.state = ViewState::Error {
                        message: "Image exceeds GPU texture size limit",
                        skipped: None,
                        sources_total: 0,
                        sources_failed: 0,
                    };
                } else {
                    let width = image.display_width();
                    let height = image.display_height();
                    let slot = self.window_slot();
                    let values = self.current_window_values();
                    let frame = FrameState::from_image_with_window(image, slot, values);
                    let texture =
                        ctx.load_texture("frame", gray_image(&frame), egui::TextureOptions::LINEAR);
                    self.state = ViewState::Image(LoadedView { frame, texture });
                    self.begin_camera_for_frame(CameraKey::File(self.generation), width, height);
                    opened = true;
                }
            }
            LoadedTarget::File(Err(error)) | LoadedTarget::Failed(error) => {
                self.state = ViewState::Error {
                    message: error.message(),
                    skipped: None,
                    sources_total: 0,
                    sources_failed: 0,
                };
            }
            LoadedTarget::Directory(Err(error)) => {
                self.state = ViewState::Error {
                    message: error.message(),
                    skipped: None,
                    sources_total: 0,
                    sources_failed: 0,
                };
            }
            LoadedTarget::Directory(Ok(catalog)) => {
                let skipped = catalog.skipped;
                let sources_total = catalog.sources_total;
                let sources_failed = catalog.sources_failed;
                let multiple_studies = study_count(&catalog) > 1;
                if catalog.is_empty() {
                    self.state = ViewState::Error {
                        message: NO_SERIES_MESSAGE,
                        skipped: Some(skipped),
                        sources_total,
                        sources_failed,
                    };
                } else {
                    let workspace = {
                        let mut workspace = Workspace::new(self.generation, catalog);
                        workspace.assign_series(PlaceId::ONE, 0);
                        workspace.place_mut(PlaceId::ONE).set_preset(preset);
                        workspace
                    };
                    if self.decode_worker.is_some() {
                        self.single_camera_key = None;
                        self.state = ViewState::Directory(DirectoryView {
                            workspace,
                            shown: None,
                            other_views: [None, None, None],
                            skipped,
                            sources_total,
                            sources_failed,
                        });
                        let now = self.animation_clock.elapsed();
                        self.sync_directory_now(now, None);
                        if multiple_studies {
                            self.open_series_list_for(PlaceId::ONE, now);
                        }
                        opened = true;
                    } else {
                        self.state = ViewState::Error {
                            message: LoadError::Io.message(),
                            skipped: Some(skipped),
                            sources_total,
                            sources_failed,
                        };
                    }
                }
            }
        }
        if opened {
            if let Some(folder) = pending_folder {
                self.picker_history.record(folder);
            }
        }
    }
}
