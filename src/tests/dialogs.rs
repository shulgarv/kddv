//! Dialogs-related binary tests.

use super::common::*;
use crate::*;

#[test]
fn info_toggle_uses_physical_i_only_once_and_respects_settings() {
    let ctx = egui::Context::default();
    let mut app = directory_app(16);
    let toggle = [press(egui::Key::A, Some(egui::Key::I))];
    assert!(app.show_info);
    app.process_early_input(&toggle, ms(0), &ctx);
    assert!(!app.show_info);
    app.process_early_input(&[repeat_key_event(egui::Key::I, None)], ms(1), &ctx);
    assert!(!app.show_info);
    app.process_early_input(&[press(egui::Key::I, None)], ms(2), &ctx);
    assert!(app.show_info);
    app.open_scroll_settings(ms(3));
    app.process_early_input(&toggle, ms(4), &ctx);
    assert!(app.show_info);
}

#[test]
fn settings_modal_blocks_viewer_input_and_resets_hold() {
    let ctx = egui::Context::default();
    let mut app = directory_app(16);
    let press_k = [press(egui::Key::K, Some(egui::Key::K))];
    let early = app.process_early_input(&press_k, ms(0), &ctx);
    assert!(!early.blocking);
    assert_eq!(requested_position(&app).slice, 1);
    assert!(app.gestures.is_active());
    let outstanding = match &app.state {
        ViewState::Directory(directory) => directory
            .session()
            .outstanding_id()
            .expect("initial request"),
        _ => panic!("not in directory"),
    };

    // Opening the settings stops the hold and lets the last requested frame
    // finish in the trace instead of dropping it.
    app.open_scroll_settings(ms(5));
    assert!(app.settings_modal.is_some());
    assert!(!app.gestures.is_active());
    assert!(app.scroll_trace.flush().is_empty());

    let preset_before = app.window_slot();
    let blocked_events = [
        press(egui::Key::J, Some(egui::Key::J)),
        press(egui::Key::ArrowDown, Some(egui::Key::ArrowDown)),
        wheel(-1.0, egui::Modifiers::NONE),
        press(egui::Key::Num2, Some(egui::Key::Num2)),
        press(egui::Key::F5, Some(egui::Key::F5)),
    ];
    let early = app.process_early_input(&blocked_events, ms(6), &ctx);
    assert!(early.blocking);
    assert!(!early.close_window);
    assert_eq!(requested_position(&app).slice, 1);
    assert_eq!(app.window_slot(), preset_before);
    assert!(matches!(app.state, ViewState::Directory(_)));
    assert!(app.settings_modal.is_some());

    // Esc cancels the modal, not the application; the hold stays stopped.
    let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];
    let early = app.process_early_input(&esc, ms(10), &ctx);
    assert!(early.blocking);
    assert!(!early.close_window);
    assert!(app.settings_modal.is_none());
    assert!(matches!(app.state, ViewState::Directory(_)));
    assert!(app.auto_scroll_step(ms(100)).is_none());
    assert_eq!(requested_position(&app).slice, 1);

    app.scroll_trace.response(outstanding, true, ms(30));
    let summaries = app.scroll_trace.flush();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].steps, 1);
    assert_eq!(summaries[0].prepared_images, 1);
    assert!((summaries[0].duration_ms - 5.0).abs() < 0.001);

    // After closing, a fresh press starts scrolling again.
    let early = app.process_early_input(&press_k, ms(40), &ctx);
    assert!(!early.blocking);
    assert_eq!(requested_position(&app).slice, 2);
    assert!(app.gestures.is_active());
}

#[test]
fn settings_modal_intercepts_picker_digits_and_enter() {
    let ctx = egui::Context::default();
    let dir = TestDir::new("picker-modal");
    let file = dir.path().join("one.dcm");
    std::fs::write(&file, b"not a dicom, only a listing entry").expect("write file");
    let mut app = directory_app(2);
    app.state = ViewState::Picker;
    app.picker = PickerModel::new(dir.path().clone());
    let id = app.picker.request(dir.path().clone());
    assert!(app.picker.apply_result(
        id,
        Ok(vec![kddv_native::picker::Entry {
            name: "one.dcm".into(),
            path: file,
            kind: kddv_native::picker::EntryKind::File,
        }])
    ));
    assert_eq!(app.picker.selected(), Some(0));
    let settings_file = dir.path().join("scroll.conf");
    app.settings_path = Some(settings_file.clone());

    let f12 = [press(egui::Key::F12, Some(egui::Key::F12))];
    let early = app.process_early_input(&f12, ms(0), &ctx);
    assert!(early.blocking);
    assert!(app.settings_modal.is_some());

    // Digits in the picker would normally open a file/folder; while the
    // modal is open they must not, and Enter applies settings instead of
    // activating the selected file.
    for digit in [egui::Key::Num1, egui::Key::Num2] {
        let events = [press(digit, Some(digit))];
        let early = app.process_early_input(&events, ms(1), &ctx);
        assert!(early.blocking);
        assert!(matches!(app.state, ViewState::Picker));
        assert_eq!(app.picker.current_path(), dir.path());
        assert!(app.settings_modal.is_some());
    }
    let enter = [press(egui::Key::Enter, Some(egui::Key::Enter))];
    let early = app.process_early_input(&enter, ms(2), &ctx);
    assert!(early.blocking);
    assert!(early.apply_settings);
    assert!(app.try_apply_scroll_settings(ms(2)));
    assert!(matches!(app.state, ViewState::Picker));
    assert_eq!(app.picker.current_path(), dir.path());
    assert!(app.settings_modal.is_none());
    assert_eq!(
        settings::load_from(&settings_file),
        ViewerSettings::default()
    );

    // System repeats of F12 neither open nor close the modal.
    let repeat_f12 = [repeat_key_event(egui::Key::F12, Some(egui::Key::F12))];
    let early = app.process_early_input(&repeat_f12, ms(3), &ctx);
    assert!(!early.blocking);
    assert!(app.settings_modal.is_none());
    let early = app.process_early_input(&f12, ms(4), &ctx);
    assert!(early.blocking);
    assert!(app.settings_modal.is_some());
    let early = app.process_early_input(&repeat_f12, ms(5), &ctx);
    assert!(early.blocking);
    assert!(app.settings_modal.is_some());
}

#[test]
fn settings_modal_opens_only_in_picker_or_viewer_not_loading_or_error() {
    let ctx = egui::Context::default();
    let mut app = directory_app(2);
    assert!(!app.can_open_scroll_settings());
    app.state = ViewState::Loading;
    assert!(!app.can_open_scroll_settings());
    app.state = ViewState::Error {
        message: LoadError::Io.message(),
        skipped: None,
        sources_total: 0,
        sources_failed: 0,
    };
    assert!(!app.can_open_scroll_settings());
    app.state = ViewState::Picker;
    assert!(app.can_open_scroll_settings());
    let f12 = [press(egui::Key::F12, Some(egui::Key::F12))];
    app.open_scroll_settings(ms(0));
    app.settings_modal = None;
    app.state = ViewState::Loading;
    let early = app.process_early_input(&f12, ms(1), &ctx);
    assert!(!early.blocking);
    assert!(app.settings_modal.is_none());
}

#[test]
fn settings_apply_reset_cancel_and_write_error() {
    let ctx = egui::Context::default();
    let dir = TestDir::new("settings-flow");
    let settings_file = dir.path().join("scroll.conf");
    let mut app = directory_app(2);
    app.state = ViewState::Picker;
    app.settings_path = Some(settings_file.clone());

    let f12 = [press(egui::Key::F12, Some(egui::Key::F12))];
    let enter = [press(egui::Key::Enter, Some(egui::Key::Enter))];
    let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];

    app.process_early_input(&f12, ms(0), &ctx);
    {
        let dialog = app.settings_modal.as_mut().expect("dialog open");
        dialog.start_text = "120".into();
        dialog.interval_text = "30".into();
        dialog.zoom_text = "10".into();
        dialog.invert_pan = true;
    }
    let early = app.process_early_input(&enter, ms(1), &ctx);
    assert!(early.blocking);
    assert!(early.apply_settings);
    assert!(app.try_apply_scroll_settings(ms(1)));
    assert!(app.settings_modal.is_none());
    let saved = ViewerSettings {
        timing: ScrollTiming {
            start_ms: 120,
            interval_ms: 30,
        },
        zoom_step_percent: 10,
        invert_pan: true,
        density: DensityMetrics::default(),
        colors: settings::MeasurementColors::default(),
        ellipse_speed: settings::EllipseSpeed::default(),
        hide_cursor: true,
    };
    assert_eq!(app.viewer_settings, saved);
    assert_eq!(app.gestures.timing(), saved.timing);
    assert_eq!(settings::load_from(&settings_file), saved);

    // A fresh dialog after restart reads back the saved values.
    let reopened = ScrollSettingsDialog::new(settings::load_from(&settings_file));
    assert_eq!(reopened.start_text, "120");
    assert_eq!(reopened.interval_text, "30");
    assert_eq!(reopened.zoom_text, "10");
    assert!(reopened.invert_pan);

    // Draft changes and "По умолчанию" do not apply or save until Apply;
    // Esc discards them without writing the config.
    app.process_early_input(&f12, ms(2), &ctx);
    {
        let dialog = app.settings_modal.as_mut().expect("dialog reopens");
        assert_eq!(dialog.start_text, "120");
        assert_eq!(dialog.interval_text, "30");
        assert_eq!(dialog.zoom_text, "10");
        assert!(dialog.invert_pan);
        dialog.start_text = "5".into();
        dialog.interval_text = "7".into();
        dialog.zoom_text = "3".into();
        dialog.invert_pan = false;
        assert_eq!(
            dialog.parsed(),
            Ok(ViewerSettings {
                timing: ScrollTiming {
                    start_ms: 5,
                    interval_ms: 7,
                },
                zoom_step_percent: 3,
                invert_pan: false,
                density: DensityMetrics::default(),
                colors: settings::MeasurementColors::default(),
                ellipse_speed: settings::EllipseSpeed::default(),
                hide_cursor: true,
            })
        );
        dialog.reset_defaults();
        assert_eq!(dialog.parsed(), Ok(ViewerSettings::default()));
    }
    app.process_early_input(&esc, ms(3), &ctx);
    assert!(app.settings_modal.is_none());
    assert_eq!(app.viewer_settings, saved);
    assert_eq!(app.gestures.timing(), saved.timing);
    assert_eq!(settings::load_from(&settings_file), saved);

    // Invalid input is not saved, and the dialog stays open with an error.
    app.process_early_input(&f12, ms(4), &ctx);
    {
        let dialog = app.settings_modal.as_mut().expect("dialog reopens");
        dialog.start_text = "601".into();
        dialog.interval_text = "30".into();
        dialog.last_start = 0;
    }
    let early = app.process_early_input(&enter, ms(5), &ctx);
    assert!(early.blocking);
    assert!(early.apply_settings);
    assert!(!app.try_apply_scroll_settings(ms(5)));
    assert!(app.settings_modal.is_some());
    assert_eq!(
        app.settings_modal.as_ref().unwrap().error,
        Some(SETTINGS_VALIDATION_ERROR)
    );
    assert_eq!(app.viewer_settings, saved);
    assert_eq!(app.gestures.timing(), saved.timing);
    assert_eq!(settings::load_from(&settings_file), saved);

    // Invalid zoom step is rejected the same way.
    {
        let dialog = app.settings_modal.as_mut().expect("dialog reopens");
        dialog.start_text = "120".into();
        dialog.interval_text = "30".into();
        dialog.zoom_text = "11".into();
    }
    assert!(!app.try_apply_scroll_settings(ms(6)));
    assert_eq!(
        app.settings_modal.as_ref().unwrap().error,
        Some(SETTINGS_VALIDATION_ERROR)
    );
    assert_eq!(settings::load_from(&settings_file), saved);
    app.process_early_input(&esc, ms(6), &ctx);

    // Reset to defaults applies 0/15, 2% and no inversion; Shift is 8 ms.
    app.process_early_input(&f12, ms(7), &ctx);
    {
        let dialog = app.settings_modal.as_mut().expect("dialog reopens");
        dialog.reset_defaults();
    }
    let early = app.process_early_input(&enter, ms(8), &ctx);
    assert!(early.apply_settings);
    assert!(app.try_apply_scroll_settings(ms(8)));
    assert!(app.settings_modal.is_none());
    assert_eq!(app.viewer_settings, ViewerSettings::default());
    assert_eq!(app.gestures.timing(), ScrollTiming::default());
    assert_eq!(
        app.gestures.timing().effective(true).interval,
        Duration::from_millis(8)
    );
    assert_eq!(
        settings::load_from(&settings_file),
        ViewerSettings::default()
    );

    // A write failure is shown without a path and does not apply or close.
    let blocker = dir.path().join("blocker");
    std::fs::write(&blocker, b"x").expect("write blocker");
    app.settings_path = Some(blocker.join("scroll.conf"));
    app.process_early_input(&f12, ms(9), &ctx);
    {
        let dialog = app.settings_modal.as_mut().expect("dialog reopens");
        dialog.start_text = "120".into();
        dialog.interval_text = "30".into();
        dialog.zoom_text = "5".into();
        dialog.invert_pan = true;
    }
    let early = app.process_early_input(&enter, ms(10), &ctx);
    assert!(early.blocking);
    assert!(early.apply_settings);
    assert!(!app.try_apply_scroll_settings(ms(10)));
    assert!(app.settings_modal.is_some());
    let error = app
        .settings_modal
        .as_ref()
        .unwrap()
        .error
        .expect("save error visible");
    assert_eq!(error, SETTINGS_SAVE_ERROR);
    assert!(!error.contains('/'));
    assert_eq!(app.viewer_settings, ViewerSettings::default());
    assert_eq!(app.gestures.timing(), ScrollTiming::default());
    assert_eq!(
        settings::load_from(&settings_file),
        ViewerSettings::default()
    );
}

#[test]
fn zoom_percent_setting_changes_keyboard_gestures_only() {
    let mut app = directory_app(8);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    let slice_before = requested_position(&app).slice;

    for percent in [1u32, 2, 10] {
        let base = 1.0 - f64::from(percent) / 100.0;
        app.viewer_settings.zoom_step_percent = percent;
        app.camera_mut().reset_fit(300.0, 400.0);
        let center_before = app.camera().center();

        // Z+J, Z+K, Z+ArrowDown and Z+ArrowUp all use the configured base.
        let events = parsed_viewer_events(&[
            press(egui::Key::Z, Some(egui::Key::Z)),
            press(egui::Key::J, Some(egui::Key::J)),
        ]);
        app.process_viewer_events(&events, ms(0));
        assert!(close(app.camera().zoom(), 1.0 / base), "{percent}% Z+J");
        assert!(close(app.camera().center()[0], center_before[0]));
        assert!(close(app.camera().center()[1], center_before[1]));
        let events = parsed_viewer_events(&[
            key_event(
                egui::Key::J,
                Some(egui::Key::J),
                false,
                egui::Modifiers::NONE,
            ),
            key_event(
                egui::Key::Z,
                Some(egui::Key::Z),
                false,
                egui::Modifiers::NONE,
            ),
            press(egui::Key::Z, Some(egui::Key::Z)),
            press(egui::Key::K, Some(egui::Key::K)),
        ]);
        app.process_viewer_events(&events, ms(1));
        assert!(close(app.camera().zoom(), 1.0), "{percent}% Z+K back");
        let events = parsed_viewer_events(&[
            key_event(
                egui::Key::K,
                Some(egui::Key::K),
                false,
                egui::Modifiers::NONE,
            ),
            key_event(
                egui::Key::Z,
                Some(egui::Key::Z),
                false,
                egui::Modifiers::NONE,
            ),
            press(egui::Key::Z, Some(egui::Key::Z)),
            press(egui::Key::ArrowDown, Some(egui::Key::ArrowDown)),
        ]);
        app.process_viewer_events(&events, ms(2));
        assert!(
            close(app.camera().zoom(), 1.0 / base),
            "{percent}% Z+ArrowDown"
        );
        let events = parsed_viewer_events(&[
            key_event(
                egui::Key::ArrowDown,
                Some(egui::Key::ArrowDown),
                false,
                egui::Modifiers::NONE,
            ),
            key_event(
                egui::Key::Z,
                Some(egui::Key::Z),
                false,
                egui::Modifiers::NONE,
            ),
            press(egui::Key::Z, Some(egui::Key::Z)),
            press(egui::Key::ArrowUp, Some(egui::Key::ArrowUp)),
        ]);
        app.process_viewer_events(&events, ms(3));
        assert!(close(app.camera().zoom(), 1.0), "{percent}% Z+ArrowUp back");
        let events = parsed_viewer_events(&[
            key_event(
                egui::Key::ArrowUp,
                Some(egui::Key::ArrowUp),
                false,
                egui::Modifiers::NONE,
            ),
            key_event(
                egui::Key::Z,
                Some(egui::Key::Z),
                false,
                egui::Modifiers::NONE,
            ),
        ]);
        app.process_viewer_events(&events, ms(4));

        // Plain +/- use the same base.
        app.camera_mut().reset_fit(300.0, 400.0);
        let events = parsed_viewer_events(&[press(egui::Key::Equals, Some(egui::Key::Equals))]);
        app.process_viewer_events(&events, ms(5));
        assert!(close(app.camera().zoom(), 1.0 / base), "{percent}% +");
        let events = parsed_viewer_events(&[
            key_event(
                egui::Key::Equals,
                Some(egui::Key::Equals),
                false,
                egui::Modifiers::NONE,
            ),
            press(egui::Key::Minus, Some(egui::Key::Minus)),
        ]);
        app.process_viewer_events(&events, ms(6));
        assert!(close(app.camera().zoom(), 1.0), "{percent}% - back");
        let events = parsed_viewer_events(&[key_event(
            egui::Key::Minus,
            Some(egui::Key::Minus),
            false,
            egui::Modifiers::NONE,
        )]);
        app.process_viewer_events(&events, ms(7));

        // Several individual steps match one coalesced step.
        app.camera_mut().reset_fit(300.0, 400.0);
        for _ in 0..5 {
            assert!(app.zoom_camera(1, 1));
        }
        let single = app.camera();
        app.camera_mut().reset_fit(300.0, 400.0);
        let events = parsed_viewer_events(&[
            press(egui::Key::Z, Some(egui::Key::Z)),
            press(egui::Key::J, Some(egui::Key::J)),
        ]);
        app.process_viewer_events(&events, ms(8));
        let events = parsed_viewer_events(&[
            key_event(
                egui::Key::J,
                Some(egui::Key::J),
                false,
                egui::Modifiers::NONE,
            ),
            key_event(
                egui::Key::Z,
                Some(egui::Key::Z),
                false,
                egui::Modifiers::NONE,
            ),
        ]);
        app.process_viewer_events(&events, ms(9));
        app.camera_mut().reset_fit(300.0, 400.0);
        assert!(app.apply_camera_action(GestureAction::Zoom(1), 5));
        assert!(close(single.zoom(), app.camera().zoom()));
        assert!(close(single.center()[0], app.camera().center()[0]));
        assert!(close(single.center()[1], app.camera().center()[1]));

        // A accelerates repeats without changing the per-step factor:
        // A + hold + -> steps at 0 and 8 ms, each the configured base.
        app.camera_mut().reset_fit(300.0, 400.0);
        let events = parsed_viewer_events(&[
            press(egui::Key::A, Some(egui::Key::A)),
            key_event(
                egui::Key::Equals,
                Some(egui::Key::Equals),
                true,
                egui::Modifiers::NONE,
            ),
        ]);
        app.process_viewer_events(&events, ms(10));
        assert!(close(app.camera().zoom(), 1.0 / base));
        assert_eq!(app.auto_scroll_step(ms(17)), Some(ms(1)));
        assert!(close(app.camera().zoom(), 1.0 / base));
        assert!(app.auto_scroll_step(ms(18)).is_some());
        assert!(close(app.camera().zoom(), (1.0 / base).powi(2)));
        let events = parsed_viewer_events(&[
            key_event(
                egui::Key::Equals,
                Some(egui::Key::Equals),
                false,
                egui::Modifiers::NONE,
            ),
            key_event(
                egui::Key::A,
                Some(egui::Key::A),
                false,
                egui::Modifiers::NONE,
            ),
        ]);
        app.process_viewer_events(&events, ms(19));
        assert_eq!(requested_position(&app).slice, slice_before);

        // Right-button drag remains the fixed 0.9 per 100 points even
        // with 1% or 10% keyboard step and inversion enabled.
        app.viewer_settings.invert_pan = true;
        let area_min = app.view_geometry.unwrap().area.min;
        let centre = egui::pos2(area_min.x + 400.0, area_min.y + 300.0);
        let start_camera = Camera::fit(300.0, 400.0);
        app.set_camera(start_camera);
        app.process_pointer_events(
            &[pointer_button(centre, egui::PointerButton::Secondary, true)],
            ms(20),
        );
        app.process_pointer_events(
            &[pointer_moved(egui::pos2(centre.x, centre.y - 100.0))],
            ms(21),
        );
        assert!(close(app.camera().zoom(), 1.0 / 0.9), "{percent}% drag in");
        app.process_pointer_events(
            &[pointer_moved(egui::pos2(centre.x, centre.y + 100.0))],
            ms(22),
        );
        assert!(close(app.camera().zoom(), 0.9), "{percent}% drag out");
        app.process_pointer_events(
            &[pointer_button(
                centre,
                egui::PointerButton::Secondary,
                false,
            )],
            ms(23),
        );
        app.process_viewer_events(
            &parsed_viewer_events(&[egui::Event::WindowFocused(false)]),
            ms(24),
        );
        app.viewer_settings.invert_pan = false;
    }
    assert_eq!(requested_position(&app).slice, slice_before);
    assert!(app.scroll_trace.flush().is_empty());
}

#[test]
fn inverted_pan_flips_keyboard_directions_only() {
    let mut app = directory_app(8);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    let slice_before = requested_position(&app).slice;
    let cases = [
        (egui::Key::H, ViewerKey::H, (-24.0, 0.0)),
        (egui::Key::J, ViewerKey::J, (0.0, 24.0)),
        (egui::Key::K, ViewerKey::K, (0.0, -24.0)),
        (egui::Key::L, ViewerKey::L, (24.0, 0.0)),
    ];
    for invert in [false, true] {
        app.viewer_settings.invert_pan = invert;
        for (key, viewer_key, (dx, dy)) in cases {
            app.camera_mut().reset_fit(300.0, 400.0);
            let before = app
                .camera()
                .screen_rect(800.0, 600.0, 300.0, 400.0)
                .unwrap();
            let expected = if invert { (-dx, -dy) } else { (dx, dy) };
            let events = parsed_viewer_events(&[
                key_event(key, Some(key), true, egui::Modifiers::CTRL),
                key_event(key, Some(key), false, egui::Modifiers::CTRL),
            ]);
            let (changed, owner) = app.process_viewer_events(&events, ms(0));
            assert!(!changed);
            assert!(owner.is_none());
            assert_eq!(app.gestures.active_key(), None);
            // The helper identifies the same expected direction.
            let _ = viewer_key;
            let after = app
                .camera()
                .screen_rect(800.0, 600.0, 300.0, 400.0)
                .unwrap();
            assert!(
                close(after.min[0], before.min[0] + expected.0)
                    && close(after.min[1], before.min[1] + expected.1),
                "{invert} {viewer_key:?}: {:?} -> {:?}",
                before,
                after
            );
        }
    }

    // Middle-button dragging still moves the image with the pointer when
    // keyboard panning is inverted.
    app.viewer_settings.invert_pan = true;
    app.camera_mut().reset_fit(300.0, 400.0);
    let area_min = app.view_geometry.unwrap().area.min;
    let centre = egui::pos2(area_min.x + 400.0, area_min.y + 300.0);
    let before = app
        .camera()
        .screen_rect(800.0, 600.0, 300.0, 400.0)
        .unwrap();
    app.process_pointer_events(
        &[pointer_button(centre, egui::PointerButton::Middle, true)],
        ms(10),
    );
    app.process_pointer_events(
        &[pointer_moved(egui::pos2(centre.x + 24.0, centre.y + 24.0))],
        ms(11),
    );
    let after = app
        .camera()
        .screen_rect(800.0, 600.0, 300.0, 400.0)
        .unwrap();
    assert!(close(after.min[0], before.min[0] + 24.0));
    assert!(close(after.min[1], before.min[1] + 24.0));
    app.process_pointer_events(
        &[pointer_button(centre, egui::PointerButton::Middle, false)],
        ms(12),
    );
    assert_eq!(requested_position(&app).slice, slice_before);
    assert!(app.scroll_trace.flush().is_empty());
}

#[test]
fn applying_settings_preserves_camera_and_writes_only_on_apply() {
    let ctx = egui::Context::default();
    let dir = TestDir::new("settings-camera");
    let settings_file = dir.path().join("scroll.conf");
    let mut app = directory_app(8);
    app.state = ViewState::Picker;
    app.settings_path = Some(settings_file.clone());
    app.state = ViewState::Synthetic(LoadedView {
        frame: FrameState::new(),
        texture: ctx.load_texture(
            "settings-camera-test",
            gray_image(&FrameState::new()),
            egui::TextureOptions::LINEAR,
        ),
    });
    app.camera_mut().reset_fit(
        FrameState::new().image().display_width(),
        FrameState::new().image().display_height(),
    );
    app.set_camera_key(Some(CameraKey::Synthetic));
    app.view_geometry = Some(ViewGeometry {
        area: egui::Rect::from_min_size(egui::pos2(0.0, 40.0), egui::vec2(800.0, 600.0)),
        image_width: FrameState::new().image().display_width(),
        image_height: FrameState::new().image().display_height(),
    });
    assert!(app.zoom_camera(1, 4));
    assert!(app.pan_camera(1, 1, 2));
    let camera_before = app.camera();

    let f12 = [press(egui::Key::F12, Some(egui::Key::F12))];
    let enter = [press(egui::Key::Enter, Some(egui::Key::Enter))];
    app.process_early_input(&f12, ms(0), &ctx);
    {
        let dialog = app.settings_modal.as_mut().expect("dialog opens");
        dialog.start_text = "120".into();
        dialog.interval_text = "30".into();
        dialog.zoom_text = "1".into();
        dialog.invert_pan = true;
    }
    // Draft edits alone do not write the config file.
    assert!(!settings_file.exists());
    let early = app.process_early_input(&enter, ms(1), &ctx);
    assert!(early.apply_settings);
    assert!(app.try_apply_scroll_settings(ms(1)));
    assert!(app.settings_modal.is_none());
    assert_eq!(
        app.camera(),
        camera_before,
        "apply keeps the image position"
    );
    assert_eq!(app.viewer_settings.zoom_step_percent, 1);
    assert!(app.viewer_settings.invert_pan);
    assert_eq!(app.gestures.timing().start_ms, 120);
    assert_eq!(app.gestures.timing().interval_ms, 30);
    assert_eq!(
        settings::load_from(&settings_file),
        app.viewer_settings,
        "explicit apply writes the whole v2 config"
    );

    // The next gesture uses the newly applied 1% step and inverted pan.
    let events = parsed_viewer_events(&[
        press(egui::Key::Z, Some(egui::Key::Z)),
        press(egui::Key::J, Some(egui::Key::J)),
    ]);
    app.process_viewer_events(&events, ms(2));
    assert!(close(app.camera().zoom(), camera_before.zoom() / 0.99));
    let events = parsed_viewer_events(&[
        key_event(
            egui::Key::J,
            Some(egui::Key::J),
            false,
            egui::Modifiers::NONE,
        ),
        key_event(
            egui::Key::Z,
            Some(egui::Key::Z),
            false,
            egui::Modifiers::NONE,
        ),
        key_event(
            egui::Key::H,
            Some(egui::Key::H),
            true,
            egui::Modifiers::CTRL,
        ),
        key_event(
            egui::Key::H,
            Some(egui::Key::H),
            false,
            egui::Modifiers::CTRL,
        ),
    ]);
    app.process_viewer_events(&events, ms(3));
    let after_pan = app.camera();
    assert_ne!(after_pan.center(), camera_before.center());
}

#[test]
fn settings_modal_renders_in_small_window() {
    let ctx = egui::Context::default();
    let mut dialog = ScrollSettingsDialog::new(ViewerSettings::default());
    let input = || egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(320.0, 260.0),
        )),
        ..Default::default()
    };
    // First frame builds fonts/layout, second frame uses the layout.
    for _ in 0..2 {
        let mut output = ctx.run_ui(input(), |ui| {
            let action = draw_scroll_settings_modal(ui.ctx(), &mut dialog);
            assert_eq!(action, SettingsModalAction::None);
        });
        output.textures_delta.clear();
    }
    // The window fits inside the minimum window client area.
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 260.0));
    assert!(screen.width() >= 260.0);
    assert!(scroll_settings_modal_width(screen) <= screen.width());
    assert!(scroll_settings_modal_body_height(screen) > 0.0);
}

#[test]
fn help_opens_in_allowed_states_and_not_while_loading() {
    let ctx = egui::Context::default();
    let f1 = [press(egui::Key::F1, Some(egui::Key::F1))];
    let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];

    // Picker: F1 opens, Esc closes only help, system repeat is ignored.
    let mut app = directory_app(2);
    app.state = ViewState::Picker;
    let repeat_f1 = [repeat_key_event(egui::Key::F1, Some(egui::Key::F1))];
    let early = app.process_early_input(&repeat_f1, ms(0), &ctx);
    assert!(!early.blocking);
    assert!(app.help_modal.is_none());
    let early = app.process_early_input(&f1, ms(1), &ctx);
    assert!(early.blocking);
    assert!(app.help_modal.is_some());
    let early = app.process_early_input(&repeat_f1, ms(2), &ctx);
    assert!(early.blocking);
    assert!(app.help_modal.is_some());
    let early = app.process_early_input(&esc, ms(3), &ctx);
    assert!(early.blocking);
    assert!(!early.close_window);
    assert!(app.help_modal.is_none());

    // Loading / first-frame import does not open help.
    app.state = ViewState::Loading;
    let early = app.process_early_input(&f1, ms(4), &ctx);
    assert!(!early.blocking);
    assert!(app.help_modal.is_none());

    // Error screen opens help.
    app.state = ViewState::Error {
        message: LoadError::Io.message(),
        skipped: None,
        sources_total: 0,
        sources_failed: 0,
    };
    assert!(app.can_open_help());
    let early = app.process_early_input(&f1, ms(5), &ctx);
    assert!(early.blocking);
    assert!(app.help_modal.is_some());
    app.process_early_input(&f1, ms(6), &ctx);
    assert!(app.help_modal.is_none());

    // Synthetic and single-file views open help.
    let frame = FrameState::new();
    let texture = ctx.load_texture(
        "help-synthetic-test",
        gray_image(&frame),
        egui::TextureOptions::LINEAR,
    );
    app.state = ViewState::Synthetic(LoadedView { frame, texture });
    app.process_early_input(&f1, ms(7), &ctx);
    assert!(app.help_modal.is_some());
    app.process_early_input(&esc, ms(8), &ctx);
    assert!(app.help_modal.is_none());

    let image = kddv_native::frame::Image::new(40, 30, [1.0, 1.0], vec![0.0; 1200]).unwrap();
    app.apply_loaded_target(&ctx, LoadedTarget::File(Ok(image)));
    assert!(matches!(app.state, ViewState::Image(_)));
    app.process_early_input(&f1, ms(9), &ctx);
    assert!(app.help_modal.is_some());
    app.process_early_input(&esc, ms(10), &ctx);
    assert!(app.help_modal.is_none());

    // Directory view with a shown frame opens help; a pending directory
    // (first slice still importing) does not, while a first-slice decode
    // error screen does.
    let mut pending = directory_app(2);
    assert!(!pending.can_open_help());
    let early = pending.process_early_input(&f1, ms(11), &ctx);
    assert!(!early.blocking);
    assert!(pending.help_modal.is_none());

    let mut failed = directory_app(2);
    let request = match &mut failed.state {
        ViewState::Directory(directory) => directory.session_mut().sync().expect("initial request"),
        _ => panic!("not in directory"),
    };
    let outcome = match &mut failed.state {
        ViewState::Directory(directory) => directory.session_mut().handle_response(
            DecodeResponse {
                generation: request.generation,
                id: request.id,
                result: Err(LoadError::Corrupt),
            },
            8192,
        ),
        _ => panic!("not in directory"),
    };
    assert!(matches!(outcome, ResponseOutcome::Failed { .. }));
    assert!(failed.can_open_help());
    let early = failed.process_early_input(&f1, ms(12), &ctx);
    assert!(early.blocking);
    assert!(failed.help_modal.is_some());

    install_viewer_geometry(&mut app, 300.0, 400.0);
    if let ViewState::Directory(directory) = &mut app.state {
        directory.shown = Some(LoadedView {
            frame: FrameState::new(),
            texture: ctx.load_texture(
                "help-directory-test",
                gray_image(&FrameState::new()),
                egui::TextureOptions::LINEAR,
            ),
        });
    }
    assert!(app.can_open_help());
    app.process_early_input(&f1, ms(12), &ctx);
    assert!(app.help_modal.is_some());
}

#[test]
fn help_and_settings_modals_never_stack_and_esc_closes_only_the_modal() {
    let ctx = egui::Context::default();
    let mut app = directory_app(4);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    let f1 = [press(egui::Key::F1, Some(egui::Key::F1))];
    let f12 = [press(egui::Key::F12, Some(egui::Key::F12))];
    let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];

    let early = app.process_early_input(&f12, ms(0), &ctx);
    assert!(early.blocking);
    assert!(app.settings_modal.is_some());
    assert!(app.help_modal.is_none());

    // F1 is swallowed by the open settings modal and does not stack.
    let early = app.process_early_input(&f1, ms(1), &ctx);
    assert!(early.blocking);
    assert!(app.settings_modal.is_some());
    assert!(app.help_modal.is_none());

    let early = app.process_early_input(&esc, ms(2), &ctx);
    assert!(early.blocking);
    assert!(!early.close_window);
    assert!(app.settings_modal.is_none());
    assert!(app.help_modal.is_none());

    let early = app.process_early_input(&f1, ms(3), &ctx);
    assert!(early.blocking);
    assert!(app.help_modal.is_some());
    assert!(app.settings_modal.is_none());

    // F12 is swallowed by the open help modal and does not stack.
    let early = app.process_early_input(&f12, ms(4), &ctx);
    assert!(early.blocking);
    assert!(app.help_modal.is_some());
    assert!(app.settings_modal.is_none());

    let early = app.process_early_input(&esc, ms(5), &ctx);
    assert!(early.blocking);
    assert!(!early.close_window);
    assert!(app.help_modal.is_none());
    assert!(app.settings_modal.is_none());

    // A second Esc must never close the viewer.
    let early = app.process_early_input(&esc, ms(6), &ctx);
    assert!(early.blocking);
    assert!(!early.close_window);
}

#[test]
fn help_modal_blocks_input_stops_gestures_and_finishes_trace() {
    let ctx = egui::Context::default();
    let mut app = directory_app(16);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    let area_min = app.view_geometry.unwrap().area.min;
    let centre = egui::pos2(area_min.x + 400.0, area_min.y + 300.0);

    let early = app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(0), &ctx);
    assert!(!early.blocking);
    assert_eq!(requested_position(&app).slice, 1);
    assert!(app.gestures.is_active());
    let outstanding = match &app.state {
        ViewState::Directory(directory) => directory
            .session()
            .outstanding_id()
            .expect("initial request"),
        _ => panic!("not in directory"),
    };
    app.process_pointer_events(
        &[pointer_button(centre, egui::PointerButton::Secondary, true)],
        ms(1),
    );
    assert!(app.pointer_gesture.is_some());

    // Opening help stops the hold and pointer capture like F12, while the
    // in-flight request can finish in diagnostics.
    let f1 = [press(egui::Key::F1, Some(egui::Key::F1))];
    let early = app.process_early_input(&f1, ms(2), &ctx);
    assert!(early.blocking);
    assert!(app.help_modal.is_some());
    assert!(!app.gestures.is_active());
    assert!(app.pointer_gesture.is_none());
    assert!(app.scroll_trace.flush().is_empty());

    let preset_before = app.window_slot();
    let slice_before = requested_position(&app).slice;
    let camera_before = app.camera();
    let blocked_events = [
        press(egui::Key::J, Some(egui::Key::J)),
        press(egui::Key::K, Some(egui::Key::K)),
        press(egui::Key::ArrowDown, Some(egui::Key::ArrowDown)),
        press(egui::Key::Num1, Some(egui::Key::Num1)),
        press(egui::Key::Num2, Some(egui::Key::Num2)),
        press(egui::Key::Space, Some(egui::Key::Space)),
        press(egui::Key::Enter, Some(egui::Key::Enter)),
        press(egui::Key::F5, Some(egui::Key::F5)),
        wheel(-1.0, egui::Modifiers::NONE),
        pointer_button(centre, egui::PointerButton::Secondary, true),
        pointer_moved(egui::pos2(centre.x, centre.y - 100.0)),
    ];
    let early = app.process_early_input(&blocked_events, ms(3), &ctx);
    assert!(early.blocking);
    assert!(!early.close_window);
    assert!(matches!(app.state, ViewState::Directory(_)));
    assert_eq!(requested_position(&app).slice, slice_before);
    assert_eq!(app.window_slot(), preset_before);
    assert_eq!(app.camera(), camera_before);
    assert!(app.pointer_gesture.is_none());
    assert!(!app.gestures.is_active());
    assert!(app.help_modal.is_some());

    // Esc closes only help; old holds are not resumed after closing.
    let early = app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(4),
        &ctx,
    );
    assert!(early.blocking);
    assert!(!early.close_window);
    assert!(app.help_modal.is_none());
    assert!(app.pointer_gesture.is_none());
    assert!(!app.gestures.is_active());
    assert!(app.auto_scroll_step(ms(120)).is_none());
    assert_eq!(requested_position(&app).slice, slice_before);

    app.scroll_trace.response(outstanding, true, ms(30));
    let summaries = app.scroll_trace.flush();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].steps, 1);
    assert_eq!(summaries[0].prepared_images, 1);

    // A fresh press after closing works normally.
    let early = app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(40), &ctx);
    assert!(!early.blocking);
    assert_eq!(requested_position(&app).slice, slice_before + 1);
    assert!(app.gestures.is_active());
}

#[test]
fn help_modal_focuses_search_types_and_releases_focus_on_close() {
    let ctx = egui::Context::default();
    let mut app = directory_app(8);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 720.0));
    let f1 = [press(egui::Key::F1, Some(egui::Key::F1))];
    app.process_early_input(&f1, ms(0), &ctx);
    assert!(app.help_modal.is_some());

    let draw = |events: Vec<egui::Event>, app: &mut KddvApp| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            },
            |ui| {
                let action = match app.help_modal.as_mut() {
                    Some(dialog) => draw_help_modal(ui.ctx(), dialog),
                    None => HelpModalAction::None,
                };
                assert_eq!(action, HelpModalAction::None);
            },
        );
        output.textures_delta.clear();
    };
    // First frame requests focus for the search field.
    draw(Vec::new(), &mut app);
    assert!(ctx.memory(|memory| memory.has_focus(help_search_id())));

    // Keys that normally navigate or set W/C are swallowed by help.
    let slice_before = requested_position(&app).slice;
    let preset_before = app.window_slot();
    let keys = [
        press(egui::Key::J, Some(egui::Key::J)),
        press(egui::Key::K, Some(egui::Key::K)),
        press(egui::Key::Num1, Some(egui::Key::Num1)),
        press(egui::Key::Num2, Some(egui::Key::Num2)),
        press(egui::Key::Space, Some(egui::Key::Space)),
        press(egui::Key::Enter, Some(egui::Key::Enter)),
    ];
    let early = app.process_early_input(&keys, ms(1), &ctx);
    assert!(early.blocking);
    assert_eq!(requested_position(&app).slice, slice_before);
    assert_eq!(app.window_slot(), preset_before);

    // Text typed goes into the search field, not the viewer.
    let text = vec![egui::Event::Text("jk12".into())];
    assert!(app.process_early_input(&text, ms(2), &ctx).blocking);
    draw(text, &mut app);
    assert_eq!(app.help_modal.as_ref().unwrap().query, "jk12");
    assert!(help::filter("jk12").is_empty());
    assert_eq!(requested_position(&app).slice, slice_before);
    assert_eq!(app.window_slot(), preset_before);

    // Clearing via Backspace returns the full list.
    for step in 0..4 {
        let backspace = vec![egui::Event::Key {
            key: egui::Key::Backspace,
            physical_key: Some(egui::Key::Backspace),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }];
        assert!(
            app.process_early_input(&backspace, ms(3 + step), &ctx)
                .blocking
        );
        draw(backspace, &mut app);
    }
    assert_eq!(app.help_modal.as_ref().unwrap().query, "");
    assert_eq!(help::filter("").len(), help::HELP_ENTRIES.len());

    // Closing releases focus, resets the draft and lets navigation resume.
    let early = app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(10),
        &ctx,
    );
    assert!(early.blocking);
    assert!(!early.close_window);
    assert!(app.help_modal.is_none());
    assert!(!ctx.memory(|memory| memory.has_focus(help_search_id())));
    let early = app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(11), &ctx);
    assert!(!early.blocking);
    assert_eq!(requested_position(&app).slice, slice_before + 1);

    // Reopening starts with an empty query and focus requested again.
    app.process_early_input(&f1, ms(12), &ctx);
    let dialog = app.help_modal.as_ref().expect("help reopens");
    assert_eq!(dialog.query, "");
    assert!(dialog.focus_search);
}

#[test]
fn help_modal_blocks_picker_navigation_and_search_types_over_picker() {
    let ctx = egui::Context::default();
    let dir = TestDir::new("help-picker");
    let one = dir.path().join("one.dcm");
    let two = dir.path().join("two.dcm");
    std::fs::write(&one, b"not a dicom, only a listing entry").expect("write one");
    std::fs::write(&two, b"not a dicom, only a listing entry").expect("write two");
    let mut app = directory_app(2);
    app.state = ViewState::Picker;
    app.picker = PickerModel::new(dir.path().clone());
    let id = app.picker.request(dir.path().clone());
    assert!(app.picker.apply_result(
        id,
        Ok(vec![
            kddv_native::picker::Entry {
                name: "one.dcm".into(),
                path: one,
                kind: kddv_native::picker::EntryKind::File,
            },
            kddv_native::picker::Entry {
                name: "two.dcm".into(),
                path: two,
                kind: kddv_native::picker::EntryKind::File,
            },
        ])
    ));
    app.picker.select(0);
    assert_eq!(app.picker.selected(), Some(0));

    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 480.0));
    app.process_early_input(&[press(egui::Key::F1, Some(egui::Key::F1))], ms(0), &ctx);
    assert!(app.help_modal.is_some());
    let draw = |events: Vec<egui::Event>, app: &mut KddvApp| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            },
            |ui| {
                let action = match app.help_modal.as_mut() {
                    Some(dialog) => draw_help_modal(ui.ctx(), dialog),
                    None => HelpModalAction::None,
                };
                assert_eq!(action, HelpModalAction::None);
            },
        );
        output.textures_delta.clear();
    };
    draw(Vec::new(), &mut app);
    assert!(ctx.memory(|memory| memory.has_focus(help_search_id())));

    let path_before = app.picker.current_path().to_path_buf();
    let blocked = [
        press(egui::Key::J, Some(egui::Key::J)),
        press(egui::Key::K, Some(egui::Key::K)),
        press(egui::Key::Num1, Some(egui::Key::Num1)),
        press(egui::Key::Num2, Some(egui::Key::Num2)),
        press(egui::Key::Enter, Some(egui::Key::Enter)),
    ];
    let early = app.process_early_input(&blocked, ms(1), &ctx);
    assert!(early.blocking);
    assert!(matches!(app.state, ViewState::Picker));
    assert_eq!(app.picker.selected(), Some(0));
    assert_eq!(app.picker.current_path(), path_before.as_path());

    let text = vec![egui::Event::Text("jk12".into())];
    assert!(app.process_early_input(&text, ms(2), &ctx).blocking);
    draw(text, &mut app);
    assert_eq!(app.help_modal.as_ref().unwrap().query, "jk12");
    assert_eq!(app.picker.selected(), Some(0));
    assert_eq!(app.picker.current_path(), path_before.as_path());

    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(3),
        &ctx,
    );
    assert!(app.help_modal.is_none());
    assert!(matches!(app.state, ViewState::Picker));
    let early = app.process_early_input(&[press(egui::Key::J, Some(egui::Key::J))], ms(4), &ctx);
    assert!(!early.blocking);
    assert_eq!(app.picker.selected(), Some(1));
}

#[test]
fn help_table_uses_available_glyphs() {
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(Default::default(), |ui| {
        let font = egui::TextStyle::Body.resolve(ui.style());
        ui.fonts_mut(|fonts| {
            for topic in help::HelpTopic::ALL {
                for c in topic.title().chars() {
                    assert!(fonts.has_glyph(&font, c), "Missing glyph {c}");
                }
            }
            for entry in help::HELP_ENTRIES {
                for text in [entry.section, entry.action, entry.keys] {
                    for c in text.chars() {
                        assert!(fonts.has_glyph(&font, c), "Missing glyph {c} in {text}");
                    }
                }
            }
        });
    });
    output.textures_delta.clear();
}

#[test]
fn help_modal_renders_in_small_window_and_high_dpi() {
    let ctx = egui::Context::default();
    ctx.set_pixels_per_point(1.5);
    let mut dialog = HelpDialog::new(help::HelpTopic::Opening);
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 260.0));
    let input = || egui::RawInput {
        screen_rect: Some(screen),
        ..Default::default()
    };
    for _ in 0..2 {
        let mut output = ctx.run_ui(input(), |ui| {
            assert_eq!(
                draw_help_modal(ui.ctx(), &mut dialog),
                HelpModalAction::None
            );
        });
        output.textures_delta.clear();
    }
    assert!(ctx.memory(|memory| memory.has_focus(help_search_id())));
    assert!(help_modal_width(screen) <= screen.width());
    assert!(help_modal_list_height(screen) > 0.0);
    for topic in help::HelpTopic::ALL {
        dialog.select_topic(topic);
        for _ in 0..2 {
            let mut output = ctx.run_ui(input(), |ui| {
                assert_eq!(
                    draw_help_modal(ui.ctx(), &mut dialog),
                    HelpModalAction::None
                );
            });
            output.textures_delta.clear();
        }
        let response = ctx
            .read_response(help_topic_id(topic))
            .expect("topic tab rendered in small window");
        assert!(response.rect.width() <= screen.width());
        assert_eq!(dialog.topic, topic);
        assert!(!dialog.visible_entries().is_empty(), "{topic}");
    }
    // An empty result still draws without panicking and shows the message.
    dialog.query = "нет-такого-сочетания".into();
    dialog.scroll_to_top = true;
    let mut output = ctx.run_ui(input(), |ui| {
        assert_eq!(
            draw_help_modal(ui.ctx(), &mut dialog),
            HelpModalAction::None
        );
    });
    output.textures_delta.clear();
    assert!(!dialog.query.is_empty());
    assert!(dialog.visible_entries().is_empty());
}

#[test]
fn help_starts_with_current_screen_topic() {
    let ctx = egui::Context::default();
    let mut app = directory_app(4);
    assert_eq!(app.initial_help_topic(), help::HelpTopic::Viewing);
    let ViewState::Directory(directory) = &mut app.state else {
        panic!("directory view");
    };
    assert!(directory.workspace.set_layout(Layout::Grid));
    assert_eq!(app.initial_help_topic(), help::HelpTopic::WindowsLink);
    app.active_tool = Some(ActiveTool {
        key: FrameKey::Synthetic,
        kind: ToolKind::Ruler,
        draft: ToolDraft::RulerPending,
    });
    assert_eq!(app.initial_help_topic(), help::HelpTopic::Measurement);
    app.active_tool = None;
    install_viewer_geometry(&mut app, 300.0, 400.0);
    let f1 = [press(egui::Key::F1, Some(egui::Key::F1))];
    app.process_early_input(&f1, ms(1), &ctx);
    assert_eq!(
        app.help_modal.as_ref().expect("help").topic,
        help::HelpTopic::WindowsLink
    );
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(2),
        &ctx,
    );
    app.state = ViewState::Picker;
    assert_eq!(app.initial_help_topic(), help::HelpTopic::Opening);
    app.state = ViewState::Error {
        message: "ошибка",
        skipped: None,
        sources_total: 0,
        sources_failed: 0,
    };
    assert_eq!(app.initial_help_topic(), help::HelpTopic::Opening);
    app.process_early_input(&f1, ms(3), &ctx);
    assert_eq!(
        app.help_modal.as_ref().expect("help").topic,
        help::HelpTopic::Opening
    );
}

#[test]
fn help_topic_clicks_and_search_reset_navigation() {
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 720.0));
    let mut app = directory_app(4);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    app.process_early_input(&[press(egui::Key::F1, Some(egui::Key::F1))], ms(0), &ctx);
    assert_eq!(
        app.help_modal.as_ref().expect("help").topic,
        help::HelpTopic::Viewing
    );
    let draw = |events: Vec<egui::Event>, app: &mut KddvApp| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            },
            |ui| {
                let action = match app.help_modal.as_mut() {
                    Some(dialog) => draw_help_modal(ui.ctx(), dialog),
                    None => HelpModalAction::None,
                };
                assert_eq!(action, HelpModalAction::None);
            },
        );
        output.textures_delta.clear();
    };
    draw(Vec::new(), &mut app);
    assert!(ctx.memory(|memory| memory.has_focus(help_search_id())));
    assert_eq!(
        app.help_modal.as_ref().unwrap().visible_entries(),
        help::entries_in_topic(help::HelpTopic::Viewing)
    );

    // Cyrillic search still looks across every topic.
    let text = vec![egui::Event::Text("Кобб".into())];
    assert!(app.process_early_input(&text, ms(1), &ctx).blocking);
    draw(text, &mut app);
    {
        let dialog = app.help_modal.as_ref().unwrap();
        assert_eq!(dialog.query, "Кобб");
        assert_eq!(dialog.topic, help::HelpTopic::Viewing);
        assert!(dialog
            .visible_entries()
            .iter()
            .any(|entry| entry.topic == help::HelpTopic::Measurement
                && entry.action.contains("Кобба")));
    }

    // Clicking a topic switches immediately, clears the query and returns focus.
    let topic_rect = ctx
        .read_response(help_topic_id(help::HelpTopic::Measurement))
        .expect("measurement tab rendered")
        .rect;
    let center = topic_rect.center();
    draw(vec![pointer_moved(center)], &mut app);
    draw(
        vec![
            pointer_moved(center),
            pointer_button(center, egui::PointerButton::Primary, true),
        ],
        &mut app,
    );
    draw(
        vec![
            pointer_moved(center),
            pointer_button(center, egui::PointerButton::Primary, false),
        ],
        &mut app,
    );
    {
        let dialog = app.help_modal.as_ref().unwrap();
        assert_eq!(dialog.topic, help::HelpTopic::Measurement);
        assert_eq!(dialog.query, "");
        assert!(dialog.focus_search);
    }
    draw(Vec::new(), &mut app);
    assert!(ctx.memory(|memory| memory.has_focus(help_search_id())));
    assert_eq!(
        app.help_modal.as_ref().unwrap().visible_entries(),
        help::entries_in_topic(help::HelpTopic::Measurement)
    );

    // The clear button resets the query without changing the topic.
    let text = vec![egui::Event::Text("папка".into())];
    assert!(app.process_early_input(&text, ms(2), &ctx).blocking);
    draw(text, &mut app);
    assert!(app
        .help_modal
        .as_ref()
        .unwrap()
        .visible_entries()
        .iter()
        .any(|entry| entry.topic == help::HelpTopic::Opening));
    let clear_rect = ctx
        .read_response(help_clear_id())
        .expect("clear button rendered")
        .rect;
    let clear_center = clear_rect.center();
    draw(vec![pointer_moved(clear_center)], &mut app);
    draw(
        vec![
            pointer_moved(clear_center),
            pointer_button(clear_center, egui::PointerButton::Primary, true),
        ],
        &mut app,
    );
    draw(
        vec![
            pointer_moved(clear_center),
            pointer_button(clear_center, egui::PointerButton::Primary, false),
        ],
        &mut app,
    );
    {
        let dialog = app.help_modal.as_ref().unwrap();
        assert_eq!(dialog.query, "");
        assert_eq!(dialog.topic, help::HelpTopic::Measurement);
        assert!(dialog.focus_search);
    }
    draw(Vec::new(), &mut app);
    assert!(ctx.memory(|memory| memory.has_focus(help_search_id())));
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(3),
        &ctx,
    );
    assert!(app.help_modal.is_none());
    assert!(!ctx.memory(|memory| memory.has_focus(help_search_id())));
}

#[test]
fn help_topic_select_and_clear_reset_query_and_scroll() {
    let mut dialog = HelpDialog::new(help::HelpTopic::Viewing);
    dialog.query = "Кобб".into();
    dialog.scroll_to_top = false;
    dialog.select_topic(help::HelpTopic::Measurement);
    assert_eq!(dialog.topic, help::HelpTopic::Measurement);
    assert_eq!(dialog.query, "");
    assert!(dialog.scroll_to_top);
    assert!(dialog.focus_search);
    assert_eq!(
        dialog.visible_entries(),
        help::entries_in_topic(help::HelpTopic::Measurement)
    );

    dialog.query = "архив".into();
    dialog.scroll_to_top = false;
    dialog.focus_search = false;
    dialog.clear_search();
    assert_eq!(dialog.topic, help::HelpTopic::Measurement);
    assert_eq!(dialog.query, "");
    assert!(dialog.scroll_to_top);
    assert!(dialog.focus_search);

    dialog.select_topic(help::HelpTopic::WindowsLink);
    assert_eq!(dialog.topic, help::HelpTopic::WindowsLink);
    assert_eq!(
        dialog.visible_entries(),
        help::entries_in_topic(help::HelpTopic::WindowsLink)
    );
    dialog.query = "нет-такого-сочетания".into();
    assert!(dialog.visible_entries().is_empty());
}

#[test]
fn n11d_cursor_setting_applies_cancels_resets_and_survives_restart() {
    let ctx = egui::Context::default();
    let dir = TestDir::new("cursor-setting");
    let settings_file = dir.path().join("scroll.conf");
    let mut app = directory_app(2);
    app.state = ViewState::Picker;
    app.settings_path = Some(settings_file.clone());
    assert!(app.viewer_settings.hide_cursor);

    let f12 = [press(egui::Key::F12, Some(egui::Key::F12))];
    let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];
    let enter = [press(egui::Key::Enter, Some(egui::Key::Enter))];

    // Cancelling a draft keeps the enabled default and writes nothing.
    app.process_early_input(&f12, ms(0), &ctx);
    {
        let dialog = app.settings_modal.as_mut().expect("dialog opens");
        assert!(dialog.hide_cursor);
        dialog.hide_cursor = false;
    }
    app.process_early_input(&esc, ms(1), &ctx);
    assert!(app.settings_modal.is_none());
    assert!(app.viewer_settings.hide_cursor);
    assert!(!settings_file.exists());

    // Reset returns the checkbox to the default (enabled) without applying.
    app.process_early_input(&f12, ms(2), &ctx);
    {
        let dialog = app.settings_modal.as_mut().expect("dialog reopens");
        dialog.hide_cursor = false;
        dialog.reset_defaults();
        assert!(dialog.hide_cursor);
        assert_eq!(
            dialog.parsed().map(|settings| settings.hide_cursor),
            Ok(true)
        );
    }
    app.process_early_input(&esc, ms(3), &ctx);
    assert!(app.viewer_settings.hide_cursor);

    // Apply disables it, saves to disk and a restarted dialog reads it back.
    app.process_early_input(&f12, ms(4), &ctx);
    {
        let dialog = app.settings_modal.as_mut().expect("dialog reopens");
        dialog.hide_cursor = false;
    }
    let early = app.process_early_input(&enter, ms(5), &ctx);
    assert!(early.apply_settings);
    assert!(app.try_apply_scroll_settings(ms(5)));
    assert!(app.settings_modal.is_none());
    assert!(!app.viewer_settings.hide_cursor);
    let loaded = settings::load_from(&settings_file);
    assert!(!loaded.hide_cursor);
    let reopened = ScrollSettingsDialog::new(loaded);
    assert!(!reopened.hide_cursor);
    assert_eq!(
        reopened.parsed().map(|settings| settings.hide_cursor),
        Ok(false)
    );
}
