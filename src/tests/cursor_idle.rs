//! N11d timer tests for cursor auto-hide and viewport/gesture conditions.

use super::common::*;
use crate::*;

fn cursor_app() -> KddvApp {
    let mut app = directory_app(4);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    app.last_pointer_pos = Some([100.0, 100.0]);
    app
}

fn idle_at(
    app: &mut KddvApp,
    ctx: &egui::Context,
    now: u64,
    events: &[egui::Event],
    focused: bool,
    pointer_down: bool,
) -> CursorFrame {
    app.update_cursor_idle(ctx, ms(now), events, focused, pointer_down)
}

#[test]
fn n11d_cursor_hides_at_exactly_1000_ms_not_at_999() {
    let ctx = egui::Context::default();
    let mut app = cursor_app();
    let mut idle = CursorAutoHide::default();

    let frame = idle.update(ms(0), true, true, false);
    assert!(!frame.hidden);
    assert_eq!(frame.repaint_after, Some(ms(1000)));
    assert_eq!(idle.deadline(), Some(ms(1000)));

    let frame = idle.update(ms(999), true, true, false);
    assert!(!frame.hidden);
    assert_eq!(frame.repaint_after, Some(ms(1)));
    assert!(!idle.hidden());

    let frame = idle.update(ms(1000), true, true, false);
    assert!(frame.hidden);
    assert_eq!(frame.repaint_after, None);
    assert!(idle.hidden());
    assert_eq!(idle.deadline(), None);

    // App-level update uses the same deadline and requests a wake-up only.
    let first = idle_at(&mut app, &ctx, 0, &[], true, false);
    assert!(!first.hidden);
    assert_eq!(first.repaint_after, Some(ms(1000)));
    let almost = idle_at(&mut app, &ctx, 999, &[], true, false);
    assert!(!almost.hidden);
    assert_eq!(almost.repaint_after, Some(ms(1)));
    let due = idle_at(&mut app, &ctx, 1000, &[], true, false);
    assert!(due.hidden);
    assert_eq!(due.repaint_after, None);
}

#[test]
fn n11d_mouse_move_button_and_wheel_return_cursor_and_reset_countdown() {
    let ctx = egui::Context::default();
    let mut app = cursor_app();
    idle_at(&mut app, &ctx, 0, &[], true, false);
    assert!(idle_at(&mut app, &ctx, 1000, &[], true, false).hidden);

    // Pointer movement returns immediately and starts a fresh second.
    let moved = idle_at(
        &mut app,
        &ctx,
        1001,
        &[pointer_moved(egui::pos2(120.0, 120.0))],
        true,
        false,
    );
    assert!(!moved.hidden);
    assert_eq!(moved.repaint_after, Some(ms(1000)));
    assert!(!idle_at(&mut app, &ctx, 2000, &[], true, false).hidden);
    assert!(idle_at(&mut app, &ctx, 2001, &[], true, false).hidden);

    // Wheel returns and resets too, even without pointer movement.
    let wheeled = idle_at(
        &mut app,
        &ctx,
        2002,
        &[wheel(-1.0, egui::Modifiers::NONE)],
        true,
        false,
    );
    assert!(!wheeled.hidden);
    assert_eq!(wheeled.repaint_after, Some(ms(1000)));
    assert!(idle_at(&mut app, &ctx, 3002, &[], true, false).hidden);

    // A button press returns immediately, but a held button never hides.
    let press = [pointer_button(
        egui::pos2(120.0, 120.0),
        egui::PointerButton::Primary,
        true,
    )];
    let pressed = idle_at(&mut app, &ctx, 3003, &press, true, true);
    assert!(!pressed.hidden);
    assert_eq!(pressed.repaint_after, None);
    for at in [4000, 5000, 9000] {
        let held = idle_at(&mut app, &ctx, at, &[], true, true);
        assert!(!held.hidden);
        assert_eq!(held.repaint_after, None);
    }
    // Release starts a new countdown from the release frame.
    let release = [pointer_button(
        egui::pos2(120.0, 120.0),
        egui::PointerButton::Primary,
        false,
    )];
    let released = idle_at(&mut app, &ctx, 9001, &release, true, false);
    assert!(!released.hidden);
    assert_eq!(released.repaint_after, Some(ms(1000)));
    assert!(!idle_at(&mut app, &ctx, 10000, &[], true, false).hidden);
    assert!(idle_at(&mut app, &ctx, 10001, &[], true, false).hidden);
}

#[test]
fn n11d_keyboard_never_shows_or_defers_the_hidden_cursor() {
    let ctx = egui::Context::default();
    let mut app = cursor_app();
    let key = [press(egui::Key::J, Some(egui::Key::J))];
    idle_at(&mut app, &ctx, 0, &[], true, false);
    // A key at 999 neither resets the deadline nor returns the hidden cursor.
    let before = idle_at(&mut app, &ctx, 999, &key, true, false);
    assert!(!before.hidden);
    assert_eq!(before.repaint_after, Some(ms(1)));
    assert!(idle_at(&mut app, &ctx, 1000, &[], true, false).hidden);

    // While hidden, keyboard input keeps it hidden and schedules no repaint.
    for at in [1001, 1500, 4000] {
        let frame = idle_at(&mut app, &ctx, at, &key, true, false);
        assert!(frame.hidden);
        assert_eq!(frame.repaint_after, None);
    }
}

#[test]
fn n11d_only_pointer_inside_viewport_and_no_modal_or_gesture_hides() {
    let ctx = egui::Context::default();
    let mut app = cursor_app();
    idle_at(&mut app, &ctx, 0, &[], true, false);

    // Outside the viewer panel: visible, no countdown; returning starts anew.
    app.last_pointer_pos = Some([20.0, 10.0]);
    let outside = idle_at(&mut app, &ctx, 1000, &[], true, false);
    assert!(!outside.hidden);
    assert_eq!(outside.repaint_after, None);
    assert!(!idle_at(&mut app, &ctx, 5000, &[], true, false).hidden);
    app.last_pointer_pos = Some([100.0, 100.0]);
    let inside = idle_at(&mut app, &ctx, 5001, &[], true, false);
    assert!(!inside.hidden);
    assert_eq!(inside.repaint_after, Some(ms(1000)));
    assert!(!idle_at(&mut app, &ctx, 6000, &[], true, false).hidden);
    assert!(idle_at(&mut app, &ctx, 6001, &[], true, false).hidden);

    // A modal dialog keeps the cursor visible and restarts the timer on close.
    app.settings_modal = Some(ScrollSettingsDialog::new(ViewerSettings::default()));
    let modal = idle_at(&mut app, &ctx, 6100, &[], true, false);
    assert!(!modal.hidden);
    assert_eq!(modal.repaint_after, None);
    app.settings_modal = None;
    let closed = idle_at(&mut app, &ctx, 7000, &[], true, false);
    assert!(!closed.hidden);
    assert_eq!(closed.repaint_after, Some(ms(1000)));
    assert!(idle_at(&mut app, &ctx, 8000, &[], true, false).hidden);

    // Focus loss and pointer leaving the window hide nothing and reset.
    let unfocused = idle_at(&mut app, &ctx, 8001, &[], false, false);
    assert!(!unfocused.hidden);
    assert_eq!(unfocused.repaint_after, None);
    let refocused = idle_at(&mut app, &ctx, 9000, &[], true, false);
    assert!(!refocused.hidden);
    assert_eq!(refocused.repaint_after, Some(ms(1000)));
    app.last_pointer_pos = None;
    let gone = idle_at(
        &mut app,
        &ctx,
        9001,
        &[egui::Event::PointerGone],
        true,
        false,
    );
    assert!(!gone.hidden);
    assert_eq!(gone.repaint_after, None);

    // Manual W/C gesture or a captured pointer drag also prevents hiding.
    app.last_pointer_pos = Some([100.0, 100.0]);
    app.w_held = true;
    let manual = idle_at(&mut app, &ctx, 10000, &[], true, false);
    assert!(!manual.hidden);
    assert_eq!(manual.repaint_after, None);
    app.w_held = false;
    app.pointer_gesture = Some(PointerGesture::Scroll {
        last_y: 0.0,
        remainder: 0.0,
    });
    let dragging = idle_at(&mut app, &ctx, 11000, &[], true, false);
    assert!(!dragging.hidden);
    assert_eq!(dragging.repaint_after, None);
    app.pointer_gesture = None;
    let after = idle_at(&mut app, &ctx, 12000, &[], true, false);
    assert!(!after.hidden);
    assert_eq!(after.repaint_after, Some(ms(1000)));
}

#[test]
fn n11d_hidden_cursor_sets_icon_and_explicit_viewport_visibility() {
    let ctx = egui::Context::default();
    let mut app = cursor_app();
    idle_at(&mut app, &ctx, 0, &[], true, false);
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        let frame = app.update_cursor_idle(ui.ctx(), ms(1000), &[], true, false);
        assert!(frame.hidden);
    });
    output.textures_delta.clear();
    assert_eq!(output.platform_output.cursor_icon, egui::CursorIcon::None);
    let root = output
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .expect("root viewport output");
    assert!(root
        .commands
        .iter()
        .any(|command| matches!(command, egui::ViewportCommand::CursorVisible(false))));

    let moved = [pointer_moved(egui::pos2(120.0, 120.0))];
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        let frame = app.update_cursor_idle(ui.ctx(), ms(1001), &moved, true, false);
        assert!(!frame.hidden);
    });
    output.textures_delta.clear();
    assert_ne!(output.platform_output.cursor_icon, egui::CursorIcon::None);
    let root = output
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .expect("root viewport output");
    assert!(root
        .commands
        .iter()
        .any(|command| matches!(command, egui::ViewportCommand::CursorVisible(true))));
}

#[test]
fn n11d_cursor_focus_prefers_viewport_flag_over_stale_raw_input() {
    let ctx = egui::Context::default();
    let mut raw = egui::RawInput::default();
    raw.focused = false;
    raw.viewports
        .get_mut(&egui::ViewportId::ROOT)
        .expect("root viewport")
        .focused = Some(true);
    let mut focused = false;
    let mut output = ctx.run_ui(raw, |ui| {
        focused = cursor_focus(ui.ctx());
    });
    output.textures_delta.clear();
    assert!(focused);
}

#[test]
fn n11d_disabled_setting_never_hides_and_reenabling_restarts() {
    let ctx = egui::Context::default();
    let mut app = cursor_app();
    app.viewer_settings.hide_cursor = false;
    for at in [0, 999, 1000, 5000] {
        let frame = idle_at(&mut app, &ctx, at, &[], true, false);
        assert!(!frame.hidden, "{at}");
        assert_eq!(frame.repaint_after, None, "{at}");
    }
    app.viewer_settings.hide_cursor = true;
    let enabled = idle_at(&mut app, &ctx, 6000, &[], true, false);
    assert!(!enabled.hidden);
    assert_eq!(enabled.repaint_after, Some(ms(1000)));
    assert!(!idle_at(&mut app, &ctx, 6999, &[], true, false).hidden);
    assert!(idle_at(&mut app, &ctx, 7000, &[], true, false).hidden);
    // Disabling while hidden immediately returns the cursor.
    app.viewer_settings.hide_cursor = false;
    let disabled = idle_at(&mut app, &ctx, 7001, &[], true, false);
    assert!(!disabled.hidden);
    assert_eq!(disabled.repaint_after, None);
}
