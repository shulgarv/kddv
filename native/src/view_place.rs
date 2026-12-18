//! Active-place routing for the per-place camera and window selection.
//! The workspace model owns those fields; single-file/synthetic views keep
//! the same behavior through the app fallback fields.

use super::*;
use kddv_native::view_route::PointerRegion;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GridPointerRoute {
    Pass,
    Retargeted,
    Consumed,
}

/// Only two short, stationary image clicks count. A drag, including a
/// reversal back to the press point, must never expand a place.
#[derive(Default)]
pub(super) struct GridClick {
    press: Option<(PlaceId, egui::Pos2, Duration)>,
    previous: Option<(PlaceId, egui::Pos2, Duration)>,
}

impl GridClick {
    pub(super) fn begin(&mut self, place: PlaceId, pos: egui::Pos2, now: Duration) {
        self.press = Some((place, pos, now));
    }

    pub(super) fn moved(&mut self, pos: egui::Pos2) {
        if self
            .press
            .is_some_and(|(_, start, _)| start.distance(pos) > CLICK_MAX_DIST)
        {
            *self = Self::default();
        }
    }

    pub(super) fn release(&mut self, pos: egui::Pos2, now: Duration) -> bool {
        self.moved(pos);
        let Some((place, _, start)) = self.press.take() else {
            return false;
        };
        let limit = Duration::from_millis(DOUBLE_CLICK_MS);
        if now.saturating_sub(start) > limit {
            self.previous = None;
            return false;
        }
        if self.previous.take().is_some_and(|(id, point, at)| {
            id == place && now.saturating_sub(at) <= limit && point.distance(pos) <= CLICK_MAX_DIST
        }) {
            return true;
        }
        self.previous = Some((place, pos, now));
        false
    }
}

impl KddvApp {
    pub(super) fn camera(&self) -> Camera {
        match &self.state {
            ViewState::Directory(directory) => directory.workspace.active_place().camera(),
            _ => self.single_camera,
        }
    }

    pub(super) fn camera_mut(&mut self) -> &mut Camera {
        match &mut self.state {
            ViewState::Directory(directory) => directory.workspace.active_place_mut().camera_mut(),
            _ => &mut self.single_camera,
        }
    }

    pub(super) fn set_camera(&mut self, camera: Camera) {
        *self.camera_mut() = camera;
    }

    pub(super) fn camera_key(&self) -> Option<CameraKey> {
        match &self.state {
            ViewState::Directory(directory) => directory.workspace.active_place().camera_key(),
            _ => self.single_camera_key,
        }
    }

    pub(super) fn set_camera_key(&mut self, key: Option<CameraKey>) {
        match &mut self.state {
            ViewState::Directory(directory) => {
                directory.workspace.active_place_mut().set_camera_key(key)
            }
            _ => self.single_camera_key = key,
        }
    }

    pub(super) fn window_choice(&self) -> WindowChoice {
        match &self.state {
            ViewState::Directory(directory) => directory.workspace.active_place().window_choice(),
            _ => self.single_window,
        }
    }

    pub(super) fn window_choice_mut(&mut self) -> &mut WindowChoice {
        match &mut self.state {
            ViewState::Directory(directory) => {
                directory.workspace.active_place_mut().window_choice_mut()
            }
            _ => &mut self.single_window,
        }
    }

    pub(super) fn window_slot(&self) -> WindowSlot {
        self.window_choice().preset()
    }

    pub(super) fn manual_window(&self) -> Option<WindowValues> {
        self.window_choice().manual()
    }

    pub(super) fn clear_manual_window(&mut self) {
        self.window_choice_mut().clear_manual();
        self.propagate_sync_window_choice();
    }

    /// Propagate the active linked member's preset slot and manual W/C to the
    /// rest of the group. Preset definitions are not modified.
    pub(super) fn propagate_sync_window_choice(&mut self) -> bool {
        if self.sync_setup.is_some()
            || self.mpr.is_some()
            || self.mpr_pending.is_some()
            || self.pair.is_some()
            || self.pair_pending.is_some()
        {
            return false;
        }
        let generation = self.generation;
        let ViewState::Directory(directory) = &mut self.state else {
            return false;
        };
        if directory.workspace.generation() != generation {
            return false;
        }
        let active = directory.workspace.active();
        directory.workspace.sync_propagate_window_from(active)
    }

    /// Active place whose camera is driven by a valid linked group. MPR and
    /// temporary anchor setup keep their independent camera route.
    pub(super) fn linked_camera_place(&self) -> Option<PlaceId> {
        if self.mpr.is_some()
            || self.mpr_pending.is_some()
            || self.pair.is_some()
            || self.pair_pending.is_some()
            || self.sync_setup.is_some()
        {
            return None;
        }
        let ViewState::Directory(directory) = &self.state else {
            return None;
        };
        let active = directory.workspace.active();
        directory.workspace.sync_is_member(active).then_some(active)
    }

    /// Ensure the group has a physical scale before a linked camera action.
    pub(super) fn ensure_linked_camera(&mut self) -> Option<PlaceId> {
        let place = self.linked_camera_place()?;
        let has_view = matches!(
            &self.state,
            ViewState::Directory(directory) if directory.workspace.sync_view().is_some()
        );
        if has_view {
            return Some(place);
        }
        let geometry = self.active_view_geometry()?;
        let camera = self.camera();
        let scale = camera.scale(
            geometry.viewport_width(),
            geometry.viewport_height(),
            geometry.image_width,
            geometry.image_height,
        )?;
        let ViewState::Directory(directory) = &mut self.state else {
            return None;
        };
        directory
            .workspace
            .sync_ensure_view(scale)
            .ok()
            .and_then(|_| Some(place))
    }

    /// Geometry used for input. A rectangle drawn for a previous layout or
    /// expansion state is never reused after the grid changed or the
    /// generation reset.
    pub(super) fn active_view_geometry(&self) -> Option<ViewGeometry> {
        if self.mpr.is_some() || self.pair.is_some() {
            return self.view_geometry;
        }
        if let ViewState::Directory(directory) = &self.state {
            let layout = directory.workspace.layout();
            let expanded = directory.workspace.expanded();
            match self.view_geometry_layout {
                Some(tag) if tag != layout || self.view_geometry_expanded != expanded => {
                    return None;
                }
                Some(_) => {
                    let active = directory.workspace.active();
                    return self.view_geometries[active.index()];
                }
                None if layout != Layout::Single || expanded => return None,
                None => {}
            }
        }
        self.view_geometry
    }

    pub(super) fn is_active_place(&self, place: PlaceId) -> bool {
        matches!(&self.state, ViewState::Directory(directory) if directory.workspace.active() == place)
    }

    /// Layout commands are available for an open catalog, including the
    /// initial 1×1 layout so the workspace can be arranged without an extra
    /// user flag. Other views (single file, synthetic, picker) keep no grid.
    pub(super) fn layout_commands_available(&self) -> bool {
        matches!(&self.state, ViewState::Directory(_))
    }

    /// Cell under a logical screen point from the last drawn grid. A stale
    /// layout/expansion stamp is rejected just like stale view geometry.
    pub(super) fn place_at_pointer(&self, point: [f64; 2]) -> Option<PlaceId> {
        let ViewState::Directory(directory) = &self.state else {
            return None;
        };
        if self.view_geometry_layout != Some(directory.workspace.layout())
            || self.view_geometry_expanded != directory.workspace.expanded()
        {
            return None;
        }
        self.view_place_rects.as_ref()?.hit(point)
    }

    pub(super) fn pointer_region_at(&self, point: [f64; 2]) -> Option<PointerRegion> {
        let ViewState::Directory(directory) = &self.state else {
            return None;
        };
        if self.view_geometry_layout != Some(directory.workspace.layout())
            || self.view_geometry_expanded != directory.workspace.expanded()
        {
            return None;
        }
        self.pointer_map.at(point)
    }

    pub(super) fn begin_pointer_capture(&mut self) {
        let place = match &self.state {
            ViewState::Directory(directory) => Some(directory.workspace.active()),
            _ => None,
        };
        if let Some(place) = place {
            self.view_route.begin_capture(place);
        } else {
            self.view_route.end_capture();
        }
    }

    pub(super) fn end_pointer_capture(&mut self) {
        self.view_route.end_capture();
    }

    /// A target/layout change, modal or focus loss interrupts held actions and
    /// anchors so they cannot migrate to another window.
    pub(super) fn interrupt_holds_and_anchors(&mut self, now: Duration) {
        self.sync_route.clear_correction();
        self.sync_alt_active = false;
        let was_slice = self.gestures.is_slice_active();
        self.gestures.cancel_holds();
        if was_slice {
            self.scroll_trace.end_hold(now, true);
        }
        self.pointer_gesture = None;
        self.tool_drag = None;
        self.last_middle_click = None;
        self.grid_click = Default::default();
        self.preserve_cross_scroll = false;
        self.gg_prefix = None;
        self.reset_w_gesture();
        self.view_route.end_capture();
    }

    pub(super) fn open_layout_chooser(&mut self, now: Duration) -> bool {
        if !self.layout_commands_available()
            || (self.mpr.is_some() && (self.mpr_origin().is_none() || self.mpr_from_grid()))
            || self.mpr_pending.is_some()
            || self.pair.is_some()
            || self.pair_pending.is_some()
            || self.active_tool.is_some()
            || self.sync_setup.is_some()
        {
            return false;
        }
        let opened = self.view_route.open_chooser();
        if opened {
            self.stop_gestures_for_modal(now);
            self.view_route.end_capture();
        }
        opened
    }

    pub(super) fn cancel_layout_chooser(&mut self) -> bool {
        self.view_route.cancel_chooser()
    }

    pub(super) fn apply_layout_chooser_action(
        &mut self,
        action: LayoutChooserModalAction,
        now: Duration,
    ) {
        match action {
            LayoutChooserModalAction::None => {}
            LayoutChooserModalAction::Cancel => {
                self.cancel_layout_chooser();
            }
            LayoutChooserModalAction::Choose(layout) => {
                self.choose_layout(layout, now);
            }
        }
    }

    pub(super) fn draw_and_apply_layout_chooser(&mut self, ctx: &egui::Context, now: Duration) {
        if !self.view_route.chooser_open() {
            return;
        }
        let (current, linked) = match &self.state {
            ViewState::Directory(directory) => {
                (directory.workspace.layout(), directory.workspace.has_sync())
            }
            _ => (Layout::Single, false),
        };
        let action = crate::view_route_ui::draw_layout_chooser_with_link(ctx, current, linked);
        self.apply_layout_chooser_action(action, now);
    }

    pub(super) fn open_layout_chooser_early_input(
        &mut self,
        events: &[egui::Event],
        now: Duration,
    ) -> Option<EarlyInput> {
        if !crate::series_list_ui::unmodified_key_pressed_once(events, egui::Key::V)
            || !self.layout_commands_available()
            || !self.open_layout_chooser(now)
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

    /// Early input while the temporary layout chooser owns the viewer. Modals
    /// are already checked by the caller and keep priority over the grid.
    pub(super) fn handle_layout_chooser_early_input(
        &mut self,
        events: &[egui::Event],
        f5: bool,
        escape: bool,
        now: Duration,
        ctx: &egui::Context,
    ) -> Option<EarlyInput> {
        if !self.view_route.chooser_open() {
            return None;
        }
        if f5 {
            self.return_to_picker(ctx);
            return Some(EarlyInput {
                blocking: true,
                close_window: false,
                apply_settings: false,
                apply_windows: false,
            });
        }
        if escape {
            self.cancel_layout_chooser();
            return Some(EarlyInput {
                blocking: true,
                close_window: false,
                apply_settings: false,
                apply_windows: false,
            });
        }
        if let Some(layout) = crate::view_route_ui::layout_choice_from_events(events) {
            self.choose_layout(layout, now);
        }
        Some(EarlyInput {
            blocking: true,
            close_window: false,
            apply_settings: false,
            apply_windows: false,
        })
    }

    pub(super) fn choose_layout(&mut self, layout: Layout, now: Duration) -> bool {
        if self.sync_setup.is_some() {
            return false;
        }
        // Keep 1×1 MPR alive until a digit or mouse choice commits the change.
        if self.mpr.is_some()
            && (!self.view_route.chooser_open()
                || self.mpr_from_grid()
                || !self.return_from_mpr_to_grid())
        {
            return false;
        }
        let changed = {
            let KddvApp {
                state, view_route, ..
            } = self;
            match state {
                ViewState::Directory(directory) => {
                    view_route.choose_layout(&mut directory.workspace, layout)
                }
                _ => {
                    view_route.cancel_chooser();
                    false
                }
            }
        };
        if changed {
            self.interrupt_holds_and_anchors(now);
            self.sync_route.reset();
            self.sync_alt_held = false;
            if matches!(self.state, ViewState::Directory(_)) {
                self.sync_directory_now(now, None);
            }
        }
        changed
    }

    pub(super) fn focus_view_place(&mut self, place: PlaceId, now: Duration) -> bool {
        if self.mpr.is_some()
            || self.mpr_pending.is_some()
            || self.pair.is_some()
            || self.pair_pending.is_some()
            || self.active_tool.is_some()
            || self.sync_setup.is_some()
        {
            return false;
        }
        let changed = {
            let KddvApp {
                state, view_route, ..
            } = self;
            match state {
                ViewState::Directory(directory) => {
                    view_route.focus_place(&mut directory.workspace, place)
                }
                _ => false,
            }
        };
        if changed {
            self.interrupt_holds_and_anchors(now);
            if matches!(&self.state, ViewState::Directory(directory) if directory.workspace.has_sync())
            {
                self.sync_directory_now(now, None);
            }
        }
        changed
    }

    pub(super) fn step_view_focus(&mut self, delta: i32, now: Duration) -> bool {
        if self.mpr.is_some()
            || self.pair.is_some()
            || self.pair_pending.is_some()
            || self.active_tool.is_some()
            || self.sync_setup.is_some()
        {
            return false;
        }
        let changed = {
            let KddvApp {
                state, view_route, ..
            } = self;
            match state {
                ViewState::Directory(directory) => {
                    view_route.focus_step(&mut directory.workspace, delta)
                }
                _ => false,
            }
        };
        if changed {
            self.interrupt_holds_and_anchors(now);
            if matches!(&self.state, ViewState::Directory(directory) if directory.workspace.has_sync())
            {
                self.sync_directory_now(now, None);
            }
        }
        changed
    }

    pub(super) fn toggle_view_expand(&mut self, now: Duration) -> bool {
        if self.mpr.is_some()
            || self.pair.is_some()
            || self.pair_pending.is_some()
            || self.active_tool.is_some()
            || self.sync_setup.is_some()
        {
            return false;
        }
        let changed = {
            let KddvApp {
                state, view_route, ..
            } = self;
            match state {
                ViewState::Directory(directory) => {
                    view_route.toggle_expand(&mut directory.workspace)
                }
                _ => false,
            }
        };
        if changed {
            self.interrupt_holds_and_anchors(now);
            if matches!(&self.state, ViewState::Directory(directory) if directory.workspace.has_sync())
            {
                self.sync_directory_now(now, None);
            }
        }
        changed
    }

    pub(super) fn activate_place_under_pointer(&mut self, now: Duration) -> bool {
        if !self.layout_commands_available()
            || self.mpr.is_some()
            || self.mpr_pending.is_some()
            || self.pair.is_some()
            || self.pair_pending.is_some()
            || self.active_tool.is_some()
            || self.sync_setup.is_some()
            || self.pointer_gesture.is_some()
            || self.view_route.captured().is_some()
        {
            return false;
        }
        let Some(pointer) = self.last_pointer_pos else {
            return false;
        };
        let Some(place) = self.place_at_pointer(pointer) else {
            return false;
        };
        self.focus_view_place(place, now)
    }

    pub(super) fn track_grid_click(&mut self, event: &egui::Event) {
        match event {
            egui::Event::PointerMoved(pos) => self.grid_click.moved(*pos),
            egui::Event::PointerButton {
                button: egui::PointerButton::Primary,
                modifiers,
                ..
            } if modifiers.is_none()
                && !self.w_held
                && self.active_tool.is_none()
                && self.mpr.is_none()
                && self.mpr_pending.is_none()
                && self.pair.is_none()
                && self.pair_pending.is_none() => {}
            egui::Event::PointerButton { .. }
            | egui::Event::PointerGone
            | egui::Event::MouseWheel { .. }
            | egui::Event::Key { pressed: true, .. }
            | egui::Event::WindowFocused(false) => self.grid_click = Default::default(),
            _ => {}
        }
    }

    /// Route a press to a control or the place under it. Modals, tools, MPR and
    /// modifiers take priority over grid routing.
    pub(super) fn route_grid_pointer_press(
        &mut self,
        pos: egui::Pos2,
        button: egui::PointerButton,
        modifiers: egui::Modifiers,
        now: Duration,
    ) -> GridPointerRoute {
        let point = [f64::from(pos.x), f64::from(pos.y)];
        if self.sync_setup.is_some() {
            if let Some(region) = self.pointer_region_at(point) {
                match region.kind {
                    PointerRegionKind::Action(PointerAction::AcceptAnchorSetup) => {
                        if button == egui::PointerButton::Primary {
                            let _ = self.accept_sync_anchor_point(now);
                        }
                        return GridPointerRoute::Consumed;
                    }
                    PointerRegionKind::Action(PointerAction::CancelAnchorSetup) => {
                        if button == egui::PointerButton::Primary {
                            let _ = self.cancel_sync_anchor_setup(now);
                        }
                        return GridPointerRoute::Consumed;
                    }
                    PointerRegionKind::Action(_) | PointerRegionKind::Blocked => {
                        return GridPointerRoute::Consumed;
                    }
                }
            }
            if button == egui::PointerButton::Primary {
                if self
                    .active_view_geometry()
                    .is_some_and(|geometry| geometry.area.contains(pos))
                {
                    return GridPointerRoute::Pass;
                }
                return GridPointerRoute::Consumed;
            }
            return GridPointerRoute::Pass;
        }
        if self.pair_pending.is_some() {
            let _ = self.route_pair_pointer_press(pos, button, now);
            return GridPointerRoute::Consumed;
        }
        if self.pair.is_some() {
            if self.active_tool.is_some() || modifiers.any() {
                return GridPointerRoute::Pass;
            }
            if let Some(consumed) = self.route_pair_pointer_press(pos, button, now) {
                return if consumed {
                    GridPointerRoute::Consumed
                } else {
                    GridPointerRoute::Pass
                };
            }
            return GridPointerRoute::Pass;
        }
        if self.mpr.is_some() {
            if self.active_tool.is_some() || modifiers.any() {
                return GridPointerRoute::Pass;
            }
            if let Some(region) = self.pointer_region_at(point) {
                match region.kind {
                    PointerRegionKind::Action(PointerAction::ReturnTo2D) => {
                        if button == egui::PointerButton::Primary {
                            self.return_from_mpr_to_grid();
                        }
                        return GridPointerRoute::Consumed;
                    }
                    PointerRegionKind::Action(
                        action @ (PointerAction::OpenMprSlabMenu
                        | PointerAction::MprSlabThicknessDown
                        | PointerAction::MprSlabThicknessUp),
                    ) => {
                        if button == egui::PointerButton::Primary {
                            self.apply_mpr_slab_pointer_action(action, now);
                        }
                        return GridPointerRoute::Consumed;
                    }
                    PointerRegionKind::Action(_) | PointerRegionKind::Blocked => {
                        return GridPointerRoute::Consumed;
                    }
                }
            }
            return GridPointerRoute::Pass;
        }
        if self.active_tool.is_some() || !self.layout_commands_available() {
            return GridPointerRoute::Pass;
        }
        if modifiers.any() {
            return GridPointerRoute::Pass;
        }
        if let Some(region) = self.pointer_region_at(point) {
            if matches!(
                region.kind,
                PointerRegionKind::Action(PointerAction::OpenSyncMenu)
            ) {
                if button == egui::PointerButton::Primary {
                    let _ = self.open_sync_menu(now);
                }
                return GridPointerRoute::Consumed;
            }
            return GridPointerRoute::Consumed;
        }
        if self.pointer_gesture.is_some() || self.view_route.captured().is_some() {
            return GridPointerRoute::Pass;
        }
        if !matches!(
            button,
            egui::PointerButton::Primary
                | egui::PointerButton::Secondary
                | egui::PointerButton::Middle
        ) {
            return GridPointerRoute::Pass;
        }
        let Some(place) = self.place_at_pointer(point) else {
            return GridPointerRoute::Pass;
        };
        if self.focus_view_place(place, now) {
            GridPointerRoute::Retargeted
        } else {
            GridPointerRoute::Pass
        }
    }

    pub(super) fn reset_view_geometry(&mut self) {
        self.view_geometry = None;
        self.view_geometries = [None; 4];
        self.view_geometry_layout = None;
        self.view_geometry_expanded = false;
        self.view_place_rects = None;
        self.pointer_map.clear();
        self.view_route.end_capture();
    }
}

impl KddvApp {
    /// Measurement/cache identity of one 2D place without consulting focus.
    /// Two places showing the same series frame share the same series/plane
    /// key; another series with equal geometry has its own series number.
    pub(super) fn frame_key_for_place(&self, place: PlaceId) -> Option<FrameKey> {
        if self.mpr.is_some() && self.mpr_owner_place() == Some(place) {
            return self.mpr_frame_key();
        }
        match &self.state {
            ViewState::Directory(directory) => {
                let shown = directory.workspace.place(place).session().shown()?;
                Some(FrameKey::Series {
                    generation: self.generation,
                    series: shown.position.series,
                    slice: shown.position.slice,
                })
            }
            _ if place == PlaceId::ONE => self.current_frame_key(),
            _ => None,
        }
    }

    /// Leave MPR through the existing series-switch rules after the requested
    /// series actually changed. A grid-origin MPR restores its saved grid
    /// context instead of collapsing the workspace.
    pub(super) fn apply_series_switch(&mut self, now: Duration) {
        let origin = self.mpr_origin();
        let left_mpr = self.mpr.is_some() || self.mpr_pending.is_some() || origin.is_some();
        if self.mpr.is_some() {
            let _ = self.restore_2d_from_mpr();
        }
        self.reset_mpr();
        if let (Some(origin), ViewState::Directory(directory)) = (origin, &mut self.state) {
            directory
                .workspace
                .restore_context(origin.place, origin.layout, origin.expanded);
        }
        if left_mpr {
            self.reset_view_geometry();
        }
        let was_slice = self.gestures.is_slice_active();
        self.reset_gestures();
        if was_slice {
            self.scroll_trace.end_hold(now, false);
        }
    }

    fn leave_pair_for_series_switch(&mut self) -> bool {
        if self.pair.is_some() {
            return self.return_from_pair_to_grid();
        }
        if self.pair_pending.is_some() {
            self.cancel_pair_preparation();
        }
        true
    }

    pub(super) fn commit_series_list(&mut self, key: &SeriesKey, now: Duration) {
        let Some(dialog) = self.series_list_modal.take() else {
            return;
        };
        self.cancel_thumbnail_work();
        let target = dialog.target;
        let pair_owned = self.pair.is_some() || self.pair_pending.is_some();
        if pair_owned && !self.leave_pair_for_series_switch() {
            return;
        }
        let mut grid_assignment = false;
        let mut focus_target = None;
        let mut link_ended = false;
        let mut suspended_assignment = false;
        let mpr_owner = self.mpr.is_some() || self.mpr_pending.is_some();
        let mpr_origin = self.mpr_origin();
        let changed = match &mut self.state {
            ViewState::Directory(directory) => {
                if directory.workspace.generation() != target.generation {
                    return;
                }
                let expanded = directory.workspace.expanded();
                let place = if mpr_owner {
                    mpr_origin
                        .map(|origin| origin.place)
                        .unwrap_or(target.place)
                } else {
                    target.place
                };
                if directory.workspace.place(place).assignment_revision()
                    != target.assignment_revision
                {
                    return;
                }
                let grid_mode =
                    !mpr_owner && (directory.workspace.layout() != Layout::Single || expanded);
                let was_empty = !directory.workspace.place(place).is_filled();
                let composition_change = grid_mode
                    && was_empty
                    && (directory.workspace.has_sync() || directory.workspace.has_suspended_sync());
                let mut suspended = false;
                if grid_mode {
                    if !was_empty
                        && directory.workspace.has_sync()
                        && directory.workspace.sync_is_member(place)
                    {
                        let same_series = directory
                            .workspace
                            .place(place)
                            .session()
                            .assigned_series()
                            .is_some_and(|index| {
                                directory.workspace.catalog().series.get(index).is_some_and(
                                    |series| {
                                        series.study_instance_uid == key.study_instance_uid
                                            && series.series_instance_uid == key.series_instance_uid
                                    },
                                )
                            });
                        if !same_series {
                            suspended = directory.workspace.suspend_sync_for_assignment(place);
                        }
                    }
                }
                let changed = if grid_mode {
                    directory.workspace.assign_series_key_transactional(
                        place,
                        &key.study_instance_uid,
                        &key.series_instance_uid,
                    )
                } else {
                    directory
                        .workspace
                        .place_mut(place)
                        .session_mut()
                        .select_series_key(&key.study_instance_uid, &key.series_instance_uid)
                };
                if changed {
                    grid_assignment = grid_mode;
                    if suspended {
                        suspended_assignment = true;
                    }
                    if composition_change {
                        // Filling an empty place changes the grid composition:
                        // end the old explicit group only after the change
                        // succeeded, so a refusal leaves it intact.
                        directory.workspace.disconnect_sync();
                        link_ended = true;
                    }
                    if grid_mode && !expanded && was_empty {
                        focus_target = Some(place);
                    }
                } else if suspended {
                    directory.workspace.cancel_suspended_sync(place);
                }
                changed
            }
            _ => false,
        };
        if !changed {
            return;
        }
        if link_ended || suspended_assignment {
            self.sync_route.reset();
            self.sync_alt_held = false;
            self.sync_alt_active = false;
        }
        if grid_assignment {
            if let Some(worker) = &self.decode_worker {
                let _ = worker.cancel_place(target.place);
            }
            self.sync_directory_now(now, None);
            self.resolve_sync_after_outcome(target.place, now);
            if let Some(place) = focus_target {
                if let ViewState::Directory(directory) = &mut self.state {
                    directory.workspace.focus_next_free_after(place);
                }
            }
        } else {
            self.apply_series_switch(now);
            if matches!(self.state, ViewState::Directory(_)) {
                self.sync_directory_now(now, None);
            }
        }
    }
}
