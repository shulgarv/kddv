use super::*;

#[test]
fn n10c_c_toggles_only_crosshair_visibility_and_never_starts_from_2d() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([6, 6, 4]);
    let reads = Arc::new(AtomicUsize::new(0));
    let rr = Arc::clone(&reads);
    let base = synthetic.reader();
    let reader: FrameReader = Arc::new(move |frame, cancel| {
        rr.fetch_add(1, Ordering::SeqCst);
        base(frame, cancel)
    });
    let loader = MprLoader::spawn_with_reader("kddv-test-n10c-c", || {}, reader).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 1, loader);
    // C in ordinary 2D never starts preparation and does not change 2D.
    app.process_early_input(&[press(egui::Key::C, Some(egui::Key::C))], ms(0), &ctx);
    assert!(app.mpr.is_none());
    assert!(app.mpr_pending.is_none());
    assert!(app.mpr_notice.is_none());
    assert_eq!(reads.load(Ordering::SeqCst), 0);
    assert!(matches!(app.state, ViewState::Directory(_)));

    enter_mpr(&mut app, &ctx);
    let mpr = app.mpr.as_ref().unwrap();
    assert!(!mpr.crosshair_visible);
    let point = mpr.view.point_patient();
    let voxel = mpr.view.nearest_voxel();
    let active = mpr.view.active_projection();
    let info = app.current_info_prefix().unwrap();
    let camera = app.camera();
    let frame_key = app.current_frame_key().unwrap();
    let session_slice = match &app.state {
        ViewState::Directory(directory) => directory.session().shown().unwrap().position.slice,
        _ => panic!("directory"),
    };
    let image_signature = app.current_image_ref().map(|image| {
        (
            image.columns(),
            image.rows(),
            image.pixel_spacing(),
            image.hu()[0],
            image.hu()[image.hu().len() / 2],
        )
    });
    // C toggles visibility only; point, cameras, Im/session and HU stay put.
    app.process_early_input(&[press(egui::Key::C, Some(egui::Key::C))], ms(1), &ctx);
    assert!(app.mpr.as_ref().unwrap().crosshair_visible);
    app.process_early_input(&[press(egui::Key::C, Some(egui::Key::C))], ms(2), &ctx);
    assert!(!app.mpr.as_ref().unwrap().crosshair_visible);
    // Holding C (repeat events) does not toggle repeatedly.
    app.process_early_input(&[press(egui::Key::C, Some(egui::Key::C))], ms(3), &ctx);
    app.process_early_input(
        &[repeat_key_event(egui::Key::C, Some(egui::Key::C))],
        ms(4),
        &ctx,
    );
    assert!(app.mpr.as_ref().unwrap().crosshair_visible);
    let mpr = app.mpr.as_ref().unwrap();
    assert_eq!(mpr.view.point_patient(), point);
    assert_eq!(mpr.view.nearest_voxel(), voxel);
    assert_eq!(mpr.view.active_projection(), active);
    assert_eq!(app.camera(), camera);
    assert_eq!(app.current_info_prefix().unwrap(), info);
    assert_eq!(app.current_frame_key(), Some(frame_key));
    assert_eq!(
        app.current_image_ref().map(|image| (
            image.columns(),
            image.rows(),
            image.pixel_spacing(),
            image.hu()[0],
            image.hu()[image.hu().len() / 2]
        )),
        image_signature
    );
    if let ViewState::Directory(directory) = &app.state {
        assert_eq!(
            directory.session().shown().unwrap().position.slice,
            session_slice
        );
    }
    assert_eq!(reads.load(Ordering::SeqCst), 4);

    // Visibility persists across Tab and M inside the same prepared series.
    press_tab(&mut app, &ctx, 5);
    assert!(app.mpr.as_ref().unwrap().crosshair_visible);
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(6), &ctx);
    assert!(app.mpr.as_ref().unwrap().layout.is_triptych());
    assert!(app.mpr.as_ref().unwrap().crosshair_visible);
    press_tab(&mut app, &ctx, 7);
    assert!(app.mpr.as_ref().unwrap().crosshair_visible);
    app.process_early_input(&[press(egui::Key::C, Some(egui::Key::C))], ms(8), &ctx);
    assert!(!app.mpr.as_ref().unwrap().crosshair_visible);
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(9), &ctx);
    assert!(!app.mpr.as_ref().unwrap().crosshair_visible);
    assert!(!app.mpr.as_ref().unwrap().layout.is_triptych());
    assert_eq!(reads.load(Ordering::SeqCst), 4);

    // Synthetic view has no volume; C does nothing there either.
    let mut synthetic_app = directory_app_with_series(&[1]);
    synthetic_app.state = ViewState::Synthetic(LoadedView {
        frame: FrameState::new(),
        texture: ctx.load_texture(
            "n10c-synthetic",
            gray_image(&FrameState::new()),
            egui::TextureOptions::LINEAR,
        ),
    });
    synthetic_app.process_early_input(&[press(egui::Key::C, Some(egui::Key::C))], ms(10), &ctx);
    assert!(synthetic_app.mpr.is_none());
    assert!(synthetic_app.mpr_pending.is_none());
}

#[test]
fn n10c_crosshair_segments_clip_gap_edge_and_outside_center() {
    let clip = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 80.0));
    let segments = crosshair_segments(clip, egui::pos2(50.0, 40.0), 6.0).expect("segments");
    assert_eq!(segments.len(), 4);
    let has_segment = |a: egui::Pos2, b: egui::Pos2| {
        segments.iter().any(|segment| {
            (segment[0].distance(a) < 1e-4 && segment[1].distance(b) < 1e-4)
                || (segment[0].distance(b) < 1e-4 && segment[1].distance(a) < 1e-4)
        })
    };
    assert!(has_segment(egui::pos2(50.0, 0.0), egui::pos2(50.0, 34.0)));
    assert!(has_segment(egui::pos2(50.0, 46.0), egui::pos2(50.0, 80.0)));
    assert!(has_segment(egui::pos2(0.0, 40.0), egui::pos2(44.0, 40.0)));
    assert!(has_segment(egui::pos2(56.0, 40.0), egui::pos2(100.0, 40.0)));
    for segment in &segments {
        for point in segment {
            assert!(clip.contains(*point), "{point:?}");
        }
    }
    // A point outside the visible image/panel must not produce a fake center
    // clamped to the edge.
    assert!(crosshair_segments(clip, egui::pos2(-5.0, 40.0), 6.0).is_none());
    assert!(crosshair_segments(clip, egui::pos2(150.0, 40.0), 6.0).is_none());
    assert!(crosshair_segments(clip, egui::pos2(50.0, -1.0), 6.0).is_none());
    assert!(crosshair_segments(clip, egui::pos2(f32::NAN, 40.0), 6.0).is_none());
    // Near the corner the missing arms are omitted, nothing leaves the clip.
    let corner = crosshair_segments(clip, egui::pos2(5.0, 4.0), 6.0).expect("corner");
    assert!(corner.len() >= 2);
    for segment in &corner {
        for point in segment {
            assert!(clip.contains(*point), "{point:?}");
        }
    }
    assert!(!corner.iter().any(|[a, b]| a.y < 4.0 || b.y < 4.0));
}

#[test]
fn n10c_in_plane_shift_moves_point_with_hold_priority_and_clamps() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([6, 6, 4]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n10c-move", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 1, loader);
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(0), &ctx);
    assert!(wait_for_mpr(&mut app, &ctx));
    let start = app.mpr.as_ref().unwrap().view.nearest_voxel();
    let camera_before = app.camera();
    let shift = |key: egui::Key| key_event(key, Some(key), true, egui::Modifiers::SHIFT);
    // Axial active: right/left x, down/up y, z and source frame unchanged.
    app.process_early_input(&[shift(egui::Key::L)], ms(1), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(2), &ctx);
    let moved = app.mpr.as_ref().unwrap().view.nearest_voxel();
    assert_eq!(moved, [start[0] + 1, start[1], start[2]]);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    assert_eq!(app.camera(), camera_before);
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Аксиал 2/4 · Исх. срез 2/4 · Im 2")
    );
    app.process_early_input(&[shift(egui::Key::H)], ms(3), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(4), &ctx);
    assert_eq!(app.mpr.as_ref().unwrap().view.nearest_voxel(), start);
    app.process_early_input(&[shift(egui::Key::J)], ms(5), &ctx);
    app.process_early_input(&[release_key(egui::Key::J)], ms(6), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.nearest_voxel(),
        [start[0], start[1] + 1, start[2]]
    );
    app.process_early_input(&[shift(egui::Key::K)], ms(7), &ctx);
    app.process_early_input(&[release_key(egui::Key::K)], ms(8), &ctx);
    assert_eq!(app.mpr.as_ref().unwrap().view.nearest_voxel(), start);

    // Hold with A repeats the in-plane move without moving the slice.
    app.process_early_input(
        &[press(egui::Key::A, Some(egui::Key::A)), shift(egui::Key::L)],
        ms(10),
        &ctx,
    );
    assert_eq!(
        app.mpr.as_ref().unwrap().view.nearest_voxel(),
        [start[0] + 1, start[1], start[2]]
    );
    assert!(app.gestures.accelerated());
    let due = app.auto_scroll_step(ms(11)).expect("move repeat scheduled");
    app.auto_scroll_step(ms(11) + due);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.nearest_voxel(),
        [start[0] + 2, start[1], start[2]]
    );
    app.process_early_input(
        &[release_key(egui::Key::L), release_key(egui::Key::A)],
        ms(12),
        &ctx,
    );
    // Back to start with two H steps.
    app.process_early_input(&[shift(egui::Key::H)], ms(13), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(14), &ctx);
    app.process_early_input(&[shift(egui::Key::H)], ms(15), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(16), &ctx);
    assert_eq!(app.mpr.as_ref().unwrap().view.nearest_voxel(), start);

    // Sagittal active: right moves y, down moves z (source slice changes).
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(16), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(17), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    app.process_early_input(&[shift(egui::Key::L)], ms(18), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(19), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.nearest_voxel(),
        [start[0], start[1] + 1, start[2]]
    );
    app.process_early_input(&[shift(egui::Key::J)], ms(20), &ctx);
    app.process_early_input(&[release_key(egui::Key::J)], ms(21), &ctx);
    let sag_down = app.mpr.as_ref().unwrap().view.nearest_voxel();
    assert_eq!(sag_down, [start[0], start[1] + 1, start[2] - 1]);
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some(format!("Сагиттал {}/6 · Исх. срез 1/4 · Im 1", start[0] + 1).as_str())
    );
    if let ViewState::Directory(directory) = &app.state {
        assert_eq!(directory.session().shown().unwrap().position.slice, 0);
    }
    // Returning to axial shows exactly that source slice and Im.
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(21), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(21), &ctx);
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(21), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(21), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    assert_eq!(app.mpr.as_ref().unwrap().view.nearest_voxel()[2], 0);
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Аксиал 1/4 · Исх. срез 1/4 · Im 1")
    );
    // Back to Coronal for the remaining steps.
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(21), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(21), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(21), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(21), &ctx);
    // Coronal active: right moves x, down moves z.
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(22), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(23), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Coronal
    );
    app.process_early_input(&[shift(egui::Key::L)], ms(24), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(25), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.nearest_voxel(),
        [start[0] + 1, start[1] + 1, start[2] - 1]
    );
    // Boundaries clamp without wrapping; repeated hold stops at the edge.
    for step in 0..30 {
        let at = ms(30 + step * 2);
        app.process_early_input(&[shift(egui::Key::K)], at, &ctx);
        app.process_early_input(&[release_key(egui::Key::K)], ms(31 + step * 2), &ctx);
    }
    assert_eq!(app.mpr.as_ref().unwrap().view.nearest_voxel()[2], 3);

    // Tool mode and modal windows keep priority over in-plane movement.
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(100), &ctx);
    let point_before_tool = app.mpr.as_ref().unwrap().view.nearest_voxel();
    let ellipse_before = active_ellipse(&app);
    app.process_early_input(&[shift(egui::Key::J)], ms(101), &ctx);
    app.process_early_input(&[release_key(egui::Key::J)], ms(102), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.nearest_voxel(),
        point_before_tool
    );
    assert!(active_ellipse(&app).radii_mm[1] > ellipse_before.radii_mm[1]);
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(103),
        &ctx,
    );
    // D ruler rotates with R+H/L, point stays.
    app.process_early_input(&[press(egui::Key::D, Some(egui::Key::D))], ms(104), &ctx);
    let cross_before = active_cross(&app);
    app.process_early_input(
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::H, Some(egui::Key::H)),
        ],
        ms(105),
        &ctx,
    );
    app.process_early_input(
        &[release_key(egui::Key::H), release_key(egui::Key::R)],
        ms(106),
        &ctx,
    );
    assert_eq!(
        app.mpr.as_ref().unwrap().view.nearest_voxel(),
        point_before_tool
    );
    assert!(active_cross(&app).angle_deg != cross_before.angle_deg);
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(107),
        &ctx,
    );
    let point_before_modal = app.mpr.as_ref().unwrap().view.nearest_voxel();
    app.process_early_input(
        &[press(egui::Key::F12, Some(egui::Key::F12))],
        ms(108),
        &ctx,
    );
    app.process_early_input(&[shift(egui::Key::L)], ms(109), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.nearest_voxel(),
        point_before_modal
    );
}

#[derive(Debug, PartialEq)]
struct CrosshairScenario {
    point: [f64; 3],
    voxel: [usize; 3],
    active: MprProjection,
    layout: kddv_native::mpr_view::MprLayout,
    camera: Camera,
    cameras: [Camera; 3],
    info: String,
    frame_key: FrameKey,
    session_slice: usize,
    image_meta: (FrameKey, [f64; 2], usize, usize),
    center_hu: f64,
}

fn run_crosshair_scenario(crosshair: bool) -> CrosshairScenario {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([6, 6, 5]);
    let loader = MprLoader::spawn_with_reader(
        &format!("kddv-test-n10c-same-{crosshair}"),
        || {},
        synthetic.reader(),
    )
    .unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 2, loader);
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(0), &ctx);
    assert!(wait_for_mpr(&mut app, &ctx));
    if crosshair {
        app.process_early_input(&[press(egui::Key::C, Some(egui::Key::C))], ms(1), &ctx);
    }
    assert!(app.zoom_camera(1, 3));
    assert!(app.pan_camera(1, 1, 1));
    let shift = |key: egui::Key| key_event(key, Some(key), true, egui::Modifiers::SHIFT);
    for (time, event) in [
        (ms(2), shift(egui::Key::L)),
        (ms(3), release_key(egui::Key::L)),
        (ms(4), shift(egui::Key::J)),
        (ms(5), release_key(egui::Key::J)),
        (ms(6), press(egui::Key::Tab, Some(egui::Key::Tab))),
        (ms(7), shift(egui::Key::L)),
        (ms(8), release_key(egui::Key::L)),
        (ms(9), shift(egui::Key::K)),
        (ms(10), release_key(egui::Key::K)),
        (ms(11), press(egui::Key::Tab, Some(egui::Key::Tab))),
        (ms(12), shift(egui::Key::H)),
        (ms(13), release_key(egui::Key::H)),
        (ms(14), shift(egui::Key::J)),
        (ms(15), release_key(egui::Key::J)),
        (ms(16), press(egui::Key::M, Some(egui::Key::M))),
        (ms(17), press(egui::Key::Tab, Some(egui::Key::Tab))),
    ] {
        app.process_early_input(&[event], time, &ctx);
    }
    let mpr = app.mpr.as_ref().unwrap();
    let image = app.current_image_ref().unwrap();
    let center_index = (image.rows() / 2) * image.columns() + image.columns() / 2;
    let session_slice = match &app.state {
        ViewState::Directory(directory) => directory.session().shown().unwrap().position.slice,
        _ => panic!("directory"),
    };
    CrosshairScenario {
        point: mpr.view.point_patient(),
        voxel: mpr.view.nearest_voxel(),
        active: mpr.view.active_projection(),
        layout: mpr.layout,
        camera: app.camera(),
        cameras: mpr.cameras,
        info: app.current_info_prefix().unwrap(),
        frame_key: app.current_frame_key().unwrap(),
        session_slice,
        image_meta: app.current_image_meta().unwrap(),
        center_hu: image.hu()[center_index],
    }
}

#[test]
fn n10c_same_sequence_with_visible_or_hidden_lines_gives_same_state() {
    let hidden = run_crosshair_scenario(false);
    let visible = run_crosshair_scenario(true);
    assert_eq!(visible, hidden);
    // The sequence really moved and changed the source frame/Im at least once.
    assert_ne!(hidden.voxel, [0, 0, 0]);
}

#[test]
fn n10c_crosshair_projects_with_zoom_and_stays_outside_visible_area() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([6, 6, 5]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n10c-project", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 1, loader);
    enter_mpr(&mut app, &ctx);
    let (spacing, pixel, point) = {
        let pane = app.mpr.as_ref().unwrap().active_pane().unwrap();
        let point = app.mpr.as_ref().unwrap().view.point_patient();
        (
            pane.frame.image().pixel_spacing(),
            pane.geometry.patient_to_pixel(point),
            point,
        )
    };
    let _ = point;
    let geometry = app.view_geometry.unwrap();
    let mut previous_screen: Option<[f32; 2]> = None;
    for (direction, steps) in [(1, 1), (1, 2), (-1, 3)] {
        assert!(app.zoom_camera(direction, steps));
        let physical = measure::pixel_to_physical(pixel, spacing);
        let local = app
            .camera()
            .viewport_point_of(
                physical,
                geometry.viewport_width(),
                geometry.viewport_height(),
                geometry.image_width,
                geometry.image_height,
            )
            .unwrap();
        let screen = [
            geometry.area.min.x + local[0] as f32,
            geometry.area.min.y + local[1] as f32,
        ];
        if let Some(previous) = previous_screen {
            assert!(
                (screen[0] - previous[0]).abs() > 1e-4 || (screen[1] - previous[1]).abs() > 1e-4
            );
        }
        previous_screen = Some(screen);
        let clip = egui::Rect::from_min_max(geometry.area.min, geometry.area.max);
        let segments = crosshair_segments(clip, egui::pos2(screen[0], screen[1]), 6.0);
        assert!(segments.is_some());
    }
    // Zoom in and pan the common point far outside the visible panel: no fake edge lines.
    assert!(app.zoom_camera(1, 20));
    let _ = app.pan_camera(1, 1, 60);
    let _ = app.pan_camera(1, 1, 60);
    let geometry = app.view_geometry.unwrap();
    let physical = measure::pixel_to_physical(pixel, spacing);
    let local = app
        .camera()
        .viewport_point_of(
            physical,
            geometry.viewport_width(),
            geometry.viewport_height(),
            geometry.image_width,
            geometry.image_height,
        )
        .unwrap();
    let screen_center = egui::pos2(
        geometry.area.min.x + local[0] as f32,
        geometry.area.min.y + local[1] as f32,
    );
    let clip = egui::Rect::from_min_max(geometry.area.min, geometry.area.max);
    assert!(!clip.contains(screen_center));
    assert!(crosshair_segments(clip, screen_center, 6.0).is_none());
}
#[test]
fn n10c_end_to_end_measurements_tab_m_c_move_m_source_f5() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([6, 6, 5]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n10-e2e", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 1, loader);
    // Measurement in 2D before MPR; it must stay on its 2D frame only.
    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d.clone()], ms(0), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(1), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(2), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(3),
        &ctx,
    );
    assert_eq!(
        app.measurements.get(app.current_frame_key().unwrap()).len(),
        1
    );
    let source_before = app.current_info_prefix().unwrap();
    // Tab enters sagittal single panel; three more Tabs cycle sagittal ->
    // coronal -> axial -> sagittal without changing the source frame number.
    enter_mpr(&mut app, &ctx);
    for step in 0..3 {
        press_tab(&mut app, &ctx, 4 + step);
    }
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    let after_tabs = app.current_info_prefix().unwrap();
    assert!(after_tabs.contains("Исх. срез 2/5 · Im 2"), "{after_tabs}");
    let _ = source_before;
    // Measurement tool priority in MPR: fix a ruler on the sagittal plane;
    // its key is Mpr, not the 2D Series key.
    app.process_early_input(&[shift_d], ms(10), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(11), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(12), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(13),
        &ctx,
    );
    let mpr_key = app.current_frame_key().unwrap();
    assert!(matches!(mpr_key, FrameKey::Mpr { .. }));
    assert!(app.measurements.get(mpr_key).len() == 1);
    // M opens triptych; C shows crosshair; D still opens the separate ruler
    // tool and Shift+H/J/K/L move the common point.
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(14), &ctx);
    assert!(app.mpr.as_ref().unwrap().layout.is_triptych());
    app.process_early_input(&[press(egui::Key::C, Some(egui::Key::C))], ms(15), &ctx);
    assert!(app.mpr.as_ref().unwrap().crosshair_visible);
    app.process_early_input(&[press(egui::Key::D, Some(egui::Key::D))], ms(16), &ctx);
    assert_eq!(
        app.active_tool.as_ref().map(|tool| tool.kind),
        Some(ToolKind::CrossRuler)
    );
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(17),
        &ctx,
    );
    let point_before = app.mpr.as_ref().unwrap().view.nearest_voxel();
    let shift_l = key_event(
        egui::Key::L,
        Some(egui::Key::L),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_l], ms(18), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(19), &ctx);
    assert_ne!(app.mpr.as_ref().unwrap().view.nearest_voxel(), point_before);
    assert!(app.mpr.as_ref().unwrap().crosshair_visible);
    // M collapses back to the active projection; source frame/Im follow the
    // common point; F5 returns to the picker and clears transient MPR state.
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(20), &ctx);
    assert!(!app.mpr.as_ref().unwrap().layout.is_triptych());
    let info = app.current_info_prefix().unwrap();
    assert!(info.contains("Исх. срез"), "{info}");
    assert!(info.contains("Im "), "{info}");
    app.process_early_input(&[press(egui::Key::F5, Some(egui::Key::F5))], ms(21), &ctx);
    assert!(app.mpr.is_none());
    assert!(app.mpr_pending.is_none());
    assert!(app.measurements.is_empty());
    assert!(matches!(app.state, ViewState::Picker));
}

#[test]
fn n11k_crosshair_line_segments_keep_rotated_direction_clip_and_gap() {
    let clip = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 80.0));
    let center = egui::pos2(50.0, 40.0);
    let segments = crosshair_line_segments(clip, center, egui::vec2(1.0, 1.0), 6.0)
        .expect("diagonal segments");
    assert_eq!(segments.len(), 2);
    for [a, b] in &segments {
        assert!(clip.contains(*a) && clip.contains(*b));
        let delta = *b - *a;
        assert!(delta.x.abs() > 1.0 && delta.y.abs() > 1.0);
        assert!((delta.x.abs() - delta.y.abs()).abs() < 1e-3);
        // Gap around the center keeps both segments away from it.
        assert!(a.distance(center) >= 5.99 || b.distance(center) >= 5.99);
    }
    assert!(!segments
        .iter()
        .any(|[a, b]| a.x.floor() == 50.0 && b.x.floor() == 50.0));
    // An axis-aligned direction clips to the left/right arms.
    let horizontal =
        crosshair_line_segments(clip, center, egui::vec2(1.0, 0.0), 6.0).expect("horizontal");
    assert_eq!(horizontal.len(), 2);
    assert!(horizontal.iter().any(|[a, b]| {
        (a.x - 0.0).abs() < 1e-3 && (b.x - 44.0).abs() < 1e-3 && (a.y - 40.0).abs() < 1e-3
    }));
    assert!(horizontal.iter().any(|[a, b]| {
        (a.x - 56.0).abs() < 1e-3 && (b.x - 100.0).abs() < 1e-3 && (b.y - 40.0).abs() < 1e-3
    }));
    assert!(
        crosshair_line_segments(clip, egui::pos2(-5.0, 40.0), egui::vec2(1.0, 0.0), 6.0).is_none()
    );
    assert!(crosshair_line_segments(clip, center, egui::vec2(0.0, 0.0), 6.0).is_none());
    assert!(crosshair_line_segments(clip, center, egui::vec2(f32::NAN, 1.0), 6.0).is_none());
}

#[test]
fn crosshair_pointer_hit_distinguishes_center_and_line_edges() {
    let clip = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 80.0));
    let center = egui::pos2(50.0, 40.0);
    let segments = crosshair_segments(clip, center, 6.0).expect("crosshair");
    let screen = MprCrosshairScreen { center, segments };
    assert_eq!(
        crosshair_pointer_hit(&screen, center),
        Some(MprCrosshairHit::Center)
    );
    assert_eq!(
        crosshair_pointer_hit(&screen, egui::pos2(55.0, 42.0)),
        Some(MprCrosshairHit::Center)
    );
    assert_eq!(
        crosshair_pointer_hit(&screen, egui::pos2(75.0, 43.0)),
        Some(MprCrosshairHit::Edge)
    );
    assert_eq!(
        crosshair_pointer_hit(&screen, egui::pos2(53.0, 70.0)),
        Some(MprCrosshairHit::Edge)
    );
    assert_eq!(crosshair_pointer_hit(&screen, egui::pos2(75.0, 65.0)), None);
    let rotated =
        crosshair_line_segments(clip, center, egui::vec2(1.0, 1.0), 6.0).expect("diagonal");
    let rotated_screen = MprCrosshairScreen {
        center,
        segments: rotated,
    };
    assert_eq!(
        crosshair_pointer_hit(&rotated_screen, egui::pos2(60.0, 50.0)),
        Some(MprCrosshairHit::Edge)
    );
    assert_eq!(
        crosshair_pointer_hit(&rotated_screen, egui::pos2(60.0, 40.0)),
        None
    );
    assert!((crosshair_angle_delta_degrees(170.0, -170.0) - 20.0).abs() < 1e-9);
    assert!((crosshair_angle_delta_degrees(-170.0, 170.0) + 20.0).abs() < 1e-9);
    assert!(crosshair_angle_delta_degrees(10.0, 370.0).abs() < 1e-9);
}

fn render_single_mpr_for_mouse(ctx: &egui::Context, app: &mut KddvApp) {
    app.ensure_mpr_textures(ctx);
    let overlay = app.prepare_tool_overlay();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(900.0, 720.0),
        )),
        ..Default::default()
    };
    let mut drawn = None;
    let mut output = ctx.run_ui(input, |ui| {
        let mpr = app.mpr.as_ref().expect("mpr");
        drawn = Some(draw_mpr_pane(ui, mpr, &app.camera(), false, &overlay));
    });
    output.textures_delta.clear();
    let drawn = drawn.expect("single pane drawn");
    assert!(drawn.showed);
    app.view_geometry = drawn.geometry;
}

#[test]
fn crosshair_mouse_drag_moves_center_and_rotates_by_line() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([12, 12, 10]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-crosshair-mouse", || {}, synthetic.reader())
            .unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 5, loader);
    enter_mpr(&mut app, &ctx);
    app.process_early_input(&[press(egui::Key::C, Some(egui::Key::C))], ms(1), &ctx);
    assert!(app.mpr.as_ref().unwrap().crosshair_visible);
    render_single_mpr_for_mouse(&ctx, &mut app);

    let geometry = app.view_geometry.unwrap();
    let projection = app.mpr.as_ref().unwrap().active_projection();
    let camera = app.camera();
    let (spacing, width, height) = {
        let pane = app.mpr.as_ref().unwrap().active_pane().unwrap();
        let image = pane.frame.image();
        (
            image.pixel_spacing(),
            image.display_width(),
            image.display_height(),
        )
    };
    let screen = mpr_crosshair_screen(app.mpr.as_ref().unwrap(), projection, &camera, geometry)
        .expect("screen crosshair");
    assert!(!screen.segments.is_empty());
    let scale = camera
        .scale(
            geometry.viewport_width(),
            geometry.viewport_height(),
            width,
            height,
        )
        .unwrap();
    let center = screen.center;
    let start_voxel = app.mpr.as_ref().unwrap().view.nearest_voxel();
    let end = center
        + egui::vec2(
            (2.2 * spacing[1] * scale) as f32,
            (1.2 * spacing[0] * scale) as f32,
        );
    app.process_pointer_events(
        &[pointer_button(center, egui::PointerButton::Primary, true)],
        ms(2),
    );
    assert!(matches!(
        app.pointer_gesture,
        Some(PointerGesture::MprCrosshairMove { .. })
    ));
    app.process_pointer_events(
        &[
            pointer_moved(end),
            pointer_button(end, egui::PointerButton::Primary, false),
        ],
        ms(2),
    );
    assert!(app.pointer_gesture.is_none());
    let moved_voxel = app.mpr.as_ref().unwrap().view.nearest_voxel();
    assert_eq!(
        moved_voxel,
        [start_voxel[0], start_voxel[1] + 2, start_voxel[2] - 1]
    );
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        projection
    );

    let screen_after =
        mpr_crosshair_screen(app.mpr.as_ref().unwrap(), projection, &camera, geometry)
            .expect("moved crosshair");
    let away = screen_after.center + egui::vec2(120.0, 120.0);
    assert_eq!(crosshair_pointer_hit(&screen_after, away), None);
    app.process_pointer_events(
        &[pointer_button(away, egui::PointerButton::Primary, true)],
        ms(3),
    );
    assert!(matches!(
        app.pointer_gesture,
        Some(PointerGesture::Scroll { .. })
    ));
    app.process_pointer_events(
        &[pointer_button(away, egui::PointerButton::Primary, false)],
        ms(3),
    );
    assert!(app.pointer_gesture.is_none());

    let [a, b] = screen_after.segments[0];
    let edge = egui::pos2((a.x + b.x) * 0.5, (a.y + b.y) * 0.5);
    assert_eq!(
        crosshair_pointer_hit(&screen_after, edge),
        Some(MprCrosshairHit::Edge)
    );
    let center_point = screen_after.center;
    let angle = (edge.y - center_point.y).atan2(edge.x - center_point.x);
    let radius = edge.distance(center_point);
    let rotated = angle + std::f32::consts::FRAC_PI_2;
    let edge_end = egui::pos2(
        center_point.x + radius * rotated.cos(),
        center_point.y + radius * rotated.sin(),
    );
    let point_before = app.mpr.as_ref().unwrap().view.point_patient();
    let orientation_before = app.mpr.as_ref().unwrap().view.orientation().cloned();
    let camera_before = app.camera();
    app.process_pointer_events(
        &[pointer_button(edge, egui::PointerButton::Primary, true)],
        ms(4),
    );
    assert!(matches!(
        app.pointer_gesture,
        Some(PointerGesture::MprCrosshairRotate { .. })
    ));
    app.process_pointer_events(
        &[
            pointer_moved(edge_end),
            pointer_button(edge_end, egui::PointerButton::Primary, false),
        ],
        ms(4),
    );
    assert!(app.pointer_gesture.is_none());
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point_before);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        projection
    );
    assert_eq!(app.camera(), camera_before);
    assert!(app.mpr.as_ref().unwrap().view.is_oblique());
    assert_ne!(
        app.mpr.as_ref().unwrap().view.orientation(),
        orientation_before.as_ref()
    );
}
