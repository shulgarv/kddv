use super::*;

#[test]
fn rotation_budget_counts_both_replacements_before_committing() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([8, 6, 6]);
    let mut app = mpr_app(&ctx, "kddv-test-rotation-budget", &synthetic, 2, true);
    let slot = app.window_slot();
    let values = app.current_window_values();
    let mpr = app.mpr.as_mut().unwrap();
    let before = mpr.plane_keys;
    let resident = mpr.view.volume.bytes_used()
        + mpr
            .panes
            .iter()
            .flatten()
            .map(|p| p.frame.image().bytes_used())
            .sum::<usize>();
    assert!(mpr.view.rotate_active(37.0));
    let rotated = mpr.view.clone();
    let replacements: Vec<_> = MprProjection::ALL
        .into_iter()
        .filter(|&p| p != rotated.active_projection())
        .map(|p| rotated.oblique_plane(p).unwrap().sample_bytes().unwrap())
        .collect();
    let peak = resident + replacements.iter().sum::<usize>();
    mpr.budget_bytes = peak - 1;
    let failure = mpr.sync_frames(slot, values).unwrap_err();
    assert!(failure.preserved && failure.message.contains("обновление плоскостей"));
    assert_eq!(mpr.plane_keys, before);
    assert_eq!(mpr.plane_builds, [0; 3]);
    for p in MprProjection::ALL {
        assert_eq!(
            Some(mpr.view.oblique_plane(p).unwrap().identity()),
            before[p.index()]
        );
    }
    mpr.view = rotated;
    mpr.budget_bytes = peak;
    assert!(mpr.sync_frames(slot, values).is_ok());
    assert_eq!(mpr.plane_builds.iter().sum::<u64>(), 2);
}

#[test]
fn n11k_rotation_keys_repeat_reverse_accel_modal_focus_and_reset() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([8, 6, 6]);
    let mut app = mpr_app(&ctx, "kddv-test-n11k-keys", &synthetic, 2, true);
    let active = app.mpr.as_ref().unwrap().view.active_projection();
    assert_eq!(active, MprProjection::Sagittal);
    let point = app.mpr.as_ref().unwrap().view.point_patient();
    let active_key = app
        .mpr
        .as_ref()
        .unwrap()
        .view
        .oblique_plane(active)
        .unwrap()
        .identity();
    let ids = mpr_texture_ids(&app);
    let cameras = app.mpr.as_ref().unwrap().cameras;
    let active_camera = app.camera();
    let info_before = app.current_info_prefix().unwrap();
    let source_before = source_info(&info_before);

    reset_mpr_counts(&mut app);
    app.process_early_input(
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(0),
        &ctx,
    );
    assert!(app.mpr.as_ref().unwrap().view.is_oblique());
    assert_eq!(app.mpr.as_ref().unwrap().view.active_projection(), active);
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
    assert_eq!(
        app.mpr
            .as_ref()
            .unwrap()
            .view
            .oblique_plane(active)
            .unwrap()
            .identity(),
        active_key
    );
    assert_eq!(app.mpr.as_ref().unwrap().cameras, cameras);
    assert_eq!(app.camera(), active_camera);
    assert_eq!(app.mpr.as_ref().unwrap().plane_builds, [1, 0, 1]);
    app.ensure_mpr_textures(&ctx);
    assert_eq!(mpr_texture_ids(&app)[active.index()], ids[active.index()]);
    assert_eq!(app.mpr.as_ref().unwrap().texture_loads[active.index()], 0);
    assert!(source_info(&app.current_info_prefix().unwrap()) == source_before);
    let label_axial = app
        .mpr
        .as_ref()
        .unwrap()
        .view
        .projection_label(MprProjection::Axial);
    assert!(label_axial.contains("косая 1.0°"), "{label_axial}");
    assert!(label_axial.contains("интерп."), "{label_axial}");
    assert!(!app
        .mpr
        .as_ref()
        .unwrap()
        .view
        .projection_label(active)
        .contains("косая"));

    // Pressing H while R and L are held reverses immediately and returns to
    // the base basis; plain H must not switch the active MPR panel.
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(1), &ctx);
    assert_eq!(app.mpr.as_ref().unwrap().view.active_projection(), active);
    assert!(!app.mpr.as_ref().unwrap().view.is_oblique());
    assert_eq!(app.gestures.active_key(), Some(ViewerKey::H));
    app.process_early_input(&[release_key(egui::Key::H)], ms(2), &ctx);
    assert_eq!(app.gestures.active_key(), Some(ViewerKey::L));
    app.process_early_input(&[release_key(egui::Key::L)], ms(3), &ctx);
    assert!(!app.gestures.is_active());
    app.process_early_input(&[release_key(egui::Key::R)], ms(4), &ctx);
    assert!(!app.gestures.r_held());
    assert!(app.auto_scroll_step(ms(100)).is_none());

    // Hold repeats, A acceleration in-place and releasing A rebase cleanly.
    reset_mpr_counts(&mut app);
    app.process_early_input(
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(10),
        &ctx,
    );
    assert!((tilt_deg(&app, MprProjection::Axial) - 1.0).abs() < 1e-6);
    assert_eq!(app.auto_scroll_step(ms(24)), Some(ms(1)));
    assert_eq!(app.auto_scroll_step(ms(25)), Some(ms(15)));
    assert!((tilt_deg(&app, MprProjection::Axial) - 2.0).abs() < 1e-6);
    app.process_early_input(&[press(egui::Key::A, Some(egui::Key::A))], ms(26), &ctx);
    assert!(app.gestures.accelerated());
    assert_eq!(app.auto_scroll_step(ms(33)), Some(ms(1)));
    assert_eq!(app.auto_scroll_step(ms(34)), Some(ms(8)));
    assert!((tilt_deg(&app, MprProjection::Axial) - 3.0).abs() < 1e-6);
    app.process_early_input(&[release_key(egui::Key::A)], ms(35), &ctx);
    assert!(!app.gestures.accelerated());
    assert_eq!(app.auto_scroll_step(ms(49)), Some(ms(1)));
    assert_eq!(app.auto_scroll_step(ms(50)), Some(ms(15)));
    assert!((tilt_deg(&app, MprProjection::Axial) - 4.0).abs() < 1e-6);

    // Focus loss ends the gesture; late releases cannot add another step.
    app.process_early_input(&[egui::Event::WindowFocused(false)], ms(51), &ctx);
    assert!(!app.gestures.is_active());
    assert!(!app.gestures.r_held());
    assert!(app.auto_scroll_step(ms(200)).is_none());
    let tilt_after_focus = tilt_deg(&app, MprProjection::Axial);
    app.process_early_input(
        &[release_key(egui::Key::L), release_key(egui::Key::R)],
        ms(52),
        &ctx,
    );
    assert!((tilt_deg(&app, MprProjection::Axial) - tilt_after_focus).abs() < 1e-9);

    // Modals swallow R/H/L; closing and releasing them does not rotate.
    app.process_early_input(&[press(egui::Key::F12, Some(egui::Key::F12))], ms(60), &ctx);
    assert!(app.settings_modal.is_some());
    app.process_early_input(
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(61),
        &ctx,
    );
    assert!(!app.gestures.r_held());
    assert!((tilt_deg(&app, MprProjection::Axial) - tilt_after_focus).abs() < 1e-9);
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(62),
        &ctx,
    );
    app.process_early_input(
        &[release_key(egui::Key::L), release_key(egui::Key::R)],
        ms(63),
        &ctx,
    );
    assert!((tilt_deg(&app, MprProjection::Axial) - tilt_after_focus).abs() < 1e-9);

    // Shift+R resets the orientation once and does not leave a hold behind.
    app.process_early_input(
        &[key_event(
            egui::Key::R,
            Some(egui::Key::R),
            true,
            egui::Modifiers::SHIFT,
        )],
        ms(70),
        &ctx,
    );
    assert!(!app.mpr.as_ref().unwrap().view.is_oblique());
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
    assert_eq!(app.mpr.as_ref().unwrap().view.active_projection(), active);
    assert!(tilt_deg(&app, MprProjection::Axial).abs() < 1e-9);
    assert!(!app.gestures.r_held());
    app.process_early_input(&[release_key(egui::Key::R)], ms(71), &ctx);
    assert!(app.auto_scroll_step(ms(300)).is_none());
    assert!(source_info(&app.current_info_prefix().unwrap()) == source_before);
}

#[test]
fn n11k_triptych_and_single_share_rotated_hu_lines_labels_and_local_moves() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([8, 6, 6]);
    let mut trip = mpr_app(&ctx, "kddv-test-n11k-trip", &synthetic, 2, true);
    let mut single = mpr_app(&ctx, "kddv-test-n11k-single", &synthetic, 2, false);
    let active = MprProjection::Sagittal;
    assert_eq!(trip.mpr.as_ref().unwrap().view.active_projection(), active);
    assert_eq!(
        single.mpr.as_ref().unwrap().view.active_projection(),
        active
    );
    let point = trip.mpr.as_ref().unwrap().view.point_patient();
    assert_eq!(single.mpr.as_ref().unwrap().view.point_patient(), point);
    let source_before = source_info(&trip.current_info_prefix().unwrap());
    let active_key = trip
        .mpr
        .as_ref()
        .unwrap()
        .view
        .oblique_plane(active)
        .unwrap()
        .identity();
    let cameras_before = trip.mpr.as_ref().unwrap().cameras;
    let single_camera_before = single.camera();

    reset_mpr_counts(&mut trip);
    reset_mpr_counts(&mut single);
    assert!(trip.mpr_rotate(1, 10));
    assert!(single.mpr_rotate(1, 10));
    trip.flush_mpr_target();
    single.flush_mpr_target();
    trip.ensure_mpr_textures(&ctx);
    assert_eq!(trip.mpr.as_ref().unwrap().plane_builds, [1, 0, 1]);
    assert_eq!(single.mpr.as_ref().unwrap().plane_builds, [0, 0, 0]);
    assert_eq!(trip.mpr.as_ref().unwrap().cameras, cameras_before);
    assert_eq!(single.camera(), single_camera_before);
    assert_eq!(trip.mpr.as_ref().unwrap().view.point_patient(), point);
    assert_eq!(single.mpr.as_ref().unwrap().view.point_patient(), point);
    assert_eq!(
        trip.mpr
            .as_ref()
            .unwrap()
            .view
            .oblique_plane(active)
            .unwrap()
            .identity(),
        active_key
    );
    assert!(source_info(&trip.current_info_prefix().unwrap()).contains(&source_before));

    let label_axial = trip
        .mpr
        .as_ref()
        .unwrap()
        .view
        .projection_label(MprProjection::Axial);
    assert!(label_axial.contains("косая 10.0°"), "{label_axial}");
    assert!(label_axial.contains("интерп."), "{label_axial}");
    let label_active = trip.mpr.as_ref().unwrap().view.projection_label(active);
    assert!(!label_active.contains("косая"), "{label_active}");

    let trip_active_image = trip
        .mpr
        .as_ref()
        .unwrap()
        .active_pane()
        .unwrap()
        .frame
        .image()
        .clone();
    let single_active_image = single
        .mpr
        .as_ref()
        .unwrap()
        .active_pane()
        .unwrap()
        .frame
        .image()
        .clone();
    assert_image_bits_equal(&trip_active_image, &single_active_image);
    for projection in MprProjection::ALL {
        assert_eq!(
            trip.mpr
                .as_ref()
                .unwrap()
                .view
                .intersection_pixel_lines(projection),
            single
                .mpr
                .as_ref()
                .unwrap()
                .view
                .intersection_pixel_lines(projection),
            "{projection:?}"
        );
        if projection != active {
            let expected = trip
                .mpr
                .as_ref()
                .unwrap()
                .view
                .oblique_plane_image(projection, &CancelFlag::new())
                .unwrap();
            let pane = trip.mpr.as_ref().unwrap().pane_for(projection).unwrap();
            assert_image_bits_equal(pane.frame.image(), &expected);
        }
    }

    // Tab and M change the view without resetting the orientation.
    let keys_before = MprProjection::ALL.map(|projection| {
        trip.mpr
            .as_ref()
            .unwrap()
            .view
            .oblique_plane(projection)
            .unwrap()
            .identity()
    });
    press_tab(&mut trip, &ctx, 10);
    assert_eq!(
        trip.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Coronal
    );
    assert_eq!(
        MprProjection::ALL.map(|projection| {
            trip.mpr
                .as_ref()
                .unwrap()
                .view
                .oblique_plane(projection)
                .unwrap()
                .identity()
        }),
        keys_before
    );
    trip.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(11), &ctx);
    assert!(!trip.mpr.as_ref().unwrap().layout.is_triptych());
    trip.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(12), &ctx);
    assert!(trip.mpr.as_ref().unwrap().layout.is_triptych());

    // Sequential rotation from a second panel makes a double oblique and
    // only rebuilds the two planes that actually changed.
    trip.mpr_activate_panel(MprProjection::Axial);
    assert_eq!(
        trip.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    let axial_key_before = trip
        .mpr
        .as_ref()
        .unwrap()
        .view
        .oblique_plane(MprProjection::Axial)
        .unwrap()
        .identity();
    let sagittal_key_before = trip
        .mpr
        .as_ref()
        .unwrap()
        .view
        .oblique_plane(MprProjection::Sagittal)
        .unwrap()
        .identity();
    let cameras_before_second = trip.mpr.as_ref().unwrap().cameras;
    reset_mpr_counts(&mut trip);
    assert!(trip.mpr_rotate(1, 20));
    trip.flush_mpr_target();
    trip.ensure_mpr_textures(&ctx);
    assert_eq!(trip.mpr.as_ref().unwrap().plane_builds, [0, 1, 1]);
    assert_eq!(trip.mpr.as_ref().unwrap().cameras, cameras_before_second);
    assert_eq!(
        trip.mpr
            .as_ref()
            .unwrap()
            .view
            .oblique_plane(MprProjection::Axial)
            .unwrap()
            .identity(),
        axial_key_before
    );
    assert_ne!(
        trip.mpr
            .as_ref()
            .unwrap()
            .view
            .oblique_plane(MprProjection::Sagittal)
            .unwrap()
            .identity(),
        sagittal_key_before
    );
    assert!(trip
        .mpr
        .as_ref()
        .unwrap()
        .view
        .projection_label(MprProjection::Axial)
        .contains("косая"));
    assert!(trip
        .mpr
        .as_ref()
        .unwrap()
        .view
        .projection_label(MprProjection::Sagittal)
        .contains("косая"));
    assert_eq!(
        source_info(&trip.current_info_prefix().unwrap()),
        source_before
    );

    // Zoom, Space, J/K, wheel and LMB drag all work in the panel's local
    // physical basis without changing the orientation.
    let (_, active_geometry, _) = render_triptych(&ctx, &mut trip, egui::vec2(900.0, 720.0));
    trip.view_geometry = Some(active_geometry.expect("active panel geometry"));
    let orientation_before_ops = trip.mpr.as_ref().unwrap().view.orientation().cloned();
    assert!(trip.zoom_camera(1, 2));
    let fit = Camera::fit(
        trip.mpr
            .as_ref()
            .unwrap()
            .active_pane()
            .unwrap()
            .frame
            .image()
            .display_width(),
        trip.mpr
            .as_ref()
            .unwrap()
            .active_pane()
            .unwrap()
            .frame
            .image()
            .display_height(),
    );
    trip.process_early_input(
        &[press(egui::Key::Space, Some(egui::Key::Space))],
        ms(40),
        &ctx,
    );
    assert_eq!(trip.camera(), fit);
    let local = trip
        .mpr
        .as_ref()
        .unwrap()
        .view
        .oblique_plane(MprProjection::Axial)
        .unwrap();
    let point_before_wheel = trip.mpr.as_ref().unwrap().view.point_patient();
    trip.process_early_input(&[wheel(-1.0, egui::Modifiers::NONE)], ms(41), &ctx);
    let point_after_wheel = trip.mpr.as_ref().unwrap().view.point_patient();
    let delta_wheel = [
        point_after_wheel[0] - point_before_wheel[0],
        point_after_wheel[1] - point_before_wheel[1],
        point_after_wheel[2] - point_before_wheel[2],
    ];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    assert!(dot(delta_wheel, local.normal) > 1e-9);
    assert!(dot(delta_wheel, local.column_dir).abs() < 1e-9);
    assert!(dot(delta_wheel, local.row_dir).abs() < 1e-9);
    // J returns along the same local normal.
    trip.process_early_input(&[press(egui::Key::J, Some(egui::Key::J))], ms(42), &ctx);
    trip.process_early_input(&[release_key(egui::Key::J)], ms(43), &ctx);
    let point_after_j = trip.mpr.as_ref().unwrap().view.point_patient();
    let delta_j = [
        point_after_j[0] - point_after_wheel[0],
        point_after_j[1] - point_after_wheel[1],
        point_after_j[2] - point_after_wheel[2],
    ];
    assert!(dot(delta_j, local.normal) < -1e-9);
    assert!(dot(delta_j, local.column_dir).abs() < 1e-9);
    assert!(dot(delta_j, local.row_dir).abs() < 1e-9);

    let geometry = trip.view_geometry.expect("geometry");
    let start = geometry.area.center();
    let slice_count = trip
        .mpr
        .as_ref()
        .unwrap()
        .view
        .plane_dimension(MprProjection::Axial);
    let threshold = slice_drag_threshold(f64::from(geometry.area.height()), slice_count) as f32;
    let end = start + egui::vec2(0.0, threshold + 2.0);
    let point_before_drag = trip.mpr.as_ref().unwrap().view.point_patient();
    trip.process_pointer_events(
        &[
            pointer_moved(start),
            pointer_button(start, egui::PointerButton::Primary, true),
            pointer_moved(end),
            pointer_button(end, egui::PointerButton::Primary, false),
        ],
        ms(44),
    );
    trip.flush_mpr_target();
    let point_after_drag = trip.mpr.as_ref().unwrap().view.point_patient();
    let delta_drag = [
        point_after_drag[0] - point_before_drag[0],
        point_after_drag[1] - point_before_drag[1],
        point_after_drag[2] - point_before_drag[2],
    ];
    assert!(dot(delta_drag, local.normal) > 1e-9);
    assert!(dot(delta_drag, local.column_dir).abs() < 1e-9);
    assert!(dot(delta_drag, local.row_dir).abs() < 1e-9);
    assert_eq!(
        trip.mpr.as_ref().unwrap().view.orientation().cloned(),
        orientation_before_ops
    );
}

/// Emulate one UI update: input is handled before the deferred target is
/// flushed, the automatic repeat step runs with the same timestamp, and the
/// final requested geometry and its textures are prepared once for drawing.
fn rotation_frame(
    app: &mut KddvApp,
    ctx: &egui::Context,
    events: &[egui::Event],
    now: Duration,
) -> (Option<Duration>, [u64; 3], [u64; 3]) {
    reset_mpr_counts(app);
    app.process_early_input(events, now, ctx);
    app.flush_mpr_target();
    let delay = app.auto_scroll_step(now);
    if app.mpr.is_some() {
        app.flush_mpr_target();
        app.ensure_mpr_textures(ctx);
    }
    let (builds, loads) = match app.mpr.as_ref() {
        Some(mpr) => (mpr.plane_builds, mpr.texture_loads),
        None => ([0; 3], [0; 3]),
    };
    (delay, builds, loads)
}

fn assert_mpr_visible_consistent(
    app: &mut KddvApp,
    expected_fixed: Option<[usize; 3]>,
    expected_source: Option<&str>,
) {
    {
        let mpr = app.mpr.as_ref().expect("mpr");
        let cancel = CancelFlag::new();
        for projection in mpr.visible_projections() {
            let plane = mpr.view.oblique_plane(projection).expect("view plane");
            let pane = mpr
                .pane_for(projection)
                .unwrap_or_else(|| panic!("missing {projection:?} pane"));
            assert_eq!(pane.projection, projection);
            assert_eq!(
                pane.plane.as_ref().expect("pane plane").identity(),
                plane.identity(),
                "{projection:?}"
            );
            let expected = mpr
                .view
                .oblique_plane_image(projection, &cancel)
                .expect("view image");
            assert_image_bits_equal(pane.frame.image(), &expected);
            assert_eq!(
                pane.frame.image().coverage(),
                expected.coverage(),
                "{projection:?}"
            );
            let key = mpr.frame_key_for(projection).expect("frame key");
            assert_eq!(
                key,
                FrameKey::Mpr {
                    generation: mpr.view.key.generation,
                    series: mpr.view.key.series,
                    geometry: plane.identity(),
                },
                "{projection:?}"
            );
            let label = mpr.view.projection_label(projection);
            if plane.tilt_from_base_deg > 1e-6 {
                assert!(label.contains("косая"), "{projection:?}: {label}");
            } else {
                assert!(!label.contains("косая"), "{projection:?}: {label}");
            }
            assert!(
                mpr.view.intersection_pixel_lines(projection).is_some(),
                "missing intersection lines for {projection:?}"
            );
        }
    }
    if let Some(expected) = expected_fixed {
        let triptych = app.mpr.as_ref().expect("mpr").layout.is_triptych();
        if triptych {
            let overlays = app.prepare_mpr_triptych_overlays();
            let mpr = app.mpr.as_ref().expect("mpr");
            for projection in MprProjection::ALL {
                let expected_count = expected[projection.index()];
                assert_eq!(
                    overlays[projection.index()].fixed.len(),
                    expected_count,
                    "{projection:?} overlay from another geometry"
                );
                let key = mpr.frame_key_for(projection).expect("frame key");
                assert_eq!(
                    app.measurements.get(key).len(),
                    expected_count,
                    "{projection:?}"
                );
            }
        } else {
            let overlay = app.prepare_tool_overlay();
            let mpr = app.mpr.as_ref().expect("mpr");
            let active = mpr.active_projection();
            let expected_count = expected[active.index()];
            assert_eq!(overlay.fixed.len(), expected_count);
            let key = mpr.frame_key_for(active).expect("frame key");
            assert_eq!(app.measurements.get(key).len(), expected_count);
        }
    }
    if let Some(expected_source) = expected_source {
        let info = app.current_info_prefix().expect("mpr info prefix");
        assert_eq!(source_info(&info), expected_source);
    }
}

#[test]
fn n12c_hold_rotation_models_fast_slow_frames_accel_reverse_focus_and_panel_change() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([10, 8, 8]);
    let mut app = mpr_app(&ctx, "kddv-test-n12c-hold", &synthetic, 3, true);
    let active = MprProjection::Sagittal;
    assert_eq!(app.mpr.as_ref().unwrap().view.active_projection(), active);
    let active_key = app
        .mpr
        .as_ref()
        .unwrap()
        .view
        .oblique_plane(active)
        .unwrap()
        .identity();
    let active_image = app
        .mpr
        .as_ref()
        .unwrap()
        .active_pane()
        .unwrap()
        .frame
        .image()
        .clone();
    let active_texture = mpr_texture_ids(&app)[active.index()];
    let cameras = app.mpr.as_ref().unwrap().cameras;
    let active_camera = app.camera();
    let point = app.mpr.as_ref().unwrap().view.point_patient();
    let source_before = source_info(&app.current_info_prefix().unwrap());

    let check_active = |app: &mut KddvApp| {
        {
            let mpr = app.mpr.as_ref().expect("mpr");
            assert_eq!(
                mpr.view.oblique_plane(active).unwrap().identity(),
                active_key
            );
            let pane = mpr.active_pane().expect("active pane");
            assert_image_bits_equal(pane.frame.image(), &active_image);
            assert_eq!(mpr_texture_ids(app)[active.index()], active_texture);
            assert_eq!(mpr.cameras, cameras);
            assert_eq!(app.camera(), active_camera);
            assert_eq!(mpr.view.point_patient(), point);
        }
        assert_mpr_visible_consistent(app, Some([0, 0, 0]), Some(&source_before));
    };

    // Press is the immediate first degree; fast 16 ms frames each take one
    // scheduled step and schedule the next repaint for the remaining delay.
    let (delay, builds, loads) = rotation_frame(
        &mut app,
        &ctx,
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(0),
    );
    assert_eq!(delay, Some(ms(15)));
    assert_eq!(builds, [1, 0, 1]);
    assert_eq!(loads, [1, 0, 1]);
    assert!((tilt_deg(&app, MprProjection::Axial) - 1.0).abs() < 1e-6);
    check_active(&mut app);
    for (now, expected_tilt, expected_delay) in [(16, 2.0, 14), (32, 3.0, 13), (48, 4.0, 12)] {
        let (delay, builds, loads) = rotation_frame(&mut app, &ctx, &[], ms(now));
        assert_eq!(delay, Some(ms(expected_delay)), "frame {now}");
        assert_eq!(builds, [1, 0, 1], "frame {now}");
        assert_eq!(loads, [1, 0, 1], "frame {now}");
        assert!(
            (tilt_deg(&app, MprProjection::Axial) - expected_tilt).abs() < 1e-6,
            "frame {now}"
        );
        check_active(&mut app);
    }

    // Slow 100 ms and 132 ms stalls coalesce all due intervals into one final
    // angle per frame, capped by the hold catch-up rule, never a stale queue.
    let (delay, builds, loads) = rotation_frame(&mut app, &ctx, &[], ms(132));
    assert_eq!(delay, Some(ms(15)));
    assert_eq!(builds, [1, 0, 1]);
    assert_eq!(loads, [1, 0, 1]);
    assert!((tilt_deg(&app, MprProjection::Axial) - 8.0).abs() < 1e-6);
    check_active(&mut app);
    let (delay, builds, loads) = rotation_frame(&mut app, &ctx, &[], ms(232));
    assert_eq!(delay, Some(ms(15)));
    assert_eq!(builds, [1, 0, 1]);
    assert_eq!(loads, [1, 0, 1]);
    assert!((tilt_deg(&app, MprProjection::Axial) - 12.0).abs() < 1e-6);
    check_active(&mut app);

    // A halves the interval to 8 ms and rebases the next due time without an
    // extra step. Slow 35 ms frames still fold four steps into one final build.
    let (delay, builds, loads) = rotation_frame(
        &mut app,
        &ctx,
        &[press(egui::Key::A, Some(egui::Key::A))],
        ms(233),
    );
    assert_eq!(delay, Some(ms(8)));
    assert_eq!(builds, [0, 0, 0]);
    assert_eq!(loads, [0, 0, 0]);
    assert!(app.gestures.accelerated());
    assert!((tilt_deg(&app, MprProjection::Axial) - 12.0).abs() < 1e-6);
    check_active(&mut app);
    for (now, expected_tilt, expected_delay) in [(268, 16.0, 5), (303, 20.0, 2)] {
        let (delay, builds, loads) = rotation_frame(&mut app, &ctx, &[], ms(now));
        assert_eq!(delay, Some(ms(expected_delay)), "accelerated frame {now}");
        assert_eq!(builds, [1, 0, 1], "accelerated frame {now}");
        assert_eq!(loads, [1, 0, 1], "accelerated frame {now}");
        assert!(
            (tilt_deg(&app, MprProjection::Axial) - expected_tilt).abs() < 1e-6,
            "accelerated frame {now}"
        );
        check_active(&mut app);
    }

    // Reversal takes effect immediately; releasing the newer direction resumes
    // the held one without an extra step, and releasing the hold stops motion.
    let (delay, builds, loads) = rotation_frame(
        &mut app,
        &ctx,
        &[press(egui::Key::H, Some(egui::Key::H))],
        ms(304),
    );
    assert_eq!(delay, Some(ms(8)));
    assert_eq!(builds, [1, 0, 1]);
    assert_eq!(loads, [1, 0, 1]);
    assert_eq!(app.gestures.active_key(), Some(ViewerKey::H));
    assert!((tilt_deg(&app, MprProjection::Axial) - 19.0).abs() < 1e-6);
    check_active(&mut app);
    let (delay, builds, loads) =
        rotation_frame(&mut app, &ctx, &[release_key(egui::Key::H)], ms(305));
    assert_eq!(delay, Some(ms(8)));
    assert_eq!(builds, [0, 0, 0]);
    assert_eq!(loads, [0, 0, 0]);
    assert_eq!(app.gestures.active_key(), Some(ViewerKey::L));
    assert!((tilt_deg(&app, MprProjection::Axial) - 19.0).abs() < 1e-6);
    check_active(&mut app);
    let (delay, builds, loads) = rotation_frame(&mut app, &ctx, &[], ms(313));
    assert_eq!(delay, Some(ms(8)));
    assert_eq!(builds, [1, 0, 1]);
    assert_eq!(loads, [1, 0, 1]);
    assert!((tilt_deg(&app, MprProjection::Axial) - 20.0).abs() < 1e-6);
    check_active(&mut app);
    let (delay, builds, loads) =
        rotation_frame(&mut app, &ctx, &[release_key(egui::Key::L)], ms(314));
    assert_eq!(delay, None);
    assert_eq!(builds, [0, 0, 0]);
    assert_eq!(loads, [0, 0, 0]);
    assert!(!app.gestures.is_active());
    assert!((tilt_deg(&app, MprProjection::Axial) - 20.0).abs() < 1e-6);
    check_active(&mut app);
    let (delay, builds, loads) = rotation_frame(
        &mut app,
        &ctx,
        &[release_key(egui::Key::R), release_key(egui::Key::A)],
        ms(315),
    );
    assert_eq!(delay, None);
    assert_eq!(builds, [0, 0, 0]);
    assert_eq!(loads, [0, 0, 0]);
    assert!(app.auto_scroll_step(ms(400)).is_none());
    assert!((tilt_deg(&app, MprProjection::Axial) - 20.0).abs() < 1e-6);
    check_active(&mut app);

    // Focus loss commits no new angle and clears all held state.
    let (_, builds, loads) = rotation_frame(
        &mut app,
        &ctx,
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(400),
    );
    assert_eq!(builds, [1, 0, 1]);
    assert_eq!(loads, [1, 0, 1]);
    assert!((tilt_deg(&app, MprProjection::Axial) - 21.0).abs() < 1e-6);
    check_active(&mut app);
    let (delay, builds, loads) = rotation_frame(
        &mut app,
        &ctx,
        &[egui::Event::WindowFocused(false)],
        ms(416),
    );
    assert_eq!(delay, None);
    assert_eq!(builds, [0, 0, 0]);
    assert_eq!(loads, [0, 0, 0]);
    assert!(!app.gestures.is_active());
    assert!(!app.gestures.r_held());
    assert!(!app.gestures.accelerated());
    assert!((tilt_deg(&app, MprProjection::Axial) - 21.0).abs() < 1e-6);
    check_active(&mut app);
    let (delay, builds, loads) = rotation_frame(
        &mut app,
        &ctx,
        &[
            release_key(egui::Key::L),
            release_key(egui::Key::R),
            release_key(egui::Key::A),
        ],
        ms(417),
    );
    assert_eq!(delay, None);
    assert_eq!(builds, [0, 0, 0]);
    assert_eq!(loads, [0, 0, 0]);
    assert!((tilt_deg(&app, MprProjection::Axial) - 21.0).abs() < 1e-6);
    check_active(&mut app);

    // Clicking another panel during the hold focuses it at the same geometry,
    // keeps the prepared panes, and stops further rotation.
    let (delay, builds, loads) = rotation_frame(
        &mut app,
        &ctx,
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(420),
    );
    assert_eq!(delay, Some(ms(15)));
    assert_eq!(builds, [1, 0, 1]);
    assert_eq!(loads, [1, 0, 1]);
    assert!((tilt_deg(&app, MprProjection::Axial) - 22.0).abs() < 1e-6);
    check_active(&mut app);
    let axial_area = app.mpr.as_ref().unwrap().panel_geometries[MprProjection::Axial.index()]
        .expect("axial panel geometry")
        .area;
    let (delay, builds, loads) = rotation_frame(
        &mut app,
        &ctx,
        &[
            pointer_button(axial_area.center(), egui::PointerButton::Primary, true),
            pointer_button(axial_area.center(), egui::PointerButton::Primary, false),
        ],
        ms(421),
    );
    assert_eq!(delay, None);
    assert_eq!(builds, [0, 0, 0]);
    assert_eq!(loads, [0, 0, 0]);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    assert_eq!(app.camera(), cameras[MprProjection::Axial.index()]);
    assert_eq!(app.mpr.as_ref().unwrap().cameras, cameras);
    assert!(!app.gestures.is_active());
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
    assert!((tilt_deg(&app, MprProjection::Axial) - 22.0).abs() < 1e-6);
    assert_mpr_visible_consistent(&mut app, Some([0, 0, 0]), Some(&source_before));
    let (delay, builds, loads) = rotation_frame(
        &mut app,
        &ctx,
        &[
            release_key(egui::Key::L),
            release_key(egui::Key::R),
            release_key(egui::Key::A),
        ],
        ms(422),
    );
    assert_eq!(delay, None);
    assert_eq!(builds, [0, 0, 0]);
    assert_eq!(loads, [0, 0, 0]);
    assert!(app.auto_scroll_step(ms(500)).is_none());
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    assert!((tilt_deg(&app, MprProjection::Axial) - 22.0).abs() < 1e-6);
    assert_mpr_visible_consistent(&mut app, Some([0, 0, 0]), Some(&source_before));
}

#[test]
fn n12c_commands_measurements_and_three_panels_during_hold_share_one_geometry() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([10, 8, 8]);
    let mut app = mpr_app(&ctx, "kddv-test-n12c-commands", &synthetic, 3, true);
    let active = MprProjection::Sagittal;
    let source_before = source_info(&app.current_info_prefix().unwrap());

    // A fixed measurement on the unchanged active plane stays visible.
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(0), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(1),
        &ctx,
    );
    let sagittal_key = app.current_frame_key().expect("sagittal key");
    assert_eq!(app.measurements.get(sagittal_key).len(), 1);

    // An active measurement tool keeps its keys while R is physically held,
    // including held repeats; orientation never changes.
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(2), &ctx);
    let (_, builds, loads) = rotation_frame(
        &mut app,
        &ctx,
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(3),
    );
    assert_eq!(builds, [0, 0, 0]);
    assert_eq!(loads, [0, 0, 0]);
    assert!(app.active_tool.is_some());
    assert!(!app.mpr.as_ref().unwrap().view.is_oblique());
    let (_, builds, loads) = rotation_frame(&mut app, &ctx, &[], ms(18));
    assert_eq!(builds, [0, 0, 0]);
    assert_eq!(loads, [0, 0, 0]);
    assert!(app.active_tool.is_some());
    assert!(!app.mpr.as_ref().unwrap().view.is_oblique());
    rotation_frame(
        &mut app,
        &ctx,
        &[release_key(egui::Key::L), release_key(egui::Key::R)],
        ms(19),
    );
    rotation_frame(
        &mut app,
        &ctx,
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(20),
    );
    assert!(app.active_tool.is_none());
    assert_mpr_visible_consistent(&mut app, Some([0, 1, 0]), Some(&source_before));

    // Hold + fast repeat + C: lines toggle without rebuilding a pane; their
    // geometry is the current one before and after the repeat.
    let (delay, builds, loads) = rotation_frame(
        &mut app,
        &ctx,
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(30),
    );
    assert_eq!(delay, Some(ms(15)));
    assert_eq!(builds, [1, 0, 1]);
    assert_eq!(loads, [1, 0, 1]);
    assert!((tilt_deg(&app, MprProjection::Axial) - 1.0).abs() < 1e-6);
    assert_mpr_visible_consistent(&mut app, Some([0, 1, 0]), Some(&source_before));
    let lines_angle1 = app
        .mpr
        .as_ref()
        .unwrap()
        .view
        .intersection_pixel_lines(active)
        .expect("angle 1 lines");
    let (delay, builds, loads) = rotation_frame(
        &mut app,
        &ctx,
        &[press(egui::Key::C, Some(egui::Key::C))],
        ms(38),
    );
    assert_eq!(delay, Some(ms(7)));
    assert_eq!(builds, [0, 0, 0]);
    assert_eq!(loads, [0, 0, 0]);
    assert!(app.mpr.as_ref().unwrap().crosshair_visible);
    assert_eq!(
        app.mpr
            .as_ref()
            .unwrap()
            .view
            .intersection_pixel_lines(active),
        Some(lines_angle1)
    );
    assert_mpr_visible_consistent(&mut app, Some([0, 1, 0]), Some(&source_before));
    let (delay, builds, loads) = rotation_frame(&mut app, &ctx, &[], ms(45));
    assert_eq!(delay, Some(ms(15)));
    assert_eq!(builds, [1, 0, 1]);
    assert_eq!(loads, [1, 0, 1]);
    assert!((tilt_deg(&app, MprProjection::Axial) - 2.0).abs() < 1e-6);
    let lines_angle2 = app
        .mpr
        .as_ref()
        .unwrap()
        .view
        .intersection_pixel_lines(active)
        .expect("angle 2 lines");
    assert_ne!(lines_angle2, lines_angle1);
    assert_mpr_visible_consistent(&mut app, Some([0, 1, 0]), Some(&source_before));

    // Tab stops the hold at the same angle; the coronal plane at that angle
    // can carry its own fixed measurement under its own geometry key.
    let (delay, builds, loads) = rotation_frame(
        &mut app,
        &ctx,
        &[press(egui::Key::Tab, Some(egui::Key::Tab))],
        ms(46),
    );
    assert_eq!(delay, None);
    assert_eq!(builds, [0, 0, 0]);
    assert_eq!(loads, [0, 0, 0]);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Coronal
    );
    assert!(!app.gestures.is_active());
    assert!((tilt_deg(&app, MprProjection::Axial) - 2.0).abs() < 1e-6);
    assert_mpr_visible_consistent(&mut app, Some([0, 1, 0]), Some(&source_before));
    let coronal_key = app.current_frame_key().expect("coronal oblique key");
    rotation_frame(
        &mut app,
        &ctx,
        &[key_event(
            egui::Key::D,
            Some(egui::Key::D),
            true,
            egui::Modifiers::SHIFT,
        )],
        ms(47),
    );
    rotation_frame(
        &mut app,
        &ctx,
        &[press(egui::Key::L, Some(egui::Key::L))],
        ms(48),
    );
    rotation_frame(&mut app, &ctx, &[release_key(egui::Key::L)], ms(49));
    let (_, builds, loads) = rotation_frame(
        &mut app,
        &ctx,
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(50),
    );
    assert_eq!(builds, [0, 0, 0]);
    assert_eq!(loads, [0, 0, 0]);
    assert_eq!(app.measurements.get(coronal_key).len(), 1);
    assert_mpr_visible_consistent(&mut app, Some([0, 1, 1]), Some(&source_before));
    rotation_frame(
        &mut app,
        &ctx,
        &[press(egui::Key::Tab, Some(egui::Key::Tab))],
        ms(51),
    );
    rotation_frame(
        &mut app,
        &ctx,
        &[press(egui::Key::Tab, Some(egui::Key::Tab))],
        ms(52),
    );
    assert_eq!(app.mpr.as_ref().unwrap().view.active_projection(), active);
    assert_mpr_visible_consistent(&mut app, Some([0, 1, 1]), Some(&source_before));

    // Rotating changes the coronal geometry, so its old measurement never
    // appears on the new plane while the unchanged sagittal one remains.
    let (delay, builds, loads) = rotation_frame(
        &mut app,
        &ctx,
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(60),
    );
    assert_eq!(delay, Some(ms(15)));
    assert_eq!(builds, [1, 0, 1]);
    assert_eq!(loads, [1, 0, 1]);
    assert!((tilt_deg(&app, MprProjection::Axial) - 3.0).abs() < 1e-6);
    assert_ne!(
        app.mpr
            .as_ref()
            .unwrap()
            .frame_key_for(MprProjection::Coronal),
        Some(coronal_key)
    );
    assert_eq!(app.measurements.get(coronal_key).len(), 1);
    assert_mpr_visible_consistent(&mut app, Some([0, 1, 0]), Some(&source_before));
    let (delay, builds, loads) = rotation_frame(&mut app, &ctx, &[], ms(76));
    assert_eq!(delay, Some(ms(14)));
    assert_eq!(builds, [1, 0, 1]);
    assert_eq!(loads, [1, 0, 1]);
    assert!((tilt_deg(&app, MprProjection::Axial) - 4.0).abs() < 1e-6);
    assert_mpr_visible_consistent(&mut app, Some([0, 1, 0]), Some(&source_before));

    // Collapsing to one panel stops the hold at the current angle; rotating
    // the active plane in single view changes only the orientation state.
    let (delay, builds, loads) = rotation_frame(
        &mut app,
        &ctx,
        &[press(egui::Key::M, Some(egui::Key::M))],
        ms(78),
    );
    assert_eq!(delay, None);
    assert_eq!(builds, [0, 0, 0]);
    assert_eq!(loads, [0, 0, 0]);
    assert!(!app.mpr.as_ref().unwrap().layout.is_triptych());
    assert!(!app.gestures.is_active());
    assert!((tilt_deg(&app, MprProjection::Axial) - 4.0).abs() < 1e-6);
    assert_mpr_visible_consistent(&mut app, Some([0, 1, 0]), Some(&source_before));
    rotation_frame(
        &mut app,
        &ctx,
        &[release_key(egui::Key::L), release_key(egui::Key::R)],
        ms(79),
    );
    let (delay, builds, loads) = rotation_frame(
        &mut app,
        &ctx,
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(80),
    );
    assert_eq!(delay, Some(ms(15)));
    assert_eq!(builds, [0, 0, 0]);
    assert_eq!(loads, [0, 0, 0]);
    assert!((tilt_deg(&app, MprProjection::Axial) - 5.0).abs() < 1e-6);
    assert_mpr_visible_consistent(&mut app, Some([0, 1, 0]), Some(&source_before));
    let (delay, builds, loads) = rotation_frame(&mut app, &ctx, &[], ms(96));
    assert_eq!(delay, Some(ms(14)));
    assert_eq!(builds, [0, 0, 0]);
    assert_eq!(loads, [0, 0, 0]);
    assert!((tilt_deg(&app, MprProjection::Axial) - 6.0).abs() < 1e-6);
    assert_mpr_visible_consistent(&mut app, Some([0, 1, 0]), Some(&source_before));

    // Expanding to three panels during the hold stops motion and prepares the
    // hidden planes once at the final angle 6, never at the stale angle 4.
    let (delay, builds, loads) = rotation_frame(
        &mut app,
        &ctx,
        &[press(egui::Key::M, Some(egui::Key::M))],
        ms(98),
    );
    assert_eq!(delay, None);
    assert_eq!(builds, [1, 0, 1]);
    assert_eq!(loads, [1, 0, 1]);
    assert!(app.mpr.as_ref().unwrap().layout.is_triptych());
    assert!(!app.gestures.is_active());
    assert!((tilt_deg(&app, MprProjection::Axial) - 6.0).abs() < 1e-6);
    assert_mpr_visible_consistent(&mut app, Some([0, 1, 0]), Some(&source_before));
    rotation_frame(
        &mut app,
        &ctx,
        &[release_key(egui::Key::L), release_key(egui::Key::R)],
        ms(99),
    );

    // Shift+R during a hold resets once to the exact series basis and stops
    // the hold; the base sagittal measurement is visible again.
    let (_, builds, loads) = rotation_frame(
        &mut app,
        &ctx,
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(100),
    );
    assert_eq!(builds, [1, 0, 1]);
    assert_eq!(loads, [1, 0, 1]);
    assert!((tilt_deg(&app, MprProjection::Axial) - 7.0).abs() < 1e-6);
    assert_mpr_visible_consistent(&mut app, Some([0, 1, 0]), Some(&source_before));
    let (delay, builds, loads) = rotation_frame(
        &mut app,
        &ctx,
        &[key_event(
            egui::Key::R,
            Some(egui::Key::R),
            true,
            egui::Modifiers::SHIFT,
        )],
        ms(101),
    );
    assert_eq!(delay, None);
    assert_eq!(builds, [1, 0, 1]);
    assert_eq!(loads, [1, 0, 1]);
    assert!(!app.gestures.is_active());
    assert!(!app.mpr.as_ref().unwrap().view.is_oblique());
    assert!(tilt_deg(&app, MprProjection::Axial).abs() < 1e-9);
    assert_mpr_visible_consistent(&mut app, Some([0, 1, 0]), Some(&source_before));
    rotation_frame(
        &mut app,
        &ctx,
        &[release_key(egui::Key::L), release_key(egui::Key::R)],
        ms(102),
    );

    // F5 during a hold leaves MPR for the picker and discards every pending
    // target and annotation; no automatic step can run afterwards.
    let (_, builds, loads) = rotation_frame(
        &mut app,
        &ctx,
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(110),
    );
    assert_eq!(builds, [1, 0, 1]);
    assert_eq!(loads, [1, 0, 1]);
    assert!((tilt_deg(&app, MprProjection::Axial) - 1.0).abs() < 1e-6);
    let (delay, builds, loads) = rotation_frame(
        &mut app,
        &ctx,
        &[press(egui::Key::F5, Some(egui::Key::F5))],
        ms(111),
    );
    assert_eq!(delay, None);
    assert_eq!(builds, [0, 0, 0]);
    assert_eq!(loads, [0, 0, 0]);
    assert!(app.mpr.is_none());
    assert!(matches!(app.state, ViewState::Picker));
    assert!(!app.gestures.is_active());
    assert!(app.measurements.is_empty());
    assert!(app.auto_scroll_step(ms(200)).is_none());
}

#[test]
fn n12c_series_change_during_hold_stops_motion_and_restores_exact_2d_source() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([8, 6, 6]);
    let mut second = synthetic.series(false);
    second.series_instance_uid = "series.2".into();
    second.series_number = Some(2);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n12c-series", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_series(
        &ctx,
        &synthetic,
        vec![synthetic.series(false), second],
        2,
        loader,
    );
    enter_mpr(&mut app, &ctx);
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(1), &ctx);
    app.ensure_mpr_textures(&ctx);
    let (geometries, active_geometry, _) =
        render_triptych(&ctx, &mut app, egui::vec2(900.0, 720.0));
    assert!(geometries.iter().all(Option::is_some));
    app.view_geometry = Some(active_geometry.expect("active panel geometry"));
    let source_before = source_info(&app.current_info_prefix().unwrap());

    let (delay, builds, loads) = rotation_frame(
        &mut app,
        &ctx,
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(10),
    );
    assert_eq!(delay, Some(ms(15)));
    assert_eq!(builds, [1, 0, 1]);
    assert_eq!(loads, [1, 0, 1]);
    assert!((tilt_deg(&app, MprProjection::Axial) - 1.0).abs() < 1e-6);
    assert_mpr_visible_consistent(&mut app, Some([0, 0, 0]), Some(&source_before));

    let (delay, builds, loads) = rotation_frame(
        &mut app,
        &ctx,
        &[key_event(
            egui::Key::Period,
            Some(egui::Key::Period),
            true,
            egui::Modifiers::SHIFT,
        )],
        ms(12),
    );
    assert_eq!(delay, None);
    assert_eq!(builds, [0, 0, 0]);
    assert_eq!(loads, [0, 0, 0]);
    assert!(app.mpr.is_none());
    assert!(!app.gestures.is_active());
    assert_eq!(requested_position(&app).series, 1);
    {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not a directory view");
        };
        let shown_position = directory
            .session()
            .shown()
            .expect("restored 2D shown position")
            .position;
        assert_eq!(shown_position.series, 0);
        assert_eq!(shown_position.slice, 2);
        let shown = directory.shown.as_ref().expect("restored 2D shown frame");
        let expected = synthetic.image_with_instance(2, Some(3));
        assert_image_bits_equal(shown.frame.image(), &expected);
        assert_eq!(shown.frame.image().coverage(), expected.coverage());
    }
    let info = app.current_info_prefix().expect("2D info prefix");
    assert!(!info.contains("косая"), "{info}");
    assert!(!info.contains("MPR"), "{info}");
    rotation_frame(
        &mut app,
        &ctx,
        &[
            release_key(egui::Key::L),
            release_key(egui::Key::R),
            release_key(egui::Key::A),
        ],
        ms(13),
    );
    assert!(app.auto_scroll_step(ms(200)).is_none());
    assert!(app.mpr.is_none());
}

#[test]
fn n12c_budget_failure_during_hold_rolls_back_and_stops_rotation() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([8, 6, 6]);
    let mut app = mpr_app(&ctx, "kddv-test-n12c-budget", &synthetic, 2, true);
    let active = MprProjection::Sagittal;
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(0), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(1),
        &ctx,
    );
    let active_key = app.current_frame_key().expect("active key");
    assert_eq!(app.measurements.get(active_key).len(), 1);
    let source_before = source_info(&app.current_info_prefix().unwrap());

    let (delay, builds, loads) = rotation_frame(
        &mut app,
        &ctx,
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(10),
    );
    assert_eq!(delay, Some(ms(15)));
    assert_eq!(builds, [1, 0, 1]);
    assert_eq!(loads, [1, 0, 1]);
    assert!((tilt_deg(&app, MprProjection::Axial) - 1.0).abs() < 1e-6);
    assert_mpr_visible_consistent(&mut app, Some([0, 1, 0]), Some(&source_before));

    let before_orientation = app.mpr.as_ref().unwrap().view.orientation().cloned();
    let before_point = app.mpr.as_ref().unwrap().view.point_patient();
    let before_keys = app.mpr.as_ref().unwrap().plane_keys;
    let before_ids = mpr_texture_ids(&app);
    let before_images = MprProjection::ALL.map(|projection| {
        app.mpr
            .as_ref()
            .unwrap()
            .pane_for(projection)
            .expect("pane")
            .frame
            .image()
            .clone()
    });
    let (resident, replacements) = {
        let mpr = app.mpr.as_ref().unwrap();
        let resident = mpr.view.volume.bytes_used()
            + mpr
                .panes
                .iter()
                .flatten()
                .map(|pane| pane.frame.image().bytes_used())
                .sum::<usize>();
        let mut probe = mpr.view.clone();
        assert!(probe.rotate_active(1.0));
        let replacements = MprProjection::ALL
            .into_iter()
            .filter(|projection| *projection != active)
            .map(|projection| {
                probe
                    .oblique_plane(projection)
                    .expect("probe plane")
                    .sample_bytes()
                    .expect("probe bytes")
            })
            .sum::<usize>();
        (resident, replacements)
    };
    let peak = resident + replacements;
    app.mpr.as_mut().unwrap().budget_bytes = peak - 1;

    let (delay, builds, loads) = rotation_frame(&mut app, &ctx, &[], ms(26));
    assert_eq!(delay, Some(ms(14)));
    assert_eq!(builds, [0, 0, 0]);
    assert_eq!(loads, [0, 0, 0]);
    assert!(!app.gestures.is_active());
    assert!(app
        .mpr_notice
        .as_deref()
        .is_some_and(|message| message.contains("обновление плоскостей")));
    {
        let mpr = app.mpr.as_ref().unwrap();
        assert_eq!(mpr.view.orientation().cloned(), before_orientation);
        assert_eq!(mpr.view.point_patient(), before_point);
        assert_eq!(mpr.plane_keys, before_keys);
        assert_eq!(mpr_texture_ids(&app), before_ids);
        for projection in MprProjection::ALL {
            let pane = mpr.pane_for(projection).expect("pane after rollback");
            assert_image_bits_equal(pane.frame.image(), &before_images[projection.index()]);
        }
    }
    assert!((tilt_deg(&app, MprProjection::Axial) - 1.0).abs() < 1e-6);
    assert_mpr_visible_consistent(&mut app, Some([0, 1, 0]), Some(&source_before));
    assert!(app.auto_scroll_step(ms(200)).is_none());
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), before_point);
    assert_mpr_visible_consistent(&mut app, Some([0, 1, 0]), Some(&source_before));
    rotation_frame(
        &mut app,
        &ctx,
        &[release_key(egui::Key::L), release_key(egui::Key::R)],
        ms(27),
    );
    app.mpr.as_mut().unwrap().budget_bytes = peak;
    assert!(app.auto_scroll_step(ms(300)).is_none());
    assert!((tilt_deg(&app, MprProjection::Axial) - 1.0).abs() < 1e-6);
    assert_mpr_visible_consistent(&mut app, Some([0, 1, 0]), Some(&source_before));
}
