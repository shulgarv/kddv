//! Keyboard and modifier gestures for the 2D viewer: slice scrolling, held-Z
//! zoom and Ctrl pan. Timing and repeat scheduling are shared with
//! `scroll::HoldMachine`; this layer only maps keys and modes to actions.

use std::time::Duration;

use crate::scroll::{HoldMachine, HoldStep, ScrollTiming};

/// Physical viewer keys that can start or end a held gesture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ViewerKey {
    J,
    K,
    ArrowDown,
    ArrowUp,
    H,
    L,
    Z,
    ZoomIn,
    ZoomOut,
}

/// What a held gesture does on each step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GestureAction {
    /// Slice delta in the current series (`J`/`ArrowUp` -1, `K`/`ArrowDown` +1).
    Slice(i32),
    /// Zoom direction in ordinary KDDV terms: +1 zooms in, -1 zooms out.
    Zoom(i32),
    /// Image-only pan in logical screen points: `dx`, `dy` (y down).
    Pan(i32, i32),
}

/// Input to the pure gesture controller. System key repeats are filtered by
/// the caller and never reach `Press`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GestureInput {
    Press {
        key: ViewerKey,
        shift: bool,
        ctrl: bool,
        blocked: bool,
    },
    Release(ViewerKey),
    Modifiers {
        shift: bool,
        ctrl: bool,
        blocked: bool,
    },
    FocusLost,
    Reset,
}

/// One accepted step group: `steps` intervals folded into `action`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GestureStep {
    pub action: GestureAction,
    pub steps: u32,
    pub coalesced: u32,
}

pub struct GestureController {
    machine: HoldMachine<ViewerKey, GestureAction>,
    z_held: bool,
    ctrl_held: bool,
    blocked: bool,
}

impl Default for GestureController {
    fn default() -> Self {
        Self::new(ScrollTiming::default())
    }
}

impl GestureController {
    pub fn new(timing: ScrollTiming) -> Self {
        Self {
            machine: HoldMachine::new(timing),
            z_held: false,
            ctrl_held: false,
            blocked: false,
        }
    }

    pub fn set_timing(&mut self, timing: ScrollTiming, now: Duration) {
        self.machine.set_timing(timing, now);
    }

    pub fn timing(&self) -> ScrollTiming {
        self.machine.timing()
    }

    pub fn is_active(&self) -> bool {
        self.machine.is_active()
    }

    pub fn is_slice_active(&self) -> bool {
        matches!(self.machine.active_action(), Some(GestureAction::Slice(_)))
    }

    pub fn active_key(&self) -> Option<ViewerKey> {
        self.machine.active_key()
    }

    pub fn active_action(&self) -> Option<GestureAction> {
        self.machine.active_action()
    }

    pub fn next_due(&self) -> Option<Duration> {
        self.machine.next_due()
    }

    pub fn z_held(&self) -> bool {
        self.z_held
    }

    pub fn clear_active(&mut self) {
        self.machine.clear_active();
    }

    pub fn reset(&mut self) {
        self.machine.reset();
        self.z_held = false;
        self.ctrl_held = false;
        self.blocked = false;
    }

    fn sync_modifiers(&mut self, shift: bool, ctrl: bool, blocked: bool, now: Duration) {
        let mode_changed = ctrl != self.ctrl_held || blocked != self.blocked;
        self.ctrl_held = ctrl;
        self.blocked = blocked;
        if mode_changed {
            // A mode switch invalidates the old gesture so releasing the
            // modifier or its key cannot produce a stray slice step.
            self.machine.clear_gesture();
        }
        self.machine.modifiers(shift, self.blocked, now);
    }

    pub fn handle(&mut self, input: GestureInput, now: Duration) -> Option<GestureStep> {
        match input {
            GestureInput::Press {
                key,
                shift,
                ctrl,
                blocked,
            } => {
                self.sync_modifiers(shift, ctrl, blocked, now);
                if key == ViewerKey::Z {
                    if self.ctrl_held || self.blocked {
                        return None;
                    }
                    if !self.z_held {
                        self.z_held = true;
                        self.machine.clear_gesture();
                    }
                    return None;
                }
                if self.blocked {
                    return None;
                }
                let action = if self.ctrl_held {
                    match key {
                        ViewerKey::H => Some(GestureAction::Pan(-1, 0)),
                        ViewerKey::J => Some(GestureAction::Pan(0, 1)),
                        ViewerKey::K => Some(GestureAction::Pan(0, -1)),
                        ViewerKey::L => Some(GestureAction::Pan(1, 0)),
                        _ => None,
                    }
                } else if self.z_held {
                    // Ordinary KDDV zoom directions, not the inverted native
                    // slice direction: J/ArrowDown zoom in, K/ArrowUp zoom out.
                    match key {
                        ViewerKey::J | ViewerKey::ArrowDown | ViewerKey::ZoomIn => {
                            Some(GestureAction::Zoom(1))
                        }
                        ViewerKey::K | ViewerKey::ArrowUp | ViewerKey::ZoomOut => {
                            Some(GestureAction::Zoom(-1))
                        }
                        ViewerKey::H | ViewerKey::L | ViewerKey::Z => None,
                    }
                } else {
                    match key {
                        // Native slice order after 85b33ad: J is previous (-1).
                        ViewerKey::J | ViewerKey::ArrowUp => Some(GestureAction::Slice(-1)),
                        ViewerKey::K | ViewerKey::ArrowDown => Some(GestureAction::Slice(1)),
                        ViewerKey::ZoomIn => Some(GestureAction::Zoom(1)),
                        ViewerKey::ZoomOut => Some(GestureAction::Zoom(-1)),
                        ViewerKey::H | ViewerKey::L | ViewerKey::Z => None,
                    }
                };
                let action = action?;
                self.machine
                    .press(key, action, shift, self.blocked, now)
                    .map(map_step)
            }
            GestureInput::Release(key) => {
                if key == ViewerKey::Z {
                    if self.z_held {
                        self.z_held = false;
                        self.machine.clear_gesture();
                    }
                } else {
                    self.machine.release(key, now);
                }
                None
            }
            GestureInput::Modifiers {
                shift,
                ctrl,
                blocked,
            } => {
                self.sync_modifiers(shift, ctrl, blocked, now);
                None
            }
            GestureInput::FocusLost | GestureInput::Reset => {
                self.reset();
                None
            }
        }
    }

    pub fn poll(&mut self, now: Duration) -> Option<GestureStep> {
        self.machine.poll(now).map(map_step)
    }
}

fn map_step(step: HoldStep<GestureAction>) -> GestureStep {
    GestureStep {
        action: step.action,
        steps: step.steps,
        coalesced: step.coalesced,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    fn press(
        controller: &mut GestureController,
        key: ViewerKey,
        now: Duration,
    ) -> Option<GestureAction> {
        controller
            .handle(
                GestureInput::Press {
                    key,
                    shift: false,
                    ctrl: false,
                    blocked: false,
                },
                now,
            )
            .map(|step| step.action)
    }

    fn press_ctrl(
        controller: &mut GestureController,
        key: ViewerKey,
        now: Duration,
    ) -> Option<GestureAction> {
        controller
            .handle(
                GestureInput::Press {
                    key,
                    shift: false,
                    ctrl: true,
                    blocked: false,
                },
                now,
            )
            .map(|step| step.action)
    }

    #[test]
    fn plain_keys_map_to_native_slice_and_zoom_directions() {
        for (key, expected) in [
            (ViewerKey::J, GestureAction::Slice(-1)),
            (ViewerKey::K, GestureAction::Slice(1)),
            (ViewerKey::ArrowUp, GestureAction::Slice(-1)),
            (ViewerKey::ArrowDown, GestureAction::Slice(1)),
            (ViewerKey::ZoomIn, GestureAction::Zoom(1)),
            (ViewerKey::ZoomOut, GestureAction::Zoom(-1)),
        ] {
            let mut controller = GestureController::default();
            assert_eq!(
                press(&mut controller, key, ms(0)),
                Some(expected),
                "{key:?}"
            );
        }
        for key in [ViewerKey::H, ViewerKey::L] {
            let mut controller = GestureController::default();
            assert_eq!(press(&mut controller, key, ms(0)), None);
            assert!(!controller.is_active());
        }
    }

    #[test]
    fn held_z_turns_j_k_and_arrows_into_zoom_and_clears_on_release() {
        let mut controller = GestureController::default();
        assert_eq!(press(&mut controller, ViewerKey::Z, ms(0)), None);
        assert!(controller.z_held());
        assert_eq!(
            press(&mut controller, ViewerKey::J, ms(1)),
            Some(GestureAction::Zoom(1))
        );
        assert_eq!(
            press(&mut controller, ViewerKey::K, ms(2)),
            Some(GestureAction::Zoom(-1))
        );
        assert_eq!(
            press(&mut controller, ViewerKey::ArrowDown, ms(3)),
            Some(GestureAction::Zoom(1))
        );
        assert_eq!(
            press(&mut controller, ViewerKey::ArrowUp, ms(4)),
            Some(GestureAction::Zoom(-1))
        );
        // Release Z: old zoom gesture is not resumed on J/K release.
        controller.handle(GestureInput::Release(ViewerKey::Z), ms(5));
        assert!(!controller.z_held());
        assert!(!controller.is_active());
        controller.handle(GestureInput::Release(ViewerKey::J), ms(6));
        assert!(!controller.is_active());
        assert!(controller.poll(ms(100)).is_none());
    }

    #[test]
    fn ctrl_pans_in_vim_directions_and_wins_over_z() {
        let cases = [
            (ViewerKey::H, GestureAction::Pan(-1, 0)),
            (ViewerKey::J, GestureAction::Pan(0, 1)),
            (ViewerKey::K, GestureAction::Pan(0, -1)),
            (ViewerKey::L, GestureAction::Pan(1, 0)),
        ];
        for (key, expected) in cases {
            let mut controller = GestureController::default();
            controller.handle(
                GestureInput::Modifiers {
                    shift: false,
                    ctrl: true,
                    blocked: false,
                },
                ms(0),
            );
            assert_eq!(
                press_ctrl(&mut controller, key, ms(1)),
                Some(expected),
                "{key:?}"
            );
        }

        let mut controller = GestureController::default();
        assert_eq!(press(&mut controller, ViewerKey::Z, ms(0)), None);
        // Ctrl arrives while Z is held: old gesture is cleared, Ctrl wins.
        controller.handle(
            GestureInput::Modifiers {
                shift: false,
                ctrl: true,
                blocked: false,
            },
            ms(1),
        );
        assert_eq!(
            press_ctrl(&mut controller, ViewerKey::J, ms(2)),
            Some(GestureAction::Pan(0, 1))
        );
        assert_eq!(
            press_ctrl(&mut controller, ViewerKey::K, ms(3)),
            Some(GestureAction::Pan(0, -1))
        );
        // Releasing Ctrl clears the pan; Z remains physically held and zooms.
        controller.handle(
            GestureInput::Modifiers {
                shift: false,
                ctrl: false,
                blocked: false,
            },
            ms(4),
        );
        assert!(!controller.is_active());
        assert_eq!(
            press(&mut controller, ViewerKey::J, ms(5)),
            Some(GestureAction::Zoom(1))
        );
    }

    #[test]
    fn mode_change_resets_gesture_without_stray_slice_step() {
        let mut controller = GestureController::default();
        assert_eq!(
            press(&mut controller, ViewerKey::J, ms(0)),
            Some(GestureAction::Slice(-1))
        );
        assert_eq!(
            press(&mut controller, ViewerKey::K, ms(2)),
            Some(GestureAction::Slice(1))
        );

        // Pressing Z stops the slice hold and leaves no held keys behind.
        assert_eq!(press(&mut controller, ViewerKey::Z, ms(4)), None);
        assert!(!controller.is_active());
        controller.handle(GestureInput::Release(ViewerKey::K), ms(6));
        controller.handle(GestureInput::Release(ViewerKey::J), ms(8));
        assert!(controller.poll(ms(100)).is_none());

        // Same when Ctrl changes mode while a slice key is held.
        let mut controller = GestureController::default();
        assert_eq!(
            press(&mut controller, ViewerKey::K, ms(0)),
            Some(GestureAction::Slice(1))
        );
        controller.handle(
            GestureInput::Modifiers {
                shift: false,
                ctrl: true,
                blocked: false,
            },
            ms(5),
        );
        assert!(!controller.is_active());
        controller.handle(GestureInput::Release(ViewerKey::K), ms(6));
        controller.handle(
            GestureInput::Modifiers {
                shift: false,
                ctrl: false,
                blocked: false,
            },
            ms(7),
        );
        assert!(controller.poll(ms(100)).is_none());

        // Alt/command-style blocked modifier also cancels and blocks.
        let mut controller = GestureController::default();
        assert_eq!(
            press(&mut controller, ViewerKey::K, ms(0)),
            Some(GestureAction::Slice(1))
        );
        controller.handle(GestureInput::Release(ViewerKey::K), ms(1));
        let blocked = controller.handle(
            GestureInput::Press {
                key: ViewerKey::K,
                shift: false,
                ctrl: false,
                blocked: true,
            },
            ms(2),
        );
        assert_eq!(blocked, None);
        assert!(!controller.is_active());
    }

    #[test]
    fn last_press_wins_and_release_resumes_without_start_delay() {
        let mut controller = GestureController::new(ScrollTiming {
            start_ms: 300,
            interval_ms: 20,
        });
        assert_eq!(
            press(&mut controller, ViewerKey::J, ms(0)),
            Some(GestureAction::Slice(-1))
        );
        assert_eq!(
            press(&mut controller, ViewerKey::K, ms(5)),
            Some(GestureAction::Slice(1))
        );
        assert_eq!(controller.active_key(), Some(ViewerKey::K));
        controller.handle(GestureInput::Release(ViewerKey::K), ms(10));
        assert_eq!(controller.active_key(), Some(ViewerKey::J));
        // Resumed key uses one current interval, not the 300 ms start pause.
        assert!(controller.poll(ms(29)).is_none());
        assert_eq!(
            controller.poll(ms(30)).map(|step| step.action),
            Some(GestureAction::Slice(-1))
        );
    }

    #[test]
    fn zoom_and_pan_holds_repeat_with_shift_acceleration_and_resume() {
        let mut controller = GestureController::default();
        assert_eq!(press(&mut controller, ViewerKey::Z, ms(0)), None);
        controller.handle(
            GestureInput::Press {
                key: ViewerKey::J,
                shift: true,
                ctrl: false,
                blocked: false,
            },
            ms(0),
        );
        // Shift halves 15 ms to 8 ms; the immediate step was on press.
        assert!(controller.poll(ms(7)).is_none());
        assert_eq!(
            controller.poll(ms(8)).map(|step| step.action),
            Some(GestureAction::Zoom(1))
        );
        controller.handle(
            GestureInput::Press {
                key: ViewerKey::K,
                shift: true,
                ctrl: false,
                blocked: false,
            },
            ms(10),
        );
        controller.handle(GestureInput::Release(ViewerKey::K), ms(20));
        assert_eq!(controller.active_key(), Some(ViewerKey::J));
        assert!(controller.poll(ms(27)).is_none());
        assert_eq!(
            controller.poll(ms(28)).map(|step| step.action),
            Some(GestureAction::Zoom(1))
        );

        let mut pan = GestureController::default();
        pan.handle(GestureInput::Release(ViewerKey::Z), ms(0));
        pan.handle(
            GestureInput::Modifiers {
                shift: false,
                ctrl: true,
                blocked: false,
            },
            ms(0),
        );
        assert_eq!(
            press_ctrl(&mut pan, ViewerKey::L, ms(0)),
            Some(GestureAction::Pan(1, 0))
        );
        assert_eq!(
            press_ctrl(&mut pan, ViewerKey::H, ms(2)),
            Some(GestureAction::Pan(-1, 0))
        );
        pan.handle(GestureInput::Release(ViewerKey::H), ms(10));
        assert_eq!(pan.active_key(), Some(ViewerKey::L));
        assert!(pan.poll(ms(24)).is_none());
        assert_eq!(
            pan.poll(ms(25)).map(|step| step.action),
            Some(GestureAction::Pan(1, 0))
        );
    }

    #[test]
    fn duplicate_press_is_ignored_and_focus_loss_resets_everything() {
        let mut controller = GestureController::default();
        assert_eq!(press(&mut controller, ViewerKey::Z, ms(0)), None);
        assert_eq!(
            press(&mut controller, ViewerKey::J, ms(1)),
            Some(GestureAction::Zoom(1))
        );
        assert_eq!(press(&mut controller, ViewerKey::J, ms(2)), None);
        controller.handle(GestureInput::FocusLost, ms(3));
        assert!(!controller.z_held());
        assert!(!controller.is_active());
        assert!(controller.poll(ms(100)).is_none());
        // A system repeat after focus loss is filtered by the parser, and the
        // controller itself has no held keys left to resume.
        controller.handle(GestureInput::Release(ViewerKey::J), ms(4));
        assert!(!controller.is_active());
    }
}
