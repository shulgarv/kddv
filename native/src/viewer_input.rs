use super::*;

impl KddvApp {
    pub(super) fn process_viewer_events(
        &mut self,
        events: &[ViewerEvent],
        now: Duration,
    ) -> (bool, Option<u64>) {
        let mut changed = false;
        let mut owner = None;
        let directory_view = matches!(self.state, ViewState::Directory(_));
        for event in events {
            match *event {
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
                            ctrl,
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
                    // Any other key press breaks a pending `g` prefix.
                    self.gg_prefix = None;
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
                        && self.sync_correction_place_for(true).is_some()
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
                                    } else if self.gestures.is_active() {
                                        let was = self.gestures.is_slice_active();
                                        self.gestures.clear_active();
                                        if was {
                                            self.scroll_trace.end_hold(now, true);
                                        }
                                    }
                                } else if self.mpr.is_some() {
                                    if self.mpr_scroll(direction, step.steps) {
                                        changed = true;
                                    } else if self.gestures.is_active() {
                                        let was = self.gestures.is_slice_active();
                                        self.gestures.clear_active();
                                        if was {
                                            self.scroll_trace.end_hold(now, true);
                                        }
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
                                    } else if self.gestures.is_active() {
                                        // Boundary: stop the repeat instead of
                                        // spinning a repaint timer that can never
                                        // move the target.
                                        let was = self.gestures.is_slice_active();
                                        self.gestures.clear_active();
                                        if was {
                                            self.scroll_trace.end_hold(now, true);
                                        }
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
                                if !self.apply_tool_action(key, shift, step.steps) {
                                    self.gestures.clear_active();
                                }
                            }
                            GestureAction::MovePoint(dx, dy) => {
                                if self.mpr_move_plane(dx, dy, step.steps) {
                                    changed = true;
                                } else {
                                    self.gestures.clear_active();
                                }
                            }
                            GestureAction::Rotate(direction) => {
                                if self.mpr_rotate(direction, step.steps) {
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
                    if self.mpr.is_some() {
                        let reset = self.mpr_reset_orientation();
                        let was_slice = self.gestures.is_slice_active();
                        self.reset_gestures();
                        if was_slice {
                            self.scroll_trace.end_hold(now, false);
                        }
                        if reset {
                            self.flush_mpr_target();
                            changed = true;
                            owner = None;
                        }
                    }
                }
                ViewerEvent::FocusLost => {
                    // Commit the final requested target before clearing inputs.
                    self.flush_mpr_target();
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
                    if self.navigate_series_requested(delta) {
                        changed = true;
                        owner = None;
                        self.apply_series_switch(now);
                    }
                }
                ViewerEvent::WheelSlice(delta) => {
                    self.gg_prefix = None;
                    if self.w_held {
                        // While physical W is held the mouse belongs to W/C.
                        continue;
                    }
                    if let Some(place) = self.sync_correction_place() {
                        if self.adjust_correction_depth(place, delta) != 0 {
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
                    if self.w_held {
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
                    match command {
                        ToolCommand::Ruler => self.toggle_tool(ToolKind::Ruler, now),
                        ToolCommand::Ellipse => self.toggle_tool(ToolKind::Ellipse, now),
                        ToolCommand::CrossRuler => self.toggle_tool(ToolKind::CrossRuler, now),
                    };
                }
                ViewerEvent::ToolSpace => {
                    self.gg_prefix = None;
                    self.flush_mpr_target();
                    if self.space_keeps_ruler_priority() {
                        self.switch_tool_end();
                    } else {
                        self.fit_current_slice_camera();
                    }
                }
                ViewerEvent::CommitTool => {
                    self.gg_prefix = None;
                    self.flush_mpr_target();
                    let committed = self.commit_active_tool();
                    if !committed && self.active_tool.is_none() && self.mpr.is_none() {
                        self.toggle_view_expand(now);
                    }
                }
                ViewerEvent::DeleteLast => {
                    self.gg_prefix = None;
                    self.flush_mpr_target();
                    self.delete_last_measurement();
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
                        || blocked
                        || self.gestures.z_held()
                        || !matches!(self.state, ViewState::Directory(_))
                    {
                        self.gg_prefix = None;
                        continue;
                    }
                    if self.mpr.is_some() {
                        let was_slice = self.gestures.is_slice_active();
                        self.gestures.cancel_holds();
                        self.pointer_gesture = None;
                        self.last_middle_click = None;
                        if was_slice {
                            self.scroll_trace.end_hold(now, true);
                        }
                        if shift {
                            self.gg_prefix = None;
                            if self.mpr_jump_boundary(true) {
                                changed = true;
                                owner = None;
                            }
                            continue;
                        }
                        if let Some(start) = self.gg_prefix {
                            if now.checked_sub(start).is_some_and(|elapsed| {
                                elapsed <= Duration::from_millis(GG_PAIR_WINDOW_MS)
                            }) {
                                self.gg_prefix = None;
                                if self.mpr_jump_boundary(false) {
                                    changed = true;
                                    owner = None;
                                }
                            } else {
                                self.gg_prefix = Some(now);
                            }
                        } else {
                            self.gg_prefix = Some(now);
                        }
                        continue;
                    }
                    if shift {
                        // Shift+G jumps to the last slice immediately.
                        self.gg_prefix = None;
                        if self.jump_to_slice_boundary(true, now) {
                            if self.active_tool.is_some() {
                                self.reset_gestures();
                            }
                            changed = true;
                            owner = None;
                        }
                        continue;
                    }
                    if let Some(start) = self.gg_prefix {
                        if now.checked_sub(start).is_some_and(|elapsed| {
                            elapsed <= Duration::from_millis(GG_PAIR_WINDOW_MS)
                        }) {
                            self.gg_prefix = None;
                            if self.jump_to_slice_boundary(false, now) {
                                if self.active_tool.is_some() {
                                    self.reset_gestures();
                                }
                                changed = true;
                                owner = None;
                            }
                        } else {
                            // Expired pair: this G starts a new pair.
                            self.gg_prefix = Some(now);
                        }
                    } else {
                        self.gg_prefix = Some(now);
                    }
                }
            }
        }
        (changed, owner)
    }

    pub(super) fn process_pointer_events(&mut self, events: &[egui::Event], now: Duration) {
        let mut has_image = self.has_viewer_image();
        let mut geometry = self.active_view_geometry();
        let mut slice_changed = false;
        for event in events {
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
                    // Physical W (Ц on the Russian layout) owns the mouse
                    // while held. Repeats never start or resume the gesture.
                    if physical_key.unwrap_or(*key) != egui::Key::W || *repeat {
                        continue;
                    }
                    if self.sync_setup.is_some() {
                        continue;
                    }
                    if *pressed {
                        self.flush_mpr_target();
                        // Pressing W cancels any mouse gesture already begun so
                        // movement cannot zoom/pan/scroll and correct W/C at once.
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
                        self.w_held = true;
                        self.w_anchor = None;
                        self.begin_pointer_capture();
                        if let (Some(geometry), Some(pointer)) = (geometry, self.last_pointer_pos) {
                            let pos = egui::pos2(pointer[0] as f32, pointer[1] as f32);
                            if geometry.area.contains(pos) {
                                self.w_anchor = Some(WindowDragAnchor {
                                    pointer,
                                    base: self.current_window_values(),
                                });
                            }
                        }
                    } else {
                        self.w_held = false;
                        self.w_anchor = None;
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
                    if self.w_held {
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
                    if *pressed && self.mpr_activate_panel_at(*pos).is_some() {
                        geometry = self.active_view_geometry();
                    }
                    let Some(geometry) = geometry else {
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
                                                        | ToolDraft::CrossRuler(_) => {}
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
                                            self.tool_drag = Some(ToolDragState::EllipseMove {
                                                start_center: ellipse.center,
                                                start_pixel: pixel,
                                            });
                                            self.pointer_gesture = Some(PointerGesture::ToolDrag);
                                        }
                                        continue;
                                    }
                                    ToolKind::CrossRuler => continue,
                                }
                            } else if !tool_active
                                && self.pointer_gesture.is_none()
                                && modifiers.is_none()
                                && geometry.area.contains(*pos)
                                && self.slice_drag_context().is_some()
                            {
                                if self.mpr.is_none() && self.mpr_pending.is_none() {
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
                                if self.grid_click.release(*pos, now)
                                    && self.toggle_view_expand(now)
                                {
                                    self.reset_view_geometry();
                                    break;
                                }
                            }
                            self.mpr_clear_pointer_panel();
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
                                self.pointer_gesture = Some(PointerGesture::Zoom {
                                    anchor,
                                    start_camera: self.camera(),
                                    start_pointer: [f64::from(pos.x), f64::from(pos.y)],
                                    linked,
                                });
                            }
                        }
                        (egui::PointerButton::Secondary, false) => {
                            if matches!(self.pointer_gesture, Some(PointerGesture::Zoom { .. })) {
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
                            ) {
                                self.pointer_gesture = None;
                            } else if let Some(PointerGesture::Pan { start_pointer, .. }) =
                                self.pointer_gesture
                            {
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
                            self.end_pointer_capture();
                        }
                        _ => {}
                    }
                }
                egui::Event::PointerMoved(pos) => {
                    let pointer = [f64::from(pos.x), f64::from(pos.y)];
                    self.last_pointer_pos = Some(pointer);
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
                        }
                    }
                    let Some(gesture) = self.pointer_gesture else {
                        continue;
                    };
                    let Some(geometry) = geometry else {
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
                            }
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
                            }
                        }
                        PointerGesture::Scroll { last_y, remainder } => {
                            if self.apply_slice_drag_move(pointer[1], geometry, last_y, remainder) {
                                self.grid_click = Default::default();
                                slice_changed = true;
                            }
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
                    self.pointer_gesture = None;
                    self.tool_drag = None;
                    self.last_middle_click = None;
                    self.w_anchor = None;
                    self.end_pointer_capture();
                    self.mpr_clear_pointer_panel();
                    if matches!(event, egui::Event::PointerGone) {
                        // Pausing while the pointer is out of the window keeps
                        // W physically held; returning inside re-anchors.
                        self.last_pointer_pos = None;
                    } else {
                        self.w_held = false;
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
        let on_path =
            matches!(&self.state, ViewState::Directory(d) if d.session().pending_on_drag_path());
        // MPR never decodes during a drag; its deferred target is flushed once
        // at the end of the update, so only the 2D path syncs here.
        if self.mpr.is_none() && ((on_path && !dragging) || (slice_changed && !on_path)) {
            self.sync_directory_now(now, None);
        }
    }
}
