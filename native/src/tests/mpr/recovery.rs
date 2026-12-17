use super::*;

#[test]
fn n11c_mpr_texture_failure_restores_exact_source_and_next_step() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([5, 4, 4]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n11c-failure", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, true, 0, loader);

    // 2D on A: slice 0, Im 4, with a fixed measurement bound to A's key.
    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d], ms(0), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(1), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(2), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(3),
        &ctx,
    );
    let a_key = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 0,
    };
    assert_eq!(app.current_frame_key(), Some(a_key));
    assert_eq!(app.measurements.get(a_key).len(), 1);
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Серия 1/1 · Срез 1/4 · Im 4")
    );
    assert_eq!(
        app.current_image_ref().unwrap().hu(),
        synthetic.slice_hu(0).as_slice()
    );

    enter_mpr(&mut app, &ctx);
    press_tab(&mut app, &ctx, 10);
    press_tab(&mut app, &ctx, 11);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    // Move the MPR common point to B (slice 1, reverse Im 3) without decoding.
    app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(20), &ctx);
    app.process_early_input(&[release_key(egui::Key::K)], ms(21), &ctx);
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Аксиал 2/4 · Исх. срез 2/4 · Im 3")
    );
    if let ViewState::Directory(directory) = &app.state {
        assert_eq!(directory.session().requested_position().slice, 1);
        assert_eq!(directory.session().shown().unwrap().position.slice, 1);
        // The cached 2D frame is still A while MPR is active: the exact bug setup.
        assert_eq!(
            directory.shown.as_ref().unwrap().frame.image().hu(),
            synthetic.slice_hu(0).as_slice()
        );
    }
    app.pointer_gesture = Some(PointerGesture::Scroll {
        last_y: 0.0,
        remainder: 1.0,
    });
    assert!(app.gestures.mpr_plane_mode());

    // Force a GPU texture-limit failure after the session logically moved to B.
    ctx.input_mut(|input| input.max_texture_side = 2);
    app.ensure_mpr_textures(&ctx);
    ctx.input_mut(|input| input.max_texture_side = 8192);
    assert!(app.mpr.is_none());
    assert!(app
        .mpr_notice
        .as_deref()
        .is_some_and(|message| message.contains("лимит GPU")));
    assert!(app.pointer_gesture.is_none());
    assert!(!app.gestures.mpr_plane_mode());
    assert!(app.active_tool.is_none());

    // A's measurement must not appear on B.
    assert!(app.prepare_tool_overlay().fixed.is_empty());
    let expected_b = synthetic.slice_hu(1);
    let restored = app.current_image_ref().expect("restored B frame");
    assert_eq!(restored.hu(), expected_b.as_slice());
    assert_eq!(restored.instance_number(), Some(3));
    assert_eq!(restored.pixel_spacing(), [0.8, 0.6]);
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Серия 1/1 · Срез 2/4 · Im 3")
    );
    assert_eq!(
        app.current_frame_key(),
        Some(FrameKey::Series {
            generation: 0,
            series: 0,
            slice: 1,
        })
    );
    if let ViewState::Directory(directory) = &app.state {
        let view = directory.shown.as_ref().expect("restored view");
        assert_eq!(view.frame.image().hu(), expected_b.as_slice());
        assert_eq!(view.frame.image().instance_number(), Some(3));
        assert_eq!(view.texture.resolution(), [5, 4]);
    }
    assert_eq!(
        app.camera(),
        Camera::fit(restored.display_width(), restored.display_height())
    );

    // Next K starts from B -> C (slice 2), not from the stale A position.
    app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(30), &ctx);
    app.process_early_input(&[release_key(egui::Key::K)], ms(31), &ctx);
    assert_eq!(requested_position(&app).slice, 2);
    let outstanding = current_outstanding(&app).expect("decode C requested");
    // While C is pending the restored B frame and its own header stay consistent.
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Серия 1/1 · Срез 2/4 · Im 3")
    );
    app.finish_decode(
        &ctx,
        ms(32),
        DecodeResponse {
            generation: 0,
            id: outstanding,
            result: Ok(synthetic.image(2, 2)),
        },
    );
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Серия 1/1 · Срез 3/4 · Im 2")
    );
    assert_eq!(
        app.current_image_ref().unwrap().hu(),
        synthetic.slice_hu(2).as_slice()
    );

    // A decode failure on the next slice clears pixels and shows the error;
    // the following J continues from the failed target's position.
    app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(40), &ctx);
    app.process_early_input(&[release_key(egui::Key::K)], ms(41), &ctx);
    let failing = current_outstanding(&app).expect("decode D requested");
    app.finish_decode(
        &ctx,
        ms(42),
        DecodeResponse {
            generation: 0,
            id: failing,
            result: Err(LoadError::Corrupt),
        },
    );
    assert_eq!(app.current_info_prefix(), None);
    assert_eq!(app.current_image_ref(), None);
    if let ViewState::Directory(directory) = &app.state {
        assert!(directory.shown.is_none());
        assert!(directory.session().shown().is_none());
        assert_eq!(
            directory.session().error_message(),
            Some(LoadError::Corrupt.message())
        );
    }
    app.process_early_input(&[press(egui::Key::J, Some(egui::Key::J))], ms(50), &ctx);
    app.process_early_input(&[release_key(egui::Key::J)], ms(51), &ctx);
    assert_eq!(requested_position(&app).slice, 2);
    let recovered = current_outstanding(&app).expect("decode after failure");
    app.finish_decode(
        &ctx,
        ms(52),
        DecodeResponse {
            generation: 0,
            id: recovered,
            result: Ok(synthetic.image(2, 2)),
        },
    );
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Серия 1/1 · Срез 3/4 · Im 2")
    );
}

#[test]
fn n11c_mpr_failure_after_a_b_a_restores_a_and_measurement_keys() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([5, 4, 4]);
    let mut frames = synthetic.frames(false);
    frames[0].instance_number = None;
    frames[1].instance_number = Some(7);
    frames[2].instance_number = Some(7);
    frames[3].instance_number = Some(3);
    let mut series = synthetic.series(false);
    series.frames = frames;
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n11c-aba", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_series(&ctx, &synthetic, vec![series], 0, loader);
    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d], ms(0), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(1), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(2), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(3),
        &ctx,
    );
    assert_eq!(app.prepare_tool_overlay().fixed.len(), 1);
    // A has no Im value; the label stays explicit and never invents one.
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Серия 1/1 · Срез 1/4 · Im —")
    );

    enter_mpr(&mut app, &ctx);
    press_tab(&mut app, &ctx, 10);
    press_tab(&mut app, &ctx, 11);
    app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(20), &ctx);
    app.process_early_input(&[release_key(egui::Key::K)], ms(21), &ctx);
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Аксиал 2/4 · Исх. срез 2/4 · Im 7")
    );
    // Return the common point from B to A, then fail preparation.
    app.process_early_input(&[press(egui::Key::J, Some(egui::Key::J))], ms(22), &ctx);
    app.process_early_input(&[release_key(egui::Key::J)], ms(23), &ctx);
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Аксиал 1/4 · Исх. срез 1/4 · Im —")
    );
    ctx.input_mut(|input| input.max_texture_side = 2);
    app.ensure_mpr_textures(&ctx);
    ctx.input_mut(|input| input.max_texture_side = 8192);
    assert!(app.mpr.is_none());
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Серия 1/1 · Срез 1/4 · Im —")
    );
    assert_eq!(
        app.current_image_ref().unwrap().hu(),
        synthetic.slice_hu(0).as_slice()
    );
    assert_eq!(app.current_image_ref().unwrap().instance_number(), None);
    let a_key = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 0,
    };
    assert_eq!(app.current_frame_key(), Some(a_key));
    assert_eq!(app.prepare_tool_overlay().fixed.len(), 1);
    assert_eq!(
        app.camera(),
        Camera::fit(
            app.current_image_ref().unwrap().display_width(),
            app.current_image_ref().unwrap().display_height()
        )
    );
    // Repeated Im values stay tied to their own frames after decoding too.
    app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(24), &ctx);
    app.process_early_input(&[release_key(egui::Key::K)], ms(25), &ctx);
    let outstanding = current_outstanding(&app).expect("B after fallback");
    app.finish_decode(
        &ctx,
        ms(26),
        DecodeResponse {
            generation: 0,
            id: outstanding,
            result: Ok(synthetic.image_with_instance(1, Some(7))),
        },
    );
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Серия 1/1 · Срез 2/4 · Im 7")
    );
    app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(27), &ctx);
    app.process_early_input(&[release_key(egui::Key::K)], ms(28), &ctx);
    let outstanding = current_outstanding(&app).expect("C repeated Im");
    app.finish_decode(
        &ctx,
        ms(29),
        DecodeResponse {
            generation: 0,
            id: outstanding,
            result: Ok(synthetic.image_with_instance(2, Some(7))),
        },
    );
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Серия 1/1 · Срез 3/4 · Im 7")
    );
    // F5 still returns to the picker with MPR and measurements cleared.
    app.process_early_input(&[press(egui::Key::F5, Some(egui::Key::F5))], ms(40), &ctx);
    assert!(app.mpr.is_none());
    assert!(app.mpr_pending.is_none());
    assert!(app.measurements.is_empty());
    assert!(matches!(app.state, ViewState::Picker));
}

#[test]
fn n11c_series_switch_from_mpr_restores_consistent_frame_and_ignores_late_response() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([5, 4, 4]);
    let first = synthetic.series(true);
    let mut second = synthetic.series(false);
    second.series_instance_uid = "series.2".into();
    second.series_number = Some(2);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n11c-series", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_series(&ctx, &synthetic, vec![first, second], 0, loader);
    enter_mpr(&mut app, &ctx);
    press_tab(&mut app, &ctx, 10);
    press_tab(&mut app, &ctx, 11);
    app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(20), &ctx);
    app.process_early_input(&[release_key(egui::Key::K)], ms(21), &ctx);
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Аксиал 2/4 · Исх. срез 2/4 · Im 3")
    );
    let shift_period = key_event(
        egui::Key::Period,
        Some(egui::Key::Period),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_period], ms(30), &ctx);
    assert!(app.mpr.is_none());
    let requested = requested_position(&app);
    assert_eq!(requested.series, 1);
    assert_eq!(requested.slice, 0);
    // Until the new series decodes, the restored old-series B frame and its
    // own header remain paired; no stale A pixels under B's identity.
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Серия 1/2 · Срез 2/4 · Im 3")
    );
    assert_eq!(
        app.current_image_ref().unwrap().hu(),
        synthetic.slice_hu(1).as_slice()
    );
    let outstanding = current_outstanding(&app).expect("series 2 request");
    let stale_id = outstanding.saturating_sub(1).max(1);
    app.finish_decode(
        &ctx,
        ms(31),
        DecodeResponse {
            generation: 0,
            id: stale_id,
            result: Ok(synthetic.image(0, 4)),
        },
    );
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Серия 1/2 · Срез 2/4 · Im 3")
    );
    assert_eq!(
        app.current_image_ref().unwrap().hu(),
        synthetic.slice_hu(1).as_slice()
    );
    app.finish_decode(
        &ctx,
        ms(32),
        DecodeResponse {
            generation: 0,
            id: outstanding,
            result: Ok(synthetic.image_with_instance(0, Some(1))),
        },
    );
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Серия 2/2 · Срез 1/4 · Im 1")
    );
    assert_eq!(
        app.current_image_ref().unwrap().hu(),
        synthetic.slice_hu(0).as_slice()
    );
}

#[test]
fn n11f_budget_failure_message_and_f5_release_panel_volume() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([5, 4, 4]);
    let reads = Arc::new(AtomicUsize::new(0));
    let read_counter = Arc::clone(&reads);
    let base = synthetic.reader();
    let reader: FrameReader = Arc::new(move |frame, cancel| {
        read_counter.fetch_add(1, Ordering::SeqCst);
        base(frame, cancel)
    });
    let tiny: MemorySource = Arc::new(|| MemorySnapshot {
        available_bytes: Some(kddv_native::memory::MIN_OS_UI_RESERVE_BYTES),
        ..Default::default()
    });
    let loader =
        MprLoader::spawn_with_resources("kddv-test-n11f-ui-budget", || {}, reader, tiny).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 1, loader);
    press_tab(&mut app, &ctx, 1);
    assert!(!wait_for_mpr(&mut app, &ctx));
    assert!(app.mpr.is_none());
    assert!(matches!(app.state, ViewState::Directory(_)));
    let notice = app.mpr_notice.as_deref().expect("budget notice");
    assert!(notice.contains("MPR недоступна"));
    assert!(notice.contains("планирование"));
    assert!(notice.contains("нужно не менее"));
    assert!(notice.contains("бюджет 0 МиБ"));
    assert_eq!(reads.load(Ordering::SeqCst), 0);

    let memory_calls = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&memory_calls);
    let enough: MemorySource = Arc::new(move || {
        calls.fetch_add(1, Ordering::SeqCst);
        MemorySnapshot {
            available_bytes: Some(2 * kddv_native::memory::FALLBACK_BUDGET_BYTES),
            ..Default::default()
        }
    });
    let loader = MprLoader::spawn_with_resources(
        "kddv-test-n11f-ui-ready",
        || {},
        synthetic.reader(),
        enough,
    )
    .unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 1, loader);
    enter_mpr(&mut app, &ctx);
    assert_eq!(memory_calls.load(Ordering::SeqCst), 1);
    let weak = Arc::downgrade(&app.mpr.as_ref().unwrap().view.volume);
    assert!(weak.upgrade().is_some());
    // Projection/layout/movement paths never resample the memory source.
    press_tab(&mut app, &ctx, 21);
    assert!(app.mpr.is_some());
    assert!(app.mpr_pending.is_none());
    assert_eq!(memory_calls.load(Ordering::SeqCst), 1);
    app.process_early_input(&[press(egui::Key::F5, Some(egui::Key::F5))], ms(20), &ctx);
    assert!(app.mpr.is_none());
    assert!(matches!(app.state, ViewState::Picker));
    assert!(
        weak.upgrade().is_none(),
        "F5 must drop panel and cache Arcs"
    );
}

#[test]
fn n13d_series_list_from_mpr_cancels_without_leaving_mpr_and_commits_via_switch_rules() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([5, 4, 4]);
    let first = synthetic.series(false);
    let mut second = synthetic.series(false);
    second.series_instance_uid = "series.2".into();
    second.series_number = Some(2);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n13d-list", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_series(&ctx, &synthetic, vec![first, second], 0, loader);
    enter_mpr(&mut app, &ctx);
    press_tab(&mut app, &ctx, 10);
    press_tab(&mut app, &ctx, 11);
    let info_before = app.current_info_prefix();
    let requested_before = requested_position(&app);
    let camera_before = app.camera();

    app.process_early_input(&[press(egui::Key::S, Some(egui::Key::S))], ms(20), &ctx);
    assert!(app.mpr.is_some());
    assert!(app.series_list_modal.is_some());
    let dialog = app.series_list_modal.as_ref().expect("series list");
    assert_eq!(
        dialog.model.focused_key(),
        Some(kddv_native::series_list::SeriesKey {
            study_instance_uid: "study".into(),
            series_instance_uid: "series".into(),
        })
    );
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(21),
        &ctx,
    );
    assert!(app.series_list_modal.is_none());
    assert!(app.mpr.is_some());
    assert_eq!(requested_position(&app), requested_before);
    assert_eq!(app.current_info_prefix(), info_before);
    assert_eq!(app.camera(), camera_before);

    app.process_early_input(&[press(egui::Key::S, Some(egui::Key::S))], ms(22), &ctx);
    app.process_early_input(&[press(egui::Key::J, Some(egui::Key::J))], ms(23), &ctx);
    assert!(app.mpr.is_some());
    assert_eq!(requested_position(&app), requested_before);
    let target = app
        .series_list_modal
        .as_ref()
        .and_then(|dialog| dialog.model.focused_key())
        .expect("focused target");
    assert_eq!(target.study_instance_uid, "study");
    assert_eq!(target.series_instance_uid, "series.2");
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(24),
        &ctx,
    );
    assert!(app.series_list_modal.is_none());
    assert!(app.mpr.is_none());
    assert_eq!(requested_position(&app).series, 1);
    assert_eq!(requested_position(&app).slice, 0);
    // Until the new series decodes, the restored old-series frame and label
    // remain paired; no stale label is replaced ahead of pixels.
    assert!(app
        .current_info_prefix()
        .as_deref()
        .is_some_and(|info| info.starts_with("Серия 1/2")));
    let outstanding = current_outstanding(&app).expect("series 2 request");
    let stale_id = outstanding.saturating_sub(1).max(1);
    app.finish_decode(
        &ctx,
        ms(25),
        DecodeResponse {
            generation: app.generation,
            id: stale_id,
            result: Ok(synthetic.image(0, 4)),
        },
    );
    assert!(app
        .current_info_prefix()
        .as_deref()
        .is_some_and(|info| info.starts_with("Серия 1/2")));
    app.finish_decode(
        &ctx,
        ms(26),
        DecodeResponse {
            generation: app.generation,
            id: outstanding,
            result: Ok(synthetic.image_with_instance(0, Some(1))),
        },
    );
    assert!(app
        .current_info_prefix()
        .as_deref()
        .is_some_and(|info| info.starts_with("Серия 2/2")));
}
