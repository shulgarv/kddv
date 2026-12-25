//! Frame orchestration: poll workers, route input and draw the active view.

use super::*;

impl KddvApp {
    fn repeat_blocked(&self) -> bool {
        self.settings_modal.is_some() || self.help_modal.is_some() || self.windows_modal.is_some()
    }

    // Polling a ready slab starts the deferred target immediately. Fold a due
    // slice repeat into that target first. Some(None) means the hold ended.
    pub(super) fn poll_mpr_with_repeat(
        &mut self,
        ctx: &egui::Context,
        now: Duration,
    ) -> Option<Option<Duration>> {
        let fold = self.gestures.is_slice_active()
            && !self.repeat_blocked()
            && self.mpr.as_ref().is_some_and(MprUi::has_deferred_slab_step);
        let repeat = fold.then(|| self.auto_scroll_step(now));
        self.poll_mpr(ctx, now);
        repeat
    }
}

impl eframe::App for KddvApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let max_side = ctx.input(|input| input.max_texture_side);
        self.sync_mpr_texture_limits(max_side);
        let now = self.animation_clock.elapsed();
        self.discard_stale_sync_setup();
        let events = ctx.input(|input| input.events.clone());
        let early = self.process_early_input(&events, now, &ctx);
        if early.close_window {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        // Explicit input and any new request are processed before applying
        // worker responses, so stale results can never overwrite newer
        // targets. 2D repeat still waits for the decoder.
        self.update_picker_listing(&ctx, now);
        self.poll_open(&ctx);
        self.poll_decode(&ctx, now);
        let folded_repeat = self.poll_mpr_with_repeat(&ctx, now);
        self.poll_pair_mpr(&ctx, now);
        self.warm_mpr_if_idle(&ctx, now, !events.is_empty());
        if self.series_list_modal.is_some() {
            self.poll_thumbnails(&ctx);
        }
        self.flush_mpr_target();
        self.flush_pair_target();
        let scroll_repaint = if let Some(delay) = folded_repeat {
            delay
        } else if self.repeat_blocked() {
            None
        } else {
            self.auto_scroll_step(now)
        };

        if self.mpr.is_some() {
            // Repeat steps may have changed the target after early input;
            // prepare the final plane once and load only its texture.
            self.flush_mpr_target();
            self.ensure_mpr_textures(&ctx);
        }
        if self.pair.is_some() {
            self.flush_pair_target();
            self.ensure_pair_textures(&ctx);
        }
        let pair_correction_active = self.pair_correction_active();
        let mpr_triptych = self
            .mpr
            .as_ref()
            .is_some_and(|mpr| mpr.layout.is_triptych());
        let mpr_common_info = self.mpr_common_info_prefix();
        let mpr_overlays = if mpr_triptych {
            Some(self.prepare_mpr_triptych_overlays())
        } else {
            None
        };
        let pair_overlays_pane = if self.pair.is_some() && !pair_correction_active {
            Some(self.prepare_pair_pane_overlays())
        } else {
            None
        };
        let pair_overlays_correction = if pair_correction_active {
            Some(self.prepare_pair_correction_overlays())
        } else {
            None
        };
        let window_display = self.current_window_display();
        let directory_overlays = if self.mpr.is_none()
            && self.pair.is_none()
            && matches!(self.state, ViewState::Directory(_))
        {
            Some(self.prepare_directory_overlays())
        } else {
            None
        };
        let single_overlay = if directory_overlays.is_none() && !mpr_triptych && self.pair.is_none()
        {
            self.prepare_tool_overlay()
        } else {
            ToolOverlay::default()
        };
        let anchor_setup_overlay = self.sync_setup.as_ref().map(|setup| AnchorSetupOverlay {
            place: setup.current_place(),
            step: setup.current_index(),
            total: setup.places().len(),
            error: setup.error().map(|error| error.message()),
        });
        let info_prefix = if self.mpr.is_some() {
            self.mpr_info_prefix(false)
        } else {
            self.current_info_prefix()
        };
        let mpr_progress_label = self
            .mpr_progress_label()
            .or_else(|| self.pair_progress_label());
        let mpr_notice = self.pair_notice.clone().or_else(|| self.mpr_notice.clone());
        let camera = self.camera();
        let mpr_ref = self.mpr.as_ref();
        let pair_ref = self.pair.as_ref();
        let mut loader = active_loader(&self.state, &mut self.loader_visual);
        let mut loader_animating = false;
        let mut draw_pending = |ui: &mut egui::Ui, actions: &mut Vec<UiAction>| {
            if let Some(visual) = &mut loader {
                let progress = self
                    .open_pool
                    .as_ref()
                    .map_or_else(OpenProgressSnapshot::default, OpenPool::progress);
                let now = self.animation_clock.elapsed().as_secs_f64();
                loader_animating = draw_loading_screen(ui, progress, visual, now, actions);
            } else {
                // Navigating away from a failed slice, not opening a study.
                change_study_button(ui, actions);
            }
        };

        let mut ui_actions: Vec<UiAction> = Vec::new();
        let rendered_picker = matches!(self.state, ViewState::Picker);
        let scroll_to_selection = self.scroll_to_selection;
        let show_zoom_frame = self.gestures.z_held();
        let mut drawn_geometry: Option<ViewGeometry> = None;
        let mut place_geometries: [Option<ViewGeometry>; 4] = [None; 4];
        let mut drawn_layout: Option<Layout> = None;
        let mut drawn_expanded = false;
        let mut place_rects: Option<PlaceRects> = None;
        let mut place_pointer_map = PointerMap::default();
        let mut mpr_panel_geometries_out: [Option<ViewGeometry>; 3] = [None, None, None];
        let mut pair_panel_geometries_out: Option<[Option<ViewGeometry>; 2]> = None;
        let mut pair_correction_geometries_out: Option<[Option<ViewGeometry>; 3]> = None;
        let mut showed_image = false;
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(BACKGROUND))
            .show(ui, |ui| match &self.state {
                ViewState::Picker => {
                    let notice = if now < self.workdir_notice_until {
                        ctx.request_repaint_after(self.workdir_notice_until - now);
                        self.workdir.notice()
                    } else {
                        None
                    };
                    draw_picker(
                        ui,
                        &self.picker,
                        notice,
                        scroll_to_selection,
                        &mut ui_actions,
                    );
                }
                ViewState::Synthetic(view) | ViewState::Image(view) => {
                    if self.show_info {
                        draw_info_frame(
                            ui,
                            &view.frame,
                            info_prefix.as_deref(),
                            &window_display,
                            None,
                        );
                    }
                    let drawn = draw_image(ui, view, &camera, show_zoom_frame, &single_overlay);
                    showed_image = drawn.showed;
                    drawn_geometry = drawn.geometry;
                    if let Some(notice) = &mpr_notice {
                        if let Some(geometry) = drawn.geometry {
                            ui.painter().text(
                                geometry.area.min + egui::vec2(8.0, 8.0),
                                egui::Align2::LEFT_TOP,
                                notice,
                                egui::FontId::proportional(12.0),
                                SETTINGS_ERROR_COLOR,
                            );
                        }
                    }
                }
                ViewState::Directory(directory) => {
                    drawn_layout = Some(directory.workspace.layout());
                    drawn_expanded = directory.workspace.expanded();
                    if let Some(notice) =
                        source_failure_notice(directory.sources_failed, directory.sources_total)
                    {
                        ui.label(egui::RichText::new(notice).color(SETTINGS_ERROR_COLOR));
                    }
                    if let Some(pair) = pair_ref {
                        let outcome = draw_pair_mode(
                            ui,
                            pair,
                            pair_overlays_pane.as_ref(),
                            pair_overlays_correction.as_ref(),
                            show_zoom_frame,
                            mpr_notice.as_deref(),
                            &mut place_pointer_map,
                        );
                        pair_panel_geometries_out = outcome.panel_geometries;
                        pair_correction_geometries_out = outcome.correction_geometries;
                        showed_image = outcome.showed;
                        drawn_geometry = outcome.active_geometry;
                    } else if let Some(mpr) = mpr_ref {
                        let slab = mpr.shown_slab_spec();
                        if self.show_info || slab.is_some() {
                            ui.horizontal_wrapped(|ui| {
                                if let Some(spec) = slab {
                                    draw_slab_header(ui, spec, &mut place_pointer_map);
                                }
                                if self.show_info {
                                    let prefix = if mpr.layout.is_triptych() {
                                        &mpr_common_info
                                    } else {
                                        &info_prefix
                                    };
                                    if let Some(prefix) = prefix {
                                        draw_series_prefix(ui, prefix, &mut ui_actions);
                                    }
                                    ui.label(format!("W/C {window_display}"));
                                    if !mpr.layout.is_triptych() {
                                        if let Some(pane) = mpr.active_pane() {
                                            let image = pane.frame.image();
                                            ui.label(format!(
                                                "{}×{}",
                                                image.columns(),
                                                image.rows()
                                            ));
                                        }
                                    }
                                }
                            });
                            ui.add_space(6.0);
                        }
                        if mpr.layout.is_triptych() {
                            let overlay_column = mpr_overlays.as_ref().expect("triptych overlays");
                            let (showed, geometries, active_geometry) =
                                draw_mpr_triptych(ui, mpr, overlay_column, show_zoom_frame);
                            mpr_panel_geometries_out = geometries;
                            showed_image = showed;
                            drawn_geometry = active_geometry;
                        } else if mpr.active_pane().is_some() {
                            let drawn =
                                draw_mpr_pane(ui, mpr, &camera, show_zoom_frame, &single_overlay);
                            showed_image = drawn.showed;
                            drawn_geometry = drawn.geometry;
                        }
                    } else {
                        let layout = directory.workspace.layout();
                        let grid_mode = layout != Layout::Single || directory.workspace.expanded();
                        let has_shown = directory.active_view().is_some()
                            && directory.session().shown().is_some();
                        let out_of_coverage = directory.session().is_out_of_coverage();
                        if grid_mode || has_shown || out_of_coverage {
                            let mut options = PlaceDrawOptions {
                                show_info: self.show_info,
                                compact_labels: grid_mode,
                                show_zoom_frame,
                                overlay: &single_overlay,
                                anchor_setup: anchor_setup_overlay,
                                overlays: directory_overlays.as_ref(),
                                info_prefix: info_prefix.as_deref(),
                                window_display: &window_display,
                                actions: Some(&mut ui_actions),
                            };
                            let outcome = draw_directory_places(ui, directory, &mut options);
                            showed_image = outcome.showed;
                            drawn_geometry = outcome.active_geometry;
                            place_geometries = outcome.geometries;
                            place_rects = outcome.rects;
                            place_pointer_map = outcome.pointer_map;
                        } else if let Some(message) = directory.session().error_message() {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(egui::RichText::new("Ошибка").strong());
                                ui.label(message);
                                ui.label(format!("Пропущено: {}", directory.skipped));
                                change_study_button(ui, &mut ui_actions);
                            });
                        } else {
                            draw_pending(ui, &mut ui_actions);
                        }
                        if let Some(label) = &mpr_progress_label {
                            if let Some(geometry) = drawn_geometry {
                                let painter = ui
                                    .painter()
                                    .with_clip_rect(geometry.area.intersect(ui.clip_rect()));
                                painter.text(
                                    geometry.area.min + egui::vec2(8.0, 8.0),
                                    egui::Align2::LEFT_TOP,
                                    label,
                                    egui::FontId::proportional(12.0),
                                    LOADER_PRIMARY,
                                );
                            }
                        }
                        if let Some(notice) = &mpr_notice {
                            if let Some(geometry) = drawn_geometry {
                                let painter = ui
                                    .painter()
                                    .with_clip_rect(geometry.area.intersect(ui.clip_rect()));
                                painter.text(
                                    geometry.area.min + egui::vec2(8.0, 26.0),
                                    egui::Align2::LEFT_TOP,
                                    notice,
                                    egui::FontId::proportional(12.0),
                                    SETTINGS_ERROR_COLOR,
                                );
                            }
                        }
                    }
                }
                ViewState::Loading => draw_pending(ui, &mut ui_actions),
                ViewState::Error {
                    message,
                    skipped,
                    sources_total,
                    sources_failed,
                } => {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new("Ошибка").strong());
                        ui.label(*message);
                        if let Some(skipped) = skipped {
                            ui.label(format!("Пропущено: {skipped}"));
                        }
                        if let Some(notice) = source_failure_notice(*sources_failed, *sources_total)
                        {
                            ui.label(egui::RichText::new(notice).color(SETTINGS_ERROR_COLOR));
                        }
                        change_study_button(ui, &mut ui_actions);
                    });
                }
            });

        self.view_geometry = drawn_geometry;
        if matches!(self.state, ViewState::Directory(_)) {
            self.view_geometries = place_geometries;
            self.view_geometry_layout = drawn_layout;
            self.view_geometry_expanded = drawn_expanded;
            self.view_place_rects = place_rects;
            self.pointer_map = place_pointer_map;
        } else {
            self.view_geometries = [None; 4];
            self.view_geometry_layout = None;
            self.view_geometry_expanded = false;
            self.view_place_rects = None;
            self.pointer_map.clear();
        }
        if mpr_triptych {
            self.set_mpr_panel_geometries(mpr_panel_geometries_out);
        }
        if self.mpr.is_some() {
            if let Some(mpr) = self.mpr.as_mut() {
                let active = mpr.active_projection();
                mpr.panel_geometries[active.index()] = drawn_geometry;
            }
        }
        if let Some(geometries) = pair_panel_geometries_out {
            if let Some(pair) = self.pair.as_mut() {
                pair.ui.panel_geometries = geometries;
            }
        }
        if let Some(geometries) = pair_correction_geometries_out {
            if let Some(pair) = self.pair.as_mut() {
                if let Some(correction) = pair.correction.as_mut() {
                    correction.ui.panel_geometries = geometries;
                }
            }
        }
        if self.pair.is_some() {
            self.sync_pair_active_camera();
        }
        let panel_action = if self.measurements_panel
            && matches!(
                self.state,
                ViewState::Synthetic(_) | ViewState::Image(_) | ViewState::Directory(_)
            ) {
            let scroll_to_selected = std::mem::take(&mut self.measurement_panel_scroll);
            let rows = self.measurement_panel_rows();
            let output = draw_measurement_panel(&ctx, &rows, scroll_to_selected);
            self.measurements_panel_rect = output.rect;
            Some(output.action)
        } else {
            self.measurements_panel_rect = None;
            self.measurement_panel_scroll = false;
            None
        };
        if let Some(action) = panel_action {
            if !early.blocking {
                if let Some(nav) = action.select {
                    self.select_measurement_entry(nav);
                }
                if let Some(nav) = action.open {
                    if self.open_measurement(nav, now)
                        && matches!(self.state, ViewState::Directory(_))
                        && self.pair.is_none()
                        && self.pair_pending.is_none()
                    {
                        self.sync_directory_targets(now, None, false);
                    }
                }
            }
        }
        if rendered_picker {
            self.scroll_to_selection = false;
        }
        if !early.blocking {
            for action in ui_actions {
                self.apply_ui_action(action, &ctx);
            }
        }
        let series_list_action = self.draw_series_list(&ctx);
        self.apply_series_list_action(series_list_action, now);
        self.draw_and_apply_layout_chooser(&ctx, now);
        self.draw_and_apply_mpr_slab_dialog(&ctx);
        self.draw_and_apply_pair_slab_dialog(&ctx);
        self.draw_and_apply_slab_entry_dialog(&ctx);
        self.draw_and_apply_sync_menu(&ctx, now);
        if let (Some(place), Some(geometry)) =
            (self.sync_route.correction_latched(), drawn_geometry)
        {
            if self.mpr.is_none() {
                let painter = ctx.layer_painter(egui::LayerId::new(
                    egui::Order::Middle,
                    egui::Id::unique("kddv-sync-correction-banner"),
                ));
                let text = format!(
                    "Поправка места {}: J/K, колесо или ЛКМ — глубина; Q+H/J/K/L или средняя кнопка — сдвиг; Esc — готово",
                    place.number()
                );
                let galley = painter.layout(
                    text,
                    egui::FontId::proportional(12.0),
                    egui::Color32::from_gray(235),
                    (geometry.area.width() - 16.0).max(1.0),
                );
                let origin = geometry.area.min + egui::vec2(8.0, 8.0);
                let bg = egui::Rect::from_min_size(origin, galley.size() + egui::vec2(8.0, 8.0));
                painter.rect_filled(bg, 3.0, egui::Color32::from_black_alpha(180));
                painter.galley(
                    origin + egui::vec2(4.0, 4.0),
                    galley,
                    egui::Color32::from_gray(235),
                );
            }
        }
        if slab_stats::Probe::requested() {
            slab_stats::Probe::draw(ui, self.mpr.as_ref());
        }
        let mut apply_after_draw = early.apply_settings;
        if let Some(dialog) = self.settings_modal.as_mut() {
            match draw_scroll_settings_modal(&ctx, dialog) {
                SettingsModalAction::None => {}
                SettingsModalAction::Cancel => {
                    self.settings_modal = None;
                    apply_after_draw = false;
                }
                SettingsModalAction::Apply => apply_after_draw = true,
            }
        }
        if apply_after_draw && self.settings_modal.is_some() {
            let _ = self.try_apply_scroll_settings(now);
            // Repaint even after success so visible ellipse labels pick up
            // the newly applied metric set without changing their geometry.
            ctx.request_repaint();
        }
        let mut apply_windows_after_draw = early.apply_windows;
        if let Some(dialog) = self.windows_modal.as_mut() {
            match draw_windows_modal(&ctx, dialog) {
                WindowsModalAction::None => {}
                WindowsModalAction::Cancel => {
                    self.windows_modal = None;
                    release_windows_focus(&ctx);
                    apply_windows_after_draw = false;
                }
                WindowsModalAction::Apply => apply_windows_after_draw = true,
            }
        }
        if apply_windows_after_draw && self.windows_modal.is_some() {
            if self.try_apply_windows() {
                release_windows_focus(&ctx);
            } else {
                ctx.request_repaint();
            }
        }
        if let Some(dialog) = self.help_modal.as_mut() {
            match draw_help_modal(&ctx, dialog) {
                HelpModalAction::None => {}
                HelpModalAction::Close => self.close_help(&ctx),
            }
        }
        let focused = cursor_focus(&ctx);
        let pointer_down = ctx.input(|input| input.pointer.any_down());
        self.update_cursor_idle(&ctx, now, &events, focused, pointer_down);
        if loader_animating && self.loader_visual.is_some() {
            ctx.request_repaint_after(LOADER_REPAINT);
        }
        if self.mpr.as_ref().is_some_and(MprUi::slab_pending) {
            ctx.request_repaint_after(LOADER_REPAINT);
        }
        if self.gestures.is_active() {
            if let Some(delay) = scroll_repaint {
                ctx.request_repaint_after(delay);
            }
        }
        self.flush_scroll_trace();

        if showed_image && !self.first_frame_logged {
            if let Some(start) = self.trace_start {
                eprintln!(
                    "event=first_ui_frame elapsed_us={}",
                    start.elapsed().as_micros()
                );
            }
            self.first_frame_logged = true;
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        BACKGROUND.to_normalized_gamma_f32()
    }
}
