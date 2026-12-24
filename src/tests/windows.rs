//! Windows-related binary tests.

use super::common::*;
use crate::*;

#[test]
fn extra_windows_bind_only_configured_digits_and_survive_reload() {
    let ctx = egui::Context::default();
    let dir = TestDir::new("extra-windows");
    let file = dir.path().join("windows.conf");
    let mut app = directory_app_with_series(&[2]);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    app.windows_path = Some(file.clone());
    let f2 = [press(egui::Key::F2, None)];
    app.process_early_input(&f2, ms(0), &ctx);
    let dialog = app.windows_modal.as_mut().unwrap();
    dialog.add(WindowSlot::Zero);
    dialog.add(WindowSlot::Zero);
    dialog.add(WindowSlot::One);
    dialog.remove(WindowSlot::Two);
    assert_eq!(dialog.rows.len(), 5);
    assert_eq!(dialog.parsed().unwrap_err().slot, WindowSlot::Zero);
    let row = dialog.rows.last_mut().unwrap();
    row.name = "Тест".into();
    row.width = "800".into();
    row.center = "-120".into();
    assert!(app.try_apply_windows());
    app.window_levels = settings::load_windows_from(&file);
    let events = [
        press(egui::Key::Num2, Some(egui::Key::Num0)),
        press(egui::Key::Num5, None),
        key_event(egui::Key::Num1, None, true, egui::Modifiers::CTRL),
    ];
    app.process_early_input(&events, ms(1), &ctx);
    assert_eq!(app.window_slot(), WindowSlot::Zero);
    assert_eq!(app.current_window_display(), "Тест 800/-120");
    assert_eq!(
        shown_frame(&app).values(),
        WindowValues::new(800, -120).unwrap()
    );

    let manual = WindowValues::new(500, 300).unwrap();
    if let ViewState::Directory(directory) = &mut app.state {
        let neighbor = directory
            .workspace
            .place_mut(PlaceId::TWO)
            .window_choice_mut();
        neighbor.set_preset(WindowSlot::Zero);
        neighbor.set_manual(manual);
    }
    app.process_early_input(&f2, ms(2), &ctx);
    app.windows_modal.as_mut().unwrap().remove(WindowSlot::Zero);
    app.process_early_input(&[press(egui::Key::Escape, None)], ms(3), &ctx);
    assert_eq!(app.window_slot(), WindowSlot::Zero);
    app.process_early_input(&f2, ms(4), &ctx);
    app.windows_modal.as_mut().unwrap().remove(WindowSlot::Zero);
    assert!(app.try_apply_windows());
    assert_eq!(app.window_slot(), WindowSlot::One);
    assert_eq!(
        shown_frame(&app).values(),
        default_window_values(WindowSlot::One)
    );
    assert_eq!(settings::load_windows_from(&file), WindowLevels::default());
    if let ViewState::Directory(directory) = &app.state {
        let neighbor = directory.workspace.place(PlaceId::TWO).window_choice();
        assert_eq!(neighbor.preset(), WindowSlot::One);
        assert_eq!(neighbor.manual(), Some(manual));
    }
}

#[test]
fn windows_dialog_validates_all_cells_and_resets_draft_only() {
    let defaults = WindowLevels::default();
    let mut dialog = WindowsDialog::new(&defaults);
    assert_eq!(dialog.parsed(), Ok(defaults.clone()));

    // Width bounds and temporary empty/minus input.
    for bad in ["", " ", "-", "-1", "0", "32001", "+10", "1.5"] {
        dialog.rows[1].width = bad.into();
        let issue = dialog.parsed().expect_err(bad);
        assert_eq!(issue.slot, WindowSlot::Two);
        assert_eq!(issue.field, WindowField::Width);
        assert!(dialog.rows[1].cell_issue(WindowField::Width).is_some());
    }
    for good in ["1", "32000", " 400 "] {
        dialog.rows[1].width = good.into();
        assert!(dialog.parsed().is_ok(), "{good:?}");
    }

    // Center bounds including W=1, C<0.
    dialog.rows[0].width = "1".into();
    for bad in ["", " ", "-", "--1", "32001", "-32001", "+5", "1.5"] {
        dialog.rows[0].center = bad.into();
        let issue = dialog.parsed().expect_err(bad);
        assert_eq!(issue.slot, WindowSlot::One);
        assert_eq!(issue.field, WindowField::Center);
    }
    for good in ["-32000", "32000", "-1", "-2", "0"] {
        dialog.rows[0].center = good.into();
        let parsed = dialog.parsed().expect(good);
        assert_eq!(parsed.level(WindowSlot::One).width(), 1);
        assert_eq!(
            parsed.level(WindowSlot::One).center(),
            good.trim().parse::<i32>().unwrap()
        );
    }

    // Names: trimmed non-empty, at most 40 Unicode chars, single line,
    // no control characters; spaces and punctuation stay inside.
    dialog.rows[0].name = "  Мягкие ткани, 1/2 = тест  ".into();
    dialog.rows[0].width = "400".into();
    dialog.rows[0].center = "40".into();
    assert_eq!(
        dialog.parsed().unwrap().level(WindowSlot::One).name(),
        "Мягкие ткани, 1/2 = тест"
    );
    dialog.rows[0].name = "ж".repeat(40);
    assert!(dialog.parsed().is_ok());
    for bad in [
        String::new(),
        "   ".into(),
        "ж".repeat(41),
        "две\nстроки".into(),
        "\r".into(),
        "таб\tвнутри".into(),
        "звонок\u{0007}".into(),
    ] {
        dialog.rows[0].name = bad.clone();
        let issue = dialog.parsed().expect_err(&bad);
        assert_eq!(issue.field, WindowField::Name);
        assert_eq!(issue.slot, WindowSlot::One);
        assert!(issue.text().contains("Клавиша 1"));
    }

    // "По умолчанию" replaces only the draft; no partial apply happens.
    dialog.rows[0].name = "ошибка\n".into();
    dialog.rows[1].width = "0".into();
    dialog.rows[2].center = "-".into();
    assert!(dialog.parsed().is_err());
    assert!(dialog
        .cell_issue(WindowSlot::One, WindowField::Name)
        .is_some());
    assert!(dialog
        .cell_issue(WindowSlot::Two, WindowField::Width)
        .is_some());
    assert!(dialog
        .cell_issue(WindowSlot::Three, WindowField::Center)
        .is_some());
    dialog.reset_defaults();
    assert_eq!(dialog.parsed(), Ok(defaults.clone()));

    let custom = WindowLevels::from_array([
        WindowLevel::new("Своё окно", 1600, -550).unwrap(),
        defaults.level(WindowSlot::Two).clone(),
        defaults.level(WindowSlot::Three).clone(),
        defaults.level(WindowSlot::Four).clone(),
    ]);
    dialog = WindowsDialog::new(&custom);
    dialog.reset_defaults();
    assert_eq!(dialog.parsed(), Ok(defaults));
    assert_ne!(dialog.parsed(), Ok(custom));
}

#[test]
fn f2_opens_in_allowed_states_ignores_repeat_and_not_loading() {
    let ctx = egui::Context::default();
    let f2 = [press(egui::Key::F2, Some(egui::Key::F2))];
    let repeat_f2 = [repeat_key_event(egui::Key::F2, Some(egui::Key::F2))];

    let mut pending = directory_app(2);
    // Directory with only a pending first slice is loading-like: no F2.
    assert!(!pending.can_open_windows());
    let early = pending.process_early_input(&f2, ms(0), &ctx);
    assert!(!early.blocking);
    assert!(pending.windows_modal.is_none());

    // Shown series opens, repeat neither opens nor closes, press toggles.
    let mut app = directory_app(2);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    assert!(app.can_open_windows());
    let early = app.process_early_input(&repeat_f2, ms(1), &ctx);
    assert!(!early.blocking);
    assert!(app.windows_modal.is_none());
    let early = app.process_early_input(&f2, ms(2), &ctx);
    assert!(early.blocking);
    assert!(app.windows_modal.is_some());
    let early = app.process_early_input(&repeat_f2, ms(3), &ctx);
    assert!(early.blocking);
    assert!(app.windows_modal.is_some());
    let early = app.process_early_input(&f2, ms(4), &ctx);
    assert!(early.blocking);
    assert!(!early.close_window);
    assert!(app.windows_modal.is_none());

    // Picker, synthetic and single CT open F2; loading and error do not.
    app.state = ViewState::Picker;
    assert!(app.can_open_windows());
    app.process_early_input(&f2, ms(5), &ctx);
    assert!(app.windows_modal.is_some());
    app.close_windows_dialog(&ctx);

    let frame = FrameState::new();
    let width = frame.image().display_width();
    let height = frame.image().display_height();
    app.state = ViewState::Synthetic(LoadedView {
        frame: frame.clone(),
        texture: ctx.load_texture("f2-syn", gray_image(&frame), egui::TextureOptions::LINEAR),
    });
    app.camera_mut().reset_fit(width, height);
    assert!(app.can_open_windows());
    app.process_early_input(&f2, ms(6), &ctx);
    assert!(app.windows_modal.is_some());
    app.close_windows_dialog(&ctx);

    let image = kddv_native::frame::Image::new(2, 2, [1.0, 1.0], vec![0.0; 4]).unwrap();
    app.apply_loaded_target(&ctx, LoadedTarget::File(Ok(image)));
    assert!(matches!(app.state, ViewState::Image(_)));
    app.process_early_input(&f2, ms(7), &ctx);
    assert!(app.windows_modal.is_some());
    app.close_windows_dialog(&ctx);

    app.state = ViewState::Loading;
    assert!(!app.can_open_windows());
    let early = app.process_early_input(&f2, ms(8), &ctx);
    assert!(!early.blocking);
    assert!(app.windows_modal.is_none());
    app.state = ViewState::Error {
        message: LoadError::Io.message(),
        skipped: None,
        sources_total: 0,
        sources_failed: 0,
    };
    assert!(!app.can_open_windows());
    let early = app.process_early_input(&f2, ms(9), &ctx);
    assert!(!early.blocking);
    assert!(app.windows_modal.is_none());
}

#[test]
fn windows_modal_blocks_viewer_and_picker_input_and_never_stacks() {
    let ctx = egui::Context::default();
    let mut app = directory_app(16);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    let frame = FrameState::new();
    if let ViewState::Directory(directory) = &mut app.state {
        directory.shown = Some(LoadedView {
            frame: frame.clone(),
            texture: ctx.load_texture(
                "f2-block-dir",
                gray_image(&frame),
                egui::TextureOptions::LINEAR,
            ),
        });
    }
    let area_min = app.view_geometry.unwrap().area.min;
    let centre = egui::pos2(area_min.x + 400.0, area_min.y + 300.0);

    let press_k = [press(egui::Key::K, Some(egui::Key::K))];
    let early = app.process_early_input(&press_k, ms(0), &ctx);
    assert!(!early.blocking);
    assert_eq!(requested_position(&app).slice, 1);
    assert!(app.gestures.is_active());
    app.process_pointer_events(
        &[pointer_button(centre, egui::PointerButton::Secondary, true)],
        ms(1),
    );
    assert!(app.pointer_gesture.is_some());

    let f2 = [press(egui::Key::F2, Some(egui::Key::F2))];
    let early = app.process_early_input(&f2, ms(2), &ctx);
    assert!(early.blocking);
    assert!(app.windows_modal.is_some());
    assert!(!app.gestures.is_active());
    assert!(app.pointer_gesture.is_none());
    assert!(app.scroll_trace.flush().is_empty());

    let slot_before = app.window_slot();
    let slice_before = requested_position(&app).slice;
    let camera_before = app.camera();
    let blocked = [
        press(egui::Key::J, Some(egui::Key::J)),
        press(egui::Key::K, Some(egui::Key::K)),
        press(egui::Key::ArrowDown, Some(egui::Key::ArrowDown)),
        press(egui::Key::Num1, Some(egui::Key::Num1)),
        press(egui::Key::Num2, Some(egui::Key::Num2)),
        press(egui::Key::Num3, Some(egui::Key::Num3)),
        press(egui::Key::Num4, Some(egui::Key::Num4)),
        press(egui::Key::F1, Some(egui::Key::F1)),
        press(egui::Key::F12, Some(egui::Key::F12)),
        press(egui::Key::F5, Some(egui::Key::F5)),
        wheel(1.0, egui::Modifiers::NONE),
        pointer_button(centre, egui::PointerButton::Secondary, true),
        pointer_moved(egui::pos2(centre.x, centre.y - 100.0)),
    ];
    let early = app.process_early_input(&blocked, ms(3), &ctx);
    assert!(early.blocking);
    assert!(!early.close_window);
    assert_eq!(requested_position(&app).slice, slice_before);
    assert_eq!(app.window_slot(), slot_before);
    assert_eq!(app.camera(), camera_before);
    assert!(app.pointer_gesture.is_none());
    assert!(!app.gestures.is_active());
    assert!(app.windows_modal.is_some());
    assert!(app.help_modal.is_none());
    assert!(app.settings_modal.is_none());
    assert_eq!(app.auto_scroll_step(ms(120)), None);

    // Closing via F2 still blocks the closing frame and does not exit.
    let early = app.process_early_input(&f2, ms(4), &ctx);
    assert!(early.blocking);
    assert!(!early.close_window);
    assert!(app.windows_modal.is_none());
    assert_eq!(requested_position(&app).slice, slice_before);
    assert!(!app.gestures.is_active());

    // F2 is swallowed while F1/F12 is open, and F1/F12 are swallowed by F2.
    let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];
    for opener in [egui::Key::F1, egui::Key::F12] {
        let event = [press(opener, Some(opener))];
        let early = app.process_early_input(&event, ms(5), &ctx);
        assert!(early.blocking);
        let early = app.process_early_input(&f2, ms(6), &ctx);
        assert!(early.blocking);
        assert!(app.windows_modal.is_none());
        if opener == egui::Key::F1 {
            assert!(app.help_modal.is_some());
            assert!(app.settings_modal.is_none());
        } else {
            assert!(app.settings_modal.is_some());
            assert!(app.help_modal.is_none());
        }
        app.process_early_input(&esc, ms(7), &ctx);
        assert!(app.help_modal.is_none());
        assert!(app.settings_modal.is_none());

        let early = app.process_early_input(&f2, ms(8), &ctx);
        assert!(early.blocking);
        assert!(app.windows_modal.is_some());
        let other = if opener == egui::Key::F1 {
            [press(egui::Key::F12, Some(egui::Key::F12))]
        } else {
            [press(egui::Key::F1, Some(egui::Key::F1))]
        };
        let early = app.process_early_input(&other, ms(9), &ctx);
        assert!(early.blocking);
        assert!(app.windows_modal.is_some());
        assert!(app.help_modal.is_none());
        assert!(app.settings_modal.is_none());
        app.process_early_input(&esc, ms(10), &ctx);
        assert!(app.windows_modal.is_none());
    }
    assert!(!matches!(app.state, ViewState::Picker));
    assert_eq!(requested_position(&app).slice, slice_before);
}

#[test]
fn f2_in_picker_blocks_digits_and_enter_without_opening_files() {
    let ctx = egui::Context::default();
    let dir = TestDir::new("windows-picker");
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
    let windows_file = dir.path().join("windows.conf");
    app.windows_path = Some(windows_file.clone());

    let f2 = [press(egui::Key::F2, Some(egui::Key::F2))];
    let early = app.process_early_input(&f2, ms(0), &ctx);
    assert!(early.blocking);
    assert!(app.windows_modal.is_some());

    for digit in [
        egui::Key::Num1,
        egui::Key::Num2,
        egui::Key::Num3,
        egui::Key::Num4,
    ] {
        let events = [press(digit, Some(digit))];
        let early = app.process_early_input(&events, ms(1), &ctx);
        assert!(early.blocking);
        assert!(!early.close_window);
        assert!(matches!(app.state, ViewState::Picker));
        assert_eq!(app.picker.current_path(), dir.path());
        assert!(app.windows_modal.is_some());
    }

    // Enter is saved as an apply flag, not as picker activation, and the
    // post-draw apply includes the last draft edit.
    let enter = [press(egui::Key::Enter, Some(egui::Key::Enter))];
    let early = app.process_early_input(&enter, ms(2), &ctx);
    assert!(early.blocking);
    assert!(early.apply_windows);
    assert!(!early.apply_settings);
    {
        let dialog = app.windows_modal.as_mut().expect("dialog open");
        dialog.rows[1].width = "1600".into();
        dialog.rows[1].center = "-550".into();
    }
    assert!(app.try_apply_windows());
    assert!(matches!(app.state, ViewState::Picker));
    assert_eq!(app.picker.current_path(), dir.path());
    assert!(app.windows_modal.is_none());
    let saved = settings::load_windows_from(&windows_file);
    assert_eq!(saved.level(WindowSlot::Two).width(), 1600);
    assert_eq!(saved.level(WindowSlot::Two).center(), -550);

    // Invalid draft is rejected as a whole: no file write, old values stay.
    let previous = app.window_levels.clone();
    let before = std::fs::read(&windows_file).expect("saved file");
    app.process_early_input(&f2, ms(3), &ctx);
    {
        let dialog = app.windows_modal.as_mut().expect("dialog open");
        dialog.rows[0].name = "новое имя".into();
        dialog.rows[2].width = "0".into();
    }
    let early = app.process_early_input(&enter, ms(4), &ctx);
    assert!(early.apply_windows);
    assert!(!app.try_apply_windows());
    assert!(app.windows_modal.is_some());
    let error = app.windows_modal.as_ref().unwrap().error.unwrap();
    assert!(
        matches!(error, WindowsDialogError::Field(issue) if issue.slot == WindowSlot::Three && issue.field == WindowField::Width)
    );
    assert_eq!(app.window_levels, previous);
    assert_eq!(std::fs::read(&windows_file).expect("file"), before);
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(5),
        &ctx,
    );
    assert!(app.windows_modal.is_none());
}

#[test]
fn windows_apply_edit_rules_preserve_camera_and_late_frames() {
    let ctx = egui::Context::default();
    let dir = TestDir::new("windows-apply");
    let windows_file = dir.path().join("windows.conf");
    let scroll_file = dir.path().join("scroll.conf");
    let mut app = directory_app_with_series(&[4, 3]);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    app.windows_path = Some(windows_file.clone());
    app.settings_path = Some(scroll_file.clone());

    let image =
        kddv_native::frame::Image::new(4, 1, [1.0, 1.0], vec![-1000.0, -2.5, 40.0, 500.0]).unwrap();
    let one = default_window_values(WindowSlot::One);
    let frame = FrameState::from_image_with_window(image.clone(), WindowSlot::One, one);
    let pixels_one = frame.pixels().to_vec();
    if let ViewState::Directory(directory) = &mut app.state {
        directory.shown = Some(LoadedView {
            frame,
            texture: ctx.load_texture(
                "windows-apply-dir",
                egui::ColorImage::from_gray([4, 1], &pixels_one),
                egui::TextureOptions::LINEAR,
            ),
        });
    }
    let request = match &mut app.state {
        ViewState::Directory(directory) => directory.session_mut().sync().expect("initial request"),
        _ => panic!("not directory"),
    };
    let outstanding = match &app.state {
        ViewState::Directory(directory) => directory.session().outstanding_id(),
        _ => None,
    };
    assert!(outstanding.is_some());
    if let ViewState::Directory(directory) = &mut app.state {
        // Keep the session from being touched by window edits.
        assert!(directory.session().is_loading());
    }

    // Camera is not fit; applying W/C must not reset it.
    app.camera_mut().reset_fit(4.0, 1.0);
    app.view_geometry = Some(ViewGeometry {
        area: egui::Rect::from_min_size(egui::pos2(0.0, 40.0), egui::vec2(800.0, 600.0)),
        image_width: 4.0,
        image_height: 1.0,
    });
    assert!(app.zoom_camera(1, 2));
    assert!(app.pan_camera(1, 0, 1));
    let camera = app.camera();
    assert_eq!(app.current_window_display(), "Мягкие ткани 400/40");

    // Active slot edit on Enter: post-draw last edit is applied and all
    // rows are saved; shown pixels are recomputed from cached HU.
    let f2 = [press(egui::Key::F2, Some(egui::Key::F2))];
    app.process_early_input(&f2, ms(0), &ctx);
    let enter = [press(egui::Key::Enter, Some(egui::Key::Enter))];
    let early = app.process_early_input(&enter, ms(1), &ctx);
    assert!(early.apply_windows);
    {
        let dialog = app.windows_modal.as_mut().expect("dialog open");
        dialog.rows[0].name = "  Моё окно W=1,C<0  ".into();
        dialog.rows[0].width = "1".into();
        dialog.rows[0].center = "-2".into();
        dialog.rows[1].name = "Лёгкие 2".into();
        dialog.rows[1].width = "1600".into();
        dialog.rows[1].center = "-550".into();
    }
    assert!(app.try_apply_windows());
    assert!(app.windows_modal.is_none());
    assert_eq!(app.window_slot(), WindowSlot::One);
    assert_eq!(
        app.window_levels.level(WindowSlot::One).name(),
        "Моё окно W=1,C<0"
    );
    assert_eq!(app.window_levels.level(WindowSlot::Two).width(), 1600);
    assert_eq!(app.window_levels.level(WindowSlot::Two).center(), -550);
    assert_eq!(
        settings::load_windows_from(&windows_file),
        app.window_levels
    );
    assert!(!scroll_file.exists(), "F2 must not touch scroll.conf");
    assert_eq!(app.camera(), camera);
    assert_eq!(app.current_window_display(), "Моё окно W=1,C<0 1/-2");
    let expected_pixels = image.render(WindowValues::new(1, -2).unwrap().window());
    if let ViewState::Directory(directory) = &app.state {
        let shown = directory.shown.as_ref().unwrap();
        assert_eq!(shown.frame.slot(), WindowSlot::One);
        assert_eq!(shown.frame.values(), WindowValues::new(1, -2).unwrap());
        assert_eq!(shown.frame.pixels(), expected_pixels.as_slice());
        assert_ne!(shown.frame.pixels(), pixels_one.as_slice());
        assert_eq!(directory.session().outstanding_id(), outstanding);
        assert_eq!(directory.session().requested_position().slice, 0);
    }
    assert_eq!(
        match &app.state {
            ViewState::Directory(directory) => directory.session().generation(),
            _ => 0,
        },
        request.generation
    );

    // Changing only a name does not re-render the active frame.
    let pixels_before = match &app.state {
        ViewState::Directory(directory) => {
            directory.shown.as_ref().unwrap().frame.pixels().to_vec()
        }
        _ => panic!("directory"),
    };
    app.process_early_input(&f2, ms(2), &ctx);
    {
        let dialog = app.windows_modal.as_mut().expect("dialog open");
        dialog.rows[0].name = "Только имя".into();
    }
    let early = app.process_early_input(&enter, ms(3), &ctx);
    assert!(early.apply_windows);
    assert!(app.try_apply_windows());
    assert_eq!(app.current_window_display(), "Только имя 1/-2");
    if let ViewState::Directory(directory) = &app.state {
        let shown = directory.shown.as_ref().unwrap();
        assert_eq!(shown.frame.pixels(), pixels_before.as_slice());
        assert!(!app.apply_window_to_views(WindowSlot::One, app.current_window_values()));
    }

    // Changing only an inactive slot also leaves the active frame alone.
    app.process_early_input(&f2, ms(4), &ctx);
    {
        let dialog = app.windows_modal.as_mut().expect("dialog open");
        dialog.rows[2].width = "2600".into();
        dialog.rows[2].center = "400".into();
    }
    let early = app.process_early_input(&enter, ms(5), &ctx);
    assert!(early.apply_windows);
    assert!(app.try_apply_windows());
    if let ViewState::Directory(directory) = &app.state {
        let shown = directory.shown.as_ref().unwrap();
        assert_eq!(shown.frame.slot(), WindowSlot::One);
        assert_eq!(shown.frame.pixels(), pixels_before.as_slice());
    }

    // A pending late frame arrives with the currently active slot/numbers,
    // and selecting another slot recomputes from cached HU without decode.
    app.set_window_slot(WindowSlot::Three);
    assert_eq!(app.window_slot(), WindowSlot::Three);
    assert_eq!(app.camera(), camera);
    if let ViewState::Directory(directory) = &app.state {
        let shown = directory.shown.as_ref().unwrap();
        assert_eq!(shown.frame.slot(), WindowSlot::Three);
        assert_eq!(shown.frame.values(), WindowValues::new(2600, 400).unwrap());
        assert_eq!(directory.session().outstanding_id(), outstanding);
    }
    let response = DecodeResponse {
        generation: request.generation,
        id: request.id,
        result: Ok(image.clone()),
    };
    app.finish_decode(&ctx, ms(6), response);
    let three_values = WindowValues::new(2600, 400).unwrap();
    if let ViewState::Directory(directory) = &app.state {
        let shown = directory.shown.as_ref().unwrap();
        assert_eq!(shown.frame.slot(), WindowSlot::Three);
        assert_eq!(shown.frame.values(), three_values);
        assert_eq!(
            shown.frame.pixels(),
            image.render(three_values.window()).as_slice()
        );
    }
    assert_eq!(app.camera(), camera);

    // A series switch keeps the slot and numbers; camera resets only for
    // the new shown series as before.
    let next = parsed_viewer_events(&[key_event(
        egui::Key::Period,
        Some(egui::Key::Period),
        true,
        egui::Modifiers::SHIFT,
    )]);
    let (changed, _) = app.process_viewer_events(&next, ms(7));
    assert!(changed);
    assert_eq!(requested_position(&app).series, 1);
    assert_eq!(app.window_slot(), WindowSlot::Three);
    app.set_window_slot(WindowSlot::Three);
    if let ViewState::Directory(directory) = &app.state {
        assert_eq!(
            directory.shown.as_ref().unwrap().frame.slot(),
            WindowSlot::Three
        );
        assert_eq!(
            directory.shown.as_ref().unwrap().frame.values(),
            three_values
        );
    }

    // "По умолчанию" changes only the draft; cancel leaves the file alone.
    let saved_custom = app.window_levels.clone();
    let file_before = std::fs::read(&windows_file).expect("file");
    app.process_early_input(&f2, ms(8), &ctx);
    app.windows_modal.as_mut().unwrap().reset_defaults();
    assert_eq!(
        app.windows_modal.as_ref().unwrap().parsed(),
        Ok(WindowLevels::default())
    );
    assert_eq!(app.window_levels, saved_custom);
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(9),
        &ctx,
    );
    assert!(app.windows_modal.is_none());
    assert_eq!(app.window_levels, saved_custom);
    assert_eq!(std::fs::read(&windows_file).expect("file"), file_before);

    // Reset + Apply writes defaults and updates the active frame.
    app.process_early_input(&f2, ms(10), &ctx);
    app.windows_modal.as_mut().unwrap().reset_defaults();
    let early = app.process_early_input(&enter, ms(11), &ctx);
    assert!(early.apply_windows);
    assert!(app.try_apply_windows());
    assert_eq!(app.window_levels, WindowLevels::default());
    assert_eq!(
        settings::load_windows_from(&windows_file),
        WindowLevels::default()
    );
    assert_eq!(app.window_slot(), WindowSlot::Three);
    assert_eq!(
        app.current_window_values(),
        default_window_values(WindowSlot::Three)
    );

    // Write failure keeps the existing file and active values, shows a
    // path-free error and keeps the modal open; F12 config is independent.
    let saved = app.window_levels.clone();
    let file_before = std::fs::read(&windows_file).expect("file");
    save_scroll_only(&scroll_file);
    let blocker = dir.path().join("blocker");
    std::fs::write(&blocker, b"x").expect("blocker");
    app.process_early_input(&f2, ms(12), &ctx);
    {
        let dialog = app.windows_modal.as_mut().expect("dialog open");
        dialog.rows[0].width = "500".into();
    }
    app.windows_path = Some(blocker.join("windows.conf"));
    let early = app.process_early_input(&enter, ms(13), &ctx);
    assert!(early.apply_windows);
    assert!(!app.try_apply_windows());
    let dialog = app.windows_modal.as_ref().expect("still open");
    let error = dialog.error.expect("save error").text();
    assert_eq!(error, WINDOWS_SAVE_ERROR);
    assert!(!error.contains('/'));
    assert!(!error.contains('\\'));
    assert_eq!(app.window_levels, saved);
    assert_eq!(std::fs::read(&windows_file).expect("old file"), file_before);
    assert_eq!(settings::load_from(&scroll_file), ViewerSettings::default());
}

#[test]
fn w_held_drag_changes_window_from_anchor_and_repeat_or_release_stops_it() {
    let mut app = directory_app(4);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    let request = match &mut app.state {
        ViewState::Directory(directory) => directory.session_mut().sync().expect("initial request"),
        _ => panic!("not directory"),
    };
    let outstanding = current_outstanding(&app);
    assert_eq!(outstanding, Some(request.id));
    let area = app.view_geometry.unwrap().area;
    let start = egui::pos2(area.min.x + 100.0, area.min.y + 100.0);
    let right = egui::pos2(start.x + 10.0, start.y);
    let diagonal = egui::pos2(start.x + 10.0, start.y + 5.0);
    let camera = app.camera();
    let slice_before = requested_position(&app).slice;
    let pixels_before = shown_pixels(&app);
    let generation_before = app.generation;

    // The pointer is known before W is pressed; pressing W alone only
    // anchors the gesture and changes neither numbers nor pixels.
    app.process_pointer_events(&[pointer_moved(start)], ms(0));
    app.process_pointer_events(&[w_press_on_physical_key()], ms(1));
    assert!(app.w_held);
    assert_eq!(
        app.w_anchor,
        Some(WindowDragAnchor {
            pointer: [f64::from(start.x), f64::from(start.y)],
            base: default_window_values(WindowSlot::One),
        })
    );
    assert_eq!(
        app.current_window_values(),
        default_window_values(WindowSlot::One)
    );
    assert_eq!(app.manual_window(), None);
    assert_eq!(shown_pixels(&app), pixels_before);
    assert_eq!(app.current_window_display(), "Мягкие ткани 400/40");

    // Horizontal motion widens, vertical raises center: 4 units per point.
    app.process_pointer_events(&[pointer_moved(right)], ms(2));
    let widened = WindowValues::new(440, 40).unwrap();
    assert_eq!(app.current_window_values(), widened);
    assert_eq!(app.manual_window(), Some(widened));
    assert_eq!(app.current_window_display(), "Мягкие ткани 440/40");
    assert_eq!(shown_frame(&app).slot(), WindowSlot::One);
    assert_eq!(shown_frame(&app).values(), widened);
    let expected = frame::synthetic_image().render(widened.window());
    assert_eq!(shown_pixels(&app), expected);
    assert_ne!(shown_pixels(&app), pixels_before);
    assert!(!app.gestures.is_active());
    assert!(app.gestures.next_due().is_none());
    assert_eq!(app.camera(), camera);
    assert_eq!(requested_position(&app).slice, slice_before);
    assert_eq!(current_outstanding(&app), outstanding);
    assert_eq!(app.generation, generation_before);
    assert!(app.auto_scroll_step(ms(100)).is_none());
    assert!(app.scroll_trace.flush().is_empty());

    app.process_pointer_events(&[pointer_moved(diagonal)], ms(3));
    let diagonal_values = WindowValues::new(440, 60).unwrap();
    assert_eq!(app.current_window_values(), diagonal_values);
    assert_eq!(
        shown_pixels(&app),
        frame::synthetic_image().render(diagonal_values.window())
    );

    // A movement that rounds to the same integers changes nothing and
    // does not touch the cached frame or presets.
    let pixels_440_60 = shown_pixels(&app);
    app.process_pointer_events(
        &[pointer_moved(egui::pos2(
            diagonal.x + 0.1,
            diagonal.y + 0.1,
        ))],
        ms(4),
    );
    assert_eq!(app.current_window_values(), diagonal_values);
    assert_eq!(app.manual_window(), Some(diagonal_values));
    assert_eq!(shown_pixels(&app), pixels_440_60);
    assert_eq!(app.window_levels, WindowLevels::default());

    // Releasing W ends the gesture; later mouse movement changes nothing.
    app.process_pointer_events(&[w_release_on_physical_key()], ms(5));
    assert!(!app.w_held);
    assert!(app.w_anchor.is_none());
    app.process_pointer_events(
        &[pointer_moved(egui::pos2(start.x - 50.0, start.y - 50.0))],
        ms(6),
    );
    assert_eq!(app.current_window_values(), diagonal_values);

    // A fresh press anchors from the current manual values, not presets.
    app.process_pointer_events(&[pointer_moved(start)], ms(7));
    app.process_pointer_events(&[w_press_on_physical_key()], ms(8));
    app.process_pointer_events(&[pointer_moved(right)], ms(9));
    let from_manual = WindowValues::new(480, 60).unwrap();
    assert_eq!(app.current_window_values(), from_manual);
    assert_eq!(app.manual_window(), Some(from_manual));
    assert_eq!(app.current_window_display(), "Мягкие ткани 480/60");

    // System repeat W never starts or re-anchors the gesture.
    app.process_pointer_events(&[w_release_on_physical_key()], ms(10));
    app.process_pointer_events(&[w_repeat_on_physical_key()], ms(11));
    assert!(!app.w_held);
    assert!(app.w_anchor.is_none());
    app.process_pointer_events(
        &[pointer_moved(egui::pos2(start.x + 30.0, start.y + 30.0))],
        ms(12),
    );
    assert_eq!(app.current_window_values(), from_manual);
    assert_eq!(app.window_levels, WindowLevels::default());
    assert_eq!(current_outstanding(&app), outstanding);
}

#[test]
fn w_held_owns_mouse_buttons_and_wheel_and_cancels_started_capture() {
    let ctx = egui::Context::default();
    let mut app = directory_app(4);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    let area = app.view_geometry.unwrap().area;
    let start = egui::pos2(area.min.x + 100.0, area.min.y + 100.0);
    app.process_pointer_events(&[pointer_moved(start)], ms(0));

    // Begin a right-button zoom capture, then press W: capture is dropped.
    app.process_pointer_events(
        &[pointer_button(start, egui::PointerButton::Secondary, true)],
        ms(1),
    );
    assert!(matches!(
        app.pointer_gesture,
        Some(PointerGesture::Zoom { .. })
    ));
    app.process_pointer_events(&[w_press_on_physical_key()], ms(2));
    assert!(app.w_held);
    assert!(app.pointer_gesture.is_none());
    let camera_initial = app.camera();
    app.process_pointer_events(&[pointer_moved(egui::pos2(start.x + 10.0, start.y))], ms(3));
    assert_eq!(
        app.current_window_values(),
        WindowValues::new(440, 40).unwrap()
    );
    assert_eq!(app.camera(), camera_initial, "W drag must not zoom");

    // Left and right buttons, middle drag/double click and wheel do not
    // slice, zoom, pan or reset the camera while W is held.
    let camera_before_buttons = app.camera();
    let slice_before = requested_position(&app).slice;
    app.process_pointer_events(
        &[
            pointer_button(start, egui::PointerButton::Primary, true),
            pointer_moved(egui::pos2(start.x, start.y + 200.0)),
            pointer_button(
                egui::pos2(start.x, start.y + 200.0),
                egui::PointerButton::Primary,
                false,
            ),
            pointer_button(start, egui::PointerButton::Secondary, true),
            pointer_moved(egui::pos2(start.x, start.y - 100.0)),
            pointer_button(
                egui::pos2(start.x, start.y - 100.0),
                egui::PointerButton::Secondary,
                false,
            ),
            pointer_button(start, egui::PointerButton::Middle, true),
            pointer_moved(egui::pos2(start.x + 30.0, start.y)),
            pointer_button(
                egui::pos2(start.x + 30.0, start.y),
                egui::PointerButton::Middle,
                false,
            ),
        ],
        ms(4),
    );
    assert_eq!(requested_position(&app).slice, slice_before);
    assert_eq!(app.camera(), camera_before_buttons);
    assert!(app.pointer_gesture.is_none());
    assert!(app.last_middle_click.is_none());
    // Moves still update W/C from the original anchor; buttons never
    // started gestures and the final pointer position is start + 30 in X.
    assert_eq!(
        app.current_window_values(),
        WindowValues::new(520, 40).unwrap()
    );

    let slice_with_w = requested_position(&app).slice;
    let early = app.process_early_input(&[wheel(1.0, egui::Modifiers::NONE)], ms(5), &ctx);
    assert!(!early.blocking);
    assert_eq!(requested_position(&app).slice, slice_with_w);
    assert_eq!(app.camera(), camera_before_buttons);

    // After W is released ordinary wheel, right-button zoom and left drag
    // continue to work; none changes W/C.
    app.process_pointer_events(&[w_release_on_physical_key()], ms(6));
    let values_after_w = app.current_window_values();
    let early = app.process_early_input(&[wheel(1.0, egui::Modifiers::NONE)], ms(7), &ctx);
    assert!(!early.blocking);
    assert_eq!(requested_position(&app).slice, slice_with_w + 1);
    assert_eq!(app.current_window_values(), values_after_w);

    let camera_before_zoom = app.camera();
    app.process_pointer_events(
        &[
            pointer_button(start, egui::PointerButton::Secondary, true),
            pointer_moved(egui::pos2(start.x, start.y - 100.0)),
            pointer_button(
                egui::pos2(start.x, start.y - 100.0),
                egui::PointerButton::Secondary,
                false,
            ),
        ],
        ms(8),
    );
    assert_ne!(app.camera(), camera_before_zoom, "right zoom works after W");
    assert_eq!(app.current_window_values(), values_after_w);

    let slice_before_drag = requested_position(&app).slice;
    app.process_pointer_events(
        &[
            pointer_button(start, egui::PointerButton::Primary, true),
            pointer_moved(egui::pos2(start.x, start.y - 100.0)),
            pointer_button(
                egui::pos2(start.x, start.y - 100.0),
                egui::PointerButton::Primary,
                false,
            ),
        ],
        ms(9),
    );
    assert!(
        requested_position(&app).slice > slice_before_drag,
        "left click drag scrolls after W release"
    );
    assert_eq!(app.current_window_values(), values_after_w);
}

#[test]
fn w_drag_outside_area_pauses_and_returning_reanchors_without_jump() {
    let mut app = directory_app(4);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    let area = app.view_geometry.unwrap().area;
    let outside = egui::pos2(area.min.x - 5.0, area.min.y - 5.0);
    let inside_a = egui::pos2(area.min.x + 100.0, area.min.y + 100.0);
    let inside_b = egui::pos2(area.min.x + 300.0, area.min.y + 300.0);

    app.process_pointer_events(&[pointer_moved(outside)], ms(0));
    app.process_pointer_events(&[w_press_on_physical_key()], ms(1));
    assert!(app.w_held);
    assert!(app.w_anchor.is_none());
    assert_eq!(
        app.current_window_values(),
        default_window_values(WindowSlot::One)
    );

    // First point inside becomes the anchor without a jump.
    app.process_pointer_events(&[pointer_moved(inside_a)], ms(2));
    assert_eq!(
        app.w_anchor,
        Some(WindowDragAnchor {
            pointer: [f64::from(inside_a.x), f64::from(inside_a.y)],
            base: default_window_values(WindowSlot::One),
        })
    );
    assert_eq!(
        app.current_window_values(),
        default_window_values(WindowSlot::One)
    );
    app.process_pointer_events(
        &[pointer_moved(egui::pos2(
            inside_a.x + 10.0,
            inside_a.y + 5.0,
        ))],
        ms(3),
    );
    let corrected = WindowValues::new(440, 60).unwrap();
    assert_eq!(app.current_window_values(), corrected);

    // Leaving the image pauses without changing numbers; returning creates
    // a new anchor from the current values, so there is no jump.
    app.process_pointer_events(&[pointer_moved(outside)], ms(4));
    assert!(app.w_anchor.is_none());
    assert_eq!(app.current_window_values(), corrected);
    app.process_pointer_events(&[pointer_moved(inside_b)], ms(5));
    assert_eq!(
        app.w_anchor,
        Some(WindowDragAnchor {
            pointer: [f64::from(inside_b.x), f64::from(inside_b.y)],
            base: corrected,
        })
    );
    assert_eq!(app.current_window_values(), corrected);
    app.process_pointer_events(
        &[pointer_moved(egui::pos2(inside_b.x + 5.0, inside_b.y))],
        ms(6),
    );
    assert_eq!(
        app.current_window_values(),
        WindowValues::new(460, 60).unwrap()
    );

    // PointerGone also clears the anchor; returning inside re-anchors.
    app.process_pointer_events(&[egui::Event::PointerGone], ms(7));
    assert!(app.w_anchor.is_none());
    app.process_pointer_events(&[pointer_moved(inside_a)], ms(8));
    assert!(app.w_anchor.is_some());
    assert_eq!(
        app.current_window_values(),
        WindowValues::new(460, 60).unwrap()
    );
    app.process_pointer_events(&[w_release_on_physical_key()], ms(9));
}

#[test]
fn without_w_mouse_gestures_and_shift_lmb_leave_window_unchanged() {
    let ctx = egui::Context::default();
    let mut app = directory_app(4);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    let area = app.view_geometry.unwrap().area;
    let start = egui::pos2(area.min.x + 100.0, area.min.y + 100.0);
    let values = default_window_values(WindowSlot::One);
    let pixels = shown_pixels(&app);

    // Shift + LMB deliberately does not start slice dragging or W/C.
    app.process_pointer_events(
        &[
            pointer_button_with_modifiers(
                start,
                egui::PointerButton::Primary,
                true,
                egui::Modifiers::SHIFT,
            ),
            pointer_moved(egui::pos2(start.x + 100.0, start.y + 200.0)),
            pointer_button_with_modifiers(
                egui::pos2(start.x + 100.0, start.y + 200.0),
                egui::PointerButton::Primary,
                false,
                egui::Modifiers::SHIFT,
            ),
        ],
        ms(0),
    );
    assert_eq!(app.current_window_values(), values);
    assert!(app.manual_window().is_none());
    assert_eq!(requested_position(&app).slice, 0);

    // Plain right zoom and middle pan still work and never touch W/C.
    let camera_before = app.camera();
    app.process_pointer_events(
        &[
            pointer_button(start, egui::PointerButton::Secondary, true),
            pointer_moved(egui::pos2(start.x, start.y - 100.0)),
            pointer_button(
                egui::pos2(start.x, start.y - 100.0),
                egui::PointerButton::Secondary,
                false,
            ),
        ],
        ms(1),
    );
    assert_ne!(app.camera(), camera_before);
    let camera_after_zoom = app.camera();
    app.process_pointer_events(
        &[
            pointer_button(start, egui::PointerButton::Middle, true),
            pointer_moved(egui::pos2(start.x + 24.0, start.y)),
            pointer_button(
                egui::pos2(start.x + 24.0, start.y),
                egui::PointerButton::Middle,
                false,
            ),
        ],
        ms(2),
    );
    assert_ne!(app.camera(), camera_after_zoom);
    assert_eq!(app.current_window_values(), values);
    assert_eq!(shown_pixels(&app), pixels);

    // Plain left drag scrolls and wheel scrolls; W/C stays put.
    app.process_pointer_events(
        &[
            pointer_button(start, egui::PointerButton::Primary, true),
            pointer_moved(egui::pos2(start.x, start.y - 100.0)),
            pointer_button(
                egui::pos2(start.x, start.y - 100.0),
                egui::PointerButton::Primary,
                false,
            ),
        ],
        ms(3),
    );
    assert_eq!(requested_position(&app).slice, 1);
    app.process_early_input(&[wheel(1.0, egui::Modifiers::NONE)], ms(4), &ctx);
    assert_eq!(requested_position(&app).slice, 2);
    assert_eq!(app.current_window_values(), values);
    assert!(app.manual_window().is_none());
    assert_eq!(app.window_levels, WindowLevels::default());
}

#[test]
fn w_gesture_is_unavailable_without_frame_and_resets_on_focus_f5_series_and_modals() {
    let ctx = egui::Context::default();
    let mut app = directory_app_with_series(&[4, 3]);

    // No shown frame (loading / error / picker): W does nothing.
    let area = egui::Rect::from_min_size(egui::pos2(10.0, 40.0), egui::vec2(800.0, 600.0));
    let centre = area.center();
    app.process_pointer_events(&[pointer_moved(centre)], ms(0));
    app.process_pointer_events(
        &[
            w_press_on_physical_key(),
            pointer_moved(egui::pos2(centre.x + 20.0, centre.y)),
            w_release_on_physical_key(),
        ],
        ms(1),
    );
    assert!(!app.w_held);
    assert_eq!(
        app.current_window_values(),
        default_window_values(WindowSlot::One)
    );

    install_viewer_geometry(&mut app, 300.0, 400.0);
    let area = app.view_geometry.unwrap().area;
    let start = egui::pos2(area.min.x + 100.0, area.min.y + 100.0);
    let right = egui::pos2(start.x + 10.0, start.y);
    app.process_pointer_events(&[pointer_moved(start)], ms(2));
    app.process_pointer_events(&[w_press_on_physical_key()], ms(3));
    app.process_pointer_events(&[pointer_moved(right)], ms(4));
    let corrected = WindowValues::new(440, 40).unwrap();
    assert_eq!(app.current_window_values(), corrected);
    assert!(app.w_anchor.is_some());

    // Focus loss resets held W and anchor; repeats cannot resume it.
    app.process_pointer_events(&[egui::Event::WindowFocused(false)], ms(5));
    assert!(!app.w_held);
    assert!(app.w_anchor.is_none());
    app.process_pointer_events(&[w_repeat_on_physical_key()], ms(6));
    app.process_pointer_events(&[pointer_moved(egui::pos2(start.x + 20.0, start.y))], ms(7));
    assert_eq!(app.current_window_values(), corrected);
    app.process_pointer_events(&[w_release_on_physical_key()], ms(8));

    // Opening each modal stops W capture; the closing frame still blocks
    // input and the still-held physical W does not resume until a new press.
    for (at, opener) in [
        (10, egui::Key::F1),
        (20, egui::Key::F12),
        (30, egui::Key::F2),
    ] {
        app.process_pointer_events(&[pointer_moved(start)], ms(at));
        app.process_pointer_events(&[w_press_on_physical_key()], ms(at + 1));
        app.process_pointer_events(
            &[pointer_moved(egui::pos2(start.x + 5.0, start.y))],
            ms(at + 2),
        );
        let before_modal = app.current_window_values();
        app.process_pointer_events(
            &[pointer_moved(egui::pos2(start.x + 5.0, start.y))],
            ms(at + 3),
        );
        let slice_before = requested_position(&app).slice;
        let camera_before = app.camera();
        let early = app.process_early_input(&[press(opener, Some(opener))], ms(at + 4), &ctx);
        assert!(early.blocking);
        assert!(!app.w_held);
        assert!(app.w_anchor.is_none());
        assert!(app.pointer_gesture.is_none());
        let blocked = [
            w_press_on_physical_key(),
            pointer_moved(egui::pos2(start.x + 100.0, start.y + 100.0)),
            pointer_button(start, egui::PointerButton::Secondary, true),
            pointer_moved(egui::pos2(start.x + 100.0, start.y - 100.0)),
            wheel(1.0, egui::Modifiers::NONE),
            press(egui::Key::K, Some(egui::Key::K)),
        ];
        let early = app.process_early_input(&blocked, ms(at + 5), &ctx);
        assert!(early.blocking);
        assert_eq!(app.current_window_values(), before_modal);
        assert_eq!(requested_position(&app).slice, slice_before);
        assert_eq!(app.camera(), camera_before);
        assert!(app.pointer_gesture.is_none());
        assert!(app.w_anchor.is_none());
        let close = if opener == egui::Key::F2 {
            [press(egui::Key::Escape, Some(egui::Key::Escape))]
        } else {
            [press(egui::Key::Escape, Some(egui::Key::Escape))]
        };
        let early = app.process_early_input(&close, ms(at + 6), &ctx);
        assert!(early.blocking);
        // Held W from before opening does not resume after closing.
        app.process_pointer_events(
            &[pointer_moved(egui::pos2(start.x + 40.0, start.y))],
            ms(at + 7),
        );
        assert_eq!(app.current_window_values(), before_modal);
        assert!(app.w_anchor.is_none());
        app.process_pointer_events(&[w_release_on_physical_key()], ms(at + 8));
    }

    // A fresh press works after the modal cycle; series change keeps the
    // manual numbers but resets W so an old hold cannot continue.
    app.process_pointer_events(&[pointer_moved(start)], ms(40));
    app.process_pointer_events(&[w_press_on_physical_key()], ms(41));
    app.process_pointer_events(
        &[pointer_moved(egui::pos2(start.x + 15.0, start.y + 5.0))],
        ms(42),
    );
    let before_series = app.current_window_values();
    assert_ne!(before_series, default_window_values(WindowSlot::One));
    let next = parsed_viewer_events(&[key_event(
        egui::Key::Period,
        Some(egui::Key::Period),
        true,
        egui::Modifiers::SHIFT,
    )]);
    let (changed, _) = app.process_viewer_events(&next, ms(43));
    assert!(changed);
    assert_eq!(requested_position(&app).series, 1);
    assert_eq!(app.current_window_values(), before_series);
    assert!(!app.w_held);
    assert!(app.w_anchor.is_none());
    app.process_pointer_events(
        &[pointer_moved(egui::pos2(start.x + 100.0, start.y))],
        ms(44),
    );
    assert_eq!(app.current_window_values(), before_series);
    app.process_pointer_events(&[w_release_on_physical_key()], ms(45));

    // F5 clears the manual window as well as the gesture and picks the
    // active slot's preset again.
    let f5 = [press(egui::Key::F5, Some(egui::Key::F5))];
    app.process_early_input(&f5, ms(46), &ctx);
    assert!(matches!(app.state, ViewState::Picker));
    assert!(app.manual_window().is_none());
    assert_eq!(
        app.current_window_values(),
        default_window_values(WindowSlot::One)
    );
    assert!(!app.w_held);
}

#[test]
fn w_drag_works_on_synthetic_and_single_file_and_not_in_picker_loading_or_error() {
    let ctx = egui::Context::default();
    let mut app = directory_app(4);
    let frame = FrameState::new();
    let width = frame.image().display_width();
    let height = frame.image().display_height();
    app.state = ViewState::Synthetic(LoadedView {
        frame: frame.clone(),
        texture: ctx.load_texture(
            "w-synthetic",
            gray_image(&frame),
            egui::TextureOptions::LINEAR,
        ),
    });
    app.camera_mut().reset_fit(width, height);
    let area = egui::Rect::from_min_size(egui::pos2(10.0, 40.0), egui::vec2(800.0, 600.0));
    app.view_geometry = Some(ViewGeometry {
        area,
        image_width: width,
        image_height: height,
    });
    let start = egui::pos2(area.min.x + 100.0, area.min.y + 100.0);
    app.process_pointer_events(&[pointer_moved(start)], ms(0));
    app.process_pointer_events(&[w_press_on_physical_key()], ms(1));
    app.process_pointer_events(
        &[pointer_moved(egui::pos2(start.x + 10.0, start.y + 5.0))],
        ms(2),
    );
    let manual = WindowValues::new(440, 60).unwrap();
    assert_eq!(app.current_window_values(), manual);
    assert_eq!(shown_frame(&app).values(), manual);
    assert_eq!(app.manual_window(), Some(manual));
    app.process_pointer_events(&[w_release_on_physical_key()], ms(3));

    // Single CT file also supports held-W correction.
    let image = kddv_native::frame::Image::new(2, 1, [1.0, 1.0], vec![0.0, 100.0]).unwrap();
    app.apply_loaded_target(&ctx, LoadedTarget::File(Ok(image)));
    assert!(matches!(app.state, ViewState::Image(_)));
    assert_eq!(app.manual_window(), None);
    let width = shown_frame(&app).image().display_width();
    let height = shown_frame(&app).image().display_height();
    app.view_geometry = Some(ViewGeometry {
        area,
        image_width: width,
        image_height: height,
    });
    app.process_pointer_events(&[pointer_moved(start)], ms(4));
    app.process_pointer_events(&[w_press_on_physical_key()], ms(5));
    app.process_pointer_events(&[pointer_moved(egui::pos2(start.x, start.y + 10.0))], ms(6));
    assert_eq!(
        app.current_window_values(),
        WindowValues::new(400, 80).unwrap()
    );
    assert_eq!(
        shown_frame(&app).values(),
        WindowValues::new(400, 80).unwrap()
    );
    app.process_pointer_events(&[w_release_on_physical_key()], ms(7));

    // Picker, loading and error screens never start the gesture.
    for state in [
        ViewState::Picker,
        ViewState::Loading,
        ViewState::Error {
            message: LoadError::Io.message(),
            skipped: None,
            sources_total: 0,
            sources_failed: 0,
        },
    ] {
        app.state = state;
        app.view_geometry = Some(ViewGeometry {
            area,
            image_width: width,
            image_height: height,
        });
        app.apply_manual_window(WindowValues::new(500, 50).unwrap());
        let before = app.current_window_values();
        app.process_pointer_events(
            &[
                pointer_moved(start),
                w_press_on_physical_key(),
                pointer_moved(egui::pos2(start.x + 30.0, start.y)),
                w_release_on_physical_key(),
            ],
            ms(8),
        );
        assert!(!app.w_held);
        assert_eq!(app.current_window_values(), before);
    }
}

#[test]
fn manual_window_survives_navigation_late_frames_and_errors_and_resets_by_rules() {
    let ctx = egui::Context::default();
    let dir = TestDir::new("manual-window");
    let windows_file = dir.path().join("windows.conf");
    let scroll_file = dir.path().join("scroll.conf");
    let mut app = directory_app_with_series(&[4, 3]);
    install_viewer_geometry(&mut app, 300.0, 400.0);
    app.windows_path = Some(windows_file.clone());
    app.settings_path = Some(scroll_file.clone());
    let image = kddv_native::frame::Image::new(4, 1, [1.0, 1.0], vec![-1000.0, 40.0, 200.0, 500.0])
        .unwrap();
    let request = match &mut app.state {
        ViewState::Directory(directory) => directory.session_mut().sync().expect("initial request"),
        _ => panic!("not directory"),
    };
    let area = app.view_geometry.unwrap().area;
    let start = egui::pos2(area.min.x + 100.0, area.min.y + 100.0);
    app.process_pointer_events(&[pointer_moved(start)], ms(0));
    app.process_pointer_events(&[w_press_on_physical_key()], ms(1));
    app.process_pointer_events(
        &[pointer_moved(egui::pos2(start.x + 10.0, start.y + 5.0))],
        ms(2),
    );
    app.process_pointer_events(&[w_release_on_physical_key()], ms(3));
    let manual = WindowValues::new(440, 60).unwrap();
    assert_eq!(app.current_window_values(), manual);
    assert_eq!(app.manual_window(), Some(manual));
    assert_eq!(app.current_window_display(), "Мягкие ткани 440/60");
    assert_eq!(app.window_levels, WindowLevels::default());
    assert!(!windows_file.exists(), "W drag must not write windows.conf");
    assert!(!scroll_file.exists(), "W drag must not write scroll.conf");

    // Camera and resize do not drop the manual window.
    app.camera_mut().reset_fit(4.0, 1.0);
    app.view_geometry = Some(ViewGeometry {
        area: egui::Rect::from_min_size(egui::pos2(0.0, 40.0), egui::vec2(700.0, 500.0)),
        image_width: 4.0,
        image_height: 1.0,
    });
    assert!(app.zoom_camera(1, 2));
    assert!(app.pan_camera(1, 0, 1));
    let camera = app.camera();
    set_view_area_height(&mut app, 420.0);
    assert_eq!(app.current_window_values(), manual);
    assert_eq!(app.manual_window(), Some(manual));

    // The already requested late frame renders with the manual values.
    app.finish_decode(
        &ctx,
        ms(4),
        DecodeResponse {
            generation: request.generation,
            id: request.id,
            result: Ok(image.clone()),
        },
    );
    assert_eq!(shown_frame(&app).values(), manual);
    assert_eq!(shown_pixels(&app), image.render(manual.window()).as_slice());

    // Slice navigation keeps the manual window; the next frame uses it.
    let press_k = [press(egui::Key::K, Some(egui::Key::K))];
    let release_k = [key_event(
        egui::Key::K,
        Some(egui::Key::K),
        false,
        egui::Modifiers::NONE,
    )];
    app.process_early_input(&press_k, ms(5), &ctx);
    app.process_early_input(&release_k, ms(6), &ctx);
    assert_eq!(requested_position(&app).slice, 1);
    assert_eq!(app.current_window_values(), manual);
    sync_current_request(&mut app, ms(7));
    let (generation, id) = match &app.state {
        ViewState::Directory(directory) => (
            directory.session().generation(),
            directory.session().outstanding_id().expect("slice request"),
        ),
        _ => panic!("not directory"),
    };
    app.finish_decode(
        &ctx,
        ms(8),
        DecodeResponse {
            generation,
            id,
            result: Ok(image.clone()),
        },
    );
    assert_eq!(shown_frame(&app).values(), manual);
    assert_eq!(app.camera(), camera);

    // A decode error keeps the manual window and presets.
    let press_k = [press(egui::Key::K, Some(egui::Key::K))];
    let release_k = [key_event(
        egui::Key::K,
        Some(egui::Key::K),
        false,
        egui::Modifiers::NONE,
    )];
    app.process_early_input(&press_k, ms(9), &ctx);
    app.process_early_input(&release_k, ms(10), &ctx);
    sync_current_request(&mut app, ms(11));
    let (generation, id) = match &app.state {
        ViewState::Directory(directory) => (
            directory.session().generation(),
            directory.session().outstanding_id().expect("slice request"),
        ),
        _ => panic!("not directory"),
    };
    app.finish_decode(
        &ctx,
        ms(12),
        DecodeResponse {
            generation,
            id,
            result: Err(LoadError::Corrupt),
        },
    );
    assert!(match &app.state {
        ViewState::Directory(directory) => directory.shown.is_none(),
        _ => false,
    });
    assert_eq!(app.current_window_values(), manual);
    assert_eq!(app.manual_window(), Some(manual));
    assert_eq!(app.window_levels, WindowLevels::default());

    // Series change keeps the manual window and renders the new series
    // with it; the next response is not reset to the preset.
    let next = parsed_viewer_events(&[key_event(
        egui::Key::Period,
        Some(egui::Key::Period),
        true,
        egui::Modifiers::SHIFT,
    )]);
    let (changed, _) = app.process_viewer_events(&next, ms(13));
    assert!(changed);
    assert_eq!(requested_position(&app).series, 1);
    assert_eq!(app.current_window_values(), manual);
    sync_current_request(&mut app, ms(14));
    let (generation, id) = match &app.state {
        ViewState::Directory(directory) => (
            directory.session().generation(),
            directory
                .session()
                .outstanding_id()
                .expect("series request"),
        ),
        _ => panic!("not directory"),
    };
    app.finish_decode(
        &ctx,
        ms(15),
        DecodeResponse {
            generation,
            id,
            result: Ok(image.clone()),
        },
    );
    assert_eq!(shown_frame(&app).values(), manual);
    assert_eq!(app.window_levels, WindowLevels::default());
    assert!(!windows_file.exists());
    assert!(!scroll_file.exists());

    // A digit selects its slot, clears manual values, and even a repeated
    // press on the active slot restores the saved preset.
    let press2 = [press(egui::Key::Num2, Some(egui::Key::Num2))];
    app.process_early_input(&press2, ms(16), &ctx);
    assert_eq!(app.window_slot(), WindowSlot::Two);
    assert_eq!(app.manual_window(), None);
    assert_eq!(
        app.current_window_values(),
        default_window_values(WindowSlot::Two)
    );
    assert_eq!(app.current_window_display(), "Лёгкие 1500/-600");
    assert_eq!(
        shown_frame(&app).values(),
        default_window_values(WindowSlot::Two)
    );
    app.apply_manual_window(WindowValues::new(1600, -550).unwrap());
    assert_eq!(
        app.manual_window(),
        Some(WindowValues::new(1600, -550).unwrap())
    );
    app.process_early_input(&press2, ms(17), &ctx);
    assert_eq!(app.manual_window(), None);
    assert_eq!(
        app.current_window_values(),
        default_window_values(WindowSlot::Two)
    );
    assert_eq!(
        shown_frame(&app).values(),
        default_window_values(WindowSlot::Two)
    );
    app.process_early_input(
        &[press(egui::Key::Num1, Some(egui::Key::Num1))],
        ms(18),
        &ctx,
    );
    assert_eq!(app.window_slot(), WindowSlot::One);
    assert_eq!(
        app.current_window_values(),
        default_window_values(WindowSlot::One)
    );

    // F2 opens with saved presets, not the manual window; cancel leaves
    // the manual window untouched, apply clears it and shows the preset.
    app.apply_manual_window(manual);
    let f2 = [press(egui::Key::F2, Some(egui::Key::F2))];
    app.process_early_input(&f2, ms(19), &ctx);
    assert_eq!(
        app.windows_modal.as_ref().expect("F2 open").parsed(),
        Ok(app.window_levels.clone())
    );
    assert_eq!(app.current_window_values(), manual);
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(20),
        &ctx,
    );
    assert_eq!(app.manual_window(), Some(manual));
    assert_eq!(app.current_window_values(), manual);
    app.process_early_input(&f2, ms(21), &ctx);
    app.process_early_input(&f2, ms(22), &ctx);
    assert!(app.windows_modal.is_none());
    assert_eq!(app.manual_window(), Some(manual));
    assert_eq!(app.current_window_values(), manual);
    app.process_early_input(&f2, ms(23), &ctx);
    app.close_windows_dialog(&ctx);
    assert_eq!(app.manual_window(), Some(manual));

    app.process_early_input(&f2, ms(24), &ctx);
    {
        let dialog = app.windows_modal.as_mut().expect("dialog open");
        dialog.rows[0].name = "Мягкие ткани 2".into();
    }
    let enter = [press(egui::Key::Enter, Some(egui::Key::Enter))];
    let early = app.process_early_input(&enter, ms(25), &ctx);
    assert!(early.apply_windows);
    assert!(app.try_apply_windows());
    assert!(app.windows_modal.is_none());
    assert_eq!(app.manual_window(), None);
    assert_eq!(
        app.current_window_values(),
        default_window_values(WindowSlot::One)
    );
    assert_eq!(app.current_window_display(), "Мягкие ткани 2 400/40");
    assert_eq!(
        shown_frame(&app).values(),
        default_window_values(WindowSlot::One)
    );
    assert_eq!(
        settings::load_windows_from(&windows_file)
            .level(WindowSlot::One)
            .name(),
        "Мягкие ткани 2"
    );
    assert!(!scroll_file.exists());

    // New study resets manual as well; F5 already covers picker return.
    app.apply_manual_window(manual);
    app.open_study(PathBuf::from("/tmp/new-study"));
    assert_eq!(app.manual_window(), None);
    assert_eq!(
        app.current_window_values(),
        default_window_values(WindowSlot::One)
    );
    assert!(!matches!(app.state, ViewState::Directory(_)));
}

#[test]
fn windows_modal_renders_in_small_window() {
    let ctx = egui::Context::default();
    let mut dialog = WindowsDialog::new(&WindowLevels::default());
    for slot in WindowSlot::EXTRA {
        dialog.add(slot);
    }
    assert_eq!(dialog.rows.len(), 10);
    let input = || egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(320.0, 260.0),
        )),
        ..Default::default()
    };
    for _ in 0..2 {
        let mut output = ctx.run_ui(input(), |ui| {
            let action = draw_windows_modal(ui.ctx(), &mut dialog);
            assert_eq!(action, WindowsModalAction::None);
        });
        output.textures_delta.clear();
    }
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 260.0));
    assert!(windows_modal_width(screen) <= screen.width());
    assert!(windows_modal_body_height(screen) > 0.0);
    let columns = windows_columns(240.0);
    assert!(columns.name > 0.0);
    assert!(columns.width > 0.0);
    assert!(columns.center > 0.0);
    assert!(columns.key + columns.name + columns.width + columns.center + 18.0 <= 240.0 + 0.01);
}
