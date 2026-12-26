//! Application transitions between 2D and MPR, navigation and slab requests.

use super::*;

impl KddvApp {
    /// Persist the active panel camera after a direct camera change (Space
    /// fit) so switching focus restores the fitted camera, while the other
    /// panels keep their own cameras untouched.
    pub(crate) fn mpr_store_active_camera(&mut self) {
        let camera = self.camera();
        if let Some(mpr) = self.mpr.as_mut() {
            let index = mpr.active_projection().index();
            mpr.cameras[index] = camera;
        }
    }

    pub(crate) fn reset_mpr(&mut self) {
        self.leave_mpr();
        if let Some(loader) = &self.mpr_loader {
            loader.clear_cache();
        }
    }

    fn leave_mpr(&mut self) {
        self.mpr_warmup = None;
        if let Some(loader) = &self.mpr_loader {
            loader.cancel();
        }
        self.mpr_pending = None;
        self.mpr_prepared_ui = None;
        // A deferred target lives only in `mpr.view`; dropping the MPR state
        // cancels it together with the series/generation it belongs to.
        self.mpr = None;
        self.slab_entry_dialog = None;
        self.mpr_notice = None;
        self.reset_pair_mode();
        self.gestures.set_mpr_plane_mode(false);
    }

    /// Return context of a pending or active single-series MPR.
    pub(crate) fn mpr_origin(&self) -> Option<MprOrigin> {
        self.mpr
            .as_ref()
            .and_then(|mpr| mpr.origin)
            .or_else(|| self.mpr_pending.as_ref().map(|pending| pending.origin))
    }

    pub(crate) fn mpr_owner_place(&self) -> Option<PlaceId> {
        if let Some(origin) = self.mpr_origin() {
            return Some(origin.place);
        }
        match &self.state {
            ViewState::Directory(directory) => Some(directory.workspace.active()),
            _ => None,
        }
    }

    /// True when MPR temporarily replaced a multi-place grid/expanded view,
    /// rather than the historical 1×1 single-window path.
    pub(crate) fn mpr_from_grid(&self) -> bool {
        self.mpr
            .as_ref()
            .and_then(|mpr| mpr.origin)
            .is_some_and(|origin| origin.layout != Layout::Single || origin.expanded)
    }

    pub(crate) fn mpr_frame_key(&self) -> Option<FrameKey> {
        let mpr = self.mpr.as_ref()?;
        mpr.frame_key_for(mpr.active_projection())
    }

    pub(crate) fn mpr_image_meta(&self) -> Option<(FrameKey, [f64; 2], usize, usize)> {
        let key = self.mpr_frame_key()?;
        let image = self.mpr.as_ref()?.active_pane()?.frame.image();
        Some((key, image.pixel_spacing(), image.columns(), image.rows()))
    }

    pub(crate) fn mpr_image_ref(&self) -> Option<&frame::Image> {
        Some(self.mpr.as_ref()?.active_pane()?.frame.image())
    }

    pub(crate) fn mpr_info_prefix(&self, include_layer: bool) -> Option<String> {
        let mpr = self.mpr.as_ref()?;
        let ViewState::Directory(directory) = &self.state else {
            return None;
        };
        let owner = self.mpr_owner_place()?;
        let series = directory
            .workspace
            .place(owner)
            .session()
            .catalog()
            .series
            .get(mpr.view.key.series)?;
        let mut info = mpr.info_prefix(&series.frames);
        if include_layer {
            if let Some(spec) = mpr.shown_slab_spec() {
                info.push_str(" · ");
                info.push_str(&slab_spec_label(spec));
            }
        }
        Some(series.with_info(info))
    }

    fn clear_2d_after_mpr_fallback(&mut self, owner: PlaceId) {
        if let ViewState::Directory(directory) = &mut self.state {
            *directory.view_mut(owner) = None;
            directory
                .workspace
                .place_mut(owner)
                .session_mut()
                .invalidate_shown_frame();
        }
    }

    /// Atomically replace the cached 2D frame with the exact source slice of
    /// the MPR volume for the session's logical shown position. Returns false
    /// after dropping any stale 2D frame when that slice cannot be restored.
    pub(crate) fn restore_2d_from_mpr(&mut self) -> bool {
        let Some(owner) = self.mpr_owner_place() else {
            return false;
        };
        let Some(mpr) = self.mpr.as_ref() else {
            return false;
        };
        let key = mpr.view.key;
        let saved_camera = mpr.source_entry_camera;
        let restored = if let ViewState::Directory(directory) = &mut self.state {
            let (slot, values) = {
                let place = directory.workspace.place(owner);
                let choice = place.window_choice();
                (choice.preset(), choice.values(&self.window_levels))
            };
            let session = directory.workspace.place(owner).session();
            if session.generation() != key.generation {
                None
            } else if let Some(shown) = session.shown().map(|shown| shown.position) {
                if shown.series != key.series {
                    None
                } else {
                    let instance_number = session
                        .catalog()
                        .series
                        .get(shown.series)
                        .and_then(|series| series.frames.get(shown.slice))
                        .map(|frame| frame.instance_number);
                    let image = instance_number.and_then(|instance_number| {
                        let pixels = mpr
                            .view
                            .volume
                            .plane_pixels(PlaneKind::Axial, shown.slice)?;
                        let (columns, rows, spacing) =
                            mpr.view.volume.source_frame_layout(shown.slice)?;
                        let image = frame::Image::new(columns, rows, spacing, pixels)?
                            .with_instance_number(instance_number);
                        Some(image)
                    });
                    image.and_then(|image| {
                        let frame = FrameState::from_image_with_window(image, slot, values);
                        let colors = gray_image(&frame);
                        let view = directory.view_mut(owner).as_mut()?;
                        view.frame = frame;
                        view.texture.set(colors, egui::TextureOptions::LINEAR);
                        let image = view.frame.image();
                        Some((image.display_width(), image.display_height()))
                    })
                }
            } else {
                None
            }
        } else {
            None
        };
        let Some((width, height)) = restored else {
            self.clear_2d_after_mpr_fallback(owner);
            return false;
        };
        if let ViewState::Directory(directory) = &mut self.state {
            let place = directory.workspace.place_mut(owner);
            if let Some(camera) = saved_camera {
                *place.camera_mut() = camera;
            } else {
                place.camera_mut().reset_fit(width, height);
            }
            place.set_camera_key(Some(CameraKey::Series {
                generation: key.generation,
                series: key.series,
            }));
        } else if let Some(camera) = saved_camera {
            self.single_camera = camera;
            self.single_camera_key = Some(CameraKey::Series {
                generation: key.generation,
                series: key.series,
            });
        } else {
            self.camera_mut().reset_fit(width, height);
            self.set_camera_key(Some(CameraKey::Series {
                generation: key.generation,
                series: key.series,
            }));
        }
        true
    }

    /// Leave MPR after a plane or texture failure: restore a consistent 2D
    /// frame (or drop stale pixels and request decoding), cancel captures and
    /// MPR input mode, and keep the failure notice.
    pub(crate) fn fail_mpr_to_2d(&mut self, message: String) {
        let origin = self.mpr.as_ref().and_then(|mpr| mpr.origin);
        self.mpr_notice = Some(message);
        let restored = self.restore_2d_from_mpr();
        self.mpr = None;
        if let (Some(origin), ViewState::Directory(directory)) = (origin, &mut self.state) {
            directory
                .workspace
                .restore_context(origin.place, origin.layout, origin.expanded);
        }
        self.reset_view_geometry();
        self.reset_gestures();
        if let Some(loader) = &self.mpr_loader {
            loader.clear_cache();
        }
        if !restored {
            let now = self.animation_clock.elapsed();
            self.sync_directory_now(now, None);
        }
    }

    pub(crate) fn sync_mpr_texture_limits(&mut self, max_texture_side: usize) {
        self.max_texture_side = max_texture_side;
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.set_texture_limit(max_texture_side);
        }
        if let Some(pair) = self.pair.as_mut() {
            pair.set_texture_limit(max_texture_side);
        }
    }

    /// Restore the active camera and panel geometry after a refused MPR view
    /// update so the previous visible projection stays exactly as it was.
    fn restore_mpr_view_controls(&mut self) {
        let Some(mpr) = self.mpr.as_ref() else {
            return;
        };
        let active = mpr.active_projection();
        let camera = mpr.cameras[active.index()];
        let geometry = mpr.panel_geometries[active.index()];
        self.set_camera(camera);
        if let Some(geometry) = geometry {
            self.view_geometry = Some(geometry);
        }
    }

    pub(crate) fn sync_mpr_frames(&mut self) {
        let slot = self.window_slot();
        let values = self.current_window_values();
        let camera = self.camera();
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.set_texture_limit(self.max_texture_side);
        }
        let mut result = None;
        if let Some(mpr) = self.mpr.as_mut() {
            let active = mpr.active_projection();
            mpr.cameras[active.index()] = camera;
            result = Some(mpr.sync_frames(slot, values));
        }
        if let Some(Err(failure)) = result {
            if failure.preserved {
                self.mpr_notice = Some(failure.message);
                self.gestures.cancel_holds();
                self.restore_mpr_view_controls();
            } else {
                self.fail_mpr_to_2d(failure.message);
            }
        }
    }

    pub(crate) fn ensure_mpr_textures(&mut self, ctx: &egui::Context) {
        let max_side = ctx.input(|input| input.max_texture_side);
        self.sync_mpr_texture_limits(max_side);
        let result = self
            .mpr
            .as_mut()
            .map(|mpr| mpr.ensure_textures(ctx, max_side));
        if let Some(Err(message)) = result {
            let valid = self.mpr.as_ref().is_some_and(|mpr| mpr.valid_state());
            if valid {
                self.mpr_notice = Some(message.to_string());
                self.gestures.cancel_holds();
                self.restore_mpr_view_controls();
                self.sync_mpr_session();
            } else {
                self.fail_mpr_to_2d(message.to_string());
            }
        }
    }

    pub(crate) fn sync_mpr_session(&mut self) {
        let Some(owner) = self.mpr_owner_place() else {
            return;
        };
        let Some(mpr) = &self.mpr else {
            return;
        };
        let key = mpr.view.key;
        let source_index = match &self.state {
            ViewState::Directory(directory) => directory
                .workspace
                .place(owner)
                .session()
                .catalog()
                .series
                .get(key.series)
                .and_then(|series| mpr.view.source_frame_index(&series.frames)),
            _ => None,
        };
        let Some(source_index) = source_index else {
            return;
        };
        if let ViewState::Directory(directory) = &mut self.state {
            let session = directory.workspace.place_mut(owner).session_mut();
            if session.generation() == key.generation
                && session.assigned_series() == Some(key.series)
                && session.shown().is_some()
            {
                session.align_shown_source_slice(source_index);
            }
        }
    }

    /// Finish deferred MPR target changes: rebuild only the panes whose
    /// plane index differs from the shown one and align the 2D session once.
    /// Movement handlers update `MprView` only; commands that need shown
    /// pixels and the draw path call this explicitly.
    pub(crate) fn flush_mpr_target(&mut self) {
        if self.mpr.is_none() {
            return;
        }
        let timing = self
            .mpr
            .as_ref()
            .and_then(|m| m.stats.as_ref())
            .map(|_| Instant::now());
        self.sync_mpr_frames();
        self.sync_mpr_session();
        if let Some(start) = timing {
            if let Some(s) = self.mpr.as_mut().and_then(|m| m.stats.as_mut()) {
                s.flushes += 1;
                s.flush_time += start.elapsed();
            }
        }
        // A draft belongs to one actual plane geometry. Keep it on the
        // unchanged active plane, cancel it when that plane changed.
        let draft_mismatch = self
            .active_tool
            .as_ref()
            .is_some_and(|tool| Some(tool.key) != self.current_frame_key());
        if draft_mismatch {
            self.reset_gestures();
        }
    }

    pub(crate) fn mpr_progress_label(&self) -> Option<String> {
        let pending = self.mpr_pending.as_ref()?;
        if self.mpr_prepared_ui.is_some() {
            return Some("Подготовка толстого слоя…".to_string());
        }
        let progress = self.mpr_loader.as_ref()?.progress();
        if progress.generation == pending.key.generation
            && progress.series == pending.key.series
            && progress.request_id == pending.request_id
        {
            Some(format!(
                "Подготовка MPR: {}/{}",
                progress.done, progress.total
            ))
        } else {
            Some("Подготовка MPR…".to_string())
        }
    }

    pub(crate) fn handle_mpr_shortcuts(&mut self, events: &[egui::Event]) {
        if self.pair.is_some() || self.pair_pending.is_some() {
            self.handle_pair_shortcuts(events);
            return;
        }
        if plain_key_pressed_once(events, egui::Key::Tab) {
            self.handle_mpr_tab();
        }
        if plain_key_pressed_once(events, egui::Key::M) {
            self.handle_mpr_layout_key();
        }
        if plain_key_pressed_once(events, egui::Key::C) {
            self.handle_mpr_crosshair_key();
        }
        // Outside the 1×1 path, V explicitly leaves the temporary MPR and
        // restores the saved grid context. In 1×1 the chooser owns V.
        if plain_key_pressed_once(events, egui::Key::V)
            && self.mpr.is_some()
            && self.mpr_from_grid()
        {
            self.return_from_mpr_to_grid();
        }
    }

    /// Explicit return (V or the compact mouse action) from an MPR opened
    /// from a grid to the original 2D place, layout and expansion. The MPR
    /// panels are released; keep just the loader's volume for re-entry.
    pub(crate) fn return_from_mpr_to_grid(&mut self) -> bool {
        let Some(origin) = self.mpr.as_ref().and_then(|mpr| mpr.origin) else {
            return false;
        };
        self.flush_mpr_target();
        let restored = self.restore_2d_from_mpr();
        self.leave_mpr();
        if let ViewState::Directory(directory) = &mut self.state {
            directory
                .workspace
                .restore_context(origin.place, origin.layout, origin.expanded);
        }
        self.reset_view_geometry();
        self.reset_gestures();
        if !restored {
            let now = self.animation_clock.elapsed();
            self.sync_directory_now(now, None);
        }
        true
    }

    pub(crate) fn handle_mpr_crosshair_key(&mut self) {
        // Only visibility of prepared MPR lines changes; C never starts a
        // volume load from ordinary 2D and does not touch point, cameras or W/C.
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.crosshair_visible = !mpr.crosshair_visible;
        }
    }

    /// Open the temporary single-MPR slab selector. Opening stops active
    /// gestures without changing the shown result until Apply/Enter.
    pub(crate) fn open_mpr_slab_dialog(&mut self, now: Duration) -> bool {
        if self.mpr.is_none() || self.pair.is_some() || self.pair_pending.is_some() {
            return false;
        }
        let Some(dialog) = self
            .mpr
            .as_ref()
            .map(|mpr| MprSlabDialog::from_view(&mpr.view))
        else {
            return false;
        };
        self.stop_gestures_for_modal(now);
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.slab_dialog = Some(dialog);
        }
        true
    }

    pub(crate) fn cancel_mpr_slab_dialog(&mut self, ctx: &egui::Context) {
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.slab_dialog = None;
        }
        ctx.memory_mut(|memory| memory.surrender_focus(mpr_slab_thickness_id()));
    }

    pub(crate) fn draw_and_apply_mpr_slab_dialog(&mut self, ctx: &egui::Context) {
        let action = {
            let Some(mpr) = self.mpr.as_mut() else {
                return;
            };
            let Some(dialog) = mpr.slab_dialog.as_mut() else {
                return;
            };
            draw_mpr_slab_modal(ctx, dialog)
        };
        match action {
            MprSlabModalAction::None => {}
            MprSlabModalAction::Cancel => self.cancel_mpr_slab_dialog(ctx),
            MprSlabModalAction::Apply => {
                let _ = self.commit_mpr_slab_dialog();
            }
        }
    }

    /// Open the thick-slab selector directly from ordinary 2D. Nothing is
    /// loaded until the choice is applied with Average or MIP.
    pub(crate) fn open_slab_entry_dialog(&mut self, now: Duration) -> bool {
        if self.mpr.is_some()
            || self.mpr_pending.is_some()
            || self.pair.is_some()
            || self.pair_pending.is_some()
            || self.sync_setup.is_some()
            || self.active_tool.is_some()
            || self.view_route.chooser_open()
            || self.sync_route.correction_latched().is_some()
        {
            return false;
        }
        let ViewState::Directory(directory) = &self.state else {
            self.mpr_notice =
                Some("Толстый слой из 2D недоступен: нужна открытая серия.".to_string());
            return false;
        };
        let owner = directory.workspace.active();
        if directory.view(owner).is_none()
            || directory.workspace.place(owner).session().shown().is_none()
        {
            self.mpr_notice =
                Some("Толстый слой из 2D недоступен: нет показанного кадра.".to_string());
            return false;
        }
        self.stop_gestures_for_modal(now);
        self.slab_entry_dialog = Some(MprSlabDialog::for_source_slab());
        true
    }

    pub(crate) fn cancel_slab_entry_dialog(&mut self, ctx: &egui::Context) {
        self.slab_entry_dialog = None;
        ctx.memory_mut(|memory| memory.surrender_focus(mpr_slab_thickness_id()));
    }

    pub(crate) fn draw_and_apply_slab_entry_dialog(&mut self, ctx: &egui::Context) {
        let action = {
            let Some(dialog) = self.slab_entry_dialog.as_mut() else {
                return;
            };
            draw_mpr_slab_modal(ctx, dialog)
        };
        match action {
            MprSlabModalAction::None => {}
            MprSlabModalAction::Cancel => self.cancel_slab_entry_dialog(ctx),
            MprSlabModalAction::Apply => {
                let _ = self.commit_slab_entry_dialog();
            }
        }
    }

    /// Commit the 2D slab draft. Average/MIP only; a valid choice starts the
    /// existing single-volume MPR loader at the exact source frame.
    pub(crate) fn commit_slab_entry_dialog(&mut self) -> bool {
        let Some(dialog) = self.slab_entry_dialog.clone() else {
            return false;
        };
        let Some(thickness) = dialog.thickness_mm() else {
            if let Some(draft) = self.slab_entry_dialog.as_mut() {
                draft.error = Some("Толщина слоя: число больше 0 и не больше 100 мм.");
            }
            return false;
        };
        if dialog.mode == MprSlabMode::Normal {
            if let Some(draft) = self.slab_entry_dialog.as_mut() {
                draft.error = Some("Для входа из 2D выберите среднее или MIP.");
            }
            return false;
        }
        self.slab_entry_dialog = None;
        self.start_mpr_slab_from_2d(dialog.mode, thickness)
    }

    fn start_mpr_slab_from_2d(&mut self, mode: MprSlabMode, thickness_mm: f64) -> bool {
        if mode == MprSlabMode::Normal {
            self.mpr_notice =
                Some("Толстый слой из 2D недоступен: выберите среднее или MIP.".to_string());
            return false;
        }
        if self.mpr.is_some()
            || self.mpr_pending.is_some()
            || self.pair.is_some()
            || self.pair_pending.is_some()
        {
            self.mpr_notice = Some("Толстый слой из 2D недоступен: уже открыт MPR.".to_string());
            return false;
        }
        self.pair_notice = None;
        let linked_grid = matches!(&self.state, ViewState::Directory(directory) if directory.workspace.has_sync());
        let prepared = match &self.state {
            ViewState::Directory(directory) => {
                let owner = directory.workspace.active();
                let origin = MprOrigin {
                    place: owner,
                    layout: directory.workspace.layout(),
                    expanded: directory.workspace.expanded(),
                };
                let result: Result<
                    (MprSeriesKey, kddv_native::series::Series, MprSourceEntry),
                    String,
                > = (|| {
                    let session = directory.workspace.place(owner).session();
                    let shown = session
                        .shown()
                        .ok_or_else(|| "серия ещё не показана.".to_string())?;
                    let position = shown.position;
                    let view = directory
                        .view(owner)
                        .ok_or_else(|| "нет показанного кадра.".to_string())?;
                    let image = view.frame.image();
                    let series = session
                        .catalog()
                        .series
                        .get(position.series)
                        .cloned()
                        .ok_or_else(|| "серия не найдена.".to_string())?;
                    let geometry = self
                        .active_view_geometry()
                        .ok_or_else(|| "нет геометрии вида 2D.".to_string())?;
                    kddv_native::mpr_load::validate_mpr_series(&series)
                        .map_err(|error| error.message())?;
                    let stack = kddv_native::slice_geometry::SliceStack::from_series(&series)
                        .map_err(|error| MprLoadError::Geometry(error).message())?;
                    let plane = stack
                        .frames
                        .get(position.slice)
                        .cloned()
                        .ok_or_else(|| "исходный срез вне серии.".to_string())?;
                    let spacing = image.pixel_spacing();
                    if image.columns() != plane.columns
                        || image.rows() != plane.rows
                        || (spacing[1] - plane.column_spacing_mm()).abs() > 1e-6
                        || (spacing[0] - plane.row_spacing_mm()).abs() > 1e-6
                    {
                        return Err(
                            "кадр 2D не совпадает с точной геометрией исходного среза.".to_string()
                        );
                    }
                    let center_pixel = self
                        .visible_image_center_pixel(spacing, geometry)
                        .unwrap_or([
                            image.columns() as f64 * 0.5 - 0.5,
                            image.rows() as f64 * 0.5 - 0.5,
                        ]);
                    let center_patient =
                        plane
                            .pixel_to_patient(center_pixel[0], center_pixel[1])
                            .ok_or_else(|| "физический центр недоступен.".to_string())?;
                    let camera = self.camera();
                    let points_per_mm = camera
                        .scale(
                            geometry.viewport_width(),
                            geometry.viewport_height(),
                            image.display_width(),
                            image.display_height(),
                        )
                        .ok_or_else(|| "масштаб 2D недоступен.".to_string())?;
                    let key = MprSeriesKey {
                        generation: self.generation,
                        series: position.series,
                    };
                    let entry = MprSourceEntry {
                        source_slice: position.slice,
                        center_pixel,
                        center_patient,
                        columns: plane.columns,
                        rows: plane.rows,
                        column_spacing_mm: plane.column_spacing_mm(),
                        row_spacing_mm: plane.row_spacing_mm(),
                        position: plane.position,
                        column_dir: plane.column_dir,
                        row_dir: plane.row_dir,
                        mode,
                        thickness_mm,
                        camera,
                        points_per_mm,
                        single_window: origin.layout == Layout::Single && !origin.expanded,
                    };
                    Ok((key, series, entry))
                })();
                result.map(|(key, series, entry)| (key, series, entry, origin))
            }
            _ => Err("нужна открытая серия.".to_string()),
        };
        let (key, series, entry, origin) = match prepared {
            Ok(prepared) => prepared,
            Err(reason) => {
                self.mpr_notice = Some(format!("Толстый слой из 2D недоступен: {reason}"));
                return false;
            }
        };
        let Some(loader) = self.mpr_loader.as_ref() else {
            self.mpr_notice =
                Some("Толстый слой из 2D недоступен: нет фонового загрузчика.".to_string());
            return false;
        };
        let reserved_bytes = self.decode_worker.as_ref().map_or(0, |worker| {
            let stats = worker.stats();
            stats.used_cpu_bytes.saturating_sub(stats.mpr_reserve_bytes)
        });
        let request_id = loader.submit_with_reserve(key, series, reserved_bytes);
        self.mpr_warmup = Some((key, Duration::ZERO, Some(request_id)));
        self.mpr_pending = Some(MprPending {
            key,
            request_id,
            initial_projection: MprProjection::Axial,
            initial_layout: MprLayout::Single,
            origin,
            slab_entry: Some(entry),
        });
        self.mpr_notice = linked_grid.then(|| "Связь будет разорвана при входе в MPR.".to_string());
        self.reset_gestures();
        if linked_grid {
            self.sync_route.clear_correction();
            self.sync_alt_active = false;
        }
        true
    }

    /// Poll the already built slab UI while 2D stays visible. Only a fully
    /// coherent pane set transfers the view; any refusal leaves 2D untouched.
    fn poll_pending_slab_entry(&mut self, ctx: &egui::Context, now: Duration) -> bool {
        if self.mpr_prepared_ui.is_none() {
            return false;
        }
        let Some(pending) = self.mpr_pending else {
            self.mpr_prepared_ui = None;
            return false;
        };
        let origin = pending.origin;
        let (slot, values) = match &self.state {
            ViewState::Directory(directory) => {
                let place = directory.workspace.place(origin.place);
                let choice = place.window_choice();
                (choice.preset(), choice.values(&self.window_levels))
            }
            _ => {
                self.mpr_prepared_ui = None;
                self.mpr_pending = None;
                return false;
            }
        };
        let Some(ui_box) = self.mpr_prepared_ui.take() else {
            return false;
        };
        let mut ui = *ui_box;
        if let Some(failure) = ui.poll_slab(slot, values) {
            self.mpr_pending = None;
            self.mpr_notice = Some(failure.message);
            return true;
        }
        if ui.slab_pending() || !ui.valid_state() || ui.active_pane().is_none() {
            self.mpr_prepared_ui = Some(Box::new(ui));
            ctx.request_repaint_after(Duration::from_millis(16));
            return true;
        }
        let context_ok = match &self.state {
            ViewState::Directory(directory) => {
                self.generation == pending.key.generation
                    && directory.workspace.generation() == pending.key.generation
                    && directory.workspace.active() == origin.place
                    && directory.workspace.layout() == origin.layout
                    && directory.workspace.expanded() == origin.expanded
            }
            _ => false,
        };
        if !context_ok {
            self.mpr_pending = None;
            self.mpr_notice =
                Some("Толстый слой из 2D: состояние вида изменилось до готовности.".to_string());
            return true;
        }
        ui.origin = Some(origin);
        let camera = ui.cameras[ui.active_projection().index()];
        self.set_camera(camera);
        let broke_link = match &mut self.state {
            ViewState::Directory(directory) => directory.workspace.disconnect_sync(),
            _ => false,
        };
        self.mpr = Some(ui);
        self.mpr_pending = None;
        self.gestures.set_mpr_plane_mode(true);
        self.reset_gestures();
        self.mpr_notice = None;
        if broke_link {
            self.sync_route.reset();
            self.sync_alt_held = false;
            self.sync_alt_active = false;
            self.sync_directory_now(now, None);
        }
        self.flush_mpr_target();
        ctx.request_repaint();
        true
    }

    /// Commit the dialog draft. Invalid thickness keeps the dialog open with
    /// an error; a valid choice preserves point, cameras, W/C and scroll step.
    pub(crate) fn commit_mpr_slab_dialog(&mut self) -> bool {
        let Some(dialog) = self.mpr.as_ref().and_then(|mpr| mpr.slab_dialog.clone()) else {
            return false;
        };
        let Some(thickness) = dialog.thickness_mm() else {
            if let Some(mpr) = self.mpr.as_mut() {
                if let Some(draft) = mpr.slab_dialog.as_mut() {
                    draft.error = Some("Толщина слоя: число больше 0 и не больше 100 мм.");
                }
            }
            return false;
        };
        let mut changed = false;
        if let Some(mpr) = self.mpr.as_mut() {
            changed |= mpr.view.set_slab_mode(dialog.mode);
            if let Ok(updated) = mpr.view.set_slab_thickness_mm(thickness) {
                changed |= updated;
            }
            mpr.slab_dialog = None;
        }
        if changed {
            self.reset_gestures();
            self.mpr_notice = None;
        }
        self.flush_mpr_target();
        true
    }

    pub(crate) fn set_mpr_slab_mode(&mut self, mode: MprSlabMode) -> bool {
        let changed = self
            .mpr
            .as_mut()
            .is_some_and(|mpr| mpr.view.set_slab_mode(mode));
        if changed {
            self.reset_gestures();
            self.mpr_notice = None;
            self.flush_mpr_target();
        }
        changed
    }

    pub(crate) fn step_mpr_slab_thickness_preset(&mut self, direction: i32) -> bool {
        let changed = self
            .mpr
            .as_mut()
            .is_some_and(|mpr| mpr.view.step_slab_thickness_preset(direction));
        if changed {
            self.mpr_notice = None;
            self.flush_mpr_target();
        }
        changed
    }

    pub(crate) fn poll_mpr_slab(&mut self) {
        let (slot, values) = (self.window_slot(), self.current_window_values());
        let result = self
            .mpr
            .as_mut()
            .and_then(|mpr| mpr.poll_slab(slot, values));
        if let Some(failure) = result {
            self.mpr_notice = Some(failure.message);
            if failure.preserved {
                self.gestures.cancel_holds();
                self.restore_mpr_view_controls();
                self.sync_mpr_session();
            } else {
                let message = self.mpr_notice.take().unwrap_or_default();
                self.fail_mpr_to_2d(message);
            }
        }
    }

    /// Only the visible single series is eligible. No UI transition or
    /// notice on speculative success/failure; poll_mpr drains the response.
    pub(crate) fn warm_mpr_if_idle(&mut self, ctx: &egui::Context, now: Duration, input: bool) {
        if self.mpr.is_some()
            || self.mpr_pending.is_some()
            || self.pair.is_some()
            || self.pair_pending.is_some()
            || self.series_list_modal.is_some()
        {
            return;
        }
        let (ViewState::Directory(directory), Some(loader)) = (&self.state, &self.mpr_loader)
        else {
            return;
        };
        if directory.workspace.layout() != Layout::Single {
            return;
        }
        let owner = directory.workspace.active();
        let session = directory.workspace.place(owner).session();
        let Some(shown) = session.shown() else { return };
        let key = MprSeriesKey {
            generation: self.generation,
            series: shown.position.series,
        };
        if session.assigned_series() != Some(key.series)
            || loader.has_cached_volume(key)
            || directory.view(owner).is_none()
        {
            return;
        }
        let Some(series) = session.catalog().series.get(key.series) else {
            return;
        };
        if series.frames.len() < 2 {
            return;
        }
        let deadline = now + Duration::from_millis(900);
        let warm = self.mpr_warmup.get_or_insert((key, deadline, None));
        if warm.0 != key {
            *warm = (key, deadline, None);
        }
        let busy = input || self.gestures.is_active();
        if let Some(id) = warm.2 {
            if busy && loader.progress().request_id == id {
                loader.defer_warmup(true);
            }
            return;
        }
        if busy {
            warm.1 = deadline;
        }
        if now < warm.1 {
            ctx.request_repaint_after(warm.1 - now);
            return;
        }
        let reserved = self.decode_worker.as_ref().map_or(0, |worker| {
            let stats = worker.stats();
            stats.used_cpu_bytes.saturating_sub(stats.mpr_reserve_bytes)
        });
        warm.2 = Some(loader.submit_with_reserve(key, series.clone(), reserved));
    }

    fn start_mpr_request(&mut self, initial_projection: MprProjection, initial_layout: MprLayout) {
        if self.pair.is_some() || self.pair_pending.is_some() {
            self.mpr_notice = Some("MPR недоступна: активен парный MPR.".to_string());
            return;
        }
        self.pair_notice = None;
        let linked_grid = matches!(&self.state, ViewState::Directory(directory) if directory.workspace.has_sync());
        match &self.state {
            ViewState::Synthetic(_) | ViewState::Image(_) => {
                self.mpr_notice = Some(
                    "MPR недоступна: одиночный файл и градиент не являются объёмом.".to_string(),
                );
            }
            ViewState::Directory(directory) => {
                let owner = directory.workspace.active();
                let origin = MprOrigin {
                    place: owner,
                    layout: directory.workspace.layout(),
                    expanded: directory.workspace.expanded(),
                };
                let session = directory.workspace.place(owner).session();
                let Some(shown) = session.shown() else {
                    self.mpr_notice = Some("MPR недоступна: серия ещё не показана.".to_string());
                    return;
                };
                if directory.view(owner).is_none() {
                    self.mpr_notice = Some("MPR недоступна: нет показанного кадра.".to_string());
                    return;
                }
                let position = shown.position;
                let Some(series) = session.catalog().series.get(position.series).cloned() else {
                    self.mpr_notice = Some("MPR недоступна: серия не найдена.".to_string());
                    return;
                };
                let Some(loader) = self.mpr_loader.as_ref() else {
                    self.mpr_notice = Some("MPR недоступна: нет фонового загрузчика.".to_string());
                    return;
                };
                let key = MprSeriesKey {
                    generation: self.generation,
                    series: position.series,
                };
                // The shared 2D budget already owns hidden grid places,
                // shown frames, thumbnails and in-flight work. Subtract it
                // (apart from the MPR temporary reserve counted in the plan)
                // from the MPR volume budget so hidden windows and the cache
                // are never double-spent.
                let reserved_bytes = self.decode_worker.as_ref().map_or(0, |worker| {
                    let stats = worker.stats();
                    stats.used_cpu_bytes.saturating_sub(stats.mpr_reserve_bytes)
                });
                loader.defer_warmup(false);
                let request_id = self
                    .mpr_warmup
                    .take()
                    .and_then(|(warm_key, _, id)| {
                        let progress = loader.progress();
                        id.filter(|id| {
                            warm_key == key
                                && *id == progress.request_id
                                && progress.phase == kddv_native::mpr_load::MprLoadPhase::Loading
                        })
                    })
                    .unwrap_or_else(|| loader.submit_with_reserve(key, series, reserved_bytes));
                // Do not silently restart a failed or user-cancelled request.
                self.mpr_warmup = Some((key, Duration::ZERO, Some(request_id)));
                self.mpr_pending = Some(MprPending {
                    key,
                    request_id,
                    initial_projection,
                    initial_layout,
                    origin,
                    slab_entry: None,
                });
                self.mpr_notice =
                    linked_grid.then(|| "Связь будет разорвана при входе в MPR.".to_string());
                self.reset_gestures();
                if linked_grid {
                    self.sync_route.clear_correction();
                    self.sync_alt_active = false;
                }
            }
            ViewState::Picker | ViewState::Loading | ViewState::Error { .. } => {
                self.mpr_notice = Some("MPR недоступна: нет открытой серии.".to_string());
            }
        }
    }

    pub(crate) fn handle_mpr_tab(&mut self) {
        if self.mpr.is_some() {
            self.cycle_mpr_projection();
            return;
        }
        if self.mpr_pending.is_some() {
            return;
        }
        if self.try_start_pair_mpr(PairMprStart::Pair) {
            return;
        }
        self.start_mpr_request(MprProjection::Sagittal, MprLayout::Single);
    }

    pub(crate) fn handle_mpr_layout_key(&mut self) {
        if self.mpr.is_some() {
            self.toggle_mpr_layout();
            return;
        }
        if let Some(pending) = &mut self.mpr_pending {
            // One loading request stays in place; only its first view changes.
            if pending.initial_layout == MprLayout::Single {
                pending.initial_layout = MprLayout::Triptych;
                pending.initial_projection = MprProjection::Axial;
            }
            return;
        }
        if self.try_start_pair_mpr(PairMprStart::Correction) {
            return;
        }
        self.start_mpr_request(MprProjection::Axial, MprLayout::Triptych);
    }

    pub(crate) fn toggle_mpr_layout(&mut self) {
        if self.mpr.is_none() {
            return;
        }
        // Finish a deferred point change before the visible panel set changes.
        self.flush_mpr_target();
        let Some(mpr) = self.mpr.as_mut() else {
            return;
        };
        mpr.layout = mpr.layout.toggle();
        let active = mpr.view.active_projection();
        if let Some(geometry) = mpr.panel_geometries[active.index()] {
            self.view_geometry = Some(geometry);
        }
        self.reset_gestures();
        // Expanding to three columns prepares the newly visible planes once.
        self.flush_mpr_target();
    }

    pub(crate) fn mpr_select_neighbor(&mut self, delta: i32) -> bool {
        let Some(mpr) = self.mpr.as_ref() else {
            return false;
        };
        if !mpr.layout.is_triptych() {
            return false;
        }
        let current = mpr.view.active_projection();
        let Some(target) = adjacent_projection(current, delta) else {
            return false;
        };
        self.mpr_activate_panel(target);
        true
    }

    pub(crate) fn mpr_activate_panel(&mut self, projection: MprProjection) {
        let Some(mpr) = self.mpr.as_ref() else {
            return;
        };
        if !mpr.layout.is_triptych() || mpr.view.active_projection() == projection {
            return;
        }
        // A panel change is a command boundary: finish the pending point and
        // prepare all three panes at that point before switching focus.
        self.flush_mpr_target();
        let Some(mpr) = self.mpr.as_ref() else {
            return;
        };
        let old = mpr.view.active_projection();
        let new_camera = mpr.cameras[projection.index()];
        let new_geometry = mpr.panel_geometries[projection.index()];
        let old_camera = self.camera();
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.cameras[old.index()] = old_camera;
            mpr.view.set_active_projection(projection);
            mpr.pointer_panel = Some(projection);
        }
        self.set_camera(new_camera);
        if new_geometry.is_some() {
            self.view_geometry = new_geometry;
        }
        self.reset_gestures();
    }

    pub(crate) fn mpr_common_info_prefix(&self) -> Option<String> {
        let mpr = self.mpr.as_ref()?;
        let ViewState::Directory(directory) = &self.state else {
            return None;
        };
        let series = directory
            .session()
            .catalog()
            .series
            .get(mpr.view.key.series)?;
        Some(series.with_info(format!(
            "MPR · {}",
            mpr.view.source_slice_label(&series.frames)
        )))
    }

    pub(crate) fn mpr_panel_geometries_for_input(&self) -> [Option<ViewGeometry>; 3] {
        let mut result = [None; 3];
        let Some(mpr) = self.mpr.as_ref() else {
            return result;
        };
        if !mpr.layout.is_triptych() {
            result[mpr.active_projection().index()] = self.view_geometry;
            return result;
        }
        if mpr
            .visible_projections()
            .iter()
            .all(|projection| mpr.panel_geometries[projection.index()].is_some())
        {
            return mpr.panel_geometries;
        }
        let Some(fallback) = self.view_geometry else {
            return mpr.panel_geometries;
        };
        let full = fallback.area;
        let x1 = full.min.x + full.width() / 3.0;
        let x2 = full.min.x + full.width() * 2.0 / 3.0;
        let rects = [
            egui::Rect::from_min_max(full.min, egui::pos2(x1, full.max.y)),
            egui::Rect::from_min_max(egui::pos2(x1, full.min.y), egui::pos2(x2, full.max.y)),
            egui::Rect::from_min_max(egui::pos2(x2, full.min.y), full.max),
        ];
        for projection in MprProjection::ALL {
            let index = projection.index();
            result[index] = mpr.panel_geometries[index].or_else(|| {
                let pane = mpr.pane_for(projection)?;
                let image = pane.frame.image();
                Some(ViewGeometry {
                    area: rects[index],
                    image_width: image.display_width(),
                    image_height: image.display_height(),
                })
            });
        }
        result
    }

    pub(crate) fn mpr_panel_at_pos(&self, pos: egui::Pos2) -> Option<MprProjection> {
        let mpr = self.mpr.as_ref()?;
        if !mpr.layout.is_triptych() {
            return None;
        }
        let geometries = self.mpr_panel_geometries_for_input();
        MprProjection::ALL.into_iter().find(|projection| {
            geometries[projection.index()]
                .map(|geometry| geometry.area.contains(pos))
                .unwrap_or(false)
        })
    }

    pub(crate) fn mpr_activate_panel_at(&mut self, pos: egui::Pos2) -> Option<MprProjection> {
        let projection = self.mpr_panel_at_pos(pos)?;
        if self.mpr.as_ref().is_some_and(|mpr| {
            mpr.layout.is_triptych() && mpr.view.active_projection() != projection
        }) {
            self.mpr_activate_panel(projection);
        }
        let geometry = self.mpr_panel_geometries_for_input()[projection.index()];
        if self
            .mpr
            .as_ref()
            .is_some_and(|mpr| mpr.layout.is_triptych())
            && geometry.is_some()
        {
            self.view_geometry = geometry;
        }
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.pointer_panel = Some(projection);
        }
        Some(projection)
    }

    pub(crate) fn mpr_restore_gesture_panel(&mut self, projection: MprProjection) {
        let Some(mpr) = self.mpr.as_ref() else {
            return;
        };
        if !mpr.layout.is_triptych() || mpr.view.active_projection() == projection {
            return;
        }
        // Keep the gesture on its original panel: finish what was already
        // requested there, then switch focus without touching the drag state.
        self.flush_mpr_target();
        let Some(mpr) = self.mpr.as_ref() else {
            return;
        };
        let old = mpr.view.active_projection();
        let new_camera = mpr.cameras[projection.index()];
        let new_geometry = mpr.panel_geometries[projection.index()];
        let old_camera = self.camera();
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.cameras[old.index()] = old_camera;
            mpr.view.set_active_projection(projection);
        }
        self.set_camera(new_camera);
        if new_geometry.is_some() {
            self.view_geometry = new_geometry;
        }
    }

    pub(crate) fn mpr_clear_pointer_panel(&mut self) {
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.pointer_panel = None;
        }
    }

    pub(crate) fn set_mpr_panel_geometries(&mut self, geometries: [Option<ViewGeometry>; 3]) {
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.panel_geometries = geometries;
        }
    }

    pub(crate) fn prepare_mpr_triptych_overlays(&mut self) -> [ToolOverlay; 3] {
        let KddvApp {
            mpr,
            measurements,
            active_tool,
            ellipse_cache,
            viewer_settings,
            ..
        } = self;
        let mut result = [
            ToolOverlay::default(),
            ToolOverlay::default(),
            ToolOverlay::default(),
        ];
        let Some(mpr) = mpr.as_ref() else {
            return result;
        };
        let mut visible_keys = Vec::new();
        let mut required_all = Vec::new();
        for projection in MprProjection::ALL {
            let Some(pane) = mpr.pane_for(projection) else {
                continue;
            };
            let Some(key) = mpr.frame_key_for(projection) else {
                continue;
            };
            let fixed = measurements.get(key).to_vec();
            let active = active_tool
                .as_ref()
                .filter(|tool| tool.key == key)
                .map(|tool| (tool.kind, tool.draft));
            let (overlay, required) = build_tool_overlay(
                key,
                pane.frame.image(),
                &fixed,
                active,
                ellipse_cache,
                viewer_settings.density,
                viewer_settings.colors,
            );
            visible_keys.push(key);
            required_all.extend(required);
            result[projection.index()] = overlay;
        }
        ellipse_cache.retain(|cache_key, _| {
            visible_keys.contains(&cache_key.frame) && required_all.contains(cache_key)
        });
        result
    }

    pub(crate) fn cycle_mpr_projection(&mut self) {
        if self.mpr.is_none() {
            return;
        }
        // Finish a deferred point change for the old projection before Tab
        // switches which plane is shown; the new projection is prepared below.
        self.flush_mpr_target();
        let Some(mpr) = self.mpr.as_ref() else {
            return;
        };
        let old = mpr.view.active_projection();
        let mut new_camera = self.camera();
        let old_camera = new_camera;
        let mut new_geometry = None;
        if let Some(mpr) = self.mpr.as_mut() {
            mpr.cameras[old.index()] = old_camera;
            mpr.view.cycle_projection();
            let new = mpr.view.active_projection();
            new_camera = mpr.cameras[new.index()];
            new_geometry = mpr.panel_geometries[new.index()];
        }
        self.set_camera(new_camera);
        if new_geometry.is_some() {
            self.view_geometry = new_geometry;
        }
        self.reset_gestures();
        self.mpr_notice = None;
        self.flush_mpr_target();
    }

    /// Rotate around the active plane normal: positive direction is clockwise
    /// on the active image (L), negative is counter-clockwise (H), one degree
    /// per step. Rebuilds are deferred to the next frame flush.
    pub(crate) fn mpr_rotate(&mut self, direction: i32, steps: u32) -> bool {
        if direction == 0 || steps == 0 {
            return false;
        }
        let angle = f64::from(direction) * f64::from(steps);
        self.mpr_rotate_degrees(angle)
    }

    /// Rotate the active plane by a continuous pointer angle; zero and
    /// non-finite input is ignored.
    pub(crate) fn mpr_rotate_degrees(&mut self, angle_deg: f64) -> bool {
        if !angle_deg.is_finite() || angle_deg == 0.0 {
            return false;
        }
        let Some(mpr) = self.mpr.as_mut() else {
            return false;
        };
        mpr.view.rotate_active(angle_deg)
    }

    /// Reset the orientation to the exact series basis (snapping the common
    /// point along the active base normal as defined by N11j).
    pub(crate) fn mpr_reset_orientation(&mut self) -> bool {
        let Some(mpr) = self.mpr.as_mut() else {
            return false;
        };
        mpr.view.reset_orientation()
    }

    /// Return the active MPR view to the physical plane of a saved
    /// measurement. A thick-slab mode first returns to the ordinary slice,
    /// because measurements are hidden and refused on slab results.
    pub(crate) fn mpr_jump_to_measurement(&mut self, key: FrameKey) -> bool {
        let FrameKey::Mpr {
            generation,
            series,
            geometry,
        } = key
        else {
            return false;
        };
        let Some(mpr) = self.mpr.as_ref() else {
            return false;
        };
        if mpr.view.key.generation != generation || mpr.view.key.series != series {
            return false;
        }
        let exact = self.measurements.mpr_plane_frames(key);
        let slab_active = mpr.view.slab_mode().is_slab();
        let slab_changed = slab_active && self.set_mpr_slab_mode(MprSlabMode::Normal);
        self.flush_mpr_target();
        let Some(mpr) = self.mpr.as_mut() else {
            return false;
        };
        let old = mpr.view.active_projection();
        let old_camera = self.camera();
        mpr.cameras[old.index()] = old_camera;
        let view_changed = mpr.view.jump_to_plane_key(geometry, exact);
        if !view_changed && !slab_changed {
            return false;
        }
        let new = mpr.view.active_projection();
        let camera = mpr.cameras[new.index()];
        let panel_geometry = mpr.panel_geometries[new.index()];
        if mpr.layout.is_triptych() {
            mpr.pointer_panel = Some(new);
        }
        self.set_camera(camera);
        if let Some(panel_geometry) = panel_geometry {
            self.view_geometry = Some(panel_geometry);
        }
        self.reset_gestures();
        self.mpr_notice = None;
        self.flush_mpr_target();
        true
    }

    /// Leave MPR or pair MPR for a 2D measurement target without clearing
    /// the saved measurements. Returns false when the active view cannot
    /// restore a consistent 2D directory view.
    pub(crate) fn leave_mpr_or_pair_for_measurement(&mut self) -> bool {
        if self.pair_pending.is_some() || self.mpr_pending.is_some() {
            return false;
        }
        if self.pair.is_some() && !self.return_from_pair_to_grid() {
            return false;
        }
        if self.mpr.is_none() {
            return true;
        }
        if self.mpr.as_ref().and_then(|mpr| mpr.origin).is_some() {
            return self.return_from_mpr_to_grid();
        }
        self.flush_mpr_target();
        let restored = self.restore_2d_from_mpr();
        self.leave_mpr();
        self.reset_view_geometry();
        self.reset_gestures();
        if !restored {
            let now = self.animation_clock.elapsed();
            self.sync_directory_now(now, None);
        }
        true
    }

    pub(crate) fn mpr_move_plane(&mut self, column_delta: i32, row_delta: i32, steps: u32) -> bool {
        let Some(mpr) = self.mpr.as_mut() else {
            return false;
        };
        let steps_i = steps.min(i32::MAX as u32) as i32;
        let dc = column_delta.saturating_mul(steps_i);
        let dr = row_delta.saturating_mul(steps_i);
        if !mpr.view.move_in_plane_pixels(dc, dr) {
            return false;
        }
        true
    }

    pub(crate) fn mpr_scroll(&mut self, delta: i32, steps: u32) -> bool {
        let Some(mpr) = self.mpr.as_mut() else {
            return false;
        };
        let same_scroll = mpr.slab_pending.as_ref().is_some_and(|pending| {
            let previous = pending.ahead.as_ref().unwrap_or(&pending.view);
            mpr.layout == mpr.last_valid_layout
                && pending.layout == mpr.layout
                && !mpr.view.is_oblique()
                && previous.same_display_state(&mpr.view)
        });
        if !mpr.view.scroll_active(delta, steps) {
            return false;
        }
        if let Some(pending) = mpr.slab_pending.as_mut() {
            if same_scroll {
                // A short reversal may still leave the in-flight plane on
                // the way to the new target. Drop only the superseded goal.
                let axis = mpr.view.active_projection();
                let from = mpr.last_valid_view.plane_index(axis);
                let via = pending.view.plane_index(axis);
                let to = mpr.view.active_plane_index();
                pending.ahead = ((from < via && via < to) || (from > via && via > to))
                    .then(|| mpr.view.clone());
            } else if pending.ahead.is_some() {
                mpr.cancel_slab_pending();
            }
        }
        if self.active_tool.is_some() {
            self.reset_gestures();
        }
        true
    }

    pub(crate) fn mpr_jump_boundary(&mut self, last: bool) -> bool {
        let Some(mpr) = self.mpr.as_mut() else {
            return false;
        };
        if !mpr.view.jump_active_boundary(last) {
            return false;
        }
        if self.active_tool.is_some() {
            self.reset_gestures();
        }
        true
    }

    pub(crate) fn poll_mpr(&mut self, ctx: &egui::Context, now: Duration) {
        let max_side = ctx.input(|input| input.max_texture_side);
        self.sync_mpr_texture_limits(max_side);
        self.poll_mpr_slab();
        if self.poll_pending_slab_entry(ctx, now) {
            return;
        }
        let Some(outcome) = self
            .mpr_loader
            .as_ref()
            .and_then(|loader| loader.take_result())
        else {
            return;
        };
        let Some(mut pending) = self.mpr_pending.take() else {
            return;
        };
        if pending.key != outcome.key || pending.request_id != outcome.request_id {
            self.mpr_pending = Some(pending);
            return;
        }
        let origin = pending.origin;
        // A late result from a previous owner, layout, expansion or
        // generation must never take over the grid or lose its state.
        let context_ok = match &self.state {
            ViewState::Directory(directory) => {
                self.generation == outcome.key.generation
                    && directory.workspace.generation() == outcome.key.generation
                    && directory.workspace.active() == origin.place
                    && directory.workspace.layout() == origin.layout
                    && directory.workspace.expanded() == origin.expanded
                    && directory
                        .workspace
                        .place(origin.place)
                        .session()
                        .generation()
                        == outcome.key.generation
            }
            _ => false,
        };
        if !context_ok {
            if let Some(loader) = &self.mpr_loader {
                loader.clear_cache();
            }
            return;
        }
        let volume = match outcome.result {
            Ok(volume) => volume,
            Err(error) => {
                self.mpr_notice = Some(if pending.slab_entry.is_some() {
                    format!("Толстый слой из 2D недоступен: {}", error.message())
                } else {
                    format!("MPR недоступна: {}", error.message())
                });
                return;
            }
        };
        if let Some(entry) = pending.slab_entry.clone() {
            let target = match validate_slab_source_volume(&volume, &entry) {
                Ok(point) => point,
                Err(reason) => {
                    self.mpr_notice = Some(format!("Толстый слой из 2D недоступен: {reason}"));
                    if let Some(loader) = &self.mpr_loader {
                        loader.clear_cache();
                    }
                    return;
                }
            };
            let Some(mut view) = MprView::from_patient_target(
                volume,
                outcome.key,
                target,
                MprProjection::Axial,
                None,
            ) else {
                self.mpr_notice = Some(
                    "Толстый слой из 2D недоступен: точная ориентация исходного среза недоступна."
                        .to_string(),
                );
                if let Some(loader) = &self.mpr_loader {
                    loader.clear_cache();
                }
                return;
            };
            if !source_entry_plane_matches(&view, &entry) || !view.set_slab_mode(entry.mode) {
                self.mpr_notice = Some(
                    "Толстый слой из 2D недоступен: точная геометрия исходного среза недоступна."
                        .to_string(),
                );
                if let Some(loader) = &self.mpr_loader {
                    loader.clear_cache();
                }
                return;
            }
            if let Err(error) = view.set_slab_thickness_mm(entry.thickness_mm) {
                self.mpr_notice = Some(format!(
                    "Толстый слой из 2D недоступен: {}",
                    error.message()
                ));
                if let Some(loader) = &self.mpr_loader {
                    loader.clear_cache();
                }
                return;
            }
            let mut mpr = MprUi::from_view(view, MprLayout::Single, outcome.budget_bytes);
            mpr.slab_ctx = Some(ctx.clone());
            let active = mpr.active_projection();
            let image_width = entry.columns as f64 * entry.column_spacing_mm;
            let image_height = entry.rows as f64 * entry.row_spacing_mm;
            mpr.cameras[active.index()] = if entry.single_window {
                entry.camera
            } else {
                Camera::physical(
                    entry.camera.center(),
                    entry.points_per_mm,
                    image_width,
                    image_height,
                )
                .unwrap_or_else(|| Camera::fit(image_width, image_height))
            };
            mpr.source_entry_camera = Some(entry.camera);
            mpr.set_texture_limit(max_side);
            mpr.origin = Some(origin);
            let (slot, values) = match &self.state {
                ViewState::Directory(directory) => {
                    let place = directory.workspace.place(origin.place);
                    let choice = place.window_choice();
                    (choice.preset(), choice.values(&self.window_levels))
                }
                _ => (self.window_slot(), self.current_window_values()),
            };
            if let Err(failure) = mpr.sync_frames(slot, values) {
                self.mpr_notice = Some(format!(
                    "Толстый слой из 2D недоступен: {}",
                    failure.message
                ));
                if let Some(loader) = &self.mpr_loader {
                    loader.clear_cache();
                }
                return;
            }
            pending.slab_entry = None;
            self.mpr_pending = Some(pending);
            self.mpr_prepared_ui = Some(Box::new(mpr));
            ctx.request_repaint_after(Duration::from_millis(16));
            return;
        }
        let owner = origin.place;
        let prepared = match &self.state {
            ViewState::Directory(directory) => {
                let session = directory.workspace.place(owner).session();
                let shown = session.shown().cloned();
                let frame = directory.view(owner).map(|view| view.frame.image());
                match (shown, frame) {
                    (Some(shown), Some(image)) if shown.position.series == outcome.key.series => {
                        let geometry = self.active_view_geometry();
                        let center = geometry
                            .and_then(|geometry| {
                                self.visible_image_center_pixel(image.pixel_spacing(), geometry)
                            })
                            .unwrap_or([
                                image.columns() as f64 * 0.5 - 0.5,
                                image.rows() as f64 * 0.5 - 0.5,
                            ]);
                        Some((shown.position.slice, center))
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        let Some((source_slice, center)) = prepared else {
            if let Some(loader) = &self.mpr_loader {
                loader.clear_cache();
            }
            return;
        };
        let mut mpr = MprUi::new(
            volume,
            outcome.key,
            source_slice,
            center,
            pending.initial_projection,
            pending.initial_layout,
            outcome.budget_bytes,
        );
        mpr.slab_ctx = Some(ctx.clone());
        let (slot, values) = match &self.state {
            ViewState::Directory(directory) => {
                let place = directory.workspace.place(owner);
                let choice = place.window_choice();
                (choice.preset(), choice.values(&self.window_levels))
            }
            _ => (self.window_slot(), self.current_window_values()),
        };
        mpr.set_texture_limit(max_side);
        mpr.origin = Some(origin);
        if let Err(failure) = mpr.sync_frames(slot, values) {
            self.mpr_notice = Some(failure.message);
            if let Some(loader) = &self.mpr_loader {
                loader.clear_cache();
            }
            return;
        }
        let camera = mpr.cameras[mpr.active_projection().index()];
        self.set_camera(camera);
        let broke_link = match &mut self.state {
            ViewState::Directory(directory) => directory.workspace.disconnect_sync(),
            _ => false,
        };
        self.mpr = Some(mpr);
        self.gestures.set_mpr_plane_mode(true);
        self.reset_gestures();
        self.mpr_notice = None;
        if broke_link {
            self.sync_route.reset();
            self.sync_alt_held = false;
            self.sync_alt_active = false;
            self.sync_directory_now(now, None);
        }
        self.flush_mpr_target();
        ctx.request_repaint();
    }

    pub(crate) fn cancel_mpr_preparation(&mut self) -> bool {
        if self.pair_pending.is_some() {
            self.cancel_pair_preparation();
            return true;
        }
        if self.mpr_pending.is_none() {
            return false;
        }
        if let Some(loader) = &self.mpr_loader {
            loader.cancel();
            loader.clear_cache();
        }
        self.mpr_pending = None;
        self.mpr_prepared_ui = None;
        self.mpr_notice = None;
        true
    }
}
