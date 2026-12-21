//! Cursor auto-hide over the image viewport (N11d).
//!
//! The timer is a pure monotonic state machine; the UI only feeds it the
//! current `Duration`, the F12 setting and whether hiding is currently
//! allowed. It never repaints continuously: the caller schedules one wake-up
//! for the returned deadline and hides the pointer on that frame.

use super::*;

/// Idle interval before the pointer is hidden.
pub(super) const CURSOR_HIDE_DELAY: Duration = Duration::from_millis(1000);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CursorFrame {
    pub(super) hidden: bool,
    /// One wake-up delay for the next deadline; never a continuous repaint.
    pub(super) repaint_after: Option<Duration>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct CursorAutoHide {
    hidden: bool,
    deadline: Option<Duration>,
    applied_hidden: bool,
}

impl CursorAutoHide {
    pub(super) fn hidden(&self) -> bool {
        self.hidden
    }

    pub(super) fn deadline(&self) -> Option<Duration> {
        self.deadline
    }

    /// Apply the OS cursor visibility explicitly on every state transition,
    /// in addition to egui's per-frame cursor icon.
    pub(super) fn apply_visibility(&mut self, ctx: &egui::Context, hidden: bool) {
        if self.applied_hidden != hidden {
            ctx.send_viewport_cmd(egui::ViewportCommand::CursorVisible(!hidden));
            self.applied_hidden = hidden;
        }
        if hidden {
            ctx.set_cursor_icon(egui::CursorIcon::None);
        }
    }

    /// One update at monotonic time `now`.
    ///
    /// `enabled` is the persisted F12 setting. `can_hide` is true only while
    /// the pointer is over an unobstructed viewer panel, the window is
    /// focused, no modal is open and no button/manual gesture is held.
    /// `mouse_activity` covers mouse movement, button presses/releases and
    /// wheel events; keyboard events deliberately do not reach this flag.
    pub(super) fn update(
        &mut self,
        now: Duration,
        enabled: bool,
        can_hide: bool,
        mouse_activity: bool,
    ) -> CursorFrame {
        if !enabled || !can_hide {
            self.hidden = false;
            self.deadline = None;
            return CursorFrame {
                hidden: false,
                repaint_after: None,
            };
        }
        if mouse_activity {
            self.hidden = false;
            self.deadline = Some(now + CURSOR_HIDE_DELAY);
            return CursorFrame {
                hidden: false,
                repaint_after: Some(CURSOR_HIDE_DELAY),
            };
        }
        if self.hidden {
            self.deadline = None;
            return CursorFrame {
                hidden: true,
                repaint_after: None,
            };
        }
        match self.deadline {
            None => {
                self.deadline = Some(now + CURSOR_HIDE_DELAY);
                CursorFrame {
                    hidden: false,
                    repaint_after: Some(CURSOR_HIDE_DELAY),
                }
            }
            Some(deadline) if now >= deadline => {
                self.hidden = true;
                self.deadline = None;
                CursorFrame {
                    hidden: true,
                    repaint_after: None,
                }
            }
            Some(deadline) => CursorFrame {
                hidden: false,
                repaint_after: Some(deadline.saturating_sub(now)),
            },
        }
    }
}

/// Only pointer movement, buttons and the wheel reset the cursor countdown.
/// Raw device motion without a pointer move must not keep the cursor visible.
pub(super) fn cursor_mouse_activity(events: &[egui::Event]) -> bool {
    events.iter().any(|event| match event {
        egui::Event::PointerMoved(_) | egui::Event::PointerButton { .. } => true,
        egui::Event::MouseWheel { delta, .. } => *delta != egui::Vec2::ZERO,
        _ => false,
    })
}

/// Prefer the per-viewport focus flag refreshed by the backend; RawInput's
/// global flag can remain stale on some window managers.
pub(super) fn cursor_focus(ctx: &egui::Context) -> bool {
    ctx.input(|input| input.viewport().focused.unwrap_or(input.focused))
}

impl KddvApp {
    fn viewer_modal_open(&self) -> bool {
        self.help_modal.is_some() || self.settings_modal.is_some() || self.windows_modal.is_some()
    }

    /// The pointer must be inside a visible image panel, not merely inside
    /// the window or a modal overlay.
    pub(super) fn pointer_over_view_area(&self, pointer: [f64; 2]) -> bool {
        let pos = egui::pos2(pointer[0] as f32, pointer[1] as f32);
        if !matches!(
            self.state,
            ViewState::Synthetic(_) | ViewState::Image(_) | ViewState::Directory(_)
        ) {
            return false;
        }
        if let Some(mpr) = &self.mpr {
            if mpr.layout.is_triptych() {
                return self
                    .mpr_panel_geometries_for_input()
                    .iter()
                    .flatten()
                    .any(|geometry| geometry.area.contains(pos));
            }
        }
        self.view_geometry
            .is_some_and(|geometry| geometry.area.contains(pos))
    }

    pub(super) fn cursor_can_hide(
        &self,
        pointer: Option<[f64; 2]>,
        focused: bool,
        pointer_down: bool,
    ) -> bool {
        if !focused
            || pointer_down
            || self.w_held
            || self.z_mouse_held
            || self.slab_hold.is_some()
            || self.pointer_gesture.is_some()
            || self.tool_drag.is_some()
            || self.viewer_modal_open()
            || !self.has_viewer_image()
        {
            return false;
        }
        let Some(pointer) = pointer else {
            return false;
        };
        self.pointer_over_view_area(pointer)
    }

    /// Update the auto-hide timer and apply its cursor/repaint result to egui.
    pub(super) fn update_cursor_idle(
        &mut self,
        ctx: &egui::Context,
        now: Duration,
        events: &[egui::Event],
        focused: bool,
        pointer_down: bool,
    ) -> CursorFrame {
        let enabled = self.viewer_settings.hide_cursor;
        let can_hide = self.cursor_can_hide(self.last_pointer_pos, focused, pointer_down);
        let activity = cursor_mouse_activity(events);
        let frame = self
            .cursor_auto_hide
            .update(now, enabled, can_hide, activity);
        self.cursor_auto_hide.apply_visibility(ctx, frame.hidden);
        if let Some(wait) = frame.repaint_after {
            if !wait.is_zero() {
                ctx.request_repaint_after(wait);
            }
        }
        frame
    }
}
