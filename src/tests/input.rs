//! Input-related binary tests.

use super::common::*;
use crate::*;

#[test]
fn f11_toggles_the_actual_viewport_without_closing_a_dialog() {
    let ctx = egui::Context::default();
    let mut app = directory_app(2);
    app.windows_modal = Some(WindowsDialog::new(&app.window_levels));
    let f11 = egui::Key::F11;
    for (fullscreen, event, expected) in [
        (true, press(f11, None), Some(false)),
        (false, press(f11, None), Some(true)),
        (true, key_event(f11, None, true, egui::Modifiers::ALT), None),
        (
            true,
            key_event(f11, None, false, egui::Modifiers::NONE),
            None,
        ),
    ] {
        let mut raw = egui::RawInput::default();
        raw.viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .fullscreen = Some(fullscreen);
        let mut output = ctx.run_ui(raw, |ui| {
            app.process_early_input(std::slice::from_ref(&event), ms(0), ui.ctx());
        });
        output.textures_delta.clear();
        let root = &output.viewport_output[&egui::ViewportId::ROOT];
        let command = root.commands.iter().find_map(|command| match command {
            egui::ViewportCommand::Fullscreen(value) => Some(*value),
            _ => None,
        });
        assert_eq!(command, expected);
        assert!(app.windows_modal.is_some());
    }
}

#[test]
fn texture_limit_applies_to_each_side() {
    assert!(fits_texture(8192, 2, 8192));
    assert!(!fits_texture(32768, 2, 8192));
    assert!(!fits_texture(2, 32768, 8192));
}

#[test]
fn physical_num2_with_logical_num1_selects_second_slot() {
    let events = [press(egui::Key::Num1, Some(egui::Key::Num2))];
    assert_eq!(
        window_slot_from_events(&events, &WindowLevels::default()),
        Some(WindowSlot::Two)
    );
}

#[test]
fn physical_a_with_logical_num2_selects_nothing() {
    let events = [press(egui::Key::Num2, Some(egui::Key::A))];
    assert_eq!(
        window_slot_from_events(&events, &WindowLevels::default()),
        None
    );
}

#[test]
fn missing_physical_key_falls_back_to_logical_digit() {
    let events = [press(egui::Key::Num2, None)];
    assert_eq!(
        window_slot_from_events(&events, &WindowLevels::default()),
        Some(WindowSlot::Two)
    );
}

#[test]
fn release_selects_nothing() {
    let events = [key_event(
        egui::Key::Num1,
        Some(egui::Key::Num1),
        false,
        egui::Modifiers::NONE,
    )];
    assert_eq!(
        window_slot_from_events(&events, &WindowLevels::default()),
        None
    );
}

#[test]
fn modifiers_on_the_event_select_nothing() {
    for modifiers in [
        egui::Modifiers::SHIFT,
        egui::Modifiers::CTRL,
        egui::Modifiers::ALT,
    ] {
        let events = [key_event(
            egui::Key::Num1,
            Some(egui::Key::Num1),
            true,
            modifiers,
        )];
        assert_eq!(
            window_slot_from_events(&events, &WindowLevels::default()),
            None
        );
    }
}

#[test]
fn modifier_released_in_the_same_frame_stays_ignored() {
    // The press itself carries Ctrl; the frame's final modifier state is
    // empty (Ctrl was released before the frame was handled). The event's
    // own modifiers must decide, not the current input state.
    let events = [
        key_event(
            egui::Key::Num1,
            Some(egui::Key::Num1),
            true,
            egui::Modifiers::CTRL,
        ),
        key_event(
            egui::Key::Num1,
            Some(egui::Key::Num1),
            false,
            egui::Modifiers::NONE,
        ),
    ];
    assert_eq!(
        window_slot_from_events(&events, &WindowLevels::default()),
        None
    );
}

#[test]
fn last_matching_press_in_frame_wins() {
    let events = [
        press(egui::Key::Num2, Some(egui::Key::Num2)),
        press(egui::Key::Num1, Some(egui::Key::Num1)),
    ];
    assert_eq!(
        window_slot_from_events(&events, &WindowLevels::default()),
        Some(WindowSlot::One)
    );
}

#[test]
fn slice_keys_use_physical_position_and_arrows() {
    let events = [
        press(egui::Key::J, Some(egui::Key::J)),
        press(egui::Key::ArrowDown, Some(egui::Key::ArrowDown)),
        press(egui::Key::K, Some(egui::Key::K)),
        press(egui::Key::ArrowUp, Some(egui::Key::ArrowUp)),
    ];
    assert_eq!(
        parsed_viewer_events(&events),
        vec![
            ViewerEvent::Press {
                key: ViewerKey::J,
                shift: false,
                ctrl: false,
                blocked: false
            },
            ViewerEvent::Press {
                key: ViewerKey::ArrowDown,
                shift: false,
                ctrl: false,
                blocked: false
            },
            ViewerEvent::Press {
                key: ViewerKey::K,
                shift: false,
                ctrl: false,
                blocked: false
            },
            ViewerEvent::Press {
                key: ViewerKey::ArrowUp,
                shift: false,
                ctrl: false,
                blocked: false
            },
        ]
    );

    // Physical position wins over logical key (including other layouts).
    assert_eq!(
        parsed_viewer_events(&[press(egui::Key::K, Some(egui::Key::J))]),
        vec![ViewerEvent::Press {
            key: ViewerKey::J,
            shift: false,
            ctrl: false,
            blocked: false
        }]
    );
    assert_eq!(
        parsed_viewer_events(&[press(egui::Key::J, Some(egui::Key::A))]),
        vec![ViewerEvent::Press {
            key: ViewerKey::A,
            shift: false,
            ctrl: false,
            blocked: false
        }]
    );
    assert_eq!(
        parsed_viewer_events(&[press(egui::Key::J, None)]),
        vec![ViewerEvent::Press {
            key: ViewerKey::J,
            shift: false,
            ctrl: false,
            blocked: false
        }]
    );
    assert_eq!(
        parsed_viewer_events(&[key_event(
            egui::Key::J,
            Some(egui::Key::J),
            false,
            egui::Modifiers::NONE
        )]),
        vec![ViewerEvent::Release(ViewerKey::J)]
    );
}

#[test]
fn repeat_is_ignored_and_modifiers_are_carried_for_slice_keys() {
    // System repeat never reaches the hold controller, even after a reset.
    assert!(parsed_viewer_events(&[repeat_key_event(egui::Key::J, Some(egui::Key::J))]).is_empty());
    assert_eq!(
        parsed_viewer_events(&[
            egui::Event::WindowFocused(false),
            repeat_key_event(egui::Key::J, Some(egui::Key::J)),
        ]),
        vec![ViewerEvent::FocusLost]
    );

    // Shift accelerates gestures; Ctrl selects panning; Alt blocks them.
    assert_eq!(
        parsed_viewer_events(&[key_event(
            egui::Key::J,
            Some(egui::Key::J),
            true,
            egui::Modifiers::SHIFT
        )]),
        vec![ViewerEvent::Press {
            key: ViewerKey::J,
            shift: true,
            ctrl: false,
            blocked: false
        }]
    );
    for (modifiers, shift, ctrl, blocked) in [
        (egui::Modifiers::CTRL, false, true, false),
        (egui::Modifiers::ALT, false, false, true),
        (
            egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
            true,
            true,
            false,
        ),
    ] {
        let events = [key_event(egui::Key::J, Some(egui::Key::J), true, modifiers)];
        assert_eq!(
            parsed_viewer_events(&events),
            vec![ViewerEvent::Press {
                key: ViewerKey::J,
                shift,
                ctrl,
                blocked
            }]
        );
    }
    assert_eq!(
        parsed_viewer_events(&[egui::Event::ModifiersChanged(egui::Modifiers::CTRL)]),
        vec![ViewerEvent::Modifiers {
            shift: false,
            ctrl: true,
            blocked: false
        }]
    );
    assert_eq!(
        parsed_viewer_events(&[egui::Event::ModifiersChanged(egui::Modifiers::ALT)]),
        vec![ViewerEvent::Modifiers {
            shift: false,
            ctrl: false,
            blocked: true
        }]
    );
    assert_eq!(
        parsed_viewer_events(&[egui::Event::WindowFocused(false)]),
        vec![ViewerEvent::FocusLost]
    );
}

#[test]
fn shift_period_and_comma_switch_series_without_extra_modifiers() {
    let next = [key_event(
        egui::Key::Period,
        Some(egui::Key::Period),
        true,
        egui::Modifiers::SHIFT,
    )];
    let prev = [key_event(
        egui::Key::Comma,
        Some(egui::Key::Comma),
        true,
        egui::Modifiers::SHIFT,
    )];
    assert_eq!(parsed_viewer_events(&next), vec![ViewerEvent::Series(1)]);
    assert_eq!(parsed_viewer_events(&prev), vec![ViewerEvent::Series(-1)]);

    // Physical position wins; extra modifiers are rejected; no-Shift is not
    // a series switch.
    let physical = [key_event(
        egui::Key::Comma,
        Some(egui::Key::Period),
        true,
        egui::Modifiers::SHIFT,
    )];
    assert_eq!(
        parsed_viewer_events(&physical),
        vec![ViewerEvent::Series(1)]
    );
    for modifiers in [
        egui::Modifiers::NONE,
        egui::Modifiers::SHIFT | egui::Modifiers::CTRL,
        egui::Modifiers::SHIFT | egui::Modifiers::ALT,
    ] {
        let events = [key_event(
            egui::Key::Period,
            Some(egui::Key::Period),
            true,
            modifiers,
        )];
        assert_eq!(parsed_viewer_events(&events), vec![ViewerEvent::BreakGg]);
    }
}

#[test]
fn wheel_up_is_next_slice_and_wheel_down_is_previous() {
    assert_eq!(
        parsed_viewer_events(&[wheel(1.0, egui::Modifiers::NONE)]),
        vec![ViewerEvent::WheelSlice(1)]
    );
    assert_eq!(
        parsed_viewer_events(&[wheel(-1.0, egui::Modifiers::NONE)]),
        vec![ViewerEvent::WheelSlice(-1)]
    );
    assert_eq!(
        parsed_viewer_events(&[wheel(-1.0, egui::Modifiers::CTRL)]),
        vec![ViewerEvent::BreakGg]
    );
    assert!(parsed_viewer_events(&[wheel(0.0, egui::Modifiers::NONE)]).is_empty());
}

#[test]
fn rapid_sequence_is_kept_in_event_order() {
    let events = [
        press(egui::Key::J, Some(egui::Key::J)),
        press(egui::Key::J, Some(egui::Key::J)),
        press(egui::Key::K, Some(egui::Key::K)),
    ];
    assert_eq!(
        parsed_viewer_events(&events),
        vec![
            ViewerEvent::Press {
                key: ViewerKey::J,
                shift: false,
                ctrl: false,
                blocked: false
            },
            ViewerEvent::Press {
                key: ViewerKey::J,
                shift: false,
                ctrl: false,
                blocked: false
            },
            ViewerEvent::Press {
                key: ViewerKey::K,
                shift: false,
                ctrl: false,
                blocked: false
            },
        ]
    );
}

#[test]
fn mpr_rotation_keys_physical_r_and_shift_r_reset_parse_once() {
    assert_eq!(
        parsed_viewer_events(&[press(egui::Key::L, Some(egui::Key::R))]),
        vec![ViewerEvent::Press {
            key: ViewerKey::R,
            shift: false,
            ctrl: false,
            blocked: false,
        }]
    );
    assert_eq!(
        parsed_viewer_events(&[release_key(egui::Key::R)]),
        vec![ViewerEvent::Release(ViewerKey::R)]
    );
    assert_eq!(
        parsed_viewer_events(&[key_event(
            egui::Key::R,
            Some(egui::Key::R),
            true,
            egui::Modifiers::SHIFT,
        )]),
        vec![ViewerEvent::ResetMprOrientation]
    );
    // A system repeat of Shift+R is ignored and does not reset twice.
    let repeat = [egui::Event::Key {
        key: egui::Key::R,
        physical_key: Some(egui::Key::R),
        pressed: true,
        repeat: true,
        modifiers: egui::Modifiers::SHIFT,
    }];
    assert!(parsed_viewer_events(&repeat).is_empty());
    // Ctrl+Shift+R is not the reset command and never stays free.
    assert_eq!(
        parsed_viewer_events(&[key_event(
            egui::Key::R,
            Some(egui::Key::R),
            true,
            egui::Modifiers::SHIFT | egui::Modifiers::CTRL,
        )]),
        vec![ViewerEvent::Press {
            key: ViewerKey::R,
            shift: true,
            ctrl: true,
            blocked: false,
        }]
    );
}

#[test]
fn picker_checkbox_toggles_without_opening_the_row() {
    for double in [false, true] {
        assert_eq!(
            picker_row_action(2, false, double, 10.0),
            UiAction::PickerToggleMark(2)
        );
        assert_eq!(
            picker_row_action(2, true, double, 52.0),
            UiAction::PickerToggleMark(2)
        );
    }
    assert_eq!(
        picker_row_action(2, false, false, 20.0),
        UiAction::PickerSelect(2)
    );
    assert_eq!(
        picker_row_action(2, false, true, 52.0),
        UiAction::PickerActivate(2)
    );
}

#[test]
fn picker_mark_clear_and_directory_keys() {
    let events = [
        press(egui::Key::Space, Some(egui::Key::Space)),
        press(egui::Key::Delete, Some(egui::Key::Delete)),
        key_event(
            egui::Key::Enter,
            Some(egui::Key::Enter),
            true,
            egui::Modifiers::CTRL,
        ),
    ];
    assert_eq!(
        picker_inputs_from_events(&events),
        vec![
            PickerInput::ToggleMark,
            PickerInput::ClearMarks,
            PickerInput::EnterDirectory,
        ]
    );
    assert!(picker_inputs_from_events(&[repeat_key_event(
        egui::Key::Space,
        Some(egui::Key::Space)
    )])
    .is_empty());
    for modifiers in [
        egui::Modifiers::SHIFT,
        egui::Modifiers::ALT,
        egui::Modifiers::CTRL,
    ] {
        let enter = [key_event(
            egui::Key::Enter,
            Some(egui::Key::Enter),
            true,
            modifiers,
        )];
        let expected = if modifiers == egui::Modifiers::CTRL {
            vec![PickerInput::EnterDirectory]
        } else {
            Vec::new()
        };
        assert_eq!(picker_inputs_from_events(&enter), expected);
        let space = [key_event(
            egui::Key::Space,
            Some(egui::Key::Space),
            true,
            modifiers,
        )];
        assert!(picker_inputs_from_events(&space).is_empty());
    }
    // Shift+Enter and Ctrl+Shift+Enter are not directory entry.
    let modified_enter = [key_event(
        egui::Key::Enter,
        Some(egui::Key::Enter),
        true,
        egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
    )];
    assert!(picker_inputs_from_events(&modified_enter).is_empty());
}

#[test]
fn picker_marks_keyboard_mouse_change_folder_double_click_and_reopen() {
    let ctx = egui::Context::default();
    let dir = TestDir::new("picker-marks");
    let file = dir.path().join("a.dcm");
    let sub = dir.path().join("sub");
    std::fs::write(&file, b"not a dicom, only a listing entry").unwrap();
    std::fs::create_dir_all(&sub).unwrap();
    let entries = vec![
        kddv_native::picker::Entry {
            name: "a.dcm".into(),
            path: file.clone(),
            kind: kddv_native::picker::EntryKind::File,
        },
        kddv_native::picker::Entry {
            name: "sub".into(),
            path: sub.clone(),
            kind: kddv_native::picker::EntryKind::Directory,
        },
    ];
    let setup = |entries: &[kddv_native::picker::Entry]| {
        let mut app = directory_app(1);
        app.state = ViewState::Picker;
        app.picker = PickerModel::new(dir.path().clone());
        let id = app.picker.request(dir.path().clone());
        assert!(app.picker.apply_result(id, Ok(entries.to_vec())));
        app.open_pool = OpenPool::spawn(|| {});
        app
    };
    let expected = vec![file.clone(), sub.clone()];

    let mut keyboard = setup(&entries);
    keyboard.camera_mut().reset_fit(120.0, 80.0);
    let camera_before = keyboard.camera();
    let early = keyboard.process_early_input(
        &[press(egui::Key::Space, Some(egui::Key::Space))],
        ms(0),
        &ctx,
    );
    assert!(!early.blocking);
    assert_eq!(
        keyboard.camera(),
        camera_before,
        "picker Space must not reset camera"
    );
    assert_eq!(keyboard.picker.selected(), Some(0));
    assert_eq!(keyboard.picker.marked_paths(), vec![file.clone()]);
    keyboard.process_early_input(&[press(egui::Key::J, Some(egui::Key::J))], ms(1), &ctx);
    keyboard.process_early_input(
        &[press(egui::Key::Space, Some(egui::Key::Space))],
        ms(2),
        &ctx,
    );
    assert_eq!(keyboard.picker.marked_paths(), expected);

    let mut mouse = setup(&entries);
    mouse.apply_ui_action(UiAction::PickerToggleMark(0), &ctx);
    mouse.apply_ui_action(UiAction::PickerToggleMark(1), &ctx);
    assert_eq!(mouse.picker.marked_paths(), keyboard.picker.marked_paths());
    assert_eq!(
        mouse.picker.selected(),
        Some(0),
        "Ctrl+click toggling keeps focus independent"
    );

    // Both input methods clear the same set without moving focus.
    let selected_before = keyboard.picker.selected();
    keyboard.process_early_input(
        &[press(egui::Key::Delete, Some(egui::Key::Delete))],
        ms(3),
        &ctx,
    );
    assert!(!keyboard.picker.has_marks());
    assert_eq!(keyboard.picker.selected(), selected_before);
    mouse.apply_picker_input(PickerInput::ClearMarks);
    assert!(!mouse.picker.has_marks());
    assert_eq!(mouse.picker.selected(), Some(0));

    // Changing folders and double-clicking a folder keep marks from all
    // visited directories; explicit Ctrl+Enter does the same.
    let mut changing = setup(&entries);
    changing.apply_ui_action(UiAction::PickerToggleMark(0), &ctx);
    changing.apply_ui_action(UiAction::PickerToggleMark(1), &ctx);
    changing.apply_ui_action(UiAction::PickerActivate(1), &ctx);
    assert_eq!(changing.picker.current_path(), sub.as_path());
    assert_eq!(changing.picker.marked_paths(), expected);
    let mut explicit = setup(&entries);
    explicit.apply_ui_action(UiAction::PickerToggleMark(0), &ctx);
    explicit.apply_ui_action(UiAction::PickerToggleMark(1), &ctx);
    explicit.picker.select(1);
    let ctrl_enter = key_event(
        egui::Key::Enter,
        Some(egui::Key::Enter),
        true,
        egui::Modifiers::CTRL,
    );
    explicit.process_early_input(&[ctrl_enter], ms(4), &ctx);
    assert_eq!(explicit.picker.current_path(), sub.as_path());
    assert_eq!(explicit.picker.marked_paths(), expected);
    explicit.process_early_input(
        &[press(egui::Key::Backspace, Some(egui::Key::Backspace))],
        ms(5),
        &ctx,
    );
    assert_eq!(explicit.picker.current_path(), dir.path());
    assert_eq!(explicit.picker.marked_paths(), expected);

    // Enter opens the marked set once even if several events arrive together;
    // the trailing Space is not handled by the next mode after loading starts.
    let mut opening = setup(&entries);
    opening.apply_ui_action(UiAction::PickerToggleMark(0), &ctx);
    opening.apply_ui_action(UiAction::PickerToggleMark(1), &ctx);
    let generation_before = opening.generation;
    let enter = press(egui::Key::Enter, Some(egui::Key::Enter));
    let space = press(egui::Key::Space, Some(egui::Key::Space));
    let early = opening.process_early_input(&[enter.clone(), enter, space], ms(5), &ctx);
    assert!(!early.blocking);
    assert!(matches!(opening.state, ViewState::Loading));
    assert_eq!(opening.generation, generation_before + 1);
    assert!(!opening.picker.has_marks());

    // F5 cancels the set open and a new marked set can be opened again.
    opening.process_early_input(&[press(egui::Key::F5, Some(egui::Key::F5))], ms(6), &ctx);
    assert!(matches!(opening.state, ViewState::Picker));
    assert_eq!(opening.generation, generation_before + 2);
    assert!(!opening.picker.has_marks());
    opening.picker.select(0);
    opening.apply_picker_input(PickerInput::ToggleMark);
    assert!(opening.picker.has_marks());
    opening.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(7),
        &ctx,
    );
    assert!(matches!(opening.state, ViewState::Loading));
    assert_eq!(opening.generation, generation_before + 3);
    assert!(!opening.picker.has_marks());

    // Double-click on a file keeps the normal single-open path and clears
    // hidden marks; double-click on a folder enters it preserving marks.
    let mut double_file = setup(&entries);
    double_file.apply_ui_action(UiAction::PickerToggleMark(1), &ctx);
    double_file.apply_ui_action(UiAction::PickerActivate(0), &ctx);
    assert!(matches!(double_file.state, ViewState::Loading));
    assert!(!double_file.picker.has_marks());
    let mut double_folder = setup(&entries);
    double_folder.apply_ui_action(UiAction::PickerToggleMark(0), &ctx);
    double_folder.apply_ui_action(UiAction::PickerActivate(1), &ctx);
    assert_eq!(double_folder.picker.current_path(), sub.as_path());
    assert_eq!(double_folder.picker.marked_paths(), vec![file]);
}

#[test]
fn picker_keys_map_to_navigation_and_actions() {
    let events = [
        press(egui::Key::J, Some(egui::Key::J)),
        press(egui::Key::ArrowDown, Some(egui::Key::ArrowDown)),
        press(egui::Key::K, Some(egui::Key::K)),
        press(egui::Key::ArrowUp, Some(egui::Key::ArrowUp)),
        press(egui::Key::Enter, Some(egui::Key::Enter)),
        press(egui::Key::Backspace, Some(egui::Key::Backspace)),
        press(egui::Key::Num1, Some(egui::Key::Num1)),
        press(egui::Key::Num2, Some(egui::Key::Num2)),
    ];
    assert_eq!(
        picker_inputs_from_events(&events),
        vec![
            PickerInput::Move(1),
            PickerInput::Move(1),
            PickerInput::Move(-1),
            PickerInput::Move(-1),
            PickerInput::Activate,
            PickerInput::Up,
            PickerInput::OpenFile,
            PickerInput::OpenFolder,
        ]
    );
    // Physical position wins, and modifiers reject the key.
    assert_eq!(
        picker_inputs_from_events(&[press(egui::Key::K, Some(egui::Key::J))]),
        vec![PickerInput::Move(1)]
    );
    assert!(picker_inputs_from_events(&[press(egui::Key::Num1, Some(egui::Key::A))]).is_empty());
    for modifiers in [
        egui::Modifiers::SHIFT,
        egui::Modifiers::CTRL,
        egui::Modifiers::ALT,
    ] {
        let events = [key_event(
            egui::Key::Num1,
            Some(egui::Key::Num1),
            true,
            modifiers,
        )];
        assert!(picker_inputs_from_events(&events).is_empty());
    }
}
