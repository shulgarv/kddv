//! Keyboard and modifier gestures for the 2D/MPR viewer: slice scrolling,
//! held-Z zoom, Ctrl pan and held-R MPR rotation. Timing and repeat scheduling
//! are shared with `scroll::HoldMachine`; this layer only maps keys and modes
//! to actions. Physical A is the repeat accelerator; real Shift is only used
//! to keep Shift+H/J/K/L free and is never passed to the timer as acceleration.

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
    R,
    Z,
    A,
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
    /// Tool-mode step for H/J/K/L or +/-. The active measurement decides
    /// what the key does; the flag selects resize (Shift).
    Tool(ViewerKey, bool),
    /// MPR in-plane common-point step: (column/right, row/down) in voxels.
    MovePoint(i32, i32),
    /// MPR rotation around the active plane normal: +1 is clockwise on the
    /// active image (L), -1 is counter-clockwise (H), one degree per step.
    Rotate(i32),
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
    q_held: bool,
    z_held: bool,
    r_held: bool,
    shift_held: bool,
    ctrl_held: bool,
    blocked: bool,
    a_held: bool,
    tool_mode: bool,
    tool_slice_keys: bool,
    frame_press: Duration,
    mpr_plane_mode: bool,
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
            q_held: false,
            z_held: false,
            r_held: false,
            shift_held: false,
            ctrl_held: false,
            blocked: false,
            a_held: false,
            tool_mode: false,
            tool_slice_keys: false,
            frame_press: Duration::ZERO,
            mpr_plane_mode: false,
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

    pub fn tool_mode(&self) -> bool {
        self.tool_mode
    }

    /// Enable measurement-tool key mapping. Changing the mode cancels the
    /// currently held gesture, so releasing an old key cannot step anything.
    pub fn set_tool_mode(&mut self, enabled: bool) {
        if self.tool_mode != enabled {
            self.tool_mode = enabled;
            self.machine.clear_gesture();
        }
    }

    /// Cross ruler: arrows page slices; Shift+H/J/K/L adjust the frame.
    pub fn set_tool_slice_keys(&mut self, enabled: bool) {
        if self.tool_slice_keys != enabled {
            self.tool_slice_keys = enabled;
            self.machine.clear_gesture();
        }
    }

    /// In prepared MPR, Shift+H/J/K/L move the common point in the active
    /// panel plane (held repeats and A use the same HoldMachine); plain J/K
    /// keep scrolling along the normal and H/L stay free for panel focus.
    pub fn set_mpr_plane_mode(&mut self, enabled: bool) {
        if self.mpr_plane_mode != enabled {
            self.mpr_plane_mode = enabled;
            self.machine.clear_gesture();
        }
    }

    pub fn mpr_plane_mode(&self) -> bool {
        self.mpr_plane_mode
    }

    pub fn q_held(&self) -> bool {
        self.q_held
    }

    pub fn set_q_held(&mut self, held: bool) {
        if self.q_held != held {
            self.machine.clear_gesture();
            self.q_held = held;
        }
    }

    pub fn z_held(&self) -> bool {
        self.z_held
    }

    pub fn r_held(&self) -> bool {
        self.r_held
    }

    pub fn accelerated(&self) -> bool {
        self.a_held
    }

    pub fn clear_active(&mut self) {
        self.machine.clear_active();
    }

    /// Cancel active and physically held gesture keys while keeping modifier
    /// state (Z, Ctrl and A) for the next press. Releasing the old keys later
    /// cannot resume a gesture.
    pub fn cancel_holds(&mut self) {
        self.q_held = false;
        self.machine.clear_gesture();
    }

    pub fn reset(&mut self) {
        self.machine.reset();
        self.q_held = false;
        self.z_held = false;
        self.r_held = false;
        self.shift_held = false;
        self.ctrl_held = false;
        self.blocked = false;
        self.a_held = false;
    }

    fn sync_modifiers(&mut self, shift: bool, ctrl: bool, blocked: bool, now: Duration) {
        let mode_changed = ctrl != self.ctrl_held || blocked != self.blocked;
        let shift_changed = shift != self.shift_held;
        self.ctrl_held = ctrl;
        self.blocked = blocked;
        self.shift_held = shift;
        if mode_changed {
            // A mode switch invalidates the old gesture so releasing the
            // modifier or its key cannot produce a stray slice step.
            self.machine.clear_gesture();
        } else if shift_changed
            && matches!(
                self.machine.active_action(),
                Some(GestureAction::MovePoint(..)) | Some(GestureAction::Tool(..))
            )
        {
            // Releasing Shift (or changing it mid-hold) ends a gesture whose
            // meaning depends on the modifier, without an extra step.
            self.machine.clear_gesture();
        }
        self.machine.modifiers(self.a_held, self.blocked, now);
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
                if key == ViewerKey::A {
                    // Physical A is the accelerator, not a gesture itself.
                    // It works with Ctrl, Z, an active hold or in any press
                    // order; system repeats are filtered by the parser.
                    if !self.a_held {
                        self.a_held = true;
                        self.machine.modifiers(true, self.blocked, now);
                    }
                    return None;
                }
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
                if key == ViewerKey::R {
                    if self.ctrl_held || self.blocked {
                        return None;
                    }
                    if !self.r_held {
                        self.r_held = true;
                        self.machine.clear_gesture();
                    }
                    return None;
                }
                if self.blocked {
                    return None;
                }
                // Shift no longer accelerates and Shift+H/J/K/L without Ctrl
                // or the Z mode stay free outside a measurement tool or MPR.
                if shift
                    && !self.tool_mode
                    && !self.mpr_plane_mode
                    && !self.ctrl_held
                    && !self.z_held
                    && matches!(
                        key,
                        ViewerKey::H | ViewerKey::J | ViewerKey::K | ViewerKey::L
                    )
                {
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
                        ViewerKey::H
                        | ViewerKey::L
                        | ViewerKey::R
                        | ViewerKey::Z
                        | ViewerKey::A => None,
                    }
                } else if self.tool_mode {
                    match key {
                        ViewerKey::ArrowUp if self.tool_slice_keys => {
                            Some(GestureAction::Slice(-1))
                        }
                        ViewerKey::ArrowDown if self.tool_slice_keys => {
                            Some(GestureAction::Slice(1))
                        }
                        ViewerKey::H
                        | ViewerKey::J
                        | ViewerKey::K
                        | ViewerKey::L
                        | ViewerKey::ZoomIn
                        | ViewerKey::ZoomOut => Some(GestureAction::Tool(key, shift)),
                        ViewerKey::R
                        | ViewerKey::Z
                        | ViewerKey::A
                        | ViewerKey::ArrowUp
                        | ViewerKey::ArrowDown => None,
                    }
                } else if self.mpr_plane_mode {
                    if self.r_held {
                        match key {
                            // H is counter-clockwise, L is clockwise on the
                            // active image; A accelerates the hold as usual.
                            ViewerKey::H => Some(GestureAction::Rotate(-1)),
                            ViewerKey::L => Some(GestureAction::Rotate(1)),
                            ViewerKey::J | ViewerKey::ArrowUp => Some(GestureAction::Slice(-1)),
                            ViewerKey::K | ViewerKey::ArrowDown => Some(GestureAction::Slice(1)),
                            ViewerKey::ZoomIn => Some(GestureAction::Zoom(1)),
                            ViewerKey::ZoomOut => Some(GestureAction::Zoom(-1)),
                            ViewerKey::R | ViewerKey::Z | ViewerKey::A => None,
                        }
                    } else {
                        match key {
                            ViewerKey::H if shift => Some(GestureAction::MovePoint(-1, 0)),
                            ViewerKey::J if shift => Some(GestureAction::MovePoint(0, 1)),
                            ViewerKey::K if shift => Some(GestureAction::MovePoint(0, -1)),
                            ViewerKey::L if shift => Some(GestureAction::MovePoint(1, 0)),
                            ViewerKey::J | ViewerKey::ArrowUp => Some(GestureAction::Slice(-1)),
                            ViewerKey::K | ViewerKey::ArrowDown => Some(GestureAction::Slice(1)),
                            ViewerKey::ZoomIn => Some(GestureAction::Zoom(1)),
                            ViewerKey::ZoomOut => Some(GestureAction::Zoom(-1)),
                            ViewerKey::H
                            | ViewerKey::L
                            | ViewerKey::R
                            | ViewerKey::Z
                            | ViewerKey::A => None,
                        }
                    }
                } else {
                    match key {
                        // Native slice order after 85b33ad: J is previous (-1).
                        ViewerKey::J | ViewerKey::ArrowUp => Some(GestureAction::Slice(-1)),
                        ViewerKey::K | ViewerKey::ArrowDown => Some(GestureAction::Slice(1)),
                        ViewerKey::ZoomIn => Some(GestureAction::Zoom(1)),
                        ViewerKey::ZoomOut => Some(GestureAction::Zoom(-1)),
                        ViewerKey::H
                        | ViewerKey::L
                        | ViewerKey::R
                        | ViewerKey::Z
                        | ViewerKey::A => None,
                    }
                };
                let action = action?;
                if self.tool_slice_keys && matches!(action, GestureAction::Tool(_, true)) {
                    self.frame_press = now;
                }
                self.machine
                    .press(key, action, self.a_held, self.blocked, now)
                    .map(map_step)
            }
            GestureInput::Release(key) => {
                if key == ViewerKey::A {
                    if self.a_held {
                        self.a_held = false;
                        self.machine.modifiers(false, self.blocked, now);
                    }
                } else if key == ViewerKey::Z {
                    if self.z_held {
                        self.z_held = false;
                        self.machine.clear_gesture();
                    }
                } else if key == ViewerKey::R {
                    if self.r_held {
                        self.r_held = false;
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
        let mut step = map_step(self.machine.poll(now)?);
        if self.tool_slice_keys
            && !self.r_held
            && matches!(
                step.action,
                GestureAction::Tool(
                    ViewerKey::H | ViewerKey::J | ViewerKey::K | ViewerKey::L,
                    true
                )
            )
        {
            // The common 15 ms repeat is too fast for a single precise tap.
            let elapsed = now.saturating_sub(self.frame_press).as_millis();
            if elapsed < 220 {
                return None;
            }
            let factor = 1 + ((elapsed - 220) / 160).min(9) as u32;
            step.steps = step.steps.min(4) * factor;
        }
        Some(step)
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

    #[test]
    fn frame_tap_waits_before_accelerating_and_resets_on_release() {
        let mut controller = GestureController::default();
        controller.set_tool_mode(true);
        controller.set_tool_slice_keys(true);
        let input = GestureInput::Press {
            key: ViewerKey::L,
            shift: true,
            ctrl: false,
            blocked: false,
        };
        let tap = controller.handle(input, ms(0)).unwrap();
        assert_eq!(tap.action, GestureAction::Tool(ViewerKey::L, true));
        assert_eq!(tap.steps, 1);
        assert!(controller.poll(ms(150)).is_none());
        assert!(controller.poll(ms(230)).is_some());
        assert!(controller.poll(ms(900)).unwrap().steps > 1);
        controller.handle(GestureInput::Release(ViewerKey::L), ms(901));
        assert!(controller.poll(ms(920)).is_none());
        assert_eq!(controller.handle(input, ms(930)).unwrap(), tap);
        assert!(controller.poll(ms(1030)).is_none());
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
    fn a_accelerates_in_both_press_orders_and_release_returns_to_normal_speed() {
        // A first, then the held direction key.
        let mut controller = GestureController::default();
        assert_eq!(press(&mut controller, ViewerKey::A, ms(0)), None);
        assert!(controller.accelerated());
        assert!(!controller.is_active(), "A alone must not step");
        assert_eq!(
            press(&mut controller, ViewerKey::J, ms(1)),
            Some(GestureAction::Slice(-1))
        );
        // Accelerated interval is 8 ms; the immediate step was on press.
        assert!(controller.poll(ms(8)).is_none());
        assert_eq!(
            controller.poll(ms(9)).map(|step| step.action),
            Some(GestureAction::Slice(-1))
        );
        controller.handle(GestureInput::Release(ViewerKey::A), ms(12));
        assert!(!controller.accelerated());
        // Releasing A rebases on the normal interval without a jump/restart.
        assert!(controller.poll(ms(26)).is_none());
        assert_eq!(
            controller.poll(ms(27)).map(|step| step.action),
            Some(GestureAction::Slice(-1))
        );

        // Direction key first, then A while the hold is already running.
        let mut controller = GestureController::default();
        assert_eq!(
            press(&mut controller, ViewerKey::K, ms(0)),
            Some(GestureAction::Slice(1))
        );
        assert_eq!(press(&mut controller, ViewerKey::A, ms(5)), None);
        assert!(controller.accelerated());
        assert!(controller.poll(ms(12)).is_none());
        assert_eq!(
            controller.poll(ms(13)).map(|step| step.action),
            Some(GestureAction::Slice(1))
        );
    }

    #[test]
    fn a_accelerates_zoom_and_pan_and_survives_ctrl_and_z_changes() {
        let mut zoom = GestureController::default();
        assert_eq!(press(&mut zoom, ViewerKey::Z, ms(0)), None);
        assert_eq!(press(&mut zoom, ViewerKey::A, ms(1)), None);
        assert_eq!(
            press(&mut zoom, ViewerKey::J, ms(2)),
            Some(GestureAction::Zoom(1))
        );
        assert!(zoom.poll(ms(9)).is_none());
        assert_eq!(
            zoom.poll(ms(10)).map(|step| step.action),
            Some(GestureAction::Zoom(1))
        );
        // Ctrl changes the mode and clears the old gesture, but keeps A.
        zoom.handle(
            GestureInput::Modifiers {
                shift: false,
                ctrl: true,
                blocked: false,
            },
            ms(11),
        );
        assert!(!zoom.is_active());
        assert!(zoom.accelerated());
        assert_eq!(
            press_ctrl(&mut zoom, ViewerKey::L, ms(12)),
            Some(GestureAction::Pan(1, 0))
        );
        assert!(zoom.poll(ms(19)).is_none());
        assert_eq!(
            zoom.poll(ms(20)).map(|step| step.action),
            Some(GestureAction::Pan(1, 0))
        );

        // Ctrl+A and Z+A set the accelerator without launching a gesture.
        let mut ctrl = GestureController::default();
        ctrl.handle(
            GestureInput::Modifiers {
                shift: false,
                ctrl: true,
                blocked: false,
            },
            ms(0),
        );
        assert_eq!(press_ctrl(&mut ctrl, ViewerKey::A, ms(1)), None);
        assert!(ctrl.accelerated());
        assert!(!ctrl.is_active());
        assert_eq!(
            press_ctrl(&mut ctrl, ViewerKey::H, ms(2)),
            Some(GestureAction::Pan(-1, 0))
        );
        ctrl.handle(GestureInput::Release(ViewerKey::A), ms(5));
        assert!(!ctrl.accelerated());

        let mut z = GestureController::default();
        assert_eq!(press(&mut z, ViewerKey::Z, ms(0)), None);
        assert_eq!(press(&mut z, ViewerKey::A, ms(1)), None);
        assert!(z.accelerated());
        assert!(!z.is_active());
        assert_eq!(
            press(&mut z, ViewerKey::K, ms(2)),
            Some(GestureAction::Zoom(-1))
        );
    }

    #[test]
    fn last_press_wins_and_release_resumes_accelerated() {
        let mut controller = GestureController::default();
        assert_eq!(press(&mut controller, ViewerKey::A, ms(0)), None);
        assert_eq!(
            press(&mut controller, ViewerKey::J, ms(0)),
            Some(GestureAction::Slice(-1))
        );
        assert_eq!(
            press(&mut controller, ViewerKey::K, ms(5)),
            Some(GestureAction::Slice(1))
        );
        controller.handle(GestureInput::Release(ViewerKey::K), ms(10));
        assert_eq!(controller.active_key(), Some(ViewerKey::J));
        // Resumed key uses the current accelerated interval and no start pause.
        assert!(controller.poll(ms(17)).is_none());
        assert_eq!(
            controller.poll(ms(18)).map(|step| step.action),
            Some(GestureAction::Slice(-1))
        );
    }

    #[test]
    fn shift_does_not_accelerate_and_shift_h_j_k_l_stay_free() {
        for key in [ViewerKey::H, ViewerKey::J, ViewerKey::K, ViewerKey::L] {
            let mut controller = GestureController::default();
            let step = controller.handle(
                GestureInput::Press {
                    key,
                    shift: true,
                    ctrl: false,
                    blocked: false,
                },
                ms(0),
            );
            assert_eq!(step, None, "{key:?}");
            assert!(!controller.is_active(), "{key:?}");
            assert!(controller.poll(ms(7)).is_none(), "{key:?}");
        }

        // Arrows and +/- keep working with Shift but at the normal interval.
        let mut arrows = GestureController::default();
        let step = arrows.handle(
            GestureInput::Press {
                key: ViewerKey::ArrowDown,
                shift: true,
                ctrl: false,
                blocked: false,
            },
            ms(0),
        );
        assert_eq!(step.map(|step| step.action), Some(GestureAction::Slice(1)));
        assert!(arrows.poll(ms(8)).is_none());
        assert!(arrows.poll(ms(14)).is_none());
        assert!(arrows.poll(ms(15)).is_some());

        let mut zoom = GestureController::default();
        zoom.handle(
            GestureInput::Press {
                key: ViewerKey::ZoomIn,
                shift: true,
                ctrl: false,
                blocked: false,
            },
            ms(0),
        );
        assert!(zoom.poll(ms(8)).is_none());
        assert!(zoom.poll(ms(15)).is_some());

        // A accelerates arrows and +/− exactly like the slice keys.
        let mut arrows_accel = GestureController::default();
        assert_eq!(press(&mut arrows_accel, ViewerKey::A, ms(0)), None);
        assert_eq!(
            press(&mut arrows_accel, ViewerKey::ArrowDown, ms(0)),
            Some(GestureAction::Slice(1))
        );
        assert!(arrows_accel.poll(ms(7)).is_none());
        assert_eq!(
            arrows_accel.poll(ms(8)).map(|step| step.action),
            Some(GestureAction::Slice(1))
        );
        let mut zoom_in_accel = GestureController::default();
        assert_eq!(press(&mut zoom_in_accel, ViewerKey::A, ms(0)), None);
        assert_eq!(
            press(&mut zoom_in_accel, ViewerKey::ZoomIn, ms(0)),
            Some(GestureAction::Zoom(1))
        );
        assert!(zoom_in_accel.poll(ms(7)).is_none());
        assert_eq!(
            zoom_in_accel.poll(ms(8)).map(|step| step.action),
            Some(GestureAction::Zoom(1))
        );

        // Shift+J with Ctrl still pans; with Z it still zooms, just not faster.
        let mut pan = GestureController::default();
        pan.handle(
            GestureInput::Modifiers {
                shift: false,
                ctrl: true,
                blocked: false,
            },
            ms(0),
        );
        let step = pan.handle(
            GestureInput::Press {
                key: ViewerKey::J,
                shift: true,
                ctrl: true,
                blocked: false,
            },
            ms(1),
        );
        assert_eq!(step.map(|step| step.action), Some(GestureAction::Pan(0, 1)));
    }

    #[test]
    fn duplicate_press_is_ignored_and_focus_loss_resets_everything() {
        let mut controller = GestureController::default();
        assert_eq!(press(&mut controller, ViewerKey::A, ms(0)), None);
        assert_eq!(press(&mut controller, ViewerKey::Z, ms(0)), None);
        assert_eq!(
            press(&mut controller, ViewerKey::J, ms(1)),
            Some(GestureAction::Zoom(1))
        );
        assert_eq!(press(&mut controller, ViewerKey::J, ms(2)), None);
        controller.handle(GestureInput::FocusLost, ms(3));
        assert!(!controller.z_held());
        assert!(!controller.accelerated());
        assert!(!controller.is_active());
        assert!(controller.poll(ms(100)).is_none());
        // A system repeat after focus loss is filtered by the parser, and the
        // controller itself has no held keys left to resume.
        controller.handle(GestureInput::Release(ViewerKey::J), ms(4));
        assert!(!controller.is_active());
    }

    #[test]
    fn mpr_r_rotates_with_hl_reverses_accelerates_and_releases_cleanly() {
        let mut controller = GestureController::default();
        controller.set_mpr_plane_mode(true);
        assert_eq!(press(&mut controller, ViewerKey::R, ms(0)), None);
        assert!(controller.r_held());
        assert_eq!(
            press(&mut controller, ViewerKey::H, ms(1)),
            Some(GestureAction::Rotate(-1))
        );
        assert_eq!(
            press(&mut controller, ViewerKey::L, ms(2)),
            Some(GestureAction::Rotate(1))
        );
        assert_eq!(press(&mut controller, ViewerKey::L, ms(3)), None);
        controller.handle(GestureInput::Release(ViewerKey::L), ms(4));
        assert_eq!(controller.active_key(), Some(ViewerKey::H));
        assert_eq!(controller.active_action(), Some(GestureAction::Rotate(-1)));
        assert!(controller.poll(ms(18)).is_none());
        assert_eq!(
            controller.poll(ms(19)).map(|step| step.action),
            Some(GestureAction::Rotate(-1))
        );
        // Releasing the R modifier ends the hold without an extra step;
        // later releases of the direction key do nothing.
        controller.handle(GestureInput::Release(ViewerKey::R), ms(20));
        assert!(!controller.r_held());
        assert!(!controller.is_active());
        assert!(controller.poll(ms(100)).is_none());
        controller.handle(GestureInput::Release(ViewerKey::H), ms(21));
        assert!(!controller.is_active());

        // A accelerates in either press order and rebases without a jump.
        let mut accel = GestureController::default();
        accel.set_mpr_plane_mode(true);
        assert_eq!(press(&mut accel, ViewerKey::R, ms(0)), None);
        assert_eq!(
            press(&mut accel, ViewerKey::L, ms(1)),
            Some(GestureAction::Rotate(1))
        );
        assert_eq!(press(&mut accel, ViewerKey::A, ms(2)), None);
        assert!(accel.poll(ms(9)).is_none());
        assert_eq!(
            accel.poll(ms(10)).map(|step| step.action),
            Some(GestureAction::Rotate(1))
        );
        // Release direction first, then R, then the old key: no stray step.
        assert_eq!(
            press(&mut accel, ViewerKey::H, ms(11)),
            Some(GestureAction::Rotate(-1))
        );
        accel.handle(GestureInput::Release(ViewerKey::L), ms(12));
        assert_eq!(accel.active_key(), Some(ViewerKey::H));
        accel.handle(GestureInput::Release(ViewerKey::R), ms(13));
        assert!(!accel.is_active());
        accel.handle(GestureInput::Release(ViewerKey::H), ms(14));
        assert!(accel.poll(ms(100)).is_none());

        // Releasing Shift ends an MPR in-plane move without another step.
        let mut mover = GestureController::default();
        mover.set_mpr_plane_mode(true);
        let step = mover.handle(
            GestureInput::Press {
                key: ViewerKey::H,
                shift: true,
                ctrl: false,
                blocked: false,
            },
            ms(0),
        );
        assert_eq!(
            step.map(|step| step.action),
            Some(GestureAction::MovePoint(-1, 0))
        );
        mover.handle(
            GestureInput::Modifiers {
                shift: false,
                ctrl: false,
                blocked: false,
            },
            ms(1),
        );
        assert!(!mover.is_active());
        assert!(mover.poll(ms(100)).is_none());
        mover.handle(GestureInput::Release(ViewerKey::H), ms(2));
        assert!(!mover.is_active());

        // Measurement tool keeps H/L; Ctrl pan wins over R rotation.
        let mut tool = GestureController::default();
        tool.set_mpr_plane_mode(true);
        tool.set_tool_mode(true);
        assert_eq!(press(&mut tool, ViewerKey::R, ms(0)), None);
        assert_eq!(
            press(&mut tool, ViewerKey::L, ms(1)),
            Some(GestureAction::Tool(ViewerKey::L, false))
        );
        let mut ctrl = GestureController::default();
        ctrl.set_mpr_plane_mode(true);
        assert_eq!(press(&mut ctrl, ViewerKey::R, ms(0)), None);
        let step = ctrl.handle(
            GestureInput::Press {
                key: ViewerKey::L,
                shift: false,
                ctrl: true,
                blocked: false,
            },
            ms(1),
        );
        assert_eq!(step.map(|step| step.action), Some(GestureAction::Pan(1, 0)));

        // Focus loss clears the held R state and cannot resume rotation.
        let mut lost = GestureController::default();
        lost.set_mpr_plane_mode(true);
        press(&mut lost, ViewerKey::R, ms(0));
        press(&mut lost, ViewerKey::L, ms(1));
        lost.handle(GestureInput::FocusLost, ms(2));
        assert!(!lost.r_held());
        assert!(!lost.is_active());
        lost.handle(GestureInput::Release(ViewerKey::L), ms(3));
        lost.handle(GestureInput::Release(ViewerKey::R), ms(4));
        assert!(lost.poll(ms(100)).is_none());
    }
}
