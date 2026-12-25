use super::*;
use kddv_native::mpr_view::{
    adjusted_slab_thickness, stepped_slab_thickness_preset, MprSlabMode, DEFAULT_SLAB_THICKNESS_MM,
};

pub(super) fn apply_slab_dialog_keys(events: &[egui::Event], dialog: &mut MprSlabDialog) -> bool {
    let mut changed = false;
    let current_thickness =
        |dialog: &MprSlabDialog| dialog.thickness_mm().unwrap_or(DEFAULT_SLAB_THICKNESS_MM);
    for event in events {
        let egui::Event::Key {
            key,
            physical_key,
            pressed,
            repeat,
            modifiers,
        } = event
        else {
            continue;
        };
        if !*pressed || *repeat || modifiers.ctrl || modifiers.alt || modifiers.mac_cmd {
            continue;
        }
        let effective = physical_key.unwrap_or(*key);
        match effective {
            egui::Key::Num1 => {
                dialog.mode = MprSlabMode::Normal;
                dialog.error = None;
                changed = true;
            }
            egui::Key::Num2 => {
                dialog.mode = MprSlabMode::Average;
                dialog.error = None;
                changed = true;
            }
            egui::Key::Num3 => {
                dialog.mode = MprSlabMode::Mip;
                dialog.error = None;
                changed = true;
            }
            egui::Key::Comma => {
                let current = current_thickness(dialog);
                dialog.set_thickness(stepped_slab_thickness_preset(current, -1));
                changed = true;
            }
            egui::Key::Period => {
                let current = current_thickness(dialog);
                dialog.set_thickness(stepped_slab_thickness_preset(current, 1));
                changed = true;
            }
            egui::Key::Minus => {
                let current = current_thickness(dialog);
                dialog.set_thickness(adjusted_slab_thickness(current, -1, 1));
                changed = true;
            }
            egui::Key::Plus | egui::Key::Equals => {
                let current = current_thickness(dialog);
                dialog.set_thickness(adjusted_slab_thickness(current, 1, 1));
                changed = true;
            }
            _ => {}
        }
    }
    changed
}

impl KddvApp {
    pub(super) fn handle_mpr_slab_dialog_early_input(
        &mut self,
        events: &[egui::Event],
        f5: bool,
        escape: bool,
        enter: bool,
        ctx: &egui::Context,
    ) -> Option<EarlyInput> {
        if self
            .mpr
            .as_ref()
            .and_then(|mpr| mpr.slab_dialog.as_ref())
            .is_none()
        {
            return None;
        }
        if f5 {
            self.cancel_mpr_slab_dialog(ctx);
            return None;
        }
        let blocking = EarlyInput {
            blocking: true,
            close_window: false,
            apply_settings: false,
            apply_windows: false,
        };
        if escape {
            self.cancel_mpr_slab_dialog(ctx);
            return Some(blocking);
        }
        let text_focused = ctx.memory(|memory| memory.focused().is_some());
        if !text_focused {
            if let Some(dialog) = self.mpr.as_mut().and_then(|mpr| mpr.slab_dialog.as_mut()) {
                apply_slab_dialog_keys(events, dialog);
            }
        }
        if enter {
            let _ = self.commit_mpr_slab_dialog();
            return Some(blocking);
        }
        Some(blocking)
    }

    /// Slab selector opened directly from 2D: blocking modal keys, Esc closes
    /// without loading and Enter starts the existing volume pipeline.
    pub(super) fn handle_slab_entry_dialog_early_input(
        &mut self,
        events: &[egui::Event],
        f5: bool,
        escape: bool,
        enter: bool,
        ctx: &egui::Context,
    ) -> Option<EarlyInput> {
        self.slab_entry_dialog.as_ref()?;
        if f5 {
            self.cancel_slab_entry_dialog(ctx);
            return None;
        }
        let blocking = EarlyInput {
            blocking: true,
            close_window: false,
            apply_settings: false,
            apply_windows: false,
        };
        if escape {
            self.cancel_slab_entry_dialog(ctx);
            return Some(blocking);
        }
        let text_focused = ctx.memory(|memory| memory.focused().is_some());
        if !text_focused {
            if let Some(dialog) = self.slab_entry_dialog.as_mut() {
                apply_slab_dialog_keys(events, dialog);
            }
        }
        if enter {
            let _ = self.commit_slab_entry_dialog();
            return Some(blocking);
        }
        Some(blocking)
    }

    pub(super) fn handle_mpr_slab_early_shortcuts(&mut self, events: &[egui::Event]) -> bool {
        if self.pair.is_some() {
            if self
                .pair
                .as_ref()
                .is_some_and(|pair| pair.slab_dialog.is_some() || pair.correction_active())
            {
                return false;
            }
            if plain_key_pressed_once(events, egui::Key::Comma) {
                let _ = self.step_pair_slab_thickness_preset(-1);
                return true;
            }
            if plain_key_pressed_once(events, egui::Key::Period) {
                let _ = self.step_pair_slab_thickness_preset(1);
                return true;
            }
            return false;
        }
        if self.mpr.is_none()
            || self.pair_pending.is_some()
            || self
                .mpr
                .as_ref()
                .is_some_and(|mpr| mpr.slab_dialog.is_some())
        {
            return false;
        }
        if plain_key_pressed_once(events, egui::Key::Comma) {
            let _ = self.step_mpr_slab_thickness_preset(-1);
            return true;
        }
        if plain_key_pressed_once(events, egui::Key::Period) {
            let _ = self.step_mpr_slab_thickness_preset(1);
            return true;
        }
        false
    }

    /// Handle keys that must be decided before egui draws: F1 and F12 own the
    /// modal frames (including their opening and closing frames), so no input
    /// leaks to the picker or viewer underneath. F12 opens the settings modal,
    /// F1 opens help; they never stack and Esc closes only the open modal.
    pub(super) fn process_early_input(
        &mut self,
        events: &[egui::Event],
        now: Duration,
        ctx: &egui::Context,
    ) -> EarlyInput {
        let max_side = ctx.input(|input| input.max_texture_side);
        self.sync_mpr_texture_limits(max_side);
        // Keep the way back to a decorated window available even in a dialog.
        if unmodified_key_pressed_once(events, egui::Key::F11) {
            let fullscreen =
                ctx.input(|input| input.viewport().fullscreen.unwrap_or(cfg!(windows)));
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fullscreen));
        }
        let f1 = key_pressed_once(events, egui::Key::F1);
        let f12 = key_pressed_once(events, egui::Key::F12);
        let f2 = key_pressed_once(events, egui::Key::F2);
        let f5 = key_pressed_once(events, egui::Key::F5);
        let escape = key_pressed_once(events, egui::Key::Escape);
        let enter = key_pressed_once(events, egui::Key::Enter);
        if f1 || f2 || f5 || f12 || escape {
            self.slab_hold = None;
        }
        if let Some(pos) = ctx.input(|input| input.pointer.hover_pos()) {
            self.last_pointer_pos = Some([f64::from(pos.x), f64::from(pos.y)]);
        }
        self.discard_stale_sync_setup();
        if self.sync_setup.is_some() {
            return self.handle_sync_anchor_setup_input(events, f5, escape, enter, now, ctx);
        }

        if self.series_list_modal.is_some() {
            if f5 {
                self.return_to_picker(ctx);
                return EarlyInput {
                    blocking: true,
                    close_window: false,
                    apply_settings: false,
                    apply_windows: false,
                };
            }
            if escape {
                self.series_list_modal = None;
                self.cancel_thumbnail_work();
                return EarlyInput {
                    blocking: true,
                    close_window: false,
                    apply_settings: false,
                    apply_windows: false,
                };
            }
            for input in series_list_inputs_from_events(events) {
                if self.series_list_modal.is_none() {
                    break;
                }
                match input {
                    SeriesListInput::Move(delta) => {
                        if let Some(dialog) = self.series_list_modal.as_mut() {
                            dialog.move_focus(delta);
                        }
                    }
                    SeriesListInput::Commit => {
                        let key = self
                            .series_list_modal
                            .as_ref()
                            .and_then(SeriesListDialog::focused_key);
                        if let Some(key) = key {
                            self.commit_series_list(&key, now);
                        }
                    }
                }
            }
            return EarlyInput {
                blocking: true,
                close_window: false,
                apply_settings: false,
                apply_windows: false,
            };
        }

        if self.help_modal.is_some() {
            if escape || f1 {
                self.close_help(ctx);
            }
            return EarlyInput {
                blocking: true,
                close_window: false,
                apply_settings: false,
                apply_windows: false,
            };
        }

        if self.settings_modal.is_some() {
            if escape || f12 {
                self.settings_modal = None;
                return EarlyInput {
                    blocking: true,
                    close_window: false,
                    apply_settings: false,
                    apply_windows: false,
                };
            }
            // Enter is applied after the modal has been drawn, so digits or
            // edits arriving in the same UI frame are already in the draft.
            return EarlyInput {
                blocking: true,
                close_window: false,
                apply_settings: enter,
                apply_windows: false,
            };
        }

        if self.windows_modal.is_some() {
            if escape || f2 {
                self.close_windows_dialog(ctx);
                return EarlyInput {
                    blocking: true,
                    close_window: false,
                    apply_settings: false,
                    apply_windows: false,
                };
            }
            // Apply after drawing so the last edit in this frame is included.
            return EarlyInput {
                blocking: true,
                close_window: false,
                apply_settings: false,
                apply_windows: enter,
            };
        }

        if f1 && self.can_open_help() {
            self.open_help(now);
            return EarlyInput {
                blocking: true,
                close_window: false,
                apply_settings: false,
                apply_windows: false,
            };
        }

        if f12 && self.can_open_scroll_settings() {
            self.open_scroll_settings(now);
            return EarlyInput {
                blocking: true,
                close_window: false,
                apply_settings: false,
                apply_windows: false,
            };
        }

        if f2 && self.can_open_windows() {
            self.open_windows_dialog(now);
            return EarlyInput {
                blocking: true,
                close_window: false,
                apply_settings: false,
                apply_windows: false,
            };
        }

        if let Some(early) = self.handle_mpr_slab_dialog_early_input(events, f5, escape, enter, ctx)
        {
            return early;
        }
        if let Some(early) =
            self.handle_pair_slab_dialog_early_input(events, f5, escape, enter, ctx)
        {
            return early;
        }
        if let Some(early) =
            self.handle_slab_entry_dialog_early_input(events, f5, escape, enter, ctx)
        {
            return early;
        }
        if let Some(early) = self.handle_layout_chooser_early_input(events, f5, escape, now, ctx) {
            return early;
        }
        if let Some(early) = self.handle_sync_menu_early_input(events, f5, escape, enter, now, ctx)
        {
            return early;
        }
        if !f5
            && !escape
            && (self.handle_layer_hold(events, now, ctx)
                || self.handle_mpr_slab_early_shortcuts(events))
        {
            return EarlyInput {
                blocking: true,
                close_window: false,
                apply_settings: false,
                apply_windows: false,
            };
        }
        if escape && self.sync_route.correction_latched().is_some() {
            self.sync_route.clear_correction();
            self.interrupt_holds_and_anchors(now);
            return EarlyInput {
                blocking: true,
                close_window: false,
                apply_settings: false,
                apply_windows: false,
            };
        }

        if escape {
            if self.cancel_mpr_preparation() {
                return EarlyInput {
                    blocking: true,
                    close_window: false,
                    apply_settings: false,
                    apply_windows: false,
                };
            }
            if self.active_tool.is_some() {
                // First Esc cancels the temporary measurement and never also
                // closes the application.
                self.reset_gestures();
                return EarlyInput {
                    blocking: true,
                    close_window: false,
                    apply_settings: false,
                    apply_windows: false,
                };
            }
            if self.measurements_panel
                && matches!(
                    self.state,
                    ViewState::Synthetic(_) | ViewState::Image(_) | ViewState::Directory(_)
                )
            {
                self.close_measurements_panel();
                return EarlyInput {
                    blocking: true,
                    close_window: false,
                    apply_settings: false,
                    apply_windows: false,
                };
            }
            return EarlyInput {
                blocking: true,
                close_window: false,
                apply_settings: false,
                apply_windows: false,
            };
        }

        let initial_picker = matches!(self.state, ViewState::Picker);
        if initial_picker {
            let inputs = picker_inputs_from_events(events);
            for input in inputs {
                if !matches!(self.state, ViewState::Picker) {
                    break;
                }
                self.apply_picker_input(input);
            }
        } else {
            if f5 {
                self.return_to_picker(ctx);
            } else {
                if unmodified_key_pressed_once(events, egui::Key::S) && self.can_open_series_list()
                {
                    self.open_series_list(now);
                    return EarlyInput {
                        blocking: true,
                        close_window: false,
                        apply_settings: false,
                        apply_windows: false,
                    };
                }
                if let Some(early) = self.open_layout_chooser_early_input(events, now) {
                    return early;
                }
                if let Some(early) = self.open_sync_menu_early_input(events, now) {
                    return early;
                }
                if let Some(slot) = window_slot_from_events(events, &self.window_levels) {
                    // W/C slot changes re-render shown frames, so finish any
                    // deferred MPR target first.
                    self.flush_mpr_target();
                    self.set_window_slot(slot);
                }
                if matches!(
                    self.state,
                    ViewState::Synthetic(_) | ViewState::Image(_) | ViewState::Directory(_)
                ) {
                    if events.iter().any(|event| matches!(event,
                        egui::Event::Key { key, physical_key, pressed: true, repeat: false, modifiers }
                        if modifiers.is_none() && physical_key.unwrap_or(*key) == egui::Key::I
                    )) {
                        self.show_info = !self.show_info;
                    }
                    if unmodified_key_pressed_once(events, egui::Key::F3) {
                        self.toggle_measurements_panel();
                    }
                    self.handle_mpr_shortcuts(events);
                    if self.pair_pending.is_some() {
                        // Only Esc/F5/modals and the pending M/Tab choice act
                        // while both pair volumes are loading; hidden grid
                        // commands and gestures wait for publication.
                        return EarlyInput::none();
                    }
                    // Resolve held W/Z before wheel gestures: each owns the mouse.
                    // The F3 panel overlays the image, so presses and wheel
                    // events inside its rectangle belong to the list only.
                    let panel_rect = self
                        .measurements_panel
                        .then_some(self.measurements_panel_rect)
                        .flatten();
                    let hover_pos = ctx.input(|input| input.pointer.hover_pos());
                    let panel_filtered = panel_rect.map(|rect| {
                        events
                            .iter()
                            .filter(|event| match event {
                                egui::Event::PointerButton {
                                    pos, pressed: true, ..
                                } => !rect.contains(*pos),
                                egui::Event::MouseWheel { .. } => {
                                    !hover_pos.is_some_and(|pos| rect.contains(pos))
                                }
                                _ => true,
                            })
                            .cloned()
                            .collect::<Vec<_>>()
                    });
                    let events_for_viewer = panel_filtered.as_deref().unwrap_or(events);
                    self.process_pointer_events(events_for_viewer, now);
                    let viewer_events = if ctx.memory(|memory| memory.focused().is_some()) {
                        let filtered: Vec<egui::Event> = events_for_viewer
                            .iter()
                            .filter(|event| {
                                !matches!(
                                    event,
                                    egui::Event::Key {
                                        key,
                                        physical_key,
                                        ..
                                    } if physical_key.unwrap_or(*key) == egui::Key::Delete
                                )
                            })
                            .cloned()
                            .collect();
                        parsed_viewer_events(&filtered)
                    } else {
                        parsed_viewer_events(events_for_viewer)
                    };
                    let (changed, owner) = self.process_viewer_events(&viewer_events, now);
                    // Apply the final MPR target of this update once, before
                    // the aligned source slice is checked or anything is drawn.
                    if self.mpr.is_some() {
                        self.flush_mpr_target();
                    }
                    if self.pair.is_some() {
                        self.flush_pair_target();
                    }
                    if changed
                        && matches!(self.state, ViewState::Directory(_))
                        && self.pair.is_none()
                        && self.pair_pending.is_none()
                    {
                        let wheel = viewer_events
                            .iter()
                            .any(|e| matches!(e, ViewerEvent::WheelSlice(_)));
                        self.sync_directory_targets(now, owner, wheel);
                    }
                }
            }
        }
        EarlyInput::none()
    }

    /// Stop the active slice hold after a refused step. Shared by auto
    /// scrolling and explicit keys; returns the delay (none).
    fn stop_slice_hold(&mut self, now: Duration) -> Option<Duration> {
        let was_slice = self.gestures.is_slice_active();
        self.gestures.clear_active();
        if was_slice {
            self.scroll_trace.end_hold(now, true);
        }
        None
    }

    fn stop_active_slice_hold(&mut self, now: Duration) {
        if self.gestures.is_active() {
            let _ = self.stop_slice_hold(now);
        }
    }

    /// Dispatch slice scrolling to the active MPR mode. Only the selection
    /// and hold rule are shared; pair and single models keep their own steps,
    /// coverage and edge semantics.
    fn active_mpr_scroll(&mut self, direction: i32, steps: u32) -> Option<bool> {
        if self.pair.is_some() {
            Some(self.pair_scroll(direction, steps))
        } else if self.mpr.is_some() {
            Some(self.mpr_scroll(direction, steps))
        } else {
            None
        }
    }

    fn active_mpr_move_plane(&mut self, dx: i32, dy: i32, steps: u32) -> bool {
        if self.pair.is_some() {
            self.pair_move_plane(dx, dy, steps)
        } else {
            self.mpr_move_plane(dx, dy, steps)
        }
    }

    fn active_mpr_rotate(&mut self, direction: i32, steps: u32) -> bool {
        if self.pair.is_some() {
            self.pair_rotate(direction, steps)
        } else {
            self.mpr_rotate(direction, steps)
        }
    }

    fn active_mpr_jump_boundary(&mut self, last: bool) -> Option<bool> {
        if self.pair.is_some() {
            Some(self.pair_jump_boundary(last))
        } else if self.mpr.is_some() {
            Some(self.mpr_jump_boundary(last))
        } else {
            None
        }
    }

    pub(super) fn apply_slice_step(&mut self, direction: i32, steps: u32) -> (bool, Option<u64>) {
        let delta = direction.saturating_mul(steps as i32);
        let moved = self.navigate_slice_requested(delta);
        if moved == 0 {
            return (false, None);
        }
        let actual = moved.unsigned_abs();
        let owner = self
            .scroll_trace
            .record_step(actual, actual.saturating_sub(1));
        (true, owner)
    }

    /// Automatic repeating steps run after a ready decode response has been
    /// shown. While a slice decode is in flight no timer repaint is scheduled,
    /// so slow decoding is not flooded with target changes or replacement
    /// requests; camera gestures do not wait for the decoder.
    pub(super) fn auto_scroll_step(&mut self, now: Duration) -> Option<Duration> {
        if !self.gestures.is_active() {
            return None;
        }
        let Some(action) = self.gestures.active_action() else {
            return None;
        };
        match action {
            GestureAction::Slice(_) => {
                let (is_directory, ready) = if self.mpr.is_some() || self.pair.is_some() {
                    (true, true)
                } else {
                    match &self.state {
                        ViewState::Directory(directory) => {
                            (true, !directory.session().is_loading())
                        }
                        _ => (false, false),
                    }
                };
                if !is_directory {
                    let was_slice = self.gestures.is_slice_active();
                    self.gestures.reset();
                    if was_slice {
                        self.scroll_trace.end_hold(now, true);
                    }
                    return None;
                }
                if !ready {
                    return None;
                }
            }
            GestureAction::Zoom(_) | GestureAction::Pan(..) => {
                if !self.has_viewer_image() {
                    self.gestures.reset();
                    return None;
                }
            }
            GestureAction::Tool(..) => {
                if !self.has_viewer_image() || !self.active_tool_on_shown_frame() {
                    self.reset_gestures();
                    return None;
                }
            }
            GestureAction::MovePoint(..) | GestureAction::Rotate(..) => {
                if self.mpr.is_none() && self.pair.is_none() {
                    self.gestures.reset();
                    return None;
                }
            }
        }
        let Some(step) = self.gestures.poll(now) else {
            return self.gestures.next_due().map(|due| due.saturating_sub(now));
        };
        match step.action {
            GestureAction::Slice(direction) => {
                if let Some(place) = self.sync_correction_place() {
                    let delta = direction.saturating_mul(step.steps as i32);
                    if self.adjust_correction_depth(place, delta) == 0 {
                        return self.stop_slice_hold(now);
                    }
                    self.sync_directory_now(now, None);
                    let loading = match &self.state {
                        ViewState::Directory(directory) => directory.session().is_loading(),
                        _ => false,
                    };
                    if loading {
                        return None;
                    }
                    return self.gestures.next_due().map(|due| due.saturating_sub(now));
                }
                if let Some(place) = self
                    .sync_alt_held
                    .then(|| self.pair_alt_correction_place())
                    .flatten()
                {
                    let moved =
                        self.pair_correct_depth(place, direction.saturating_mul(step.steps as i32));
                    if !moved {
                        return self.stop_slice_hold(now);
                    }
                    return self.gestures.next_due().map(|due| due.saturating_sub(now));
                }
                if let Some(moved) = self.active_mpr_scroll(direction, step.steps) {
                    if !moved {
                        return self.stop_slice_hold(now);
                    }
                    return self.gestures.next_due().map(|due| due.saturating_sub(now));
                }
                let cross_tool = self
                    .active_tool
                    .is_some_and(|tool| tool.kind == ToolKind::CrossRuler);
                let (moved, step_owner) = self.apply_slice_step(direction, step.steps);
                if !moved {
                    return self.stop_slice_hold(now);
                }
                if cross_tool {
                    self.preserve_cross_scroll = true;
                }
                self.sync_directory_now(now, step_owner);
                let loading = match &self.state {
                    ViewState::Directory(directory) => directory.session().is_loading(),
                    _ => false,
                };
                if loading {
                    None
                } else {
                    self.gestures.next_due().map(|due| due.saturating_sub(now))
                }
            }
            GestureAction::Tool(key, shift) => {
                if !self.apply_tool_action(key, shift, step.steps) {
                    self.gestures.clear_active();
                    return None;
                }
                self.gestures.next_due().map(|due| due.saturating_sub(now))
            }
            GestureAction::MovePoint(dx, dy) => {
                if !self.active_mpr_move_plane(dx, dy, step.steps) {
                    self.gestures.clear_active();
                    return None;
                }
                self.gestures.next_due().map(|due| due.saturating_sub(now))
            }
            GestureAction::Rotate(direction) => {
                if !self.active_mpr_rotate(direction, step.steps) {
                    self.gestures.clear_active();
                    return None;
                }
                self.gestures.next_due().map(|due| due.saturating_sub(now))
            }
            action => {
                if !self.apply_camera_action(action, step.steps) {
                    self.gestures.clear_active();
                    return None;
                }
                self.gestures.next_due().map(|due| due.saturating_sub(now))
            }
        }
    }

    pub(super) fn process_viewer_events(
        &mut self,
        events: &[ViewerEvent],
        now: Duration,
    ) -> (bool, Option<u64>) {
        let mut changed = false;
        let mut owner = None;
        let directory_view = matches!(self.state, ViewState::Directory(_));
        for event in events {
            if !matches!(event, ViewerEvent::WheelSlice(_))
                && self
                    .pair
                    .as_ref()
                    .is_some_and(|pair| pair.pending_steps() != 0)
            {
                self.flush_pair_target();
            }
            match *event {
                ViewerEvent::PanModifier(held) => {
                    self.gg_prefix = None;
                    let was_slice = self.gestures.is_slice_active();
                    self.gestures.set_q_held(held);
                    if was_slice && !self.gestures.is_slice_active() {
                        self.scroll_trace.end_hold(now, true);
                    }
                }
                ViewerEvent::Modifiers {
                    shift,
                    ctrl,
                    blocked,
                } => {
                    self.gg_prefix = None;
                    self.set_sync_alt_state(blocked, now);
                    let was_slice = self.gestures.is_slice_active();
                    self.gestures.handle(
                        GestureInput::Modifiers {
                            shift,
                            ctrl: ctrl || self.gestures.q_held(),
                            blocked,
                        },
                        now,
                    );
                    if was_slice && !self.gestures.is_slice_active() {
                        self.scroll_trace.end_hold(now, true);
                    }
                }
                ViewerEvent::Press {
                    key,
                    shift,
                    ctrl,
                    blocked,
                } => {
                    let ctrl = ctrl || self.gestures.q_held();
                    // Any other key press breaks a pending `g` prefix.
                    self.gg_prefix = None;
                    if self.measurements_panel
                        && matches!(key, ViewerKey::J | ViewerKey::K)
                        && !shift
                        && !ctrl
                        && !blocked
                        && !self.gestures.r_held()
                        && !self.gestures.z_held()
                    {
                        let delta = if key == ViewerKey::J { 1 } else { -1 };
                        self.step_measurement_selection(delta);
                        continue;
                    }
                    if self.pair.is_some()
                        && matches!(key, ViewerKey::H | ViewerKey::L)
                        && !ctrl
                        && !blocked
                        && !shift
                        && !self.gestures.r_held()
                        && self.active_tool.is_none()
                        && !self.gestures.tool_mode()
                        && !self.gestures.z_held()
                    {
                        let delta = if key == ViewerKey::H { -1 } else { 1 };
                        if self.pair_correction_active() {
                            self.select_pair_correction_panel(delta);
                        } else {
                            self.step_pair_focus(delta);
                        }
                        continue;
                    }
                    if self
                        .mpr
                        .as_ref()
                        .is_some_and(|mpr| mpr.layout.is_triptych())
                        && matches!(key, ViewerKey::H | ViewerKey::L)
                        && !ctrl
                        && !blocked
                        && !shift
                        && !self.gestures.r_held()
                        && self.active_tool.is_none()
                        && !self.gestures.tool_mode()
                        && !self.gestures.z_held()
                    {
                        let delta = if key == ViewerKey::H { -1 } else { 1 };
                        self.mpr_select_neighbor(delta);
                        continue;
                    }
                    if matches!(key, ViewerKey::H | ViewerKey::L)
                        && !shift
                        && !ctrl
                        && !blocked
                        && self.mpr.is_none()
                        && self.pair.is_none()
                        && self.pair_pending.is_none()
                        && self.active_tool.is_none()
                        && !self.gestures.tool_mode()
                        && !self.gestures.r_held()
                        && !self.gestures.z_held()
                    {
                        let delta = if key == ViewerKey::H { -1 } else { 1 };
                        self.step_view_focus(delta, now);
                        continue;
                    }
                    let mut gesture_blocked = blocked;
                    if blocked
                        && !shift
                        && matches!(
                            key,
                            ViewerKey::J
                                | ViewerKey::K
                                | ViewerKey::ArrowUp
                                | ViewerKey::ArrowDown
                                | ViewerKey::H
                                | ViewerKey::L
                        )
                        && (self.sync_correction_place_for(true).is_some()
                            || self.pair_alt_correction_place().is_some())
                    {
                        self.set_sync_alt_state(true, now);
                        gesture_blocked = false;
                    }
                    let was_slice = self.gestures.is_slice_active();
                    let step = self.gestures.handle(
                        GestureInput::Press {
                            key,
                            shift,
                            ctrl,
                            blocked: gesture_blocked,
                        },
                        now,
                    );
                    if !was_slice && self.gestures.is_slice_active() && directory_view {
                        self.scroll_trace.begin_hold(now);
                    } else if was_slice && !self.gestures.is_slice_active() {
                        self.scroll_trace.end_hold(now, true);
                    }
                    if let Some(step) = step {
                        match step.action {
                            GestureAction::Slice(direction) => {
                                if let Some(place) = self.sync_correction_place() {
                                    let delta = direction.saturating_mul(step.steps as i32);
                                    if self.adjust_correction_depth(place, delta) != 0 {
                                        changed = true;
                                    } else {
                                        self.stop_active_slice_hold(now);
                                    }
                                } else if let Some(place) = self
                                    .sync_alt_held
                                    .then(|| self.pair_alt_correction_place())
                                    .flatten()
                                {
                                    let delta = direction.saturating_mul(step.steps as i32);
                                    if self.pair_correct_depth(place, delta) {
                                        changed = true;
                                    } else {
                                        self.stop_active_slice_hold(now);
                                    }
                                } else if let Some(moved) =
                                    self.active_mpr_scroll(direction, step.steps)
                                {
                                    if moved {
                                        changed = true;
                                    } else {
                                        self.stop_active_slice_hold(now);
                                    }
                                } else if directory_view {
                                    let cross_tool = self
                                        .active_tool
                                        .is_some_and(|tool| tool.kind == ToolKind::CrossRuler);
                                    let (moved, step_owner) =
                                        self.apply_slice_step(direction, step.steps);
                                    if moved {
                                        if cross_tool {
                                            self.preserve_cross_scroll = true;
                                        }
                                        changed = true;
                                        owner = step_owner.or(owner);
                                    } else {
                                        // Boundary: stop the repeat instead of
                                        // spinning a repaint timer that can never
                                        // move the target.
                                        self.stop_active_slice_hold(now);
                                    }
                                } else if self.gestures.is_active() {
                                    // Slice keys do nothing in a single frame
                                    // or synthetic view, but camera keys still
                                    // work there.
                                    self.gestures.clear_active();
                                }
                            }
                            GestureAction::Tool(key, shift) => {
                                // Tool changes need the shown frame pixels.
                                self.flush_mpr_target();
                                self.flush_pair_target();
                                if !self.apply_tool_action(key, shift, step.steps) {
                                    self.gestures.clear_active();
                                }
                            }
                            GestureAction::MovePoint(dx, dy) => {
                                if self.active_mpr_move_plane(dx, dy, step.steps) {
                                    changed = true;
                                } else {
                                    self.gestures.clear_active();
                                }
                            }
                            GestureAction::Rotate(direction) => {
                                if self.active_mpr_rotate(direction, step.steps) {
                                    changed = true;
                                } else {
                                    self.gestures.clear_active();
                                }
                            }
                            action => {
                                if !self.has_viewer_image()
                                    || !self.apply_camera_action(action, step.steps)
                                {
                                    self.gestures.clear_active();
                                }
                            }
                        }
                    }
                    if !directory_view && self.gestures.is_slice_active() {
                        self.gestures.clear_active();
                    }
                }
                ViewerEvent::Release(key) => {
                    self.gg_prefix = None;
                    let was_slice = self.gestures.is_slice_active();
                    self.gestures.handle(GestureInput::Release(key), now);
                    if !directory_view && self.gestures.is_slice_active() {
                        self.gestures.clear_active();
                    }
                    if !was_slice && self.gestures.is_slice_active() && directory_view {
                        // A boundary stopped the timer, not the underlying hold.
                        self.scroll_trace.begin_hold(now);
                    } else if was_slice && !self.gestures.is_slice_active() {
                        self.scroll_trace.end_hold(now, true);
                    }
                }
                ViewerEvent::ResetMprOrientation => {
                    self.gg_prefix = None;
                    if self.mpr.is_some() || self.pair.is_some() {
                        let was_slice = self.gestures.is_slice_active();
                        let reset = if self.mpr.is_some() {
                            let orientation = self.mpr_reset_orientation();
                            let slab = self.set_mpr_slab_mode(MprSlabMode::Normal);
                            orientation || slab
                        } else {
                            let orientation = self.reset_pair_correction_rotation();
                            let slab = self.set_pair_slab_mode(MprSlabMode::Normal);
                            orientation || slab
                        };
                        self.reset_gestures();
                        if was_slice {
                            self.scroll_trace.end_hold(now, false);
                        }
                        if reset {
                            if self.mpr.is_some() {
                                self.flush_mpr_target();
                            }
                            changed = true;
                            owner = None;
                        }
                    }
                }
                ViewerEvent::FocusLost => {
                    // Commit the final requested target before clearing inputs.
                    self.flush_mpr_target();
                    self.flush_pair_target();
                    self.clear_correction_on_focus_loss();
                    let was_slice = self.gestures.is_slice_active();
                    self.gestures.handle(GestureInput::FocusLost, now);
                    self.gestures.set_tool_mode(false);
                    self.active_tool = None;
                    self.tool_drag = None;
                    self.pointer_gesture = None;
                    self.last_middle_click = None;
                    self.gg_prefix = None;
                    self.reset_w_gesture();
                    self.end_pointer_capture();
                    if was_slice && !self.gestures.is_slice_active() {
                        self.scroll_trace.end_hold(now, true);
                    }
                }
                ViewerEvent::Series(delta) => {
                    self.gg_prefix = None;
                    if self.pair.is_some() || self.pair_pending.is_some() {
                        continue;
                    }
                    if self.navigate_series_requested(delta) {
                        changed = true;
                        owner = None;
                        self.apply_series_switch(now);
                    }
                }
                ViewerEvent::WheelSlice(delta) => {
                    self.gg_prefix = None;
                    if self.w_held || self.z_mouse_held {
                        continue;
                    }
                    if let Some(place) = self.sync_correction_place() {
                        if self.adjust_correction_depth(place, delta) != 0 {
                            changed = true;
                        }
                        continue;
                    }
                    if self.pair.is_some() {
                        if let Some(place) = self
                            .sync_alt_held
                            .then(|| self.pair_alt_correction_place())
                            .flatten()
                        {
                            if self.pair_correct_depth(place, delta) {
                                changed = true;
                            }
                        } else if self.queue_pair_mouse_scroll(delta) {
                            changed = true;
                        }
                        continue;
                    }
                    if self.mpr.is_some() {
                        if self.mpr_scroll(delta, 1) {
                            changed = true;
                        }
                    } else {
                        self.activate_place_under_pointer(now);
                        if self.navigate_slice_requested(delta) != 0 {
                            if self.active_tool.is_some() {
                                self.reset_gestures();
                            }
                            changed = true;
                        }
                    }
                }
                ViewerEvent::AltWheel(direction) => {
                    self.gg_prefix = None;
                    if self.w_held || self.z_mouse_held {
                        continue;
                    }
                    if let Some(place) = self.pair_alt_correction_place() {
                        if self.pair_correct_depth(place, direction) {
                            changed = true;
                        }
                        continue;
                    }
                    let place = if self.sync_alt_held {
                        self.sync_correction_place()
                    } else if self.sync_correction_place_for(true).is_some() {
                        self.set_sync_alt_state(true, now);
                        self.sync_correction_place()
                    } else {
                        None
                    };
                    if let Some(place) = place {
                        if self.adjust_correction_depth(place, direction) != 0 {
                            changed = true;
                        }
                    }
                }
                ViewerEvent::ToolCommand(command) => {
                    self.gg_prefix = None;
                    // Switching the instrument is a command boundary.
                    self.flush_mpr_target();
                    self.flush_pair_target();
                    match command {
                        ToolCommand::Ruler => self.toggle_tool(ToolKind::Ruler, now),
                        ToolCommand::Ellipse => self.toggle_tool(ToolKind::Ellipse, now),
                        ToolCommand::CrossRuler => self.toggle_tool(ToolKind::CrossRuler, now),
                        ToolCommand::CobbAngle => self.toggle_tool(ToolKind::CobbAngle, now),
                    };
                }
                ViewerEvent::ResetFrame => {
                    self.gg_prefix = None;
                    if let Some(ToolDraft::CrossRuler(ruler)) =
                        self.active_tool.as_mut().map(|tool| &mut tool.draft)
                    {
                        self.gestures.cancel_holds();
                        ruler.frame_tenths = [0; 2];
                    }
                }
                ViewerEvent::ToolSpace => {
                    self.gg_prefix = None;
                    self.flush_mpr_target();
                    self.flush_pair_target();
                    if self.space_keeps_ruler_priority() {
                        self.switch_tool_end();
                    } else {
                        self.fit_current_slice_camera();
                    }
                }
                ViewerEvent::CommitTool => {
                    self.gg_prefix = None;
                    self.flush_mpr_target();
                    self.flush_pair_target();
                    let panel_selection = self.measurements_panel
                        && self.active_tool.is_none()
                        && self.pair_pending.is_none()
                        && self.measurement_nav.is_some();
                    if panel_selection {
                        if self.open_selected_measurement(now) {
                            changed = true;
                            owner = None;
                        }
                    } else {
                        let committed = self.commit_active_tool();
                        if !committed && self.active_tool.is_none() && self.pair_pending.is_none() {
                            if self.mpr.is_some() {
                                self.toggle_mpr_layout();
                            } else if self.pair.is_some() {
                                self.toggle_pair_expand();
                            } else {
                                self.toggle_view_expand(now);
                            }
                        }
                    }
                }
                ViewerEvent::ClearMeasurements => {
                    self.gg_prefix = None;
                    self.flush_mpr_target();
                    self.flush_pair_target();
                    self.clear_all_measurements();
                }
                ViewerEvent::MeasurementStep(direction) => {
                    self.gg_prefix = None;
                    self.flush_mpr_target();
                    self.flush_pair_target();
                    if self.navigate_measurement(direction, now) {
                        changed = true;
                        owner = None;
                    }
                }
                ViewerEvent::BreakGg => {
                    self.gg_prefix = None;
                }
                ViewerEvent::GKey {
                    shift,
                    ctrl,
                    blocked,
                } => {
                    if ctrl
                        || self.gestures.q_held()
                        || blocked
                        || self.gestures.z_held()
                        || !matches!(self.state, ViewState::Directory(_))
                    {
                        self.gg_prefix = None;
                        continue;
                    }
                    if self.mpr.is_some() || self.pair.is_some() {
                        let was_slice = self.gestures.is_slice_active();
                        self.gestures.cancel_holds();
                        self.pointer_gesture = None;
                        self.last_middle_click = None;
                        if was_slice {
                            self.scroll_trace.end_hold(now, true);
                        }
                    }
                    // gg goes to the high-index end, Shift+G to the low end.
                    let paired = self.gg_prefix.take().is_some_and(|start| {
                        now.checked_sub(start).is_some_and(|elapsed| {
                            elapsed <= Duration::from_millis(GG_PAIR_WINDOW_MS)
                        })
                    });
                    if !shift && !paired {
                        self.gg_prefix = Some(now);
                        continue;
                    }
                    let jumped = match self.active_mpr_jump_boundary(!shift) {
                        Some(jumped) => jumped,
                        None => self.jump_to_slice_boundary(!shift, now),
                    };
                    if jumped {
                        if self.mpr.is_none() && self.pair.is_none() && self.active_tool.is_some() {
                            self.reset_gestures();
                        }
                        changed = true;
                        owner = None;
                    }
                }
            }
        }
        (changed, owner)
    }

    fn mpr_crosshair_pointer_gesture(
        &self,
        pos: egui::Pos2,
        geometry: ViewGeometry,
    ) -> Option<PointerGesture> {
        if self.pair.is_some() {
            return None;
        }
        let mpr = self.mpr.as_ref()?;
        let projection = mpr.active_projection();
        let camera = if mpr.layout.is_triptych() {
            mpr.cameras[projection.index()]
        } else {
            self.camera()
        };
        let screen = mpr_crosshair_screen(mpr, projection, &camera, geometry)?;
        let hit = crosshair_pointer_hit(&screen, pos)?;
        match hit {
            MprCrosshairHit::Center => {
                let pane = mpr.pane_for(projection)?;
                let image = pane.frame.image();
                let spacing = image.pixel_spacing();
                if !spacing[0].is_finite()
                    || spacing[0] <= 0.0
                    || !spacing[1].is_finite()
                    || spacing[1] <= 0.0
                {
                    return None;
                }
                let scale = camera.scale(
                    geometry.viewport_width(),
                    geometry.viewport_height(),
                    image.display_width(),
                    image.display_height(),
                )?;
                let pixels_per_point = [1.0 / (scale * spacing[1]), 1.0 / (scale * spacing[0])];
                if !pixels_per_point.iter().all(|value| value.is_finite()) {
                    return None;
                }
                Some(PointerGesture::MprCrosshairMove {
                    last_pointer: [f64::from(pos.x), f64::from(pos.y)],
                    remainder: [0.0, 0.0],
                    pixels_per_point,
                })
            }
            MprCrosshairHit::Edge => {
                let dx = f64::from(pos.x - screen.center.x);
                let dy = f64::from(pos.y - screen.center.y);
                if dx.hypot(dy) <= 0.0 {
                    return None;
                }
                Some(PointerGesture::MprCrosshairRotate {
                    center: [f64::from(screen.center.x), f64::from(screen.center.y)],
                    last_angle_deg: dy.atan2(dx).to_degrees(),
                })
            }
        }
    }

    pub(super) fn process_pointer_events(&mut self, events: &[egui::Event], now: Duration) {
        let mut has_image = self.has_viewer_image();
        let mut geometry = self.active_view_geometry();
        let mut slice_changed = false;
        let was_dragging = matches!(self.pointer_gesture, Some(PointerGesture::Scroll { .. }));
        let mut events = events;
        while let Some((event, rest)) = events.split_first() {
            events = rest;
            self.track_grid_click(event);
            match event {
                egui::Event::ModifiersChanged(modifiers) => {
                    self.set_sync_alt_state(modifiers.alt || modifiers.mac_cmd, now);
                }
                egui::Event::MouseWheel { modifiers, .. } => {
                    self.set_sync_alt_state(modifiers.alt || modifiers.mac_cmd, now);
                }
                egui::Event::Key {
                    key,
                    physical_key,
                    pressed,
                    repeat,
                    modifiers,
                } => {
                    self.set_sync_alt_state(modifiers.alt || modifiers.mac_cmd, now);
                    let key = physical_key.unwrap_or(*key);
                    let zoom = key == egui::Key::Z;
                    if *repeat
                        || (!zoom && key != egui::Key::W)
                        || (zoom && *pressed && (!modifiers.is_none() || self.w_held))
                    {
                        continue;
                    }
                    if self.sync_setup.is_some() {
                        continue;
                    }
                    if *pressed {
                        self.flush_mpr_target();
                        self.flush_pair_target();
                        // A held mouse mode owns movement exclusively.
                        self.reset_w_gesture();
                        self.pointer_gesture = None;
                        self.tool_drag = None;
                        self.last_middle_click = None;
                        self.end_pointer_capture();
                        self.activate_place_under_pointer(now);
                        has_image = self.has_viewer_image();
                        geometry = self.active_view_geometry();
                        if !has_image {
                            self.reset_w_gesture();
                            continue;
                        }
                        self.w_held = !zoom;
                        self.z_mouse_held = zoom;
                        self.begin_pointer_capture();
                        if let (Some(geometry), Some(pointer)) = (geometry, self.last_pointer_pos) {
                            let pos = egui::pos2(pointer[0] as f32, pointer[1] as f32);
                            if geometry.area.contains(pos) {
                                if zoom {
                                    self.zoom_y = Some(pointer[1]);
                                    continue;
                                }
                                self.w_anchor = Some(WindowDragAnchor {
                                    pointer,
                                    base: self.current_window_values(),
                                });
                            }
                        }
                    } else if (zoom && self.z_mouse_held) || (!zoom && self.w_held) {
                        self.reset_w_gesture();
                        self.end_pointer_capture();
                    }
                }
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers,
                    ..
                } => {
                    self.set_sync_alt_state(modifiers.alt || modifiers.mac_cmd, now);
                    self.last_pointer_pos = Some([f64::from(pos.x), f64::from(pos.y)]);
                    // Button press/release is a command boundary: commit the
                    // final dragged target (including the last step on release)
                    // before tool/panel actions read shown pixels.
                    self.flush_mpr_target();
                    self.flush_pair_target();
                    if self.w_held || self.z_mouse_held {
                        self.pointer_gesture = None;
                        self.last_middle_click = None;
                        continue;
                    }
                    if *pressed {
                        match self.route_grid_pointer_press(*pos, *button, *modifiers, now) {
                            GridPointerRoute::Consumed => {
                                self.grid_click = Default::default();
                                self.pointer_gesture = None;
                                self.tool_drag = None;
                                self.last_middle_click = None;
                                continue;
                            }
                            GridPointerRoute::Retargeted => {
                                has_image = self.has_viewer_image();
                                geometry = self.active_view_geometry();
                            }
                            GridPointerRoute::Pass => {}
                        }
                        self.begin_pointer_capture();
                    } else {
                        self.end_pointer_capture();
                    }
                    if !has_image {
                        self.pointer_gesture = None;
                        self.last_middle_click = None;
                        continue;
                    }
                    if *pressed {
                        if self.pair.is_some() {
                            if self.pair_correction_active() {
                                if let Some(projection) = self.pair_correction_panel_at(*pos) {
                                    if self.activate_pair_correction_panel(projection) {
                                        geometry = self.active_view_geometry();
                                    }
                                }
                            } else if let Some(place) = self.pair_date_at(*pos) {
                                if self.activate_pair_place(place) {
                                    geometry = self.active_view_geometry();
                                }
                            }
                        } else if self.mpr_activate_panel_at(*pos).is_some() {
                            geometry = self.active_view_geometry();
                        }
                    }
                    if *button == egui::PointerButton::Primary
                        && modifiers.is_none()
                        && self.pair_panel_click(*pos, *pressed, now)
                    {
                        break;
                    }
                    let Some(geometry) = geometry.or_else(|| {
                        // Only the height is needed to scroll on an empty pane.
                        // Never expose the neighbour's pixels to tools or W/C.
                        if *button != egui::PointerButton::Primary || self.active_tool.is_some() {
                            return None;
                        }
                        let pair = self.pair.as_ref()?;
                        if pair.correction.is_some() {
                            return None;
                        }
                        let mut other =
                            pair.ui.panel_geometries.iter().flatten().next().copied()?;
                        let dx = if pair.ui.view.place_index(pair.active_place())? == 0 {
                            -other.area.width()
                        } else {
                            other.area.width()
                        };
                        other.area = other.area.translate(egui::vec2(dx, 0.0));
                        Some(other)
                    }) else {
                        self.pointer_gesture = None;
                        continue;
                    };
                    let tool_active = self.active_tool_on_shown_frame();
                    match (*button, *pressed) {
                        (egui::PointerButton::Primary, true) => {
                            if geometry.area.contains(*pos) {
                                if let Some(place) = self.sync_correction_place() {
                                    self.pointer_gesture = Some(PointerGesture::CorrectionScroll {
                                        place,
                                        last_y: f64::from(pos.y),
                                        remainder: 0.0,
                                    });
                                    self.grid_click = Default::default();
                                    continue;
                                }
                                if let Some(place) = self
                                    .sync_alt_held
                                    .then(|| self.pair_alt_correction_place())
                                    .flatten()
                                {
                                    self.pointer_gesture =
                                        Some(PointerGesture::PairCorrectionScroll {
                                            place,
                                            last_y: f64::from(pos.y),
                                            remainder: 0.0,
                                        });
                                    self.grid_click = Default::default();
                                    continue;
                                }
                            }
                            if tool_active && geometry.area.contains(*pos) {
                                let kind =
                                    self.active_tool.map_or(ToolKind::Ruler, |tool| tool.kind);
                                match kind {
                                    ToolKind::Ruler => {
                                        if let Some(pixel) =
                                            self.pointer_image_pixel(*pos, geometry)
                                        {
                                            if let Some(end) =
                                                self.draft_endpoint_at(*pos, geometry)
                                            {
                                                if let Some(tool) = self.active_tool.as_mut() {
                                                    match &mut tool.draft {
                                                        ToolDraft::Ruler(draft) => {
                                                            draft.active_end = end;
                                                        }
                                                        ToolDraft::RulerPending
                                                        | ToolDraft::Ellipse(_)
                                                        | ToolDraft::CrossRuler(_)
                                                        | ToolDraft::CobbAngle(_) => {}
                                                    }
                                                }
                                                self.tool_drag = Some(ToolDragState::LineEndpoint);
                                                self.pointer_gesture =
                                                    Some(PointerGesture::ToolDrag);
                                                continue;
                                            }
                                            if self.start_ruler_pointer(pixel) {
                                                continue;
                                            }
                                        }
                                    }
                                    ToolKind::Ellipse => {
                                        let Some(pixel) = self.pointer_image_pixel(*pos, geometry)
                                        else {
                                            continue;
                                        };
                                        if let Some(handle) = self.ellipse_handle_at(*pos, geometry)
                                        {
                                            self.tool_drag = Some(match handle {
                                                EllipseHandle::Width => {
                                                    ToolDragState::EllipseResizeWidth
                                                }
                                                EllipseHandle::Height => {
                                                    ToolDragState::EllipseResizeHeight
                                                }
                                            });
                                            self.pointer_gesture = Some(PointerGesture::ToolDrag);
                                            continue;
                                        }
                                        let Some((_, spacing, _, _)) = self.current_image_meta()
                                        else {
                                            continue;
                                        };
                                        let Some(tool) = self.active_tool.as_ref() else {
                                            continue;
                                        };
                                        let ToolDraft::Ellipse(ellipse) = tool.draft else {
                                            continue;
                                        };
                                        if ellipse.contains_pixel(pixel, spacing) {
                                            self.tool_drag = Some(ToolDragState::CenterMove {
                                                start_center: ellipse.center,
                                                start_pixel: pixel,
                                            });
                                            self.pointer_gesture = Some(PointerGesture::ToolDrag);
                                        }
                                        continue;
                                    }
                                    ToolKind::CobbAngle => {
                                        if let Some(pixel) =
                                            self.pointer_image_pixel(*pos, geometry)
                                        {
                                            if let Some((line, end)) =
                                                self.cobb_endpoint_at(*pos, geometry)
                                            {
                                                if self.start_cobb_endpoint_drag(line, end) {
                                                    continue;
                                                }
                                            }
                                            if self.start_cobb_pointer(pixel) {
                                                continue;
                                            }
                                        }
                                    }
                                    ToolKind::CrossRuler => {
                                        if let (
                                            Some(start_pixel),
                                            Some(ToolDraft::CrossRuler(ruler)),
                                        ) = (
                                            self.pointer_image_pixel(*pos, geometry),
                                            self.active_tool.map(|tool| tool.draft),
                                        ) {
                                            self.tool_drag = Some(ToolDragState::CenterMove {
                                                start_center: ruler.center,
                                                start_pixel,
                                            });
                                            self.pointer_gesture = Some(PointerGesture::ToolDrag);
                                        }
                                        continue;
                                    }
                                }
                            } else if !tool_active
                                && self.pointer_gesture.is_none()
                                && modifiers.is_none()
                                && geometry.area.contains(*pos)
                                && (self.slice_drag_context().is_some() || self.pair.is_some())
                            {
                                if let Some(gesture) =
                                    self.mpr_crosshair_pointer_gesture(*pos, geometry)
                                {
                                    self.pointer_gesture = Some(gesture);
                                    self.grid_click = Default::default();
                                    continue;
                                }
                                if self.mpr.is_none()
                                    && self.mpr_pending.is_none()
                                    && self.pair.is_none()
                                    && self.pair_pending.is_none()
                                {
                                    if let Some(place) =
                                        self.place_at_pointer([pos.x.into(), pos.y.into()])
                                    {
                                        self.grid_click.begin(place, *pos, now);
                                    }
                                }
                                self.pointer_gesture = Some(PointerGesture::Scroll {
                                    last_y: f64::from(pos.y),
                                    remainder: 0.0,
                                });
                            }
                        }
                        (egui::PointerButton::Primary, false) => {
                            if matches!(
                                self.pointer_gesture,
                                Some(PointerGesture::CorrectionScroll { .. })
                                    | Some(PointerGesture::PairCorrectionScroll { .. })
                                    | Some(PointerGesture::PairCorrectionShift { .. })
                            ) {
                                self.pointer_gesture = None;
                                self.tool_drag = None;
                            } else if matches!(self.pointer_gesture, Some(PointerGesture::ToolDrag))
                            {
                                self.release_tool_drag();
                            } else if matches!(
                                self.pointer_gesture,
                                Some(PointerGesture::Scroll { .. })
                            ) {
                                self.pointer_gesture = None;
                                self.tool_drag = None;
                                if self.pair.is_none()
                                    && self.grid_click.release(*pos, now)
                                    && self.toggle_view_expand(now)
                                {
                                    self.reset_view_geometry();
                                    break;
                                }
                            } else if matches!(
                                self.pointer_gesture,
                                Some(PointerGesture::MprCrosshairMove { .. })
                                    | Some(PointerGesture::MprCrosshairRotate { .. })
                            ) {
                                self.pointer_gesture = None;
                                self.tool_drag = None;
                            }
                            self.mpr_clear_pointer_panel();
                            self.clear_pair_pointer_panel();
                            self.end_pointer_capture();
                        }
                        (egui::PointerButton::Secondary, true) => {
                            if self.sync_correction_place().is_some() {
                                self.pointer_gesture = None;
                                continue;
                            }
                            if self.pointer_gesture.is_none() && geometry.area.contains(*pos) {
                                let anchor = if self.sync_setup.is_some() {
                                    geometry.center_anchor()
                                } else {
                                    self.tool_anchor_viewport().unwrap_or([
                                        f64::from(pos.x - geometry.area.min.x),
                                        f64::from(pos.y - geometry.area.min.y),
                                    ])
                                };
                                let linked = if self.sync_setup.is_some() {
                                    None
                                } else {
                                    self.linked_zoom_start(geometry, anchor)
                                };
                                if self
                                    .pair
                                    .as_ref()
                                    .is_some_and(|pair| !pair.correction_active())
                                {
                                    self.pointer_gesture = Some(PointerGesture::PairZoom {
                                        last_pointer_y: f64::from(pos.y),
                                        anchor,
                                        viewport: [
                                            geometry.viewport_width(),
                                            geometry.viewport_height(),
                                        ],
                                    });
                                } else {
                                    self.pointer_gesture = Some(PointerGesture::Zoom {
                                        anchor,
                                        start_camera: self.camera(),
                                        start_pointer: [f64::from(pos.x), f64::from(pos.y)],
                                        linked,
                                    });
                                }
                            }
                        }
                        (egui::PointerButton::Secondary, false) => {
                            if matches!(
                                self.pointer_gesture,
                                Some(PointerGesture::Zoom { .. })
                                    | Some(PointerGesture::PairZoom { .. })
                            ) {
                                self.pointer_gesture = None;
                            }
                            self.end_pointer_capture();
                        }
                        (egui::PointerButton::Middle, true) => {
                            let in_area = geometry.area.contains(*pos);
                            let double = in_area
                                && self.last_middle_click.is_some_and(|last| {
                                    now.saturating_sub(last.at)
                                        <= Duration::from_millis(DOUBLE_CLICK_MS)
                                        && last.pos.distance(*pos) <= CLICK_MAX_DIST
                                });
                            if !in_area {
                                self.last_middle_click = None;
                            } else if double {
                                self.last_middle_click = None;
                                self.pointer_gesture = None;
                                self.reset_camera_to_fit();
                            } else if self.pointer_gesture.is_none() {
                                if let Some(place) = self.sync_correction_place() {
                                    if let Some(baseline) = self.correction_shift_baseline(place) {
                                        self.pointer_gesture =
                                            Some(PointerGesture::CorrectionShift {
                                                place,
                                                start_pointer: [f64::from(pos.x), f64::from(pos.y)],
                                                baseline,
                                            });
                                    }
                                } else if self
                                    .pair
                                    .as_ref()
                                    .is_some_and(|pair| !pair.correction_active())
                                {
                                    if self.sync_alt_held {
                                        if let Some(place) = self.pair_alt_correction_place() {
                                            self.pointer_gesture =
                                                Some(PointerGesture::PairCorrectionShift {
                                                    place,
                                                    last_pointer: [
                                                        f64::from(pos.x),
                                                        f64::from(pos.y),
                                                    ],
                                                });
                                        }
                                    } else {
                                        self.pointer_gesture = Some(PointerGesture::PairPan {
                                            start_pointer: [f64::from(pos.x), f64::from(pos.y)],
                                            last_pointer: [f64::from(pos.x), f64::from(pos.y)],
                                        });
                                    }
                                } else {
                                    let linked = if self.sync_setup.is_some() {
                                        None
                                    } else {
                                        self.linked_pan_baseline()
                                    };
                                    self.pointer_gesture = Some(PointerGesture::Pan {
                                        start_camera: self.camera(),
                                        start_pointer: [f64::from(pos.x), f64::from(pos.y)],
                                        linked,
                                    });
                                }
                            }
                        }
                        (egui::PointerButton::Middle, false) => {
                            if matches!(
                                self.pointer_gesture,
                                Some(PointerGesture::CorrectionShift { .. })
                                    | Some(PointerGesture::PairCorrectionShift { .. })
                            ) {
                                self.pointer_gesture = None;
                            } else {
                                let start_pointer = match self.pointer_gesture {
                                    Some(PointerGesture::Pan { start_pointer, .. })
                                    | Some(PointerGesture::PairPan { start_pointer, .. }) => {
                                        Some(start_pointer)
                                    }
                                    _ => None,
                                };
                                if let Some(start_pointer) = start_pointer {
                                    let dx = f64::from(pos.x) - start_pointer[0];
                                    let dy = f64::from(pos.y) - start_pointer[1];
                                    if dx.hypot(dy) <= f64::from(CLICK_MAX_DIST)
                                        && geometry.area.contains(*pos)
                                    {
                                        self.last_middle_click =
                                            Some(MiddleClick { at: now, pos: *pos });
                                    } else {
                                        self.last_middle_click = None;
                                    }
                                    self.pointer_gesture = None;
                                }
                            }
                            self.end_pointer_capture();
                        }
                        _ => {}
                    }
                }
                egui::Event::PointerMoved(pos) => {
                    let pointer = [f64::from(pos.x), f64::from(pos.y)];
                    self.last_pointer_pos = Some(pointer);
                    if self.z_mouse_held {
                        if has_image && geometry.is_some_and(|g| g.area.contains(*pos)) {
                            if let Some(y) = self.zoom_y.replace(pointer[1]) {
                                if y != pointer[1] {
                                    self.zoom_camera_by_factor(camera::drag_zoom_factor(
                                        pointer[1] - y,
                                    ));
                                }
                            }
                        } else {
                            self.zoom_y = None;
                        }
                        continue;
                    }
                    if self.w_held {
                        self.pointer_gesture = None;
                        if has_image {
                            if let Some(geometry) = geometry {
                                self.apply_window_drag_move(pointer, geometry);
                            } else {
                                self.w_anchor = None;
                            }
                        } else {
                            self.w_anchor = None;
                        }
                        continue;
                    }
                    if matches!(self.pointer_gesture, Some(PointerGesture::ToolDrag)) {
                        if has_image {
                            if let Some(geometry) = geometry {
                                self.update_tool_drag(*pos, geometry);
                            }
                        }
                        continue;
                    }
                    if self.pointer_gesture.is_some() {
                        if let Some(panel) = self
                            .mpr
                            .as_ref()
                            .filter(|mpr| mpr.layout.is_triptych())
                            .and_then(|mpr| mpr.pointer_panel)
                        {
                            if self
                                .mpr
                                .as_ref()
                                .is_some_and(|mpr| mpr.view.active_projection() != panel)
                            {
                                self.mpr_restore_gesture_panel(panel);
                                geometry = self.active_view_geometry();
                            }
                        } else if let Some(panel) = self
                            .pair
                            .as_ref()
                            .and_then(|pair| pair.correction.as_ref())
                            .and_then(|correction| correction.ui.pointer_panel)
                        {
                            let active = self.pair.as_ref().and_then(|pair| {
                                pair.correction
                                    .as_ref()
                                    .map(|correction| correction.ui.active_projection())
                            });
                            if active.is_some_and(|projection| projection != panel) {
                                self.restore_pair_gesture_panel(panel);
                                geometry = self.active_view_geometry();
                            }
                        }
                    }
                    let Some(gesture) = self.pointer_gesture else {
                        continue;
                    };
                    let Some(geometry) = geometry.or_else(|| {
                        if !matches!(
                            gesture,
                            PointerGesture::Scroll { .. }
                                | PointerGesture::PairCorrectionScroll { .. }
                        ) {
                            return None;
                        }
                        self.pair
                            .as_ref()?
                            .ui
                            .panel_geometries
                            .iter()
                            .flatten()
                            .next()
                            .copied()
                    }) else {
                        self.pointer_gesture = None;
                        continue;
                    };
                    match gesture {
                        PointerGesture::Zoom {
                            anchor,
                            start_camera,
                            start_pointer,
                            linked,
                        } => {
                            let dy = pointer[1] - start_pointer[1];
                            if let Some(start) = linked {
                                let factor = camera::drag_zoom_factor(dy);
                                if let ViewState::Directory(directory) = &mut self.state {
                                    let _ = directory.workspace.sync_zoom_from_baseline(
                                        start.baseline,
                                        start.place,
                                        start.anchor_local_mm,
                                        start.offset_points,
                                        factor,
                                    );
                                }
                            } else {
                                let mut camera = start_camera;
                                camera.zoom_by_factor(
                                    camera::drag_zoom_factor(dy),
                                    geometry.image_width,
                                    geometry.image_height,
                                    geometry.viewport_width(),
                                    geometry.viewport_height(),
                                    anchor,
                                );
                                self.set_camera(camera);
                                self.sync_pair_from_app_camera();
                            }
                        }
                        PointerGesture::PairZoom {
                            last_pointer_y,
                            anchor,
                            viewport,
                        } => {
                            let dy = pointer[1] - last_pointer_y;
                            let factor = camera::drag_zoom_factor(dy);
                            let result = self
                                .pair
                                .as_mut()
                                .map(|pair| pair.zoom_at_points(factor, anchor, viewport));
                            let changed = match result {
                                Some(Ok(changed)) => {
                                    if changed {
                                        self.pair_notice = None;
                                    }
                                    changed
                                }
                                Some(Err(error)) => {
                                    self.pair_notice = Some(error.message());
                                    false
                                }
                                None => false,
                            };
                            if changed {
                                self.sync_pair_active_camera();
                            }
                            self.pointer_gesture = Some(PointerGesture::PairZoom {
                                last_pointer_y: pointer[1],
                                anchor,
                                viewport,
                            });
                        }
                        PointerGesture::Pan {
                            start_camera,
                            start_pointer,
                            linked,
                        } => {
                            let dx = pointer[0] - start_pointer[0];
                            let dy = pointer[1] - start_pointer[1];
                            if let Some(baseline) = linked {
                                if let ViewState::Directory(directory) = &mut self.state {
                                    let _ = directory
                                        .workspace
                                        .sync_pan_from_baseline(baseline, dx, dy);
                                }
                            } else {
                                let mut camera = start_camera;
                                camera.pan_by_points(
                                    dx,
                                    dy,
                                    geometry.image_width,
                                    geometry.image_height,
                                    geometry.viewport_width(),
                                    geometry.viewport_height(),
                                );
                                self.set_camera(camera);
                                self.sync_pair_from_app_camera();
                            }
                        }
                        PointerGesture::PairPan {
                            start_pointer,
                            last_pointer,
                        } => {
                            let dx = pointer[0] - last_pointer[0];
                            let dy = pointer[1] - last_pointer[1];
                            let result = self.pair.as_mut().map(|pair| pair.pan_by_points(dx, dy));
                            let changed = match result {
                                Some(Ok(changed)) => {
                                    if changed {
                                        self.pair_notice = None;
                                    }
                                    changed
                                }
                                Some(Err(error)) => {
                                    self.pair_notice = Some(error.message());
                                    false
                                }
                                None => false,
                            };
                            if changed {
                                self.sync_pair_active_camera();
                            }
                            self.pointer_gesture = Some(PointerGesture::PairPan {
                                start_pointer,
                                last_pointer: pointer,
                            });
                        }
                        PointerGesture::Scroll { last_y, remainder } => {
                            if self.apply_slice_drag_move(
                                pointer[1],
                                geometry,
                                last_y,
                                remainder,
                                &mut events,
                            ) {
                                self.grid_click = Default::default();
                                slice_changed = true;
                            }
                        }
                        PointerGesture::MprCrosshairMove {
                            last_pointer,
                            remainder,
                            pixels_per_point,
                        } => {
                            let dx = pointer[0] - last_pointer[0];
                            let dy = pointer[1] - last_pointer[1];
                            let total_x = remainder[0] + dx * pixels_per_point[0];
                            let total_y = remainder[1] + dy * pixels_per_point[1];
                            let step_x = if total_x.is_finite() {
                                total_x.trunc()
                            } else {
                                0.0
                            };
                            let step_y = if total_y.is_finite() {
                                total_y.trunc()
                            } else {
                                0.0
                            };
                            let mut new_remainder = [total_x - step_x, total_y - step_y];
                            if !new_remainder.iter().all(|value| value.is_finite()) {
                                new_remainder = [0.0, 0.0];
                            }
                            let steps_x = step_x as i32;
                            let steps_y = step_y as i32;
                            if (steps_x != 0 || steps_y != 0)
                                && !self.mpr_move_plane(steps_x, steps_y, 1)
                            {
                                new_remainder = [0.0, 0.0];
                            }
                            self.pointer_gesture = Some(PointerGesture::MprCrosshairMove {
                                last_pointer: pointer,
                                remainder: new_remainder,
                                pixels_per_point,
                            });
                            self.grid_click = Default::default();
                        }
                        PointerGesture::MprCrosshairRotate {
                            center,
                            last_angle_deg,
                        } => {
                            let dx = pointer[0] - center[0];
                            let dy = pointer[1] - center[1];
                            if dx.hypot(dy) > 0.5 {
                                let angle = dy.atan2(dx).to_degrees();
                                let delta = crosshair_angle_delta_degrees(last_angle_deg, angle);
                                if delta != 0.0 {
                                    let _ = self.mpr_rotate_degrees(delta);
                                }
                                self.pointer_gesture = Some(PointerGesture::MprCrosshairRotate {
                                    center,
                                    last_angle_deg: angle,
                                });
                            }
                            self.grid_click = Default::default();
                        }
                        PointerGesture::CorrectionScroll {
                            place,
                            last_y,
                            remainder,
                        } => {
                            let dy = last_y - pointer[1];
                            let context = match &self.state {
                                ViewState::Directory(directory) => {
                                    directory.workspace.sync_slice_drag_context(place)
                                }
                                _ => None,
                            };
                            let Some((slice_count, current_slice)) = context else {
                                self.pointer_gesture = None;
                                continue;
                            };
                            let at_first = current_slice == 0;
                            let at_last = current_slice + 1 >= slice_count;
                            let mut steps = 0;
                            let mut new_remainder = if !dy.is_finite() || slice_count <= 1 {
                                0.0
                            } else if (at_last && dy > 0.0) || (at_first && dy < 0.0) {
                                0.0
                            } else {
                                let threshold = slice_drag_threshold(
                                    f64::from(geometry.area.height()),
                                    slice_count,
                                );
                                let (computed, rest) =
                                    accumulate_slice_drag(remainder, dy, threshold);
                                steps = computed;
                                rest
                            };
                            if steps != 0 {
                                let moved = self.adjust_correction_depth(place, steps);
                                if moved == 0 {
                                    new_remainder = 0.0;
                                } else {
                                    slice_changed = true;
                                    if moved != steps {
                                        new_remainder = 0.0;
                                    }
                                }
                            }
                            self.pointer_gesture = Some(PointerGesture::CorrectionScroll {
                                place,
                                last_y: pointer[1],
                                remainder: new_remainder,
                            });
                            self.grid_click = Default::default();
                        }
                        PointerGesture::CorrectionShift {
                            place,
                            start_pointer,
                            baseline,
                        } => {
                            let dx = pointer[0] - start_pointer[0];
                            let dy = pointer[1] - start_pointer[1];
                            self.correction_shift_to_baseline(place, baseline, dx, dy);
                            self.grid_click = Default::default();
                        }
                        PointerGesture::PairCorrectionScroll {
                            place,
                            last_y,
                            remainder,
                        } => {
                            let dy = last_y - pointer[1];
                            let threshold =
                                slice_drag_threshold(f64::from(geometry.area.height()), 8);
                            let mut new_remainder = 0.0;
                            if dy.is_finite() {
                                let (steps, rest) = accumulate_slice_drag(remainder, dy, threshold);
                                new_remainder = rest;
                                if steps != 0 {
                                    let moved = self.pair_correct_depth(place, steps);
                                    if !moved {
                                        new_remainder = 0.0;
                                    } else {
                                        slice_changed = true;
                                    }
                                }
                            }
                            self.pointer_gesture = Some(PointerGesture::PairCorrectionScroll {
                                place,
                                last_y: pointer[1],
                                remainder: new_remainder,
                            });
                            self.grid_click = Default::default();
                        }
                        PointerGesture::PairCorrectionShift {
                            place,
                            last_pointer,
                        } => {
                            let dx = pointer[0] - last_pointer[0];
                            let dy = pointer[1] - last_pointer[1];
                            if dx != 0.0 || dy != 0.0 {
                                let _ = self.pair_correct_shift_by_points(place, dx, dy);
                            }
                            self.pointer_gesture = Some(PointerGesture::PairCorrectionShift {
                                place,
                                last_pointer: pointer,
                            });
                            self.grid_click = Default::default();
                        }
                        PointerGesture::ToolDrag => {}
                    }
                }
                egui::Event::PointerGone | egui::Event::WindowFocused(false) => {
                    // Keep the final target requested before focus/capture loss,
                    // then cancel the capture so later moves do nothing.
                    if matches!(event, egui::Event::WindowFocused(false)) {
                        self.set_sync_alt_state(false, now);
                    }
                    self.flush_mpr_target();
                    self.flush_pair_target();
                    self.pointer_gesture = None;
                    self.tool_drag = None;
                    self.last_middle_click = None;
                    self.w_anchor = None;
                    self.zoom_y = None;
                    self.end_pointer_capture();
                    self.mpr_clear_pointer_panel();
                    self.clear_pair_pointer_panel();
                    if matches!(event, egui::Event::PointerGone) {
                        // Pausing while the pointer is out of the window keeps
                        // W physically held; returning inside re-anchors.
                        self.last_pointer_pos = None;
                    } else {
                        self.reset_w_gesture();
                        self.clear_correction_on_focus_loss();
                        self.finish_correction_modifier(now);
                    }
                }
                _ => {}
            }
        }
        // Keep accumulating movement in requested_position, but let the
        // decoder finish a useful frame before submitting the newest target.
        // Reversal or release can supersede that frame immediately.
        let dragging = matches!(self.pointer_gesture, Some(PointerGesture::Scroll { .. }));
        if self.mpr.is_none()
            && self.pair.is_none()
            && self.pair_pending.is_none()
            && self.sync_setup.is_none()
            && matches!(&self.state, ViewState::Directory(d) if d.workspace.has_sync())
        {
            // A wheel request is not a released drag. Idle pointer passes must
            // not replace it; on movement evaluate each member independently.
            if slice_changed || (was_dragging && !dragging) {
                self.sync_directory_targets(now, None, dragging);
            }
            return;
        }
        let on_path =
            matches!(&self.state, ViewState::Directory(d) if d.session().pending_on_drag_path());
        // MPR never decodes during a drag; its deferred target is flushed once
        // at the end of the update, so only the 2D path syncs here.
        if self.mpr.is_none()
            && self.pair.is_none()
            && self.pair_pending.is_none()
            && ((on_path && !dragging) || (slice_changed && !on_path))
        {
            self.sync_directory_now(now, None);
        }
    }
}
