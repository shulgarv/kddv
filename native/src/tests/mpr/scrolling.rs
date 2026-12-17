use super::*;

#[test]
fn n11a_pointer_batch_matches_keys_and_split_packets_with_one_plane_build() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([20, 10, 8]);
    let run_drag = |name: &str, chunks: &[usize]| {
        let mut app = mpr_app(&ctx, name, &synthetic, 2, false);
        let geometry = app.view_geometry.expect("geometry");
        let start = geometry.area.center();
        let threshold = slice_drag_threshold(f64::from(geometry.area.height()), 20) as f32;
        let step = threshold * 0.25;
        let start_voxel = app.mpr.as_ref().unwrap().view.nearest_voxel();
        let mut y = start.y;
        let mut builds_per_packet = Vec::new();
        for (packet, &count) in chunks.iter().enumerate() {
            let mut events = Vec::new();
            if packet == 0 {
                events.push(pointer_moved(start));
                events.push(pointer_button(start, egui::PointerButton::Primary, true));
            }
            for _ in 0..count {
                y += step;
                events.push(pointer_moved(egui::pos2(start.x, y)));
            }
            reset_mpr_counts(&mut app);
            app.process_early_input(&events, ms(10 + packet as u64), &ctx);
            builds_per_packet.push(app.mpr.as_ref().unwrap().plane_builds);
        }
        let mpr = app.mpr.as_ref().unwrap();
        let voxel = mpr.view.nearest_voxel();
        assert_eq!(voxel[0], start_voxel[0] + 5);
        assert_eq!(voxel[1], start_voxel[1]);
        assert_eq!(voxel[2], start_voxel[2]);
        let remainder = match app.pointer_gesture {
            Some(PointerGesture::Scroll { remainder, .. }) => remainder,
            other => panic!("expected scroll gesture, got {other:?}"),
        };
        let info = app.current_info_prefix().unwrap();
        let session_slice = match &app.state {
            ViewState::Directory(directory) => directory.session.shown().unwrap().position.slice,
            _ => panic!("directory expected"),
        };
        app.ensure_mpr_textures(&ctx);
        let loads = app.mpr.as_ref().unwrap().texture_loads;
        reset_mpr_counts(&mut app);
        let release = egui::pos2(start.x, y);
        app.process_early_input(
            &[pointer_button(release, egui::PointerButton::Primary, false)],
            ms(60),
            &ctx,
        );
        assert!(app.pointer_gesture.is_none());
        let mpr = app.mpr.as_ref().unwrap();
        assert_eq!(mpr.plane_builds, [0, 0, 0]);
        assert_eq!(mpr.view.nearest_voxel(), voxel);
        (
            builds_per_packet,
            loads,
            voxel,
            remainder,
            info,
            session_slice,
        )
    };

    let (one_builds, one_loads, one_voxel, one_rem, one_info, one_session) =
        run_drag("kddv-test-n11a-batch-one", &[20]);
    assert_eq!(one_builds, vec![[0, 1, 0]]);
    assert_eq!(one_loads, [0, 1, 0]);
    assert!(one_rem.abs() < 1e-3, "remainder {one_rem}");

    let (split_builds, split_loads, split_voxel, split_rem, split_info, split_session) =
        run_drag("kddv-test-n11a-batch-split", &[1, 4, 10, 5]);
    for builds in &split_builds {
        assert!(builds[MprProjection::Sagittal.index()] <= 1);
        assert_eq!(builds[MprProjection::Axial.index()], 0);
        assert_eq!(builds[MprProjection::Coronal.index()], 0);
    }
    assert_eq!(split_loads, [0, 1, 0]);
    assert_eq!(split_voxel, one_voxel);
    assert!(close(split_rem, one_rem));
    assert_eq!(split_info, one_info);
    assert_eq!(split_session, one_session);

    // J/K at the same start and end position prepare the same final frame.
    let mut keys = mpr_app(&ctx, "kddv-test-n11a-keys", &synthetic, 2, false);
    let key_start = keys.mpr.as_ref().unwrap().view.nearest_voxel();
    assert_eq!(key_start[0] + 5, one_voxel[0]);
    assert_eq!(key_start[1], one_voxel[1]);
    assert_eq!(key_start[2], one_voxel[2]);
    for step in 0..5u64 {
        let at = ms(100 + step * 2);
        keys.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], at, &ctx);
        keys.process_early_input(&[release_key(egui::Key::K)], at + ms(1), &ctx);
    }
    assert_eq!(keys.mpr.as_ref().unwrap().view.nearest_voxel(), one_voxel);
    assert_eq!(keys.current_info_prefix().unwrap(), one_info);
    let key_session_slice = match &keys.state {
        ViewState::Directory(directory) => directory.session.shown().unwrap().position.slice,
        _ => panic!("directory expected"),
    };
    assert_eq!(key_session_slice, one_session);
}

#[test]
fn n11a_return_to_shown_plane_in_one_packet_builds_nothing() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([20, 10, 8]);
    let mut app = mpr_app(&ctx, "kddv-test-n11a-return", &synthetic, 2, false);
    let geometry = app.view_geometry.expect("geometry");
    let start = geometry.area.center();
    let threshold = slice_drag_threshold(f64::from(geometry.area.height()), 20) as f32;
    let step = threshold * 0.25;
    let start_voxel = app.mpr.as_ref().unwrap().view.nearest_voxel();
    let start_info = app.current_info_prefix().unwrap();
    let mut events = vec![
        pointer_moved(start),
        pointer_button(start, egui::PointerButton::Primary, true),
    ];
    let mut y = start.y;
    for _ in 0..12 {
        y += step;
        events.push(pointer_moved(egui::pos2(start.x, y)));
    }
    for _ in 0..12 {
        y -= step;
        events.push(pointer_moved(egui::pos2(start.x, y)));
    }
    events.push(pointer_button(
        egui::pos2(start.x, y),
        egui::PointerButton::Primary,
        false,
    ));
    reset_mpr_counts(&mut app);
    app.process_early_input(&events, ms(1), &ctx);
    app.ensure_mpr_textures(&ctx);
    let mpr = app.mpr.as_ref().unwrap();
    assert_eq!(mpr.plane_builds, [0, 0, 0]);
    assert_eq!(mpr.texture_loads, [0, 0, 0]);
    assert_eq!(mpr.view.nearest_voxel(), start_voxel);
    assert!(app.pointer_gesture.is_none());
    assert_eq!(app.current_info_prefix().unwrap(), start_info);
}

#[test]
fn n11a_boundary_reversal_keeps_no_debt_and_matches_split_packets() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([6, 4, 3]);
    let run = |name: &str, chunks: &[usize]| {
        let mut app = mpr_app(&ctx, name, &synthetic, 1, false);
        // Six planes use the minimum divisor of eight: 80 / 8 = 10 points.
        set_view_area_height(&mut app, 80.0);
        assert!(app.mpr_scroll(-1, 100));
        app.flush_mpr_target();
        let geometry = app.view_geometry.expect("geometry");
        let start = geometry.area.center();
        let threshold = slice_drag_threshold(f64::from(geometry.area.height()), 6) as f32;
        assert!((threshold - 10.0).abs() < 1e-5);
        let start_voxel = app.mpr.as_ref().unwrap().view.nearest_voxel();
        assert_eq!(start_voxel[0], 0);
        let dys = [7.0_f32, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, -7.0, -7.0];
        let mut y = start.y;
        let mut cursor = 0usize;
        let mut builds_per_packet = Vec::new();
        for (packet, &count) in chunks.iter().enumerate() {
            let mut events = Vec::new();
            if packet == 0 {
                events.push(pointer_moved(start));
                events.push(pointer_button(start, egui::PointerButton::Primary, true));
            }
            for _ in 0..count {
                y += dys[cursor];
                cursor += 1;
                events.push(pointer_moved(egui::pos2(start.x, y)));
            }
            reset_mpr_counts(&mut app);
            app.process_early_input(&events, ms(10 + packet as u64), &ctx);
            builds_per_packet.push(app.mpr.as_ref().unwrap().plane_builds);
        }
        assert_eq!(cursor, dys.len());
        let mpr = app.mpr.as_ref().unwrap();
        let voxel = mpr.view.nearest_voxel();
        let remainder = match app.pointer_gesture {
            Some(PointerGesture::Scroll { remainder, .. }) => remainder,
            other => panic!("expected scroll gesture, got {other:?}"),
        };
        assert_eq!(voxel[0], start_voxel[0] + 4);
        assert_eq!(voxel[1], start_voxel[1]);
        assert_eq!(voxel[2], start_voxel[2]);
        assert!(close(remainder, -4.0), "remainder {remainder}");
        (builds_per_packet, voxel, remainder)
    };

    let (one_builds, one_voxel, one_rem) = run("kddv-test-n11a-boundary-one", &[10]);
    assert!(one_builds
        .iter()
        .all(|builds| builds[MprProjection::Sagittal.index()] <= 1));

    let (split_builds, split_voxel, split_rem) = run("kddv-test-n11a-boundary-split", &[4, 4, 2]);
    for builds in &split_builds {
        assert!(builds[MprProjection::Sagittal.index()] <= 1);
        assert_eq!(builds[MprProjection::Axial.index()], 0);
        assert_eq!(builds[MprProjection::Coronal.index()], 0);
    }
    assert_eq!(split_voxel, one_voxel);
    assert!(close(split_rem, one_rem));
}

#[test]
fn n11a_triptych_batch_builds_only_changed_panel_and_keeps_pointer_capture() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([20, 10, 8]);
    let mut app = mpr_app(&ctx, "kddv-test-n11a-triptych", &synthetic, 2, true);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    let geometries = app.mpr.as_ref().unwrap().panel_geometries;
    let sagittal_area = geometries[MprProjection::Sagittal.index()]
        .expect("sagittal area")
        .area;
    let coronal_center = geometries[MprProjection::Coronal.index()]
        .expect("coronal area")
        .area
        .center();
    let start = sagittal_area.center();
    let threshold = slice_drag_threshold(f64::from(sagittal_area.height()), 20) as f32;
    let step = threshold * 0.25;
    let start_voxel = app.mpr.as_ref().unwrap().view.nearest_voxel();
    let mut events = vec![
        pointer_moved(start),
        pointer_button(start, egui::PointerButton::Primary, true),
    ];
    let mut y = start.y;
    for _ in 0..20 {
        y += step;
        events.push(pointer_moved(egui::pos2(coronal_center.x, y)));
    }
    reset_mpr_counts(&mut app);
    app.process_early_input(&events, ms(1), &ctx);
    app.ensure_mpr_textures(&ctx);
    let mpr = app.mpr.as_ref().unwrap();
    assert_eq!(mpr.plane_builds, [0, 1, 0]);
    assert_eq!(mpr.texture_loads, [0, 1, 0]);
    assert_eq!(mpr.view.active_projection(), MprProjection::Sagittal);
    assert_eq!(mpr.pointer_panel, Some(MprProjection::Sagittal));
    assert_eq!(
        mpr.view.nearest_voxel(),
        [start_voxel[0] + 5, start_voxel[1], start_voxel[2]]
    );
    assert_eq!(app.view_geometry.unwrap().area, sagittal_area);
    reset_mpr_counts(&mut app);
    let release = egui::pos2(coronal_center.x, y);
    app.process_early_input(
        &[pointer_button(release, egui::PointerButton::Primary, false)],
        ms(2),
        &ctx,
    );
    assert!(app.pointer_gesture.is_none());
    let mpr = app.mpr.as_ref().unwrap();
    assert_eq!(mpr.pointer_panel, None);
    assert_eq!(mpr.plane_builds, [0, 0, 0]);
}

#[test]
fn n11a_restore_gesture_panel_works_for_all_three_columns_with_one_build() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([12, 10, 8]);
    for captured in MprProjection::ALL {
        let mut app = mpr_app(
            &ctx,
            &format!("kddv-test-n11a-restore-{}", captured.index()),
            &synthetic,
            2,
            true,
        );
        let geometries = app.mpr.as_ref().unwrap().panel_geometries;
        let geometry = geometries[captured.index()].expect("panel geometry");
        let start_voxel = app.mpr.as_ref().unwrap().view.nearest_voxel();
        let other = MprProjection::ALL[(captured.index() + 1) % 3];
        {
            let mpr = app.mpr.as_mut().unwrap();
            mpr.view.set_active_projection(other);
            mpr.pointer_panel = Some(captured);
        }
        app.view_geometry = Some(geometry);
        let start = geometry.area.center();
        app.pointer_gesture = Some(PointerGesture::Scroll {
            last_y: f64::from(start.y),
            remainder: 0.0,
        });
        let dimension = app.mpr.as_ref().unwrap().view.plane_dimension(captured);
        let threshold = slice_drag_threshold(f64::from(geometry.area.height()), dimension) as f32;
        let per_move = threshold * 0.25;
        let mut y = start.y;
        let mut events = Vec::new();
        for _ in 0..8 {
            y += per_move;
            events.push(pointer_moved(egui::pos2(start.x, y)));
        }
        reset_mpr_counts(&mut app);
        app.process_early_input(&events, ms(1), &ctx);
        app.ensure_mpr_textures(&ctx);
        let mpr = app.mpr.as_ref().unwrap();
        assert_eq!(mpr.view.active_projection(), captured);
        assert_eq!(mpr.pointer_panel, Some(captured));
        assert_eq!(app.view_geometry.unwrap().area, geometry.area);
        let axis = mpr.view.volume.geometry.plane_fixed_axis(captured.kind());
        let after = mpr.view.nearest_voxel();
        assert_eq!(after[axis], start_voxel[axis] + 2);
        for index in 0..3 {
            if index != axis {
                assert_eq!(after[index], start_voxel[index]);
            }
        }
        for projection in MprProjection::ALL {
            let expected = if projection == captured { 1 } else { 0 };
            assert_eq!(
                mpr.plane_builds[projection.index()],
                expected,
                "{captured:?} build {projection:?}"
            );
            assert_eq!(
                mpr.texture_loads[projection.index()],
                expected,
                "{captured:?} texture {projection:?}"
            );
        }
    }
}

#[test]
fn n11a_release_and_focus_loss_commit_final_step_and_ignore_later_moves() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([20, 10, 8]);
    let mut app = mpr_app(&ctx, "kddv-test-n11a-release-focus", &synthetic, 2, false);
    let geometry = app.view_geometry.expect("geometry");
    let start = geometry.area.center();
    let threshold = slice_drag_threshold(f64::from(geometry.area.height()), 20) as f32;
    let step = threshold * 0.25;
    let start_voxel = app.mpr.as_ref().unwrap().view.nearest_voxel();
    let mut y = start.y;
    let mut events = vec![
        pointer_moved(start),
        pointer_button(start, egui::PointerButton::Primary, true),
    ];
    for _ in 0..8 {
        y += step;
        events.push(pointer_moved(egui::pos2(start.x, y)));
    }
    reset_mpr_counts(&mut app);
    app.process_early_input(&events, ms(1), &ctx);
    let after_move = app.mpr.as_ref().unwrap().view.nearest_voxel();
    assert_eq!(after_move[0], start_voxel[0] + 2);
    assert_eq!(app.mpr.as_ref().unwrap().plane_builds, [0, 1, 0]);

    reset_mpr_counts(&mut app);
    app.process_early_input(
        &[pointer_button(
            egui::pos2(start.x, y),
            egui::PointerButton::Primary,
            false,
        )],
        ms(2),
        &ctx,
    );
    assert!(app.pointer_gesture.is_none());
    assert_eq!(app.mpr.as_ref().unwrap().view.nearest_voxel(), after_move);
    assert_eq!(app.mpr.as_ref().unwrap().plane_builds, [0, 0, 0]);

    reset_mpr_counts(&mut app);
    app.process_early_input(
        &[pointer_moved(egui::pos2(start.x, y + 10.0 * threshold))],
        ms(3),
        &ctx,
    );
    assert_eq!(app.mpr.as_ref().unwrap().view.nearest_voxel(), after_move);
    assert_eq!(app.mpr.as_ref().unwrap().plane_builds, [0, 0, 0]);

    let mut y2 = start.y;
    let mut focus_events = vec![pointer_button(start, egui::PointerButton::Primary, true)];
    for _ in 0..8 {
        y2 += step;
        focus_events.push(pointer_moved(egui::pos2(start.x, y2)));
    }
    y2 += step * 4.0;
    focus_events.push(pointer_moved(egui::pos2(start.x, y2)));
    focus_events.push(egui::Event::WindowFocused(false));
    reset_mpr_counts(&mut app);
    app.process_early_input(&focus_events, ms(4), &ctx);
    let after_focus = app.mpr.as_ref().unwrap().view.nearest_voxel();
    assert_eq!(after_focus[0], after_move[0] + 3);
    assert_eq!(app.mpr.as_ref().unwrap().plane_builds, [0, 1, 0]);
    assert!(app.pointer_gesture.is_none());
    reset_mpr_counts(&mut app);
    app.process_early_input(
        &[pointer_moved(egui::pos2(start.x, y2 + 10.0 * threshold))],
        ms(5),
        &ctx,
    );
    assert_eq!(app.mpr.as_ref().unwrap().view.nearest_voxel(), after_focus);
    assert_eq!(app.mpr.as_ref().unwrap().plane_builds, [0, 0, 0]);
}

#[test]
fn n11a_tool_command_flushes_pending_drag_and_f5_cancels_deferred_target() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([20, 10, 8]);
    let mut app = mpr_app(&ctx, "kddv-test-n11a-command", &synthetic, 2, false);
    let geometry = app.view_geometry.expect("geometry");
    let start = geometry.area.center();
    let threshold = slice_drag_threshold(f64::from(geometry.area.height()), 20) as f32;
    let step = threshold * 0.25;
    let start_voxel = app.mpr.as_ref().unwrap().view.nearest_voxel();
    let mut y = start.y;
    let mut events = vec![
        pointer_moved(start),
        pointer_button(start, egui::PointerButton::Primary, true),
    ];
    for _ in 0..8 {
        y += step;
        events.push(pointer_moved(egui::pos2(start.x, y)));
    }
    events.push(press(egui::Key::D, Some(egui::Key::D)));
    reset_mpr_counts(&mut app);
    app.process_early_input(&events, ms(1), &ctx);
    let target = app.mpr.as_ref().unwrap().view.nearest_voxel();
    assert_eq!(target[0], start_voxel[0] + 2);
    let mpr = app.mpr.as_ref().unwrap();
    assert_eq!(mpr.plane_builds, [0, 1, 0]);
    let tool = app.active_tool.as_ref().expect("cross ruler active");
    assert_eq!(tool.kind, ToolKind::CrossRuler);
    assert_eq!(Some(tool.key), app.current_frame_key());
    let expected_geometry = app
        .mpr
        .as_ref()
        .unwrap()
        .view
        .oblique_plane(MprProjection::Sagittal)
        .expect("sagittal plane")
        .identity();
    assert_eq!(
        tool.key,
        FrameKey::Mpr {
            generation: 0,
            series: 0,
            geometry: expected_geometry,
        }
    );
    assert_eq!(
        app.mpr
            .as_ref()
            .unwrap()
            .view
            .plane_index(MprProjection::Sagittal),
        target[0]
    );

    if let Some(mpr) = app.mpr.as_mut() {
        assert!(mpr.view.scroll_active(1, 1));
    }
    app.process_early_input(&[press(egui::Key::F5, Some(egui::Key::F5))], ms(2), &ctx);
    assert!(app.mpr.is_none());
    assert!(app.mpr_pending.is_none());
    assert!(matches!(app.state, ViewState::Picker));
}
