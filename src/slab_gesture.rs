//! X only modifies thickness keys and vertical mouse movement.
use super::*;
use kddv_native::mpr_view::MprSlabMode;

#[derive(Default)]
pub(super) struct SlabHold {
    used: bool,
    repeat: Option<(egui::Key, Duration)>,
    drag_y: Option<f32>,
}

impl KddvApp {
    pub(super) fn open_layer_menu(&mut self, now: Duration) -> bool {
        if self.pair.is_some() {
            self.open_pair_slab_dialog(now)
        } else if self.mpr.is_some() {
            self.open_mpr_slab_dialog(now)
        } else {
            self.open_slab_entry_dialog(now)
        }
    }

    fn change_layer(&mut self, steps: i32, now: Duration) {
        use MprSlabMode::{Mip, Normal};
        let (mode, current) = if let Some(pair) = &self.pair {
            (pair.slab_mode(), pair.slab_thickness_mm())
        } else if let Some(ui) = self.mpr.as_ref().or(self.mpr_prepared_ui.as_deref()) {
            (ui.view.slab_mode(), ui.view.slab_thickness_mm())
        } else if let Some(entry) = self.mpr_pending.and_then(|p| p.slab_entry) {
            (entry.mode, entry.thickness_mm)
        } else {
            (Normal, 0.0)
        };
        let base = if mode == Normal { 0.0 } else { current };
        let mm = base + 0.5 * f64::from(steps);
        if mm < 0.5 {
            if mode != Normal && !self.cancel_mpr_preparation() {
                if self.pair.is_some() {
                    self.set_pair_slab_mode(Normal);
                } else {
                    self.set_mpr_slab_mode(Normal);
                }
            }
            return;
        }
        let mm = mm.min(100.0);
        let mode = if mode == Normal { Mip } else { mode };
        // Keep the 2D loader and its original centre; only replace its target.
        if let Some(entry) = self
            .mpr_pending
            .as_mut()
            .and_then(|p| p.slab_entry.as_mut())
        {
            entry.thickness_mm = mm;
            return;
        }
        if self.mpr_prepared_ui.is_some() {
            let (slot, values) = (self.window_slot(), self.current_window_values());
            if let Some(ui) = self.mpr_prepared_ui.as_mut() {
                let _ = ui.view.set_slab_thickness_mm(mm);
                if let Err(failure) = ui.sync_frames(slot, values) {
                    self.cancel_mpr_preparation();
                    self.mpr_notice = Some(failure.message);
                }
            }
            return;
        }
        if self.pair.is_none() && self.mpr.is_none() && !self.open_slab_entry_dialog(now) {
            return;
        }
        let mut choice = MprSlabDialog::for_source_slab();
        choice.mode = mode;
        choice.set_thickness(mm);
        if let Some(pair) = &mut self.pair {
            pair.slab_dialog = Some(choice);
            self.commit_pair_slab_dialog();
        } else if let Some(ui) = &mut self.mpr {
            ui.slab_dialog = Some(choice);
            self.commit_mpr_slab_dialog();
        } else {
            self.slab_entry_dialog = Some(choice);
            self.commit_slab_entry_dialog();
        }
    }

    pub(super) fn handle_layer_hold(
        &mut self,
        events: &[egui::Event],
        now: Duration,
        ctx: &egui::Context,
    ) -> bool {
        use egui::{Event, Key, PointerButton};
        if self.slab_hold.is_none() && !plain_key_pressed_once(events, Key::X) {
            return false;
        }
        if self.pair_correction_active()
            || self.pair_pending.is_some()
            || self.sync_route.correction_latched().is_some()
            || self.active_tool.is_some()
            || !matches!(self.state, ViewState::Directory(_))
            || (self.mpr_pending.is_some()
                && self.mpr_prepared_ui.is_none()
                && self.mpr_pending.is_some_and(|p| p.slab_entry.is_none()))
        {
            self.slab_hold = None;
            return false;
        }
        let mut hold = self.slab_hold.take();
        let mut steps = 0;
        let direction = |key| if key == Key::K { 1 } else { -1 };
        for event in events {
            match event {
                Event::WindowFocused(false) | Event::PointerGone => {
                    self.reset_gestures();
                    return true;
                }
                Event::Key {
                    key,
                    physical_key,
                    pressed,
                    repeat,
                    modifiers,
                    ..
                } => {
                    let key = physical_key.unwrap_or(*key);
                    if key == Key::X {
                        if *pressed && !*repeat && modifiers.is_none() {
                            self.stop_gestures_for_modal(now);
                            self.activate_place_under_pointer(now);
                            let drag_y = self.last_pointer_pos.and_then(|[x, y]| {
                                let pos = egui::pos2(x as f32, y as f32);
                                self.active_view_geometry()?
                                    .area
                                    .contains(pos)
                                    .then_some(pos.y)
                            });
                            hold = Some(SlabHold {
                                drag_y,
                                ..Default::default()
                            });
                        } else if !*pressed {
                            hold = None;
                        }
                    } else if let Some(h) = &mut hold {
                        if matches!(key, Key::J | Key::K) {
                            if *pressed && !*repeat {
                                h.used = true;
                                steps += direction(key);
                                h.repeat = Some((key, now + Duration::from_millis(300)));
                            } else if !*pressed && h.repeat.is_some_and(|(k, _)| k == key) {
                                h.repeat = None;
                            }
                        } else if *pressed && !*repeat {
                            return h.used;
                        }
                    }
                }
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    ..
                } => {
                    if let Some(h) = &mut hold {
                        h.used = true;
                        h.drag_y = self
                            .active_view_geometry()
                            .filter(|g| g.area.contains(*pos))
                            .map(|_| pos.y);
                    }
                }
                Event::PointerMoved(pos) => {
                    self.last_pointer_pos = Some([f64::from(pos.x), f64::from(pos.y)]);
                    if let Some(h) = &mut hold {
                        if h.drag_y.is_none()
                            && !self
                                .active_view_geometry()
                                .is_some_and(|g| g.area.contains(*pos))
                        {
                            continue;
                        }
                        let y = h.drag_y.get_or_insert(pos.y);
                        let count = ((*y - pos.y) / 4.0).trunc() as i32;
                        h.used |= count != 0;
                        *y -= count as f32 * 4.0;
                        steps += count;
                    }
                }
                _ => {}
            }
        }
        if let Some((key, next)) = hold.as_mut().and_then(|h| h.repeat.as_mut()) {
            if now >= *next {
                steps += direction(*key);
                *next = now + Duration::from_millis(50);
            }
            ctx.request_repaint_after(next.saturating_sub(now));
        }
        if steps != 0 {
            self.change_layer(steps, now);
        }
        self.slab_hold = hold;
        true
    }
}
