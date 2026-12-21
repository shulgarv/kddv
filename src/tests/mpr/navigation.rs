use super::*;

#[test]
fn n10a_tab_enters_sagittal_from_visible_center_and_cycles_with_cameras() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([8, 6, 5]);
    let reads = Arc::new(AtomicUsize::new(0));
    let reader_reads = Arc::clone(&reads);
    let base_reader = synthetic.reader();
    let reader: FrameReader = Arc::new(move |frame, cancel| {
        reader_reads.fetch_add(1, Ordering::SeqCst);
        base_reader(frame, cancel)
    });
    let loader = MprLoader::spawn_with_reader("kddv-test-n10a-center", || {}, reader).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 2, loader);
    // Shift the camera and place the pointer elsewhere: the entry point must
    // come from the visible image centre on the shown slice, not the cursor.
    assert!(app.zoom_camera(1, 4));
    assert!(app.pan_camera(1, -1, 2));
    app.last_pointer_pos = Some([777.0, 555.0]);
    let geometry = app.view_geometry.unwrap();
    let center = app
        .visible_image_center_pixel([0.8, 0.6], geometry)
        .expect("visible center");
    let expected_voxel = [
        center[0].round().clamp(0.0, 7.0) as usize,
        center[1].round().clamp(0.0, 5.0) as usize,
        2usize,
    ];
    press_tab(&mut app, &ctx, 0);
    assert!(app.mpr_pending.is_some());
    assert!(matches!(app.state, ViewState::Directory(_)));
    assert!(app.mpr.is_none());
    assert!(wait_for_mpr(&mut app, &ctx));
    assert_eq!(reads.load(Ordering::SeqCst), 5);
    let mpr = app.mpr.as_ref().expect("mpr active");
    assert_eq!(mpr.view.active_projection(), MprProjection::Sagittal);
    assert_eq!(mpr.view.nearest_voxel(), expected_voxel);
    let point = mpr.view.point_patient();
    assert_eq!(
        mpr.view.plane_index(MprProjection::Sagittal),
        expected_voxel[0]
    );
    assert_eq!(
        mpr.view.plane_index(MprProjection::Coronal),
        expected_voxel[1]
    );
    assert_eq!(
        mpr.view.plane_index(MprProjection::Axial),
        expected_voxel[2]
    );
    // Sagittal plane: columns along patient +Y (0.8 mm), rows down patient -Z
    // (1.25 mm), physical aspect preserved and source frame/Im unchanged.
    let pane = mpr.active_pane().expect("active pane");
    assert_eq!(pane.geometry.columns, 6);
    assert_eq!(pane.geometry.rows, 5);
    assert_eq!(pane.geometry.column_spacing_mm, 0.8);
    assert_eq!(pane.geometry.row_spacing_mm, 1.25);
    assert!(pane.geometry.orientation[1] > 0.99);
    assert!(pane.geometry.orientation[5] < -0.99);
    let image = pane.frame.image();
    assert_eq!(image.pixel_spacing(), [1.25, 0.8]);
    assert_eq!(image.columns(), 6);
    assert_eq!(image.rows(), 5);
    assert!((image.display_width() - 4.8).abs() < 1e-9);
    assert!((image.display_height() - 6.25).abs() < 1e-9);
    // HU comes from the shown plane voxels, not a rescaled/window copy.
    assert_eq!(
        *image.hu().first().unwrap(),
        synthetic.hu([expected_voxel[0], 0, 4])
    );
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some(
            format!(
                "Сагиттал {}/8 · Исх. срез 3/5 · Im 3",
                expected_voxel[0] + 1
            )
            .as_str()
        )
    );
    let expected_geometry = mpr
        .view
        .oblique_plane(MprProjection::Sagittal)
        .expect("sagittal plane")
        .identity();
    assert_eq!(
        app.current_frame_key(),
        Some(FrameKey::Mpr {
            generation: 0,
            series: 0,
            geometry: expected_geometry,
        })
    );
    let meta = app.current_image_meta().unwrap();
    assert_eq!(meta.1, [1.25, 0.8]);
    assert_eq!((meta.2, meta.3), (6, 5));
    if let ViewState::Directory(directory) = &app.state {
        assert_eq!(
            directory.session().requested_position().slice,
            expected_voxel[2]
        );
        assert_eq!(
            directory.session().shown().unwrap().position.slice,
            expected_voxel[2]
        );
    }
    assert_eq!(app.mpr_notice, None);

    // Separate per-projection cameras and no extra reads on Tab cycles.
    assert!(app.zoom_camera(1, 3));
    let sagittal_camera = app.camera();
    press_tab(&mut app, &ctx, 1);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Coronal
    );
    assert_ne!(app.camera(), sagittal_camera);
    assert!(app.zoom_camera(-1, 2));
    let coronal_camera = app.camera();
    press_tab(&mut app, &ctx, 2);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    let axial_camera = app.camera();
    press_tab(&mut app, &ctx, 3);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    assert_eq!(app.camera(), sagittal_camera);
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
    press_tab(&mut app, &ctx, 4);
    assert_eq!(app.camera(), coronal_camera);
    press_tab(&mut app, &ctx, 5);
    assert_eq!(app.camera(), axial_camera);
    assert_eq!(reads.load(Ordering::SeqCst), 5);
    assert!(app.mpr_pending.is_none());
}

#[test]
fn n10a_axial_navigation_updates_source_im_session_and_returns_same_frame() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([5, 4, 4]);
    let reads = Arc::new(AtomicUsize::new(0));
    let rr = Arc::clone(&reads);
    let base = synthetic.reader();
    let reader: FrameReader = Arc::new(move |frame, cancel| {
        rr.fetch_add(1, Ordering::SeqCst);
        base(frame, cancel)
    });
    let loader = MprLoader::spawn_with_reader("kddv-test-n10a-scroll", || {}, reader).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, true, 0, loader);
    // Reverse instance numbers: source frame 0 is Im 4, last is Im 1.
    enter_mpr(&mut app, &ctx);
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Сагиттал 3/5 · Исх. срез 1/4 · Im 4")
    );
    let initial = app.mpr.as_ref().unwrap().view.nearest_voxel();
    // Tab from sagittal -> coronal -> axial.
    press_tab(&mut app, &ctx, 1);
    press_tab(&mut app, &ctx, 2);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Аксиал 1/4 · Исх. срез 1/4 · Im 4")
    );
    // K / arrow / wheel / pointer drag advance along the plane normal, keeping
    // x/y voxel coordinates and updating Session + Im together.
    app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(3), &ctx);
    app.process_early_input(&[release_key(egui::Key::K)], ms(4), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.nearest_voxel(),
        [initial[0], initial[1], 1]
    );
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Аксиал 2/4 · Исх. срез 2/4 · Im 3")
    );
    if let ViewState::Directory(directory) = &app.state {
        assert_eq!(directory.session().requested_position().slice, 1);
        assert_eq!(directory.session().shown().unwrap().position.slice, 1);
    }
    // Return to sagittal then axial without moving the point: same frame.
    press_tab(&mut app, &ctx, 5);
    press_tab(&mut app, &ctx, 6);
    press_tab(&mut app, &ctx, 7);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    assert_eq!(app.mpr.as_ref().unwrap().view.active_plane_index(), 1);
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Аксиал 2/4 · Исх. срез 2/4 · Im 3")
    );
    // Next step starts from this frame, not the old slice 0.
    app.process_early_input(
        &[press(egui::Key::ArrowDown, Some(egui::Key::ArrowDown))],
        ms(8),
        &ctx,
    );
    assert_eq!(
        app.mpr.as_ref().unwrap().view.nearest_voxel(),
        [initial[0], initial[1], 2]
    );
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Аксиал 3/4 · Исх. срез 3/4 · Im 2")
    );
    // Wheel moves to the last slice, and the boundary stops.
    app.process_early_input(&[wheel(1.0, egui::Modifiers::NONE)], ms(9), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.nearest_voxel(),
        [initial[0], initial[1], 3]
    );
    app.process_early_input(&[wheel(1.0, egui::Modifiers::NONE)], ms(10), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.nearest_voxel(),
        [initial[0], initial[1], 3]
    );
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Аксиал 4/4 · Исх. срез 4/4 · Im 1")
    );
    // Pointer drag and gg/Shift+G navigate the active plane as well.
    let geometry = app.view_geometry.unwrap();
    let start = geometry.area.min + egui::vec2(300.0, 300.0);
    let threshold = slice_drag_threshold(geometry.area.height() as f64, 4) as f32;
    let end = start - egui::vec2(0.0, threshold + 2.0);
    app.process_pointer_events(
        &[
            pointer_button(start, egui::PointerButton::Primary, true),
            pointer_moved(start),
            pointer_moved(
                end - egui::vec2(0.0, threshold + 2.0) + egui::vec2(0.0, threshold + 2.0),
            ),
        ],
        ms(11),
    );
    // Drag upward from the last slice cannot move, then jump to first with Shift+G.
    app.process_pointer_events(
        &[pointer_button(end, egui::PointerButton::Primary, false)],
        ms(12),
    );
    let shift_g = key_event(
        egui::Key::G,
        Some(egui::Key::G),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_g], ms(20), &ctx);
    let first = app.mpr.as_ref().unwrap().view.nearest_voxel();
    assert_eq!(first, [initial[0], initial[1], 0]);
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Аксиал 1/4 · Исх. срез 1/4 · Im 4")
    );
    app.process_early_input(&[press(egui::Key::G, Some(egui::Key::G))], ms(30), &ctx);
    app.process_early_input(&[press(egui::Key::G, Some(egui::Key::G))], ms(40), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.nearest_voxel(),
        [initial[0], initial[1], 3]
    );
    assert_eq!(reads.load(Ordering::SeqCst), 4);
}

#[test]
fn n10a_unavailable_cancel_repeated_tab_and_retry_after_error() {
    let ctx = egui::Context::default();
    // Synthetic and single-file/frames are not volumes; 2D stays visible.
    let mut app = directory_app_with_series(&[1]);
    app.state = ViewState::Synthetic(LoadedView {
        frame: FrameState::new(),
        texture: ctx.load_texture(
            "mpr-unavailable",
            gray_image(&FrameState::new()),
            egui::TextureOptions::LINEAR,
        ),
    });
    app.camera_mut().reset_fit(
        FrameState::new().image().display_width(),
        FrameState::new().image().display_height(),
    );
    press_tab(&mut app, &ctx, 0);
    assert!(app.mpr.is_none());
    assert!(app.mpr_pending.is_none());
    assert!(matches!(app.state, ViewState::Synthetic(_)));
    assert!(app
        .mpr_notice
        .as_deref()
        .is_some_and(|text| text.contains("MPR недоступна")));

    // One-slice directory: loader reports geometry refusal without replacing
    // the shown 2D frame.
    let single = Synthetic::standard([4, 4, 1], [1.0, 1.0, 1.0]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n10a-single", || {}, single.reader()).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &single, false, 0, loader);
    press_tab(&mut app, &ctx, 1);
    assert!(!wait_for_mpr(&mut app, &ctx));
    assert!(app.mpr.is_none());
    assert!(matches!(app.state, ViewState::Directory(_)));
    assert!(app
        .mpr_notice
        .as_deref()
        .is_some_and(|text| text.contains("MPR недоступна")));

    // Repeated Tab while preparation is blocked does not submit another load;
    // Esc cancels it and keeps 2D.
    struct Gate {
        started: (std::sync::Mutex<bool>, std::sync::Condvar),
        release: (std::sync::Mutex<bool>, std::sync::Condvar),
    }
    let gate = Arc::new(Gate {
        started: (std::sync::Mutex::new(false), std::sync::Condvar::new()),
        release: (std::sync::Mutex::new(false), std::sync::Condvar::new()),
    });
    let gate_reader = Arc::clone(&gate);
    let synthetic = Synthetic::standard([4, 4, 3], [1.0, 1.0, 1.0]);
    let base = synthetic.reader();
    let failed_first = Arc::new(AtomicUsize::new(0));
    let failed = Arc::clone(&failed_first);
    let reader: FrameReader = Arc::new(move |frame, cancel| {
        {
            let mut started = gate_reader.started.0.lock().unwrap();
            *started = true;
            gate_reader.started.1.notify_all();
        }
        let mut release = gate_reader.release.0.lock().unwrap();
        while !*release && !cancel.is_cancelled() {
            release = gate_reader.release.1.wait(release).unwrap();
        }
        drop(release);
        if cancel.is_cancelled() {
            return Err(LoadError::Io);
        }
        if failed.fetch_add(1, Ordering::SeqCst) == 0 {
            return Err(LoadError::Corrupt);
        }
        base(frame, cancel)
    });
    let loader = MprLoader::spawn_with_reader("kddv-test-n10a-cancel", || {}, reader).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 1, loader);
    press_tab(&mut app, &ctx, 10);
    let pending_id = app.mpr_pending.unwrap().request_id;
    for _ in 0..200 {
        if *gate.started.0.lock().unwrap() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    press_tab(&mut app, &ctx, 11);
    press_tab(&mut app, &ctx, 12);
    assert_eq!(app.mpr_pending.unwrap().request_id, pending_id);
    // Esc cancels preparation, no result is published after releasing A.
    let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];
    let early = app.process_early_input(&esc, ms(13), &ctx);
    assert!(early.blocking);
    assert!(!early.close_window);
    assert!(app.mpr_pending.is_none());
    *gate.release.0.lock().unwrap() = true;
    gate.release.1.notify_all();
    std::thread::sleep(Duration::from_millis(30));
    app.poll_mpr(&ctx, ms(200));
    assert!(app.mpr.is_none());
    assert!(matches!(app.state, ViewState::Directory(_)));

    // Retry after a preparation error works without restarting: first attempt
    // publishes an error notice, second builds the volume.
    press_tab(&mut app, &ctx, 14);
    assert!(!wait_for_mpr(&mut app, &ctx));
    assert!(app.mpr.is_none());
    assert!(app
        .mpr_notice
        .as_deref()
        .is_some_and(|text| text.contains("MPR недоступна")));
    press_tab(&mut app, &ctx, 15);
    assert!(wait_for_mpr(&mut app, &ctx));
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
}

#[test]
fn n10b_enter_expands_active_mpr_panel_and_returns_triptych() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([8, 6, 5]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n10b-enter-expand", || {}, synthetic.reader())
            .unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 2, loader);
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(0), &ctx);
    assert!(wait_for_mpr(&mut app, &ctx));
    let mpr = app.mpr.as_ref().unwrap();
    assert!(mpr.layout.is_triptych());
    let active = mpr.view.active_projection();
    let point = mpr.view.point_patient();
    let camera = app.camera();

    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(1),
        &ctx,
    );
    app.process_early_input(&[release_key(egui::Key::Enter)], ms(2), &ctx);
    let mpr = app.mpr.as_ref().unwrap();
    assert!(!mpr.layout.is_triptych());
    assert_eq!(mpr.view.active_projection(), active);
    assert_eq!(mpr.view.point_patient(), point);
    assert_eq!(app.camera(), camera);

    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(3),
        &ctx,
    );
    app.process_early_input(&[release_key(egui::Key::Enter)], ms(4), &ctx);
    let mpr = app.mpr.as_ref().unwrap();
    assert!(mpr.layout.is_triptych());
    assert_eq!(mpr.view.active_projection(), active);
    assert_eq!(mpr.view.point_patient(), point);
    assert_eq!(app.camera(), camera);
}

#[test]
fn n10b_m_direct_triptych_equal_panels_hl_tab_click_and_cameras() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([8, 6, 4]);
    let reads = Arc::new(AtomicUsize::new(0));
    let rr = Arc::clone(&reads);
    let base = synthetic.reader();
    let reader: FrameReader = Arc::new(move |frame, cancel| {
        rr.fetch_add(1, Ordering::SeqCst);
        base(frame, cancel)
    });
    let loader = MprLoader::spawn_with_reader("kddv-test-n10b-m", || {}, reader).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 1, loader);
    assert!(app.zoom_camera(1, 3));
    assert!(app.pan_camera(1, -1, 1));
    let geometry = app.view_geometry.unwrap();
    let center = app
        .visible_image_center_pixel([0.8, 0.6], geometry)
        .expect("visible center");
    let expected_voxel = [
        center[0].round().clamp(0.0, 7.0) as usize,
        center[1].round().clamp(0.0, 5.0) as usize,
        1usize,
    ];
    // M from ordinary 2D opens the triptych directly, active axial.
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(0), &ctx);
    let pending = app.mpr_pending.expect("mpr pending");
    assert_eq!(pending.initial_projection, MprProjection::Axial);
    assert_eq!(
        pending.initial_layout,
        kddv_native::mpr_view::MprLayout::Triptych
    );
    assert!(wait_for_mpr(&mut app, &ctx));
    assert_eq!(reads.load(Ordering::SeqCst), 4);
    {
        let mpr = app.mpr.as_ref().unwrap();
        assert_eq!(mpr.layout, kddv_native::mpr_view::MprLayout::Triptych);
        assert_eq!(mpr.view.active_projection(), MprProjection::Axial);
        assert_eq!(mpr.view.nearest_voxel(), expected_voxel);
        let axial = mpr.pane_for(MprProjection::Axial).unwrap();
        let sagittal = mpr.pane_for(MprProjection::Sagittal).unwrap();
        let coronal = mpr.pane_for(MprProjection::Coronal).unwrap();
        assert_eq!((axial.geometry.columns, axial.geometry.rows), (8, 6));
        assert_eq!((sagittal.geometry.columns, sagittal.geometry.rows), (6, 4));
        assert_eq!((coronal.geometry.columns, coronal.geometry.rows), (8, 4));
        assert_eq!(axial.frame.image().pixel_spacing(), [0.8, 0.6]);
        assert_eq!(sagittal.frame.image().pixel_spacing(), [1.25, 0.8]);
        assert_eq!(coronal.frame.image().pixel_spacing(), [1.25, 0.6]);
        // Aspect follows physical spacing in every panel.
        assert!((sagittal.frame.image().display_width() - 6.0 * 0.8).abs() < 1e-9);
        assert!((sagittal.frame.image().display_height() - 4.0 * 1.25).abs() < 1e-9);
        assert!((coronal.frame.image().display_width() - 8.0 * 0.6).abs() < 1e-9);
        assert!((coronal.frame.image().display_height() - 4.0 * 1.25).abs() < 1e-9);
    }
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some(format!("Аксиал 2/4 · Исх. срез 2/4 · Im 2").as_str())
    );
    // Shared header source string and equal vertical columns in a normal and a
    // small window.
    let common = app.mpr_common_info_prefix().unwrap();
    assert_eq!(common, "MPR · Исх. срез 2/4 · Im 2");
    let (geometries, active_geometry, showed) =
        render_triptych(&ctx, &mut app, egui::vec2(900.0, 720.0));
    assert!(showed);
    let areas: Vec<_> = geometries
        .iter()
        .map(|geometry| geometry.expect("panel geometry").area)
        .collect();
    assert!((areas[0].width() - 300.0).abs() < 0.01);
    assert!((areas[1].width() - 300.0).abs() < 0.01);
    assert!((areas[2].width() - 300.0).abs() < 0.01);
    for area in &areas {
        assert!((area.height() - 720.0).abs() < 0.01);
    }
    assert_eq!(areas[0].min.x, 0.0);
    assert_eq!(areas[2].max.x, 900.0);
    assert_eq!(active_geometry.unwrap().area, areas[0]);
    let small = egui::Context::default();
    let (small_geometries, _, _) = render_triptych(&small, &mut app, egui::vec2(320.0, 220.0));
    let small_areas: Vec<_> = small_geometries
        .iter()
        .map(|geometry| geometry.expect("small panel").area)
        .collect();
    let width_sum: f32 = small_areas.iter().map(|area| area.width()).sum();
    assert!((width_sum - 320.0).abs() < 0.01);
    for area in &small_areas {
        assert!(area.width() > 100.0 && area.width() < 110.0);
        assert!(area.height() > 200.0);
    }
    // Re-render at the normal geometry for click tests.
    let (geometries, _, _) = render_triptych(&ctx, &mut app, egui::vec2(900.0, 720.0));
    let coronal_area = geometries[2].unwrap().area;
    let axial_area = geometries[0].unwrap().area;
    // Hover alone does not move keyboard focus.
    app.process_pointer_events(&[pointer_moved(coronal_area.center())], ms(1));
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    // Click activates a panel and gives it its own geometry/camera.
    app.process_pointer_events(
        &[
            pointer_button(coronal_area.center(), egui::PointerButton::Primary, true),
            pointer_button(coronal_area.center(), egui::PointerButton::Primary, false),
        ],
        ms(2),
    );
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Coronal
    );
    assert_eq!(app.view_geometry.unwrap().area, coronal_area);

    // H/L choose neighbouring panels without wrapping and preserve per-panel
    // cameras and the common point.
    let point = app.mpr.as_ref().unwrap().view.point_patient();
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(3), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    assert!(app.zoom_camera(1, 5));
    let sagittal_camera = app.camera();
    app.process_early_input(&[release_key(egui::Key::H)], ms(4), &ctx);
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(5), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    let axial_camera = app.camera();
    assert_ne!(axial_camera, sagittal_camera);
    app.process_early_input(&[release_key(egui::Key::H)], ms(6), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(7), &ctx);
    assert_eq!(app.camera(), sagittal_camera);
    app.process_early_input(&[release_key(egui::Key::L)], ms(8), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(9), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Coronal
    );
    app.process_early_input(&[release_key(egui::Key::L)], ms(10), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(11), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Coronal
    );
    app.process_early_input(&[release_key(egui::Key::L)], ms(12), &ctx);
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(13), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(14), &ctx);
    assert_eq!(app.camera(), sagittal_camera);
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);

    // Tab cycles the active panel in column order without changing layout,
    // point, source frame or volume reads.
    let active_before = app.mpr.as_ref().unwrap().view.active_projection();
    assert_eq!(active_before, MprProjection::Sagittal);
    press_tab(&mut app, &ctx, 15);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Coronal
    );
    press_tab(&mut app, &ctx, 16);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    press_tab(&mut app, &ctx, 17);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    assert_eq!(
        app.mpr.as_ref().unwrap().layout,
        kddv_native::mpr_view::MprLayout::Triptych
    );
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
    assert_eq!(reads.load(Ordering::SeqCst), 4);
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some(
            format!(
                "Сагиттал {}/8 · Исх. срез 2/4 · Im 2",
                expected_voxel[0] + 1
            )
            .as_str()
        )
    );

    // Repeated M collapses to the active projection without resetting point
    // or camera, then expands back to three panels.
    let camera_before = app.camera();
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(18), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().layout,
        kddv_native::mpr_view::MprLayout::Single
    );
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    assert_eq!(app.camera(), camera_before);
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(19), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().layout,
        kddv_native::mpr_view::MprLayout::Triptych
    );
    assert_eq!(app.camera(), camera_before);
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
    assert_eq!(reads.load(Ordering::SeqCst), 4);
    // Click on axial panel after layout toggles still uses correct geometry.
    let (geometries, _, _) = render_triptych(&ctx, &mut app, egui::vec2(900.0, 720.0));
    assert_eq!(geometries[0].unwrap().area, axial_area);

    // Measurement keys keep priority in tool mode; Ctrl/Z do not select
    // panels; modal windows block layout keys entirely.
    app.process_pointer_events(
        &[
            pointer_button(axial_area.center(), egui::PointerButton::Primary, true),
            pointer_button(axial_area.center(), egui::PointerButton::Primary, false),
        ],
        ms(20),
    );
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    app.process_early_input(&[press(egui::Key::D, Some(egui::Key::D))], ms(21), &ctx);
    let cross_before = active_cross(&app);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(22), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(23), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    assert!(active_cross(&app).center[0] > cross_before.center[0]);
    let camera_before_ctrl = app.camera();
    let ctrl_l = key_event(
        egui::Key::L,
        Some(egui::Key::L),
        true,
        egui::Modifiers::CTRL,
    );
    app.process_early_input(&[ctrl_l], ms(24), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(25), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    assert_ne!(app.camera(), camera_before_ctrl);
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(26),
        &ctx,
    );
    assert!(app.active_tool.is_none());
    let active_snapshot = app.mpr.as_ref().unwrap().view.active_projection();
    let layout_snapshot = app.mpr.as_ref().unwrap().layout;
    app.process_early_input(&[press(egui::Key::F12, Some(egui::Key::F12))], ms(27), &ctx);
    assert!(app.settings_modal.is_some());
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(28), &ctx);
    app.process_early_input(&[press(egui::Key::Tab, Some(egui::Key::Tab))], ms(29), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        active_snapshot
    );
    assert_eq!(app.mpr.as_ref().unwrap().layout, layout_snapshot);
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(30),
        &ctx,
    );
    assert!(app.settings_modal.is_none());
}

#[test]
fn n10b_m_from_single_projection_preserves_active_camera_point_and_f5_resets() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([6, 5, 4], [0.5, 0.7, 1.25]);
    let reads = Arc::new(AtomicUsize::new(0));
    let rr = Arc::clone(&reads);
    let base = synthetic.reader();
    let reader: FrameReader = Arc::new(move |frame, cancel| {
        rr.fetch_add(1, Ordering::SeqCst);
        base(frame, cancel)
    });
    let loader = MprLoader::spawn_with_reader("kddv-test-n10b-single", || {}, reader).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 2, loader);
    enter_mpr(&mut app, &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    let point = app.mpr.as_ref().unwrap().view.point_patient();
    assert!(app.zoom_camera(1, 4));
    assert!(app.pan_camera(1, 1, 2));
    let camera = app.camera();
    // M from a single projection opens the triptych with the same active
    // projection, point and camera; another M collapses back.
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(1), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().layout,
        kddv_native::mpr_view::MprLayout::Triptych
    );
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    assert_eq!(app.camera(), camera);
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
    assert!(app
        .mpr
        .as_ref()
        .unwrap()
        .pane_for(MprProjection::Axial)
        .is_some());
    assert!(app
        .mpr
        .as_ref()
        .unwrap()
        .pane_for(MprProjection::Coronal)
        .is_some());
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(2), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().layout,
        kddv_native::mpr_view::MprLayout::Single
    );
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    assert_eq!(app.camera(), camera);
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
    assert_eq!(reads.load(Ordering::SeqCst), 4);
    // F5 discards MPR state and returns to the picker.
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(3), &ctx);
    app.process_early_input(&[press(egui::Key::F5, Some(egui::Key::F5))], ms(4), &ctx);
    assert!(app.mpr.is_none());
    assert!(app.mpr_pending.is_none());
    assert!(matches!(app.state, ViewState::Picker));
}

#[test]
fn n11d_space_fits_single_mpr_camera_and_preserves_point_info_and_other_cameras() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([6, 5, 4], [0.5, 0.7, 1.25]);
    let mut app = mpr_app(&ctx, "kddv-test-n11d-single", &synthetic, 2, false);
    {
        let pane = app.mpr.as_ref().unwrap().active_pane().expect("pane");
        let width = pane.frame.image().display_width();
        let height = pane.frame.image().display_height();
        let area = app.view_geometry.unwrap().area;
        app.view_geometry = Some(ViewGeometry {
            area,
            image_width: width,
            image_height: height,
        });
    }
    let pane_image = app.current_image_ref().unwrap().clone();
    let fit = Camera::fit(pane_image.display_width(), pane_image.display_height());
    let point = app.mpr.as_ref().unwrap().view.point_patient();
    let voxel = app.mpr.as_ref().unwrap().view.nearest_voxel();
    let info = app.current_info_prefix().unwrap();
    let slot = app.window_slot();
    let session_slice = match &app.state {
        ViewState::Directory(directory) => directory.session().shown().unwrap().position.slice,
        _ => panic!("directory"),
    };
    let cameras_before = app.mpr.as_ref().unwrap().cameras;
    assert!(app.zoom_camera(1, 4));
    assert!(app.pan_camera(1, 1, 2));
    assert_ne!(app.camera(), fit);

    let space = [press(egui::Key::Space, Some(egui::Key::Space))];
    app.process_early_input(&space, ms(10), &ctx);
    assert_eq!(app.camera(), fit);
    {
        let mpr = app.mpr.as_ref().unwrap();
        let active = mpr.active_projection();
        assert_eq!(mpr.cameras[active.index()], fit);
        for projection in MprProjection::ALL {
            if projection != active {
                assert_eq!(
                    mpr.cameras[projection.index()],
                    cameras_before[projection.index()],
                    "{projection:?}"
                );
            }
        }
    }
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
    assert_eq!(app.mpr.as_ref().unwrap().view.nearest_voxel(), voxel);
    assert_eq!(app.current_info_prefix().unwrap(), info);
    assert_eq!(app.window_slot(), slot);
    if let ViewState::Directory(directory) = &app.state {
        assert_eq!(
            directory.session().shown().unwrap().position.slice,
            session_slice
        );
    }
    assert_eq!(
        app.current_image_ref().unwrap().hu(),
        pane_image.hu(),
        "Space must not reread or rebuild the shown plane"
    );

    // The fitted active camera survives projection cycling in a single pane.
    press_tab(&mut app, &ctx, 11);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Coronal
    );
    press_tab(&mut app, &ctx, 12);
    press_tab(&mut app, &ctx, 13);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    assert_eq!(app.camera(), fit);
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
    assert_eq!(app.current_info_prefix().unwrap(), info);
}

#[test]
fn n11d_space_fits_only_active_triptych_camera_and_keeps_it_after_focus_change() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([6, 5, 4], [0.5, 0.7, 1.25]);
    let mut app = mpr_app(&ctx, "kddv-test-n11d-triptych", &synthetic, 2, true);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    let panel_image_wh = |app: &KddvApp, projection: MprProjection| {
        let mpr = app.mpr.as_ref().unwrap();
        let pane = mpr.pane_for(projection).expect("pane");
        (
            pane.frame.image().display_width(),
            pane.frame.image().display_height(),
        )
    };
    let (sag_w, sag_h) = panel_image_wh(&app, MprProjection::Sagittal);
    let (axial_w, axial_h) = panel_image_wh(&app, MprProjection::Axial);
    let (cor_w, cor_h) = panel_image_wh(&app, MprProjection::Coronal);
    let sag_fit = Camera::fit(sag_w, sag_h);
    let axial_fit = Camera::fit(axial_w, axial_h);
    let cor_fit = Camera::fit(cor_w, cor_h);

    // Move the sagittal camera, then focus the axial panel and move it too.
    assert!(app.zoom_camera(1, 4));
    assert!(app.pan_camera(1, -1, 2));
    let sag_moved = app.camera();
    assert_ne!(sag_moved, sag_fit);
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(1), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(2), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    assert_eq!(app.camera(), axial_fit);
    assert!(app.zoom_camera(1, 3));
    assert!(app.pan_camera(0, 1, 2));
    assert_ne!(app.camera(), axial_fit);
    let cor_camera = app.mpr.as_ref().unwrap().cameras[MprProjection::Coronal.index()];
    assert_eq!(cor_camera, cor_fit);

    let point = app.mpr.as_ref().unwrap().view.point_patient();
    let voxel = app.mpr.as_ref().unwrap().view.nearest_voxel();
    let info = app.current_info_prefix().unwrap();
    let space = [press(egui::Key::Space, Some(egui::Key::Space))];
    app.process_early_input(&space, ms(10), &ctx);
    assert_eq!(app.camera(), axial_fit);
    {
        let mpr = app.mpr.as_ref().unwrap();
        assert_eq!(mpr.cameras[MprProjection::Axial.index()], axial_fit);
        assert_eq!(mpr.cameras[MprProjection::Sagittal.index()], sag_moved);
        assert_eq!(mpr.cameras[MprProjection::Coronal.index()], cor_fit);
    }
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
    assert_eq!(app.mpr.as_ref().unwrap().view.nearest_voxel(), voxel);
    assert_eq!(app.current_info_prefix().unwrap(), info);
    assert_eq!(
        app.mpr.as_ref().unwrap().layout,
        kddv_native::mpr_view::MprLayout::Triptych
    );

    // Switching focus restores each panel's own camera, including the fit.
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(11), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(12), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    assert_eq!(app.camera(), sag_moved);
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(13), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(14), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    assert_eq!(
        app.camera(),
        axial_fit,
        "fitted active camera must survive panel focus change"
    );

    // Repeating Space on an already fitted panel changes nothing and leaves
    // no old camera gesture scheduled.
    app.process_early_input(&space, ms(15), &ctx);
    assert_eq!(app.camera(), axial_fit);
    {
        let mpr = app.mpr.as_ref().unwrap();
        assert_eq!(mpr.cameras[MprProjection::Axial.index()], axial_fit);
        assert_eq!(mpr.cameras[MprProjection::Sagittal.index()], sag_moved);
        assert_eq!(mpr.cameras[MprProjection::Coronal.index()], cor_fit);
    }
    assert!(!app.gestures.is_active());
    assert!(app.auto_scroll_step(ms(200)).is_none());
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
    assert_eq!(app.current_info_prefix().unwrap(), info);
}

#[test]
fn n17g_single_navigation_move_and_boundary_hold_are_preserved() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([6, 5, 5]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n17g4-single", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 2, loader);
    enter_mpr(&mut app, &ctx);
    press_tab(&mut app, &ctx, 1);
    press_tab(&mut app, &ctx, 2);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    let start = app.mpr.as_ref().unwrap().view.nearest_voxel();
    let camera_before = app.camera();
    app.process_early_input(
        &[key_event(
            egui::Key::L,
            Some(egui::Key::L),
            true,
            egui::Modifiers::SHIFT,
        )],
        ms(3),
        &ctx,
    );
    app.process_early_input(&[release_key(egui::Key::L)], ms(4), &ctx);
    let moved = app.mpr.as_ref().unwrap().view.nearest_voxel();
    assert_eq!(moved, [start[0] + 1, start[1], start[2]]);
    assert_eq!(app.camera(), camera_before);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );

    // Wheel to the last plane, then a refused step clears the hold instead of
    // leaving an auto-scroll timer alive.
    for step in 0..10 {
        app.process_early_input(&[wheel(1.0, egui::Modifiers::NONE)], ms(10 + step), &ctx);
    }
    assert_eq!(app.mpr.as_ref().unwrap().view.nearest_voxel()[2], 4);
    app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(30), &ctx);
    assert!(!app.gestures.is_active());
    app.process_early_input(&[release_key(egui::Key::K)], ms(31), &ctx);
    assert_eq!(app.mpr.as_ref().unwrap().view.nearest_voxel()[2], 4);
}
