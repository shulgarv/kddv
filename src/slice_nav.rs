//! Slice and series navigation, including drag accumulation and boundaries.

use super::*;

impl KddvApp {
    pub(super) fn navigate_slice_requested(&mut self, delta: i32) -> i32 {
        let setup_place = self.sync_setup.as_ref().map(SyncSetupDraft::current_place);
        if let ViewState::Directory(directory) = &mut self.state {
            if let Some(place) = setup_place {
                let session = directory.workspace.place_mut(place).session_mut();
                let before = session.requested();
                session.navigate_slice(delta);
                return before
                    .zip(session.requested())
                    .map_or(0, |(a, b)| (b.slice as i64 - a.slice as i64) as i32);
            }
            if let Some(moved) = directory.workspace.sync_step_from_active(delta) {
                return moved;
            }
            let session = directory.session_mut();
            let before = session.requested();
            session.navigate_slice(delta);
            before
                .zip(session.requested())
                .map_or(0, |(a, b)| (b.slice as i64 - a.slice as i64) as i32)
        } else {
            0
        }
    }

    /// Slice dragging works only on a shown series image whose requested
    /// series matches the shown one: an unfinished series switch must not
    /// start a drag against the old series still on screen.
    pub(super) fn slice_drag_context(&self) -> Option<(usize, usize)> {
        if let Some(mpr) = &self.mpr {
            let projection = mpr.view.active_projection();
            return Some((
                mpr.view.plane_dimension(projection),
                mpr.view.active_plane_index(),
            ));
        }
        let ViewState::Directory(directory) = &self.state else {
            return None;
        };
        if self.sync_setup.is_none() {
            let active = directory.workspace.active();
            if directory.workspace.sync_is_member(active) {
                if let Some(context) = directory.workspace.sync_slice_drag_context(active) {
                    return Some(context);
                }
            }
        }
        directory.active_view()?;
        let requested = directory.session().requested()?;
        if let Some(shown) = directory.session().shown() {
            if shown.position.series != requested.series {
                return None;
            }
        }
        let slice_count = directory.session().series_frame_count(requested.series);
        if slice_count == 0 {
            return None;
        }
        Some((slice_count, requested.slice))
    }

    pub(super) fn requested_slice_at_boundary(&self, slice_count: usize) -> bool {
        let ViewState::Directory(directory) = &self.state else {
            return false;
        };
        directory
            .session()
            .requested()
            .is_some_and(|position| position.slice == 0 || position.slice + 1 >= slice_count)
    }

    /// Slice drag shares the threshold and accumulation helper with the pair
    /// drag, but requested-target and boundary remainder rules stay per mode.
    pub(super) fn apply_slice_drag_move(
        &mut self,
        mut pointer_y: f64,
        geometry: ViewGeometry,
        mut last_y: f64,
        mut remainder: f64,
        remaining: &mut &[egui::Event],
    ) -> bool {
        let dy = last_y - pointer_y;
        if let Some(changed) = self.pair_slice_drag_move(pointer_y, geometry, dy, remainder) {
            return changed;
        }
        let Some((slice_count, current_slice)) = self.slice_drag_context() else {
            self.pointer_gesture = None;
            return false;
        };
        if self.mpr.as_ref().is_some_and(|mpr| mpr.view.is_oblique()) {
            // Oblique drag uses the active panel's local normal in physical
            // coordinates: the nearest base-plane index can stay unchanged
            // even when the common point really moved.
            let threshold = slice_drag_threshold(f64::from(geometry.area.height()), slice_count);
            let (steps, rest) = if !dy.is_finite() || slice_count == 0 {
                (0, 0.0)
            } else {
                accumulate_slice_drag(remainder, dy, threshold)
            };
            let mut new_remainder = rest;
            let mut changed = false;
            if steps != 0 {
                let before = self
                    .mpr
                    .as_ref()
                    .map(|mpr| mpr.view.point_patient())
                    .unwrap_or([0.0; 3]);
                let moved_any = self.mpr_scroll(steps, 1);
                let after = self
                    .mpr
                    .as_ref()
                    .map(|mpr| mpr.view.point_patient())
                    .unwrap_or(before);
                if !moved_any || after == before {
                    new_remainder = 0.0;
                } else {
                    changed = true;
                    if let Some(ranges) = self
                        .mpr
                        .as_ref()
                        .and_then(|mpr| mpr.view.active_movement_ranges())
                    {
                        let at_boundary = if steps > 0 {
                            ranges.normal.1 <= 1e-9
                        } else {
                            ranges.normal.0 >= -1e-9
                        };
                        if at_boundary {
                            new_remainder = 0.0;
                        }
                    }
                }
            }
            self.pointer_gesture = Some(PointerGesture::Scroll {
                last_y: pointer_y,
                remainder: new_remainder,
            });
            return changed;
        }
        if let Some(mpr) = &self.mpr {
            // For a straight slab, fold consecutive moves in index space. Keep
            // every threshold crossing and edge reset, but update the patient
            // point and the worker's deferred target only once per burst.
            let batch = mpr.view.slab_spec().is_some() && self.active_tool.is_none();
            let threshold = slice_drag_threshold(f64::from(geometry.area.height()), slice_count);
            let mut target = current_slice;
            loop {
                let dy = last_y - pointer_y;
                if slice_count <= 1
                    || (target == 0 && dy < 0.0)
                    || (target + 1 >= slice_count && dy > 0.0)
                {
                    remainder = 0.0;
                } else {
                    let (steps, rest) = accumulate_slice_drag(remainder, dy, threshold);
                    target = target
                        .saturating_add_signed(steps as isize)
                        .min(slice_count - 1);
                    remainder = if steps != 0 && (target == 0 || target + 1 == slice_count) {
                        0.0
                    } else {
                        rest
                    };
                }
                last_y = pointer_y;
                if !batch {
                    break;
                }
                let [egui::Event::PointerMoved(pos), rest @ ..] = *remaining else {
                    break;
                };
                *remaining = rest;
                self.grid_click.moved(*pos);
                pointer_y = f64::from(pos.y);
                self.last_pointer_pos = Some([f64::from(pos.x), pointer_y]);
            }
            let delta = target as i64 - current_slice as i64;
            let changed = delta != 0 && self.mpr_scroll(delta as i32, 1);
            if delta != 0 && !changed {
                remainder = 0.0;
            }
            self.pointer_gesture = Some(PointerGesture::Scroll { last_y, remainder });
            return changed;
        }
        let mut steps = 0;
        let at_first = current_slice == 0;
        let at_last = current_slice + 1 >= slice_count;
        let mut new_remainder = if !dy.is_finite() || slice_count <= 1 {
            0.0
        } else if (at_last && dy > 0.0) || (at_first && dy < 0.0) {
            // Beyond the series boundary keep no debt, so reversing direction
            // takes effect after one threshold again.
            0.0
        } else {
            let threshold = slice_drag_threshold(f64::from(geometry.area.height()), slice_count);
            let (computed, rest) = accumulate_slice_drag(remainder, dy, threshold);
            steps = computed;
            rest
        };
        let mut changed = false;
        if steps != 0 {
            let moved = self.navigate_slice_requested(steps);
            if moved == 0 {
                new_remainder = 0.0;
            } else {
                changed = true;
                if moved != steps || self.requested_slice_at_boundary(slice_count) {
                    new_remainder = 0.0;
                }
            }
        }
        self.pointer_gesture = Some(PointerGesture::Scroll {
            last_y: pointer_y,
            remainder: new_remainder,
        });
        changed
    }

    /// Jump to the first/last slice of the requested series in one Session
    /// change. Cancels repetition and pointer capture, finishes the active
    /// trace hold, and leaves camera, W/C, info row and modifier state alone.
    pub(super) fn jump_to_slice_boundary(&mut self, last: bool, now: Duration) -> bool {
        let was_slice = self.gestures.is_slice_active();
        self.gestures.cancel_holds();
        self.pointer_gesture = None;
        self.last_middle_click = None;
        if was_slice {
            self.scroll_trace.end_hold(now, true);
        }
        if let ViewState::Directory(directory) = &mut self.state {
            let active = directory.workspace.active();
            if self.sync_setup.is_none() && directory.workspace.sync_is_member(active) {
                if let Some(changed) = directory.workspace.sync_jump_boundary(active, last) {
                    return changed;
                }
            }
            directory.session_mut().navigate_slice_boundary(last)
        } else {
            false
        }
    }

    /// Jump to one exact series/slice of the active 2D place. Linked grid
    /// members are disconnected by the caller path because this is a
    /// per-window measurement target, not a common scroll step.
    pub(super) fn navigate_to_series_slice(
        &mut self,
        series: usize,
        slice: usize,
        now: Duration,
    ) -> bool {
        if self.mpr.is_some()
            || self.pair.is_some()
            || self.pair_pending.is_some()
            || self.sync_setup.is_some()
        {
            return false;
        }
        let was_slice = self.gestures.is_slice_active();
        self.gestures.cancel_holds();
        self.pointer_gesture = None;
        self.last_middle_click = None;
        if was_slice {
            self.scroll_trace.end_hold(now, true);
        }
        let (changed, was_member) = if let ViewState::Directory(directory) = &mut self.state {
            let active = directory.workspace.active();
            let was_member =
                directory.workspace.has_sync() && directory.workspace.sync_is_member(active);
            let changed = directory
                .workspace
                .place_mut(active)
                .session_mut()
                .navigate_to_position(series, slice);
            if changed && was_member {
                directory.workspace.disconnect_sync();
            }
            (changed, was_member)
        } else {
            (false, false)
        };
        if changed && was_member {
            self.sync_route.reset();
            self.sync_alt_held = false;
            self.sync_alt_active = false;
        }
        changed
    }

    pub(super) fn navigate_series_requested(&mut self, delta: i32) -> bool {
        if self.pair.is_some() || self.pair_pending.is_some() {
            return false;
        }
        let mpr_active = self.mpr.is_some();
        let owner = self.mpr_origin().map(|origin| origin.place);
        let (changed, was_member) = if let ViewState::Directory(directory) = &mut self.state {
            let place = if mpr_active {
                owner.unwrap_or_else(|| directory.workspace.active())
            } else {
                directory.workspace.active()
            };
            let was_member = !mpr_active
                && directory.workspace.has_sync()
                && directory.workspace.sync_is_member(place);
            let changed = directory
                .workspace
                .place_mut(place)
                .session_mut()
                .navigate_series(delta);
            if changed && was_member {
                directory.workspace.disconnect_sync();
            }
            (changed, was_member)
        } else {
            (false, false)
        };
        if changed && was_member {
            self.sync_route.reset();
            self.sync_alt_held = false;
            self.sync_alt_active = false;
        }
        changed
    }
}
