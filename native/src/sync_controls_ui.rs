//! Link menu, correction modifier state and link-end routing for 2D grids.

use super::*;

fn plain_key_once(events: &[egui::Event], wanted: egui::Key) -> bool {
    events.iter().any(|event| {
        matches!(
            event,
            egui::Event::Key {
                key,
                physical_key,
                pressed: true,
                repeat: false,
                modifiers,
            } if *modifiers == egui::Modifiers::NONE
                && physical_key.unwrap_or(*key) == wanted
        )
    })
}

impl KddvApp {
    pub(super) fn sync_menu_available(&self) -> bool {
        if self.mpr.is_some()
            || self.mpr_pending.is_some()
            || self.pair.is_some()
            || self.pair_pending.is_some()
            || self.active_tool.is_some()
            || self.sync_setup.is_some()
            || self.help_modal.is_some()
            || self.series_list_modal.is_some()
            || self.settings_modal.is_some()
            || self.windows_modal.is_some()
        {
            return false;
        }
        matches!(
            &self.state,
            ViewState::Directory(directory)
                if directory.workspace.generation() == self.generation
                    && directory.workspace.layout() != Layout::Single
                    && !directory.workspace.has_suspended_sync()
        )
    }

    pub(super) fn open_sync_menu(&mut self, now: Duration) -> bool {
        if !self.sync_menu_available() {
            return false;
        }
        let opened = match &self.state {
            ViewState::Directory(directory) => self.sync_route.open_menu(&directory.workspace),
            _ => false,
        };
        if opened {
            self.sync_route.clear_correction();
            self.sync_alt_active = false;
            self.interrupt_holds_and_anchors(now);
        }
        opened
    }

    pub(super) fn open_sync_menu_early_input(
        &mut self,
        events: &[egui::Event],
        now: Duration,
    ) -> Option<EarlyInput> {
        if self.sync_route.menu_is_open()
            || !plain_key_once(events, egui::Key::C)
            || !self.open_sync_menu(now)
        {
            return None;
        }
        Some(EarlyInput {
            blocking: true,
            close_window: false,
            apply_settings: false,
            apply_windows: false,
        })
    }

    pub(super) fn handle_sync_menu_early_input(
        &mut self,
        events: &[egui::Event],
        f5: bool,
        escape: bool,
        enter: bool,
        now: Duration,
        ctx: &egui::Context,
    ) -> Option<EarlyInput> {
        if !self.sync_route.menu_is_open() {
            return None;
        }
        let blocked = EarlyInput {
            blocking: true,
            close_window: false,
            apply_settings: false,
            apply_windows: false,
        };
        if f5 {
            self.return_to_picker(ctx);
            return Some(blocked);
        }
        if escape || plain_key_once(events, egui::Key::C) {
            self.sync_route.close_menu();
            return Some(blocked);
        }
        let mut move_delta = 0i32;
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
            if !*pressed || *repeat || *modifiers != egui::Modifiers::NONE {
                continue;
            }
            match physical_key.unwrap_or(*key) {
                egui::Key::J | egui::Key::ArrowDown => move_delta += 1,
                egui::Key::K | egui::Key::ArrowUp => move_delta -= 1,
                _ => {}
            }
        }
        if move_delta != 0 {
            self.sync_route.menu_move(move_delta);
            return Some(blocked);
        }
        if enter {
            if let Some(action) = self.sync_route.menu_confirm() {
                self.apply_sync_menu_action(action, now);
            }
        }
        Some(blocked)
    }

    pub(super) fn apply_sync_menu_action(&mut self, action: SyncMenuAction, now: Duration) {
        match action {
            SyncMenuAction::Cancel => {
                self.sync_route.close_menu();
            }
            SyncMenuAction::SetAnchors | SyncMenuAction::ConfirmTilt => {
                self.sync_route.menu_clear_error();
                let result = if action == SyncMenuAction::ConfirmTilt {
                    if !self
                        .sync_route
                        .menu()
                        .actions()
                        .contains(&SyncMenuAction::ConfirmTilt)
                    {
                        return;
                    }
                    self.start_anchor_draft(now, true)
                } else {
                    self.start_sync_anchor_setup(now)
                };
                match result {
                    Ok(()) => {
                        self.sync_route.close_menu();
                        self.sync_route.clear_correction();
                    }
                    Err(error) => {
                        self.sync_route.menu_set_error(error.message());
                    }
                }
            }
            SyncMenuAction::Disconnect => {
                let disconnected = match &mut self.state {
                    ViewState::Directory(directory) => directory.workspace.disconnect_sync(),
                    _ => false,
                };
                if disconnected {
                    self.terminate_sync_state(now);
                } else {
                    self.sync_route.close_menu();
                }
            }
            SyncMenuAction::Correction => {
                let place = match &self.state {
                    ViewState::Directory(directory) => {
                        let workspace = &directory.workspace;
                        let active = workspace.active();
                        workspace
                            .has_sync()
                            .then(|| workspace.sync_is_member(active).then_some(active))
                            .flatten()
                    }
                    _ => None,
                };
                if let Some(place) = place {
                    self.interrupt_holds_and_anchors(now);
                    self.sync_route.close_menu();
                    self.sync_route.latch_correction(place);
                } else {
                    self.sync_route.close_menu();
                }
            }
        }
    }

    pub(super) fn terminate_sync_state(&mut self, now: Duration) {
        self.sync_route.reset();
        self.sync_alt_held = false;
        self.sync_alt_active = false;
        if matches!(self.state, ViewState::Directory(_)) {
            self.sync_directory_now(now, None);
        }
    }

    pub(super) fn draw_and_apply_sync_menu(&mut self, ctx: &egui::Context, now: Duration) {
        if !self.sync_route.menu_is_open() {
            return;
        }
        let caption = match &self.state {
            ViewState::Directory(directory) => {
                LinkStatus::from_workspace(&directory.workspace).caption()
            }
            _ => "Связь: нет".to_string(),
        };
        let action = draw_sync_menu(ctx, self.sync_route.menu(), &caption);
        if let Some(action) = action {
            self.apply_sync_menu_action(action, now);
        }
    }

    /// Active linked place currently receiving per-place correction through
    /// the held Alt modifier or the menu-driven latch.
    pub(super) fn sync_correction_place(&self) -> Option<PlaceId> {
        self.sync_correction_place_for(self.sync_alt_held)
    }

    pub(super) fn sync_correction_place_for(&self, alt_held: bool) -> Option<PlaceId> {
        if self.mpr.is_some()
            || self.mpr_pending.is_some()
            || self.pair.is_some()
            || self.pair_pending.is_some()
            || self.sync_setup.is_some()
            || self.active_tool.is_some()
        {
            return None;
        }
        let ViewState::Directory(directory) = &self.state else {
            return None;
        };
        let workspace = &directory.workspace;
        if workspace.generation() != self.generation || !workspace.has_sync() {
            return None;
        }
        let active = workspace.active();
        if !workspace.sync_is_member(active) {
            return None;
        }
        if !self.sync_route.correction_active(active, alt_held) {
            return None;
        }
        Some(active)
    }

    pub(super) fn adjust_correction_depth(&mut self, place: PlaceId, delta: i32) -> i32 {
        match &mut self.state {
            ViewState::Directory(directory) => directory
                .workspace
                .sync_adjust_depth(place, delta)
                .unwrap_or(0),
            _ => 0,
        }
    }

    pub(super) fn correction_shift_baseline(&self, place: PlaceId) -> Option<[f64; 3]> {
        match &self.state {
            ViewState::Directory(directory) => directory.workspace.sync_correction_mm(place),
            _ => None,
        }
    }

    pub(super) fn correction_shift_to_baseline(
        &mut self,
        place: PlaceId,
        baseline: [f64; 3],
        dx: f64,
        dy: f64,
    ) -> bool {
        match &mut self.state {
            ViewState::Directory(directory) => directory
                .workspace
                .sync_shift_from_baseline(place, baseline, dx, dy),
            _ => false,
        }
    }

    pub(super) fn set_sync_alt_state(&mut self, alt: bool, now: Duration) {
        if alt == self.sync_alt_held {
            if alt && self.sync_correction_place().is_some() {
                self.sync_alt_active = true;
            }
            return;
        }
        if !alt {
            self.finish_correction_modifier(now);
        }
        self.sync_alt_held = alt;
        if alt && self.sync_correction_place().is_some() {
            self.sync_alt_active = true;
        }
    }

    pub(super) fn finish_correction_modifier(&mut self, now: Duration) {
        self.sync_alt_held = false;
        self.sync_alt_active = false;
        let correction_pointer = matches!(
            self.pointer_gesture,
            Some(PointerGesture::CorrectionScroll { .. })
                | Some(PointerGesture::CorrectionShift { .. })
                | Some(PointerGesture::PairCorrectionScroll { .. })
                | Some(PointerGesture::PairCorrectionShift { .. })
        );
        if correction_pointer {
            self.pointer_gesture = None;
            self.end_pointer_capture();
        }
        let was_slice = self.gestures.is_slice_active();
        self.gestures.cancel_holds();
        if was_slice {
            self.scroll_trace.end_hold(now, true);
        }
    }

    pub(super) fn clear_correction_on_focus_loss(&mut self) {
        self.sync_alt_held = false;
        self.sync_alt_active = false;
        self.sync_route.clear_correction();
    }

    /// Settle a paused link after a grid series replacement outcome:
    /// a failed/cancelled replacement restores the same group; success drops
    /// it and restores real frames for out-of-coverage companions.
    pub(super) fn resolve_sync_after_outcome(&mut self, place: PlaceId, now: Duration) {
        let resolved = match &mut self.state {
            ViewState::Directory(directory) => directory.workspace.resolve_suspended_sync(place),
            _ => false,
        };
        if resolved {
            self.sync_route.reset();
            self.sync_alt_held = false;
            self.sync_alt_active = false;
            if matches!(self.state, ViewState::Directory(_)) {
                self.sync_directory_now(now, None);
            }
        }
    }

    /// Short note shown before a transition that ends the current link.
    pub(super) fn link_warning_for_place(&self, place: PlaceId) -> bool {
        let ViewState::Directory(directory) = &self.state else {
            return false;
        };
        let workspace = &directory.workspace;
        if !workspace.has_sync() {
            return false;
        }
        workspace.sync_is_member(place) || !workspace.place(place).is_filled()
    }
}
