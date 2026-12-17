use super::*;
use kddv_native::mpr_orientation::{MprOrientation, PlaneGeometryKey};
use kddv_native::mpr_view::MprLayout;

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
            ViewState::Directory(directory) => directory.session().shown().unwrap().position.slice,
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
        ViewState::Directory(directory) => directory.session().shown().unwrap().position.slice,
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

fn n12d_scroll_deliver_2d(
    app: &mut KddvApp,
    ctx: &egui::Context,
    synthetic: &Synthetic,
    now: Duration,
) {
    let (id, slice) = match &app.state {
        ViewState::Directory(directory) => {
            let id = directory
                .session()
                .outstanding_id()
                .expect("N12d 2D decode request");
            (id, directory.session().requested_position().slice)
        }
        _ => panic!("N12d 2D directory expected"),
    };
    let image = synthetic.image_with_instance(slice, Some(slice as i64 + 1));
    app.finish_decode(
        ctx,
        now,
        DecodeResponse {
            generation: app.generation,
            id,
            result: Ok(image),
        },
    );
    match &app.state {
        ViewState::Directory(directory) => assert_eq!(
            directory
                .session()
                .shown()
                .expect("shown frame")
                .position
                .slice,
            slice
        ),
        _ => panic!("N12d 2D directory expected"),
    }
}

#[test]
fn n12d_2d_drag_and_keys_scroll_same_route_and_final_frame() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([24, 16, 30]);
    let slices = 30;
    let route = [1, 1, 1, 1, 1, -1, -1, 1, 1, 1];
    let net: i32 = route.iter().sum();
    let run = |input: &str| -> (usize, usize, String, Vec<u8>, u64, u64, u64) {
        let name = format!("kddv-test-n12d-2d-{input}");
        let loader = MprLoader::spawn_with_reader(&name, || {}, synthetic.reader()).unwrap();
        let mut app = app_with_mpr_loader(&ctx, &synthetic, false, slices / 2, loader);
        let geometry = app.view_geometry.expect("2D geometry");
        let threshold = slice_drag_threshold(f64::from(geometry.area.height()), slices);
        assert!((threshold - 20.0).abs() < 1e-9, "threshold {threshold}");
        let start = geometry.area.center();
        let mut y = start.y;
        let mut events_total = 0u64;
        let mut nav_total = 0u64;
        let mut updates = 0u64;
        if input == "drag" {
            app.process_early_input(
                &[
                    pointer_moved(start),
                    pointer_button(start, egui::PointerButton::Primary, true),
                ],
                ms(0),
                &ctx,
            );
            events_total += 2;
        }
        for (index, direction) in route.iter().copied().enumerate() {
            let now = ms(100 + index as u64 * 20);
            let before = requested_position(&app).slice;
            let events: Vec<egui::Event> = if input == "drag" {
                let mut batch = Vec::with_capacity(4);
                for _ in 0..4 {
                    y += direction as f32 * (threshold as f32 / 4.0);
                    batch.push(pointer_moved(egui::pos2(start.x, y)));
                }
                batch
            } else {
                let key = if direction > 0 {
                    egui::Key::K
                } else {
                    egui::Key::J
                };
                vec![press(key, Some(key))]
            };
            app.process_early_input(&events, now, &ctx);
            let after = requested_position(&app).slice;
            assert_eq!(
                after as i64,
                before as i64 + i64::from(direction),
                "2D route step {index}"
            );
            n12d_scroll_deliver_2d(&mut app, &ctx, &synthetic, now);
            updates += 1;
            if input == "drag" {
                events_total += events.len() as u64;
                nav_total += events.len() as u64;
            } else {
                events_total += 1;
                nav_total += 1;
                let key = if direction > 0 {
                    egui::Key::K
                } else {
                    egui::Key::J
                };
                app.process_early_input(&[release_key(key)], now + ms(1), &ctx);
                events_total += 1;
                assert_eq!(requested_position(&app).slice, after);
            }
        }
        if input == "drag" {
            let release =
                pointer_button(egui::pos2(start.x, y), egui::PointerButton::Primary, false);
            app.process_early_input(&[release], ms(400), &ctx);
            events_total += 1;
            assert!(app.pointer_gesture.is_none());
        }
        let requested = requested_position(&app).slice;
        let shown = match &app.state {
            ViewState::Directory(directory) => {
                directory
                    .session()
                    .shown()
                    .expect("final shown")
                    .position
                    .slice
            }
            _ => panic!("N12d 2D directory expected"),
        };
        assert_eq!(requested, shown);
        (
            requested,
            shown,
            app.current_info_prefix().expect("final info"),
            shown_pixels(&app),
            events_total,
            nav_total,
            updates,
        )
    };
    let drag = run("drag");
    let keys = run("keys");
    let expected_final = (slices / 2) as i32 + net;
    assert_eq!(drag.0, expected_final as usize);
    assert_eq!(keys.0, expected_final as usize);
    assert_eq!(drag.0, keys.0);
    assert_eq!(drag.1, keys.1);
    assert_eq!(drag.2, keys.2);
    assert_eq!(drag.3, keys.3);
    assert_eq!(drag.6, route.len() as u64);
    assert_eq!(keys.6, route.len() as u64);
    assert_eq!(drag.4, 43);
    assert_eq!(keys.4, 20);
    assert_eq!(drag.5, 40);
    assert_eq!(keys.5, 10);
}

fn n12d_scroll_render_single(ctx: &egui::Context, app: &mut KddvApp) {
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
fn n12d_mpr_drag_and_keys_scroll_same_route_for_layouts_and_oblique() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([24, 24, 30]);
    let slices = 30;
    let route = [1, 1, 1, 1, -1, -1, 1, 1, 1];
    #[derive(Debug, PartialEq)]
    struct FinalState {
        active: MprProjection,
        point: [f64; 3],
        voxel: [usize; 3],
        orientation: Option<MprOrientation>,
        cameras: [Camera; 3],
        camera: Camera,
        plane_keys: [Option<PlaneGeometryKey>; 3],
        source_slice: Option<usize>,
    }
    for layout in [MprLayout::Single, MprLayout::Triptych] {
        for oblique in [false, true] {
            let run = |input: &str| -> (FinalState, u64, u64, u64, [u64; 3], [u64; 3]) {
                let name = format!(
                    "kddv-test-n12d-mpr-{}-{}-{input}",
                    if layout.is_triptych() {
                        "triptych"
                    } else {
                        "single"
                    },
                    if oblique { "oblique" } else { "straight" }
                );
                let mut app = mpr_app(&ctx, &name, &synthetic, slices / 2, layout.is_triptych());
                if oblique {
                    let mpr = app.mpr.as_mut().expect("mpr");
                    assert!(mpr.view.rotate_active(30.0));
                }
                app.process_early_input(
                    &[press(egui::Key::Tab, Some(egui::Key::Tab))],
                    ms(0),
                    &ctx,
                );
                app.ensure_mpr_textures(&ctx);
                assert_eq!(
                    app.mpr.as_ref().expect("mpr").view.active_projection(),
                    MprProjection::Coronal
                );
                if layout.is_triptych() {
                    let (geometries, active, showed) =
                        render_triptych(&ctx, &mut app, egui::vec2(900.0, 720.0));
                    assert!(geometries.iter().all(Option::is_some));
                    assert!(showed);
                    app.view_geometry = Some(active.expect("active panel geometry"));
                } else {
                    n12d_scroll_render_single(&ctx, &mut app);
                }
                set_view_area_height(&mut app, 480.0);
                if let Some(mpr) = app.mpr.as_mut() {
                    for geometry in mpr.panel_geometries.iter_mut().flatten() {
                        geometry.area = egui::Rect::from_min_size(
                            geometry.area.min,
                            egui::vec2(geometry.area.width(), 480.0),
                        );
                    }
                }
                assert_eq!(
                    app.mpr.as_ref().expect("mpr").view.is_oblique(),
                    oblique,
                    "orientation mode"
                );
                let geometry = app.view_geometry.expect("MPR geometry");
                let active = app.mpr.as_ref().expect("mpr").view.active_projection();
                let dimension = app.mpr.as_ref().expect("mpr").view.plane_dimension(active);
                let threshold = slice_drag_threshold(f64::from(geometry.area.height()), dimension);
                assert!((threshold - 20.0).abs() < 1e-9, "threshold {threshold}");
                let start = geometry.area.center();
                let mut y = start.y;
                let mut events_total = 0u64;
                let mut nav_total = 0u64;
                let mut updates = 0u64;
                let mut builds_total = [0u64; 3];
                let mut loads_total = [0u64; 3];
                if input == "drag" {
                    app.process_early_input(
                        &[
                            pointer_moved(start),
                            pointer_button(start, egui::PointerButton::Primary, true),
                        ],
                        ms(0),
                        &ctx,
                    );
                    events_total += 2;
                }
                for (index, direction) in route.iter().copied().enumerate() {
                    let now = ms(100 + index as u64 * 20);
                    let before = app.mpr.as_ref().expect("mpr").view.point_patient();
                    let events: Vec<egui::Event> = if input == "drag" {
                        let mut batch = Vec::with_capacity(4);
                        for _ in 0..4 {
                            y += direction as f32 * (threshold as f32 / 4.0);
                            batch.push(pointer_moved(egui::pos2(start.x, y)));
                        }
                        batch
                    } else {
                        let key = if direction > 0 {
                            egui::Key::K
                        } else {
                            egui::Key::J
                        };
                        vec![press(key, Some(key))]
                    };
                    reset_mpr_counts(&mut app);
                    app.process_early_input(&events, now, &ctx);
                    let after = app.mpr.as_ref().expect("mpr").view.point_patient();
                    assert_ne!(after, before, "MPR route step {index}");
                    let mpr = app.mpr.as_ref().expect("mpr");
                    assert_eq!(mpr.plane_builds, [0, 0, 1], "builds step {index}");
                    let builds = mpr.plane_builds;
                    app.ensure_mpr_textures(&ctx);
                    let loads = app.mpr.as_ref().expect("mpr").texture_loads;
                    assert_eq!(loads, [0, 0, 1], "loads step {index}");
                    for axis in 0..3 {
                        builds_total[axis] += builds[axis];
                        loads_total[axis] += loads[axis];
                    }
                    updates += 1;
                    if input == "drag" {
                        events_total += events.len() as u64;
                        nav_total += events.len() as u64;
                    } else {
                        events_total += 1;
                        nav_total += 1;
                        let key = if direction > 0 {
                            egui::Key::K
                        } else {
                            egui::Key::J
                        };
                        reset_mpr_counts(&mut app);
                        app.process_early_input(&[release_key(key)], now + ms(1), &ctx);
                        events_total += 1;
                        let mpr = app.mpr.as_ref().expect("mpr");
                        assert_eq!(mpr.plane_builds, [0; 3]);
                        assert_eq!(mpr.texture_loads, [0; 3]);
                        assert_eq!(mpr.view.point_patient(), after);
                    }
                }
                if input == "drag" {
                    let release =
                        pointer_button(egui::pos2(start.x, y), egui::PointerButton::Primary, false);
                    reset_mpr_counts(&mut app);
                    app.process_early_input(&[release], ms(400), &ctx);
                    events_total += 1;
                    assert!(app.pointer_gesture.is_none());
                    assert_eq!(app.mpr.as_ref().expect("mpr").plane_builds, [0; 3]);
                }
                let mpr = app.mpr.as_ref().expect("mpr");
                let final_state = FinalState {
                    active: mpr.view.active_projection(),
                    point: mpr.view.point_patient(),
                    voxel: mpr.view.nearest_voxel(),
                    orientation: mpr.view.orientation().cloned(),
                    cameras: mpr.cameras,
                    camera: app.camera(),
                    plane_keys: MprProjection::ALL.map(|projection| {
                        Some(
                            mpr.view
                                .oblique_plane(projection)
                                .expect("final plane")
                                .identity(),
                        )
                    }),
                    source_slice: match &app.state {
                        ViewState::Directory(directory) => directory
                            .session()
                            .shown()
                            .map(|shown| shown.position.slice),
                        _ => None,
                    },
                };
                (
                    final_state,
                    events_total,
                    nav_total,
                    updates,
                    builds_total,
                    loads_total,
                )
            };
            let drag = run("drag");
            let keys = run("keys");
            assert_eq!(drag.0, keys.0, "final state");
            assert_eq!(drag.0.active, MprProjection::Coronal);
            assert_eq!(drag.3, route.len() as u64);
            assert_eq!(keys.3, route.len() as u64);
            let expected_builds = [0, 0, route.len() as u64];
            assert_eq!(drag.4, expected_builds);
            assert_eq!(drag.5, expected_builds);
            assert_eq!(keys.4, expected_builds);
            assert_eq!(keys.5, expected_builds);
            assert_eq!(drag.1, 2 + 4 * route.len() as u64 + 1);
            assert_eq!(keys.1, 2 * route.len() as u64);
            assert_eq!(drag.2, 4 * route.len() as u64);
            assert_eq!(keys.2, route.len() as u64);
        }
    }
}
