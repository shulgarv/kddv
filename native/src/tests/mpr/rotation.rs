use super::*;

#[test]
fn rotation_budget_counts_both_replacements_before_committing() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([8, 6, 6]);
    let mut app = mpr_app(&ctx, "kddv-test-rotation-budget", &synthetic, 2, true);
    let slot = app.window_slot;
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
    let active_camera = app.camera;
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
    assert_eq!(app.camera, active_camera);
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
    let single_camera_before = single.camera;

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
    assert_eq!(single.camera, single_camera_before);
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
    assert_eq!(trip.camera, fit);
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
