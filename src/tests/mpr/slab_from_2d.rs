//! N17j: thick slab entry directly from ordinary 2D, exact source
//! geometry, refusals, series/generation changes and return to the
//! corresponding real frame.

use super::*;
use kddv_native::mpr_orientation::PlanePath;
use kddv_native::mpr_slab::{SlabProjection, SlabSpec};
use kddv_native::mpr_view::MprSlabMode;
use kddv_native::slice_geometry::SliceStack;
use std::sync::{Condvar, Mutex};

fn press_key(app: &mut KddvApp, ctx: &egui::Context, key: egui::Key, at: u64) {
    app.process_early_input(&[press(key, Some(key))], ms(at), ctx);
    if key == egui::Key::X {
        app.process_early_input(&[release_key(key)], ms(at), ctx);
    }
}

fn wait_for_slab_entry(app: &mut KddvApp, ctx: &egui::Context) -> bool {
    for step in 0..1200 {
        app.poll_mpr(ctx, ms(1000 + step));
        let ready = app.mpr_pending.is_none()
            && app
                .mpr
                .as_ref()
                .is_some_and(|mpr| !mpr.slab_pending() && mpr.active_pane().is_some());
        if ready {
            app.flush_mpr_target();
            app.ensure_mpr_textures(ctx);
            app.poll_mpr(ctx, ms(2000 + step));
            app.flush_mpr_target();
            app.ensure_mpr_textures(ctx);
            return true;
        }
        if app.mpr.is_none() && app.mpr_pending.is_none() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    false
}

fn wait_for_slab_update(app: &mut KddvApp, ctx: &egui::Context) {
    for step in 0..800 {
        app.poll_mpr(ctx, ms(3000 + step));
        if !app.mpr.as_ref().is_some_and(|mpr| mpr.slab_pending()) {
            app.flush_mpr_target();
            app.ensure_mpr_textures(ctx);
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("slab update did not finish");
}

fn open_slab_choice(app: &mut KddvApp, ctx: &egui::Context, at: &mut u64, mode: egui::Key) {
    assert!(app.open_layer_menu(ms(*at)));
    *at += 1;
    assert!(app.slab_entry_dialog.is_some());
    press_key(app, ctx, mode, *at);
    *at += 1;
    press_key(app, ctx, egui::Key::Enter, *at);
    *at += 1;
}

fn close3(left: [f64; 3], right: [f64; 3], tolerance: f64) -> bool {
    (0..3).all(|axis| (left[axis] - right[axis]).abs() <= tolerance)
}

#[test]
fn n17j_entry_from_edges_and_middle_preserves_exact_source_view_and_returns() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([7, 6, 5]);
    let series = synthetic.series(false);
    let stack = SliceStack::from_series(&series).expect("stack");
    for shown_slice in [0usize, 2, 4] {
        let loader = MprLoader::spawn_with_reader(
            &format!("kddv-test-n17j-entry-{shown_slice}"),
            || {},
            synthetic.reader(),
        )
        .unwrap();
        let mut app = app_with_mpr_loader(&ctx, &synthetic, false, shown_slice, loader);
        assert!(app.zoom_camera(1, 3));
        assert!(app.pan_camera(1, -1, 1));
        let geometry = app.view_geometry.expect("geometry");
        let spacing = app.current_image_ref().unwrap().pixel_spacing();
        let center_pixel = app
            .visible_image_center_pixel(spacing, geometry)
            .expect("visible center");
        let frame_plane = &stack.frames[shown_slice];
        let expected_point = frame_plane
            .pixel_to_patient(center_pixel[0], center_pixel[1])
            .expect("patient center");
        let source_info = app.current_info_prefix();
        let source_hu = app.current_image_ref().unwrap().hu().to_vec();
        let source_key = app.current_frame_key();
        let camera_before = app.camera();
        let window_before = app.current_window_values();

        let mut at = 10u64;
        open_slab_choice(&mut app, &ctx, &mut at, egui::Key::Num2);
        assert!(app.slab_entry_dialog.is_none());
        assert!(app.mpr_pending.is_some());
        assert!(app.mpr.is_none());
        // Loading does not disturb the visible 2D frame.
        assert_eq!(app.current_image_ref().unwrap().hu(), source_hu.as_slice());
        assert_eq!(app.camera(), camera_before);
        assert_eq!(app.current_window_values(), window_before);
        assert!(wait_for_slab_entry(&mut app, &ctx));

        let mpr = app.mpr.as_ref().expect("slab mpr");
        assert_eq!(mpr.view.active_projection(), MprProjection::Axial);
        assert_eq!(mpr.layout, kddv_native::mpr_view::MprLayout::Single);
        assert_eq!(mpr.view.slab_mode(), MprSlabMode::Average);
        assert_eq!(mpr.view.slab_thickness_mm(), 10.0);
        assert_eq!(mpr.view.key.generation, 0);
        assert_eq!(mpr.view.key.series, 0);
        assert!(close3(mpr.view.point_patient(), expected_point, 1e-9));
        let plane = mpr
            .view
            .oblique_plane(MprProjection::Axial)
            .expect("axial plane");
        assert_eq!(plane.path, PlanePath::SourceFrame(shown_slice));
        assert!(!plane.interpolated);
        assert!(close3(plane.position, frame_plane.position, 1e-9));
        assert!(close3(plane.column_dir, frame_plane.column_dir, 1e-9));
        assert!(close3(plane.row_dir, frame_plane.row_dir, 1e-9));
        assert!((plane.point_pixel[0] - center_pixel[0]).abs() <= 1e-9);
        assert!((plane.point_pixel[1] - center_pixel[1]).abs() <= 1e-9);
        assert_eq!(
            mpr.shown_slab_spec(),
            Some(SlabSpec {
                projection: SlabProjection::Average,
                thickness_mm: 10.0,
            })
        );
        let info = app.current_info_prefix().expect("info");
        assert!(info.contains("Среднее · 10 мм"));
        assert!(info.contains(&format!(
            "Исх. срез {}/{}",
            shown_slice + 1,
            synthetic.slices()
        )));
        assert_eq!(app.camera(), camera_before);
        assert_eq!(app.current_window_values(), window_before);
        assert_eq!(
            app.mpr.as_ref().unwrap().view.key.series,
            0,
            "series must be preserved"
        );
        assert_same_hu(app.current_image_ref().unwrap(), &expected_slab_image(&app));
        assert!(app.current_frame_key().expect("slab key").is_slab());

        // V -> 1 returns to the matching real source frame with no movement.
        press_key(&mut app, &ctx, egui::Key::V, at);
        at += 1;
        assert!(app.view_route.chooser_open());
        press_key(&mut app, &ctx, egui::Key::Num1, at);
        assert!(app.mpr.is_none());
        assert!(app.mpr_pending.is_none());
        assert_eq!(app.current_image_ref().unwrap().hu(), source_hu.as_slice());
        assert_eq!(app.current_info_prefix(), source_info);
        assert_eq!(app.current_frame_key(), source_key);
        assert_eq!(app.camera(), camera_before);
        assert_eq!(app.current_window_values(), window_before);
        if let ViewState::Directory(directory) = &app.state {
            assert_eq!(
                directory.session().shown().unwrap().position.slice,
                shown_slice
            );
        }
    }
}

#[test]
fn n17j_oblique_source_plane_and_unsupported_geometry_refusal() {
    let ctx = egui::Context::default();
    let orientation = [0.6, 0.8, 0.0, -0.8, 0.6, 0.0];
    let synthetic = Synthetic::anisotropic([7, 6, 5]).with_orientation(orientation);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n17j-oblique", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 2, loader);
    let series = synthetic.series(false);
    let stack = SliceStack::from_series(&series).expect("oblique stack");
    let frame_plane = stack.frames[2].clone();
    let geometry = app.view_geometry.expect("geometry");
    let spacing = app.current_image_ref().unwrap().pixel_spacing();
    let center_pixel = app
        .visible_image_center_pixel(spacing, geometry)
        .expect("visible center");
    let mut at = 10u64;
    open_slab_choice(&mut app, &ctx, &mut at, egui::Key::Num3);
    assert!(wait_for_slab_entry(&mut app, &ctx));
    let mpr = app.mpr.as_ref().expect("oblique slab mpr");
    let plane = mpr
        .view
        .oblique_plane(MprProjection::Axial)
        .expect("oblique source plane");
    assert_eq!(plane.path, PlanePath::SourceFrame(2));
    assert!(!plane.interpolated);
    assert!(close3(plane.column_dir, [0.6, 0.8, 0.0], 1e-9));
    assert!(close3(plane.row_dir, [-0.8, 0.6, 0.0], 1e-9));
    assert!(plane.column_dir[0].abs() < 0.99);
    assert!(close3(plane.position, frame_plane.position, 1e-9));
    assert!((plane.point_pixel[0] - center_pixel[0]).abs() <= 1e-9);
    assert!((plane.point_pixel[1] - center_pixel[1]).abs() <= 1e-9);
    assert!(plane.tilt_from_base_deg.abs() < 1e-6);
    assert!(app
        .current_info_prefix()
        .as_deref()
        .is_some_and(|info| info.contains("MIP · 10 мм")));
    assert_same_hu(app.current_image_ref().unwrap(), &expected_slab_image(&app));

    // One-slice series cannot supply exact volume/slab geometry: refusal is
    // reported synchronously and the 2D view/frame remain unchanged.
    let single = Synthetic::standard([4, 4, 1], [1.0, 1.0, 1.0]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n17j-single", || {}, single.reader()).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &single, false, 0, loader);
    let before_info = app.current_info_prefix();
    let before_hu = app.current_image_ref().unwrap().hu().to_vec();
    let before_camera = app.camera();
    let before_window = app.current_window_values();
    let mut at = 10u64;
    open_slab_choice(&mut app, &ctx, &mut at, egui::Key::Num2);
    assert!(app.slab_entry_dialog.is_none());
    assert!(app.mpr_pending.is_none());
    assert!(app.mpr.is_none());
    assert_eq!(app.current_info_prefix(), before_info);
    assert_eq!(app.current_image_ref().unwrap().hu(), before_hu.as_slice());
    assert_eq!(app.camera(), before_camera);
    assert_eq!(app.current_window_values(), before_window);
    let notice = app.mpr_notice.as_deref().expect("geometry refusal notice");
    assert!(notice.contains("Толстый слой из 2D недоступен"));
    assert!(notice.contains("не меньше двух срезов"));
}

#[test]
fn n17j_cancel_loading_memory_shortage_f5_and_series_switch() {
    let ctx = egui::Context::default();

    // Esc cancels volume loading without changing 2D.
    struct Gate {
        started: (Mutex<bool>, Condvar),
        release: (Mutex<bool>, Condvar),
    }
    let gate = Arc::new(Gate {
        started: (Mutex::new(false), Condvar::new()),
        release: (Mutex::new(false), Condvar::new()),
    });
    let gate_reader = Arc::clone(&gate);
    let synthetic = Synthetic::anisotropic([7, 6, 5]);
    let base = synthetic.reader();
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
        base(frame, cancel)
    });
    let loader = MprLoader::spawn_with_reader("kddv-test-n17j-cancel", || {}, reader).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 2, loader);
    let before_info = app.current_info_prefix();
    let before_hu = app.current_image_ref().unwrap().hu().to_vec();
    let before_camera = app.camera();
    let mut at = 10u64;
    open_slab_choice(&mut app, &ctx, &mut at, egui::Key::Num2);
    assert!(app.mpr_pending.is_some());
    for _ in 0..400 {
        if *gate.started.0.lock().unwrap() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(*gate.started.0.lock().unwrap());
    press_key(&mut app, &ctx, egui::Key::Escape, at);
    assert!(app.mpr_pending.is_none());
    assert!(app.mpr.is_none());
    *gate.release.0.lock().unwrap() = true;
    gate.release.1.notify_all();
    std::thread::sleep(Duration::from_millis(30));
    app.poll_mpr(&ctx, ms(100));
    assert!(app.mpr.is_none());
    assert!(app.mpr_pending.is_none());
    assert!(matches!(app.state, ViewState::Directory(_)));
    assert_eq!(app.current_info_prefix(), before_info);
    assert_eq!(app.current_image_ref().unwrap().hu(), before_hu.as_slice());
    assert_eq!(app.camera(), before_camera);
    assert!(app.mpr_notice.is_none());

    // Memory shortage refuses before publication and keeps the exact 2D view.
    let synthetic = Synthetic::anisotropic([7, 6, 5]);
    let tiny: MemorySource = Arc::new(|| MemorySnapshot {
        available_bytes: Some(kddv_native::memory::MIN_OS_UI_RESERVE_BYTES),
        ..Default::default()
    });
    let loader =
        MprLoader::spawn_with_resources("kddv-test-n17j-budget", || {}, synthetic.reader(), tiny)
            .unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 1, loader);
    let before_info = app.current_info_prefix();
    let before_hu = app.current_image_ref().unwrap().hu().to_vec();
    let before_camera = app.camera();
    let mut at = 10u64;
    open_slab_choice(&mut app, &ctx, &mut at, egui::Key::Num3);
    assert!(!wait_for_slab_entry(&mut app, &ctx));
    assert!(app.mpr.is_none());
    assert!(app.mpr_pending.is_none());
    assert!(matches!(app.state, ViewState::Directory(_)));
    assert_eq!(app.current_info_prefix(), before_info);
    assert_eq!(app.current_image_ref().unwrap().hu(), before_hu.as_slice());
    assert_eq!(app.camera(), before_camera);
    let notice = app.mpr_notice.as_deref().expect("budget notice");
    assert!(notice.contains("Толстый слой из 2D недоступен"));
    assert!(notice.contains("Бюджет MPR"));
    assert!(notice.contains("нужно не менее"));
    assert!(notice.contains("бюджет 0 МиБ"));

    // F5 clears a ready slab MPR and releases its volume.
    let synthetic = Synthetic::anisotropic([7, 6, 5]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n17j-f5", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 1, loader);
    let mut at = 10u64;
    open_slab_choice(&mut app, &ctx, &mut at, egui::Key::Num2);
    assert!(wait_for_slab_entry(&mut app, &ctx));
    let weak = Arc::downgrade(&app.mpr.as_ref().unwrap().view.volume);
    assert!(weak.upgrade().is_some());
    press_key(&mut app, &ctx, egui::Key::F5, at);
    assert!(app.mpr.is_none());
    assert!(app.mpr_pending.is_none());
    assert!(matches!(app.state, ViewState::Picker));
    assert!(weak.upgrade().is_none());

    // A series switch leaves the slab MPR and applies the normal 2D switch.
    let synthetic = Synthetic::anisotropic([5, 4, 4]);
    let first = synthetic.series(true);
    let mut second = synthetic.series(false);
    second.series_instance_uid = "series.2".into();
    second.series_number = Some(2);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n17j-series", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_series(&ctx, &synthetic, vec![first, second], 1, loader);
    let mut at = 10u64;
    open_slab_choice(&mut app, &ctx, &mut at, egui::Key::Num2);
    assert!(wait_for_slab_entry(&mut app, &ctx));
    assert!(app.mpr.is_some());
    let shift_period = key_event(
        egui::Key::Period,
        Some(egui::Key::Period),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_period], ms(at), &ctx);
    assert!(app.mpr.is_none());
    assert!(app.mpr_pending.is_none());
    assert!(app.pair.is_none());
    let requested = requested_position(&app);
    assert_eq!(requested.series, 1);
    assert_eq!(requested.slice, 0);
    let outstanding = current_outstanding(&app).expect("series 2 request");
    app.finish_decode(
        &ctx,
        ms(at + 1),
        DecodeResponse {
            generation: 0,
            id: outstanding,
            result: Ok(synthetic.image_with_instance(0, Some(1))),
        },
    );
    assert!(app.mpr.is_none());
    assert_eq!(
        app.current_image_ref().unwrap().hu(),
        synthetic.slice_hu(0).as_slice()
    );
}

#[test]
fn n17k3_source_hold_repeat_drag_and_cancel() {
    use egui::Key::{J, K, X};
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([7, 6, 9]);
    let loader = MprLoader::spawn_with_reader("n17k3", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 4, loader);
    let pos = app.view_geometry.unwrap().area.center();
    let down = |k| press(k, Some(k));
    app.process_early_input(&[down(X), down(K)], ms(10), &ctx);
    assert!(app.slab_entry_dialog.is_none());
    app.process_early_input(&[], ms(320), &ctx);
    app.process_early_input(&[release_key(X), release_key(K)], ms(321), &ctx);
    assert!(wait_for_slab_entry(&mut app, &ctx));
    let view = &app.mpr.as_ref().unwrap().view;
    assert_eq!(view.slab_mode(), MprSlabMode::Mip);
    assert_eq!(view.slab_thickness_mm(), 1.0);
    assert_eq!(view.nearest_voxel()[2], 4);
    app.process_early_input(&[pointer_moved(pos), down(X)], ms(2998), &ctx);
    app.process_early_input(&[pointer_moved(pos - egui::vec2(0.0, 3.0))], ms(2999), &ctx);
    app.process_early_input(
        &[pointer_moved(pos - egui::vec2(0.0, 12.0)), release_key(X)],
        ms(3000),
        &ctx,
    );
    assert_eq!(app.mpr.as_ref().unwrap().view.slab_thickness_mm(), 2.5);
    app.process_early_input(
        &[
            pointer_moved(pos),
            down(X),
            pointer_moved(pos + egui::vec2(0.0, 4.0)),
            pointer_moved(pos),
            release_key(X),
        ],
        ms(3005),
        &ctx,
    );
    assert!(app.mpr.as_ref().unwrap().slab_dialog.is_none());
    app.process_early_input(
        &[down(X), down(J), release_key(J), release_key(X)],
        ms(3010),
        &ctx,
    );
    let ui = app.mpr.as_ref().unwrap();
    assert_eq!(ui.view.slab_thickness_mm(), 2.0);
    assert_eq!(ui.view.nearest_voxel()[2], 4);
    assert!(ui.slab_dialog.is_none());
    for event in [egui::Event::WindowFocused(false), down(egui::Key::Escape)] {
        app.process_early_input(&[down(X)], ms(3020), &ctx);
        app.process_early_input(&[event], ms(3021), &ctx);
        app.process_early_input(&[release_key(X)], ms(3022), &ctx);
        assert!(app.mpr.as_ref().unwrap().slab_dialog.is_none());
    }
    app.process_early_input(&[down(X)], ms(3030), &ctx);
    app.process_early_input(&[down(egui::Key::F5)], ms(3031), &ctx);
    assert!(app.slab_hold.is_none());
    assert!(app.mpr.is_none());
}

#[test]
fn n17k2_continuous_source_scroll_preserves_progress_and_reverses() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([7, 6, 16]);
    let loader = MprLoader::spawn_with_reader("n17k2", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 2, loader);
    let mut at = 10;
    open_slab_choice(&mut app, &ctx, &mut at, egui::Key::Num3);
    assert!(wait_for_slab_entry(&mut app, &ctx));
    let before = app.mpr.as_ref().unwrap().slab_jobs_submitted;
    // No polling between inputs: even an already completed answer must survive.
    for _ in 0..4 {
        assert!(app.mpr_scroll(1, 1));
        app.flush_mpr_target();
    }
    assert_eq!(app.mpr.as_ref().unwrap().slab_jobs_submitted, before + 1);
    wait_for_slab_update(&mut app, &ctx);
    assert_eq!(app.mpr.as_ref().unwrap().slab_jobs_submitted, before + 2);
    assert_eq!(app.mpr.as_ref().unwrap().view.nearest_voxel()[2], 6);
    assert_same_hu(app.current_image_ref().unwrap(), &expected_slab_image(&app));
    for delta in [1, 1, -3] {
        assert!(app.mpr_scroll(delta, 1));
        app.flush_mpr_target();
    }
    wait_for_slab_update(&mut app, &ctx);
    assert_eq!(app.mpr.as_ref().unwrap().view.nearest_voxel()[2], 5);
    assert_same_hu(app.current_image_ref().unwrap(), &expected_slab_image(&app));
}

#[test]
fn axial_mip_drag_keeps_useful_work_across_bursts_and_partial_reversals() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([7, 6, 40]);
    let loader = MprLoader::spawn_with_reader("mip-drag", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 20, loader);
    let mut at = 10;
    open_slab_choice(&mut app, &ctx, &mut at, egui::Key::Num3);
    assert!(wait_for_slab_entry(&mut app, &ctx));
    let area = app.view_geometry.unwrap().area;
    let step = slice_drag_threshold(f64::from(area.height()), 40) as f32;
    let pos = |offset: f32| area.center() - egui::vec2(0.0, offset * step);
    let moved = |offset| pointer_moved(pos(offset));
    let button = |offset, down| pointer_button(pos(offset), egui::PointerButton::Primary, down);
    let ui = app.mpr.as_ref().unwrap();
    let submitted = ui.slab_jobs_submitted;
    let cancelled = ui.slab_jobs_cancelled;

    // Don't poll: even a completed reply for 23 must survive the corrections.
    app.process_early_input(&[button(0.0, true), moved(3.0)], ms(100), &ctx);
    app.process_early_input(&[moved(8.0)], ms(101), &ctx);
    app.process_early_input(&[moved(6.0)], ms(102), &ctx);
    assert!(app.mpr.as_ref().unwrap().has_deferred_slab_step());
    app.process_early_input(
        &[moved(1.0), moved(5.0), button(5.0, false), moved(9.0)],
        ms(103),
        &ctx,
    );
    let ui = app.mpr.as_ref().unwrap();
    assert_eq!(ui.view.active_plane_index(), 25);
    assert_eq!(ui.active_pane().unwrap().index, 20);
    assert_eq!(ui.slab_jobs_submitted, submitted + 1);
    assert_eq!(ui.slab_jobs_cancelled, cancelled);
    assert!(app.pointer_gesture.is_none());
    wait_for_slab_update(&mut app, &ctx);
    let ui = app.mpr.as_ref().unwrap();
    assert_eq!(ui.active_pane().unwrap().index, 25);
    assert_eq!(ui.slab_jobs_submitted, submitted + 2);
    assert_same_hu(app.current_image_ref().unwrap(), &expected_slab_image(&app));

    // Returning exactly to the pending plane removes the deferred target.
    // Moving past it must replace it, not display an overshooting result.
    app.process_early_input(&[button(0.0, true), moved(-3.0)], ms(110), &ctx);
    app.process_early_input(&[moved(-7.0)], ms(111), &ctx);
    app.process_early_input(&[moved(-3.0)], ms(112), &ctx);
    let ui = app.mpr.as_ref().unwrap();
    assert!(!ui.has_deferred_slab_step());
    assert_eq!(ui.slab_jobs_submitted, submitted + 3);
    app.process_early_input(&[moved(-1.0), button(-1.0, false)], ms(113), &ctx);
    wait_for_slab_update(&mut app, &ctx);
    let ui = app.mpr.as_ref().unwrap();
    assert_eq!(ui.slab_jobs_cancelled, cancelled + 1);
    assert_eq!(ui.active_pane().unwrap().index, 24);

    // Overshoot 39, reverse by 1.5 steps, carry half a step to the next packet.
    app.process_early_input(
        &[button(0.0, true), moved(18.0), moved(16.5)],
        ms(120),
        &ctx,
    );
    assert_eq!(app.mpr.as_ref().unwrap().view.active_plane_index(), 38);
    app.process_early_input(&[moved(16.0), button(16.0, false)], ms(121), &ctx);
    wait_for_slab_update(&mut app, &ctx);
    assert_eq!(app.mpr.as_ref().unwrap().active_pane().unwrap().index, 37);
    assert_same_hu(app.current_image_ref().unwrap(), &expected_slab_image(&app));
}

#[test]
fn slab_tab_cycle_keeps_inflight_steps_and_discards_reversed_targets() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([21, 21, 21]);
    let loader = MprLoader::spawn_with_reader("slab-cycle", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 10, loader);
    let mut at = 10;
    open_slab_choice(&mut app, &ctx, &mut at, egui::Key::Num3);
    assert!(wait_for_slab_entry(&mut app, &ctx));
    for axis in [
        MprProjection::Sagittal,
        MprProjection::Coronal,
        MprProjection::Axial,
    ] {
        app.handle_mpr_tab();
        wait_for_slab_update(&mut app, &ctx);
        let ui = app.mpr.as_ref().unwrap();
        assert_eq!(ui.active_projection(), axis);
        let start = ui.view.active_plane_index();
        let jobs = ui.slab_jobs_submitted;
        for _ in 0..3 {
            assert!(app.mpr_scroll(1, 1));
            app.flush_mpr_target();
        }
        assert_eq!(app.mpr.as_ref().unwrap().slab_jobs_submitted, jobs + 1);
        wait_for_slab_update(&mut app, &ctx);
        assert_eq!(app.mpr.as_ref().unwrap().slab_jobs_submitted, jobs + 2);
        for delta in [1, 1, -3] {
            assert!(app.mpr_scroll(delta, 1));
            app.flush_mpr_target();
        }
        wait_for_slab_update(&mut app, &ctx);
        assert_eq!(
            app.mpr.as_ref().unwrap().view.active_plane_index(),
            start + 2
        );
        assert_same_hu(app.current_image_ref().unwrap(), &expected_slab_image(&app));
    }
}

#[test]
fn n17j_scroll_then_return_maps_to_corresponding_real_frame() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([7, 6, 5]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n17j-scroll-return", || {}, synthetic.reader())
            .unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 2, loader);
    assert!(app.zoom_camera(1, 2));
    let camera_before = app.camera();
    let window_before = app.current_window_values();
    let mut at = 10u64;
    open_slab_choice(&mut app, &ctx, &mut at, egui::Key::Num3);
    assert!(wait_for_slab_entry(&mut app, &ctx));
    assert_eq!(app.camera(), camera_before);
    for step in 0..2 {
        press_key(&mut app, &ctx, egui::Key::K, at);
        at += 1;
        app.process_early_input(&[release_key(egui::Key::K)], ms(at), &ctx);
        at += 1;
        app.flush_mpr_target();
        wait_for_slab_update(&mut app, &ctx);
        if let ViewState::Directory(directory) = &app.state {
            assert_eq!(
                directory.session().shown().unwrap().position.slice,
                3 + step
            );
        }
    }
    assert_eq!(app.camera(), camera_before);
    press_key(&mut app, &ctx, egui::Key::V, at);
    at += 1;
    press_key(&mut app, &ctx, egui::Key::Num1, at);
    assert!(app.mpr.is_none());
    assert!(app.mpr_pending.is_none());
    assert_eq!(
        app.current_image_ref().unwrap().hu(),
        synthetic.slice_hu(4).as_slice()
    );
    assert_eq!(app.camera(), camera_before);
    assert_eq!(app.current_window_values(), window_before);
    if let ViewState::Directory(directory) = &app.state {
        assert_eq!(directory.session().shown().unwrap().position.slice, 4);
    }
}

#[test]
fn n17j_controls_mouse_dialog_and_help_search() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([7, 6, 5]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n17j-controls", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 1, loader);
    let mut at = 10u64;

    press_key(&mut app, &ctx, egui::Key::X, at);
    assert!(app.slab_hold.is_none());
    assert!(app.slab_entry_dialog.is_none());
    assert!(app.mpr_pending.is_none());

    // The header menu defaults to Average/10 mm; Esc cancels without loading.
    assert!(app.open_layer_menu(ms(at)));
    at += 1;
    let dialog = app.slab_entry_dialog.as_ref().expect("dialog");
    assert_eq!(dialog.mode, MprSlabMode::Average);
    assert_eq!(dialog.thickness_mm(), Some(10.0));
    press_key(&mut app, &ctx, egui::Key::Num3, at);
    at += 1;
    assert_eq!(
        app.slab_entry_dialog.as_ref().unwrap().mode,
        MprSlabMode::Mip
    );
    press_key(&mut app, &ctx, egui::Key::Escape, at);
    at += 1;
    assert!(app.slab_entry_dialog.is_none());
    assert!(app.mpr_pending.is_none());
    assert!(app.mpr.is_none());

    // Normal mode is rejected in the 2D entry dialog and keeps it open.
    assert!(app.open_layer_menu(ms(at)));
    at += 1;
    press_key(&mut app, &ctx, egui::Key::Num1, at);
    at += 1;
    press_key(&mut app, &ctx, egui::Key::Enter, at);
    at += 1;
    assert!(app.slab_entry_dialog.is_some());
    assert!(app
        .slab_entry_dialog
        .as_ref()
        .and_then(|dialog| dialog.error)
        .is_some_and(|error| error.contains("среднее или MIP")));
    assert!(app.mpr_pending.is_none());
    press_key(&mut app, &ctx, egui::Key::Escape, at);
    at += 1;

    // Fractional thickness through the same text field and keyboard.
    assert!(app.open_layer_menu(ms(at)));
    at += 1;
    app.slab_entry_dialog.as_mut().unwrap().thickness_text = "7.25".to_string();
    press_key(&mut app, &ctx, egui::Key::Num2, at);
    at += 1;
    press_key(&mut app, &ctx, egui::Key::Enter, at);
    at += 1;
    assert!(wait_for_slab_entry(&mut app, &ctx));
    assert!(app
        .current_info_prefix()
        .as_deref()
        .is_some_and(|info| info.contains("Среднее · 7.25 мм")));
    press_key(&mut app, &ctx, egui::Key::F5, at);
    assert!(matches!(app.state, ViewState::Picker));

    // Mouse dialog: open, choose MIP, preset 20 mm and Apply starts the same
    // entry request.
    let synthetic = Synthetic::anisotropic([7, 6, 5]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n17j-mouse", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 1, loader);
    assert!(app.open_layer_menu(ms(10)));
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 720.0));
    let modal = mpr_slab_modal_geometry(screen);
    let click = |events: Vec<egui::Event>, app: &mut KddvApp| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            },
            |ui| {
                let inside = ui.ctx().clone();
                app.draw_and_apply_slab_entry_dialog(&inside);
            },
        );
        output.textures_delta.clear();
    };
    let click_at = |pos: egui::Pos2, app: &mut KddvApp| {
        click(vec![pointer_moved(pos)], app);
        click(
            vec![
                pointer_moved(pos),
                pointer_button(pos, egui::PointerButton::Primary, true),
            ],
            app,
        );
        click(
            vec![
                pointer_moved(pos),
                pointer_button(pos, egui::PointerButton::Primary, false),
            ],
            app,
        );
    };
    // Warm up the modal layer before the first pointer click.
    click(Vec::new(), &mut app);
    let rendered_center = |id: egui::Id| {
        ctx.read_response(id)
            .expect("modal control rendered")
            .rect
            .center()
    };
    let mip_center = rendered_center(egui::Id::unique(("kddv-mpr-slab-mode", 2usize)));
    assert!(
        (mip_center - modal.mode_buttons[2].1.center()).length() < 1.0,
        "modal geometry must match the rendered control"
    );
    click_at(mip_center, &mut app);
    assert_eq!(
        app.slab_entry_dialog.as_ref().unwrap().mode,
        MprSlabMode::Mip
    );
    let preset_20 = rendered_center(egui::Id::unique(("kddv-mpr-slab-preset", 3usize)));
    click_at(preset_20, &mut app);
    assert_eq!(
        app.slab_entry_dialog.as_ref().unwrap().thickness_mm(),
        Some(20.0)
    );
    let apply_center = rendered_center(egui::Id::unique(("kddv-mpr-slab-button", 1u8)));
    click_at(apply_center, &mut app);
    assert!(app.slab_entry_dialog.is_none());
    assert!(app.mpr_pending.is_some());
    assert!(wait_for_slab_entry(&mut app, &ctx));
    assert!(app
        .current_info_prefix()
        .as_deref()
        .is_some_and(|info| info.contains("MIP · 20 мм")));

    // F1 search finds the 2D slab entry, refusal and return entries.
    let help = kddv_native::help::filter("толстый слой из 2d");
    assert!(help
        .iter()
        .any(|entry| entry.action.contains("ПКМ по строке серии открывает выбор")));
    assert!(help
        .iter()
        .any(|entry| entry.action.contains("сохранить серию")));
    assert!(help
        .iter()
        .any(|entry| entry.action.contains("отказ остаётся в 2D")));
    assert!(help
        .iter()
        .any(|entry| entry.action.contains("реальному кадру")));
}
