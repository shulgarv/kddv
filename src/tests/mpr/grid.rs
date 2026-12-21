//! N14f integration tests: temporary single-series MPR from a grid.

use super::*;

fn active_place(app: &KddvApp) -> PlaceId {
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    directory.workspace.active()
}

fn place_layout(app: &KddvApp) -> Layout {
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    directory.workspace.layout()
}

fn place_expanded(app: &KddvApp) -> bool {
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    directory.workspace.expanded()
}

fn show_grid_place(
    app: &mut KddvApp,
    ctx: &egui::Context,
    synthetic: &Synthetic,
    place: PlaceId,
    slice: usize,
    at: u64,
) {
    let levels = app.window_levels.clone();
    let (request_id, slot, values, outcome) = {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        let place_ref = directory.workspace.place_mut(place);
        let choice = place_ref.window_choice();
        let session = place_ref.session_mut();
        let request = session.sync().expect("grid place request");
        let frame = session
            .catalog()
            .series
            .get(request.position.series)
            .and_then(|series| series.frames.get(request.position.slice))
            .expect("frame");
        let image = synthetic.image_with_instance(slice, frame.instance_number);
        let outcome = session.handle_response(
            DecodeResponse {
                generation: request.generation,
                id: request.id,
                result: Ok(image),
            },
            8192,
        );
        (request.id, choice.preset(), choice.values(&levels), outcome)
    };
    app.apply_decode_outcome_for_place(ctx, place, request_id, outcome, slot, values, ms(at));
}

fn grid_mpr_app(ctx: &egui::Context, synthetic: &Synthetic, loader: MprLoader) -> KddvApp {
    let first = synthetic.series(false);
    let mut second = synthetic.series(false);
    second.series_instance_uid = "series.2".into();
    second.series_number = Some(2);
    let mut app = app_with_mpr_series(ctx, synthetic, vec![first, second], 0, loader);
    let catalog = match &app.state {
        ViewState::Directory(directory) => directory.workspace.catalog().clone(),
        _ => panic!("not directory"),
    };
    let mut workspace = Workspace::new(0, catalog);
    assert!(workspace.assign_series(PlaceId::ONE, 0));
    assert!(workspace.assign_series(PlaceId::TWO, 1));
    assert!(workspace.set_layout(Layout::Grid));
    assert!(workspace.focus_place(PlaceId::TWO));
    if let ViewState::Directory(directory) = &mut app.state {
        directory.workspace = workspace;
        directory.shown = None;
        directory.other_views = [None, None, None];
    }
    show_grid_place(&mut app, ctx, synthetic, PlaceId::ONE, 0, 1);
    show_grid_place(&mut app, ctx, synthetic, PlaceId::TWO, 0, 2);
    app
}

#[test]
fn n14f_mpr_from_grid_uses_active_owner_and_restores_context_on_v() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([5, 4, 4]);
    let reads = Arc::new(AtomicUsize::new(0));
    let read_counter = Arc::clone(&reads);
    let base = synthetic.reader();
    let reader: FrameReader = Arc::new(move |frame, cancel| {
        read_counter.fetch_add(1, Ordering::SeqCst);
        base(frame, cancel)
    });
    let loader = MprLoader::spawn_with_reader("kddv-test-n14f-grid-mpr", || {}, reader).unwrap();
    let mut app = grid_mpr_app(&ctx, &synthetic, loader);
    let key_one = app.frame_key_for_place(PlaceId::ONE).unwrap();
    let key_two = app.frame_key_for_place(PlaceId::TWO).unwrap();
    assert!(app.measurements.push(
        key_one,
        Measurement::Line(LineMeasurement::new([0.0, 0.0], [1.0, 0.0]).unwrap())
    ));
    assert!(app.measurements.push(
        key_two,
        Measurement::Line(LineMeasurement::new([0.0, 0.0], [2.0, 0.0]).unwrap())
    ));
    let one_pixels = match &app.state {
        ViewState::Directory(directory) => directory
            .view(PlaceId::ONE)
            .expect("one view")
            .frame
            .pixels()
            .to_vec(),
        _ => panic!("not directory"),
    };

    // Tab from the filled active place opens the owner's single MPR only.
    press_tab(&mut app, &ctx, 10);
    assert!(app.mpr_pending.is_some());
    assert!(wait_for_mpr(&mut app, &ctx));
    assert_eq!(
        app.mpr_origin(),
        Some(MprOrigin {
            place: PlaceId::TWO,
            layout: Layout::Grid,
            expanded: false,
        })
    );
    assert_eq!(app.mpr.as_ref().unwrap().view.key.series, 1);
    assert_eq!(reads.load(Ordering::SeqCst), synthetic.slices());
    let key_series0 = MprSeriesKey {
        generation: 0,
        series: 0,
    };
    let key_series1 = MprSeriesKey {
        generation: 0,
        series: 1,
    };
    let loader = app.mpr_loader.as_ref().unwrap();
    assert!(loader.has_cached_volume(key_series1));
    assert!(!loader.has_cached_volume(key_series0));
    assert_eq!(active_place(&app), PlaceId::TWO);
    assert_eq!(place_layout(&app), Layout::Grid);
    assert!(!place_expanded(&app));
    let mpr_key = app.current_frame_key().unwrap();
    assert!(matches!(
        mpr_key,
        FrameKey::Mpr {
            generation: 0,
            series: 1,
            ..
        }
    ));
    assert_ne!(mpr_key, key_two);
    assert_eq!(app.measurements.get(key_two).len(), 1);
    assert_eq!(app.measurements.get(mpr_key).len(), 0);
    assert!(app.measurements.push(
        mpr_key,
        Measurement::Line(LineMeasurement::new([0.0, 0.0], [3.0, 0.0]).unwrap())
    ));

    // Rotation and explicit V return restore the grid and owner 2D view.
    assert!(app.mpr_rotate(1, 1));
    app.flush_mpr_target();
    app.process_early_input(&[press(egui::Key::V, Some(egui::Key::V))], ms(11), &ctx);
    assert!(app.mpr.is_none());
    assert!(app.mpr_origin().is_none());
    assert_eq!(active_place(&app), PlaceId::TWO);
    assert_eq!(place_layout(&app), Layout::Grid);
    assert!(!place_expanded(&app));
    assert!(app
        .mpr_loader
        .as_ref()
        .unwrap()
        .has_cached_volume(key_series1));
    let overlays = app.prepare_directory_overlays();
    assert_eq!(overlays[PlaceId::ONE.index()].fixed.len(), 1);
    assert_eq!(overlays[PlaceId::TWO.index()].fixed.len(), 1);
    assert_eq!(app.measurements.get(mpr_key).len(), 1);
    let one_pixels_after = match &app.state {
        ViewState::Directory(directory) => directory
            .view(PlaceId::ONE)
            .expect("one view")
            .frame
            .pixels()
            .to_vec(),
        _ => panic!("not directory"),
    };
    assert_eq!(one_pixels, one_pixels_after);

    app.handle_mpr_layout_key();
    assert!(wait_for_mpr(&mut app, &ctx));
    assert_eq!(app.mpr.as_ref().unwrap().view.key, key_series1);
    assert_eq!(reads.load(Ordering::SeqCst), synthetic.slices());
    app.reset_mpr();
    assert!(!app
        .mpr_loader
        .as_ref()
        .unwrap()
        .has_cached_volume(key_series1));
}

#[test]
fn n14f_mouse_2d_action_returns_from_expanded_grid_mpr() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([5, 4, 4]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n14f-grid-mouse", || {}, synthetic.reader())
            .unwrap();
    let mut app = grid_mpr_app(&ctx, &synthetic, loader);
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.workspace.expand());
    }
    enter_mpr(&mut app, &ctx);
    assert_eq!(
        app.mpr_origin(),
        Some(MprOrigin {
            place: PlaceId::TWO,
            layout: Layout::Grid,
            expanded: true,
        })
    );
    let mut map = PointerMap::default();
    let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(area),
            ..Default::default()
        },
        |ui| {
            let drawn = draw_return_to_2d_action(ui, area, &mut map);
            assert!(drawn.is_some());
        },
    );
    output.textures_delta.clear();
    let button = map
        .regions()
        .iter()
        .find(|region| {
            matches!(
                region.kind,
                PointerRegionKind::Action(PointerAction::ReturnTo2D)
            )
        })
        .expect("2D action region")
        .rect;
    assert!(button.has_positive_area());
    app.pointer_map = map;
    app.view_geometry_layout = Some(Layout::Grid);
    app.view_geometry_expanded = true;
    let center = egui::pos2(
        ((button.min_x + button.max_x) * 0.5) as f32,
        ((button.min_y + button.max_y) * 0.5) as f32,
    );
    app.process_early_input(
        &[
            pointer_moved(center),
            pointer_button(center, egui::PointerButton::Primary, true),
        ],
        ms(20),
        &ctx,
    );
    assert!(app.mpr.is_none());
    assert!(app.mpr_origin().is_none());
    assert_eq!(active_place(&app), PlaceId::TWO);
    assert_eq!(place_layout(&app), Layout::Grid);
    assert!(place_expanded(&app));
}

#[test]
fn n14f_series_switch_from_grid_mpr_addresses_owner_and_keeps_grid() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([5, 4, 4]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n14f-grid-switch", || {}, synthetic.reader())
            .unwrap();
    let mut app = grid_mpr_app(&ctx, &synthetic, loader);
    enter_mpr(&mut app, &ctx);
    assert_eq!(app.mpr.as_ref().unwrap().view.key.series, 1);
    let shift_comma = [key_event(
        egui::Key::Comma,
        Some(egui::Key::Comma),
        true,
        egui::Modifiers::SHIFT,
    )];
    app.process_early_input(&shift_comma, ms(30), &ctx);
    assert!(app.mpr.is_none());
    assert!(app.mpr_origin().is_none());
    assert_eq!(active_place(&app), PlaceId::TWO);
    assert_eq!(place_layout(&app), Layout::Grid);
    assert!(!place_expanded(&app));
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    assert_eq!(
        directory
            .workspace
            .place(PlaceId::TWO)
            .session()
            .requested()
            .expect("owner request")
            .series,
        0
    );
    assert_eq!(
        directory
            .workspace
            .place(PlaceId::ONE)
            .session()
            .requested()
            .expect("neighbor request")
            .series,
        0
    );
    assert!(directory.view(PlaceId::ONE).is_some());
    assert!(directory.view(PlaceId::TWO).is_some());
}

#[test]
fn n14f_mpr_cancel_late_owner_change_refusal_and_f5_preserve_grid() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([5, 4, 4]);

    // Esc before the volume is ready cancels preparation and keeps the grid.
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n14f-grid-cancel", || {}, synthetic.reader())
            .unwrap();
    let mut app = grid_mpr_app(&ctx, &synthetic, loader);
    press_tab(&mut app, &ctx, 1);
    assert!(app.mpr_pending.is_some());
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(2),
        &ctx,
    );
    assert!(app.mpr_pending.is_none());
    assert!(app.mpr_origin().is_none());
    assert!(app.mpr.is_none());
    assert_eq!(active_place(&app), PlaceId::TWO);
    assert_eq!(place_layout(&app), Layout::Grid);
    assert!(!wait_for_mpr(&mut app, &ctx));
    assert!(app.mpr.is_none());

    // Changing the active owner before the result arrives drops the late
    // result without touching the grid, focus or layout.
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n14f-grid-late", || {}, synthetic.reader())
            .unwrap();
    let mut app = grid_mpr_app(&ctx, &synthetic, loader);
    press_tab(&mut app, &ctx, 10);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(11), &ctx);
    assert_eq!(active_place(&app), PlaceId::THREE);
    assert!(!wait_for_mpr(&mut app, &ctx));
    assert!(app.mpr.is_none());
    assert!(app.mpr_origin().is_none());
    assert_eq!(active_place(&app), PlaceId::THREE);
    assert_eq!(place_layout(&app), Layout::Grid);

    // A memory refusal keeps the grid, owner views and local notice.
    let tiny: MemorySource = Arc::new(|| MemorySnapshot {
        available_bytes: Some(kddv_native::memory::MIN_OS_UI_RESERVE_BYTES),
        ..Default::default()
    });
    let loader = MprLoader::spawn_with_resources(
        "kddv-test-n14f-grid-budget",
        || {},
        synthetic.reader(),
        tiny,
    )
    .unwrap();
    let mut app = grid_mpr_app(&ctx, &synthetic, loader);
    press_tab(&mut app, &ctx, 20);
    assert!(!wait_for_mpr(&mut app, &ctx));
    assert!(app.mpr.is_none());
    assert!(app.mpr_origin().is_none());
    assert_eq!(active_place(&app), PlaceId::TWO);
    assert_eq!(place_layout(&app), Layout::Grid);
    assert!(app
        .mpr_notice
        .as_deref()
        .is_some_and(|notice| notice.contains("MPR недоступна")));
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    assert!(directory.view(PlaceId::ONE).is_some());
    assert!(directory.view(PlaceId::TWO).is_some());

    // F5 while preparation is pending leaves the viewer for the picker and
    // cancels the generation without applying a late volume.
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n14f-grid-f5", || {}, synthetic.reader()).unwrap();
    let mut app = grid_mpr_app(&ctx, &synthetic, loader);
    let generation = app.generation;
    press_tab(&mut app, &ctx, 30);
    assert!(app.mpr_pending.is_some());
    app.process_early_input(&[press(egui::Key::F5, Some(egui::Key::F5))], ms(31), &ctx);
    assert!(matches!(app.state, ViewState::Picker));
    assert!(app.mpr_pending.is_none());
    assert!(app.mpr_origin().is_none());
    assert!(app.mpr.is_none());
    assert_eq!(app.generation, generation + 1);
    assert!(!wait_for_mpr(&mut app, &ctx));
}

#[test]
fn idle_warmup_yields_to_input_and_tab_adopts_the_same_request() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([5, 4, 4]);
    let base = synthetic.reader();
    let (release, gate) = std::sync::mpsc::channel();
    let gate = std::sync::Mutex::new(gate);
    let reader: FrameReader = Arc::new(move |frame, cancel| {
        gate.lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(3))
            .unwrap();
        base(frame, cancel)
    });
    let loader = MprLoader::spawn_with_reader("mpr-warm", || {}, reader).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 0, loader);
    app.warm_mpr_if_idle(&ctx, ms(0), false);
    app.warm_mpr_if_idle(&ctx, ms(800), true);
    app.warm_mpr_if_idle(&ctx, ms(1000), false);
    assert_eq!(app.mpr_loader.as_ref().unwrap().progress().request_id, 0);
    app.warm_mpr_if_idle(&ctx, ms(1800), false);
    let request = app.mpr_loader.as_ref().unwrap().progress().request_id;
    assert_ne!(request, 0);
    assert!(app.mpr_pending.is_none() && app.mpr.is_none());
    press_tab(&mut app, &ctx, 1801);
    assert_eq!(app.mpr_pending.unwrap().request_id, request);
    for _ in 0..synthetic.slices() {
        release.send(()).unwrap();
    }
    assert!(wait_for_mpr(&mut app, &ctx));
    assert!(app.return_from_mpr_to_grid());
    app.handle_mpr_layout_key();
    assert!(wait_for_mpr(&mut app, &ctx));
}

#[test]
fn n14f_single_mpr_v_preserves_on_cancel_and_switches_to_grid_on_choice() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([5, 4, 4]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n14f-single", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 0, loader);
    enter_mpr(&mut app, &ctx);
    assert_eq!(
        app.mpr_origin(),
        Some(MprOrigin {
            place: PlaceId::ONE,
            layout: Layout::Single,
            expanded: false,
        })
    );
    let before = app.mpr.as_ref().unwrap().view.active_projection();
    app.process_early_input(&[press(egui::Key::V, Some(egui::Key::V))], ms(20), &ctx);
    assert!(app.mpr.is_some());
    assert!(app.view_route.chooser_open());
    app.process_early_input(&[press(egui::Key::Escape, None)], ms(21), &ctx);
    assert!(!app.view_route.chooser_open());
    assert_eq!(app.mpr.as_ref().unwrap().view.active_projection(), before);
    press_tab(&mut app, &ctx, 22);
    assert_ne!(app.mpr.as_ref().unwrap().view.active_projection(), before);
    assert_eq!(app.mpr.as_ref().unwrap().view.key.series, 0);
    app.process_early_input(&[press(egui::Key::V, Some(egui::Key::V))], ms(23), &ctx);
    app.process_early_input(&[press(egui::Key::Num2, None)], ms(24), &ctx);
    assert!(!app.view_route.chooser_open());
    assert!(app.mpr.is_none());
    assert!(app.mpr_origin().is_none());
    assert_eq!(place_layout(&app), Layout::Pair);
    let ViewState::Directory(directory) = &app.state else {
        panic!("expected directory");
    };
    assert_eq!(directory.session().assigned_series(), Some(0));
}

#[test]
fn n17g_single_opening_rejects_late_result_after_context_change() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([5, 4, 4]);

    // Active owner changed while loading: late result must not take over.
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n17g-grid-owner", || {}, synthetic.reader())
            .unwrap();
    let mut app = grid_mpr_app(&ctx, &synthetic, loader);
    press_tab(&mut app, &ctx, 1);
    assert!(app.mpr_pending.is_some());
    assert_eq!(
        app.mpr_origin().map(|origin| origin.place),
        Some(PlaceId::TWO)
    );
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.workspace.focus_place(PlaceId::ONE));
    }
    assert!(!wait_for_mpr(&mut app, &ctx));
    assert!(app.mpr.is_none());
    assert!(app.mpr_pending.is_none());
    assert!(app.mpr_origin().is_none());
    assert_eq!(active_place(&app), PlaceId::ONE);
    assert_eq!(place_layout(&app), Layout::Grid);

    // Layout change while loading: result is refused, saved grid is untouched.
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n17g-grid-layout", || {}, synthetic.reader())
            .unwrap();
    let mut app = grid_mpr_app(&ctx, &synthetic, loader);
    press_tab(&mut app, &ctx, 2);
    assert!(app.mpr_pending.is_some());
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.workspace.set_layout(Layout::Pair));
    }
    assert!(!wait_for_mpr(&mut app, &ctx));
    assert!(app.mpr.is_none());
    assert!(app.mpr_pending.is_none());
    assert!(app.mpr_origin().is_none());
    assert_eq!(place_layout(&app), Layout::Pair);

    // Expansion change while loading: result is refused.
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n17g-grid-expand", || {}, synthetic.reader())
            .unwrap();
    let mut app = grid_mpr_app(&ctx, &synthetic, loader);
    press_tab(&mut app, &ctx, 3);
    assert!(app.mpr_pending.is_some());
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.workspace.expand());
    }
    assert!(!wait_for_mpr(&mut app, &ctx));
    assert!(app.mpr.is_none());
    assert!(app.mpr_pending.is_none());
    assert!(app.mpr_origin().is_none());
    assert!(place_expanded(&app));
    assert_eq!(place_layout(&app), Layout::Grid);

    // Series replacement while loading leaves MPR and ignores the late volume.
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n17g-grid-series", || {}, synthetic.reader())
            .unwrap();
    let mut app = grid_mpr_app(&ctx, &synthetic, loader);
    press_tab(&mut app, &ctx, 4);
    assert!(app.mpr_pending.is_some());
    app.process_early_input(
        &[key_event(
            egui::Key::Comma,
            Some(egui::Key::Comma),
            true,
            egui::Modifiers::SHIFT,
        )],
        ms(5),
        &ctx,
    );
    assert!(app.mpr.is_none());
    assert!(app.mpr_pending.is_none());
    assert!(app.mpr_origin().is_none());
    assert_eq!(place_layout(&app), Layout::Grid);
    for attempt in 0..100 {
        app.poll_mpr(&ctx, ms(100 + attempt));
        if app.mpr.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(app.mpr.is_none());

    // F5 raises the generation and drops the pending request.
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n17g-grid-f5", || {}, synthetic.reader()).unwrap();
    let mut app = grid_mpr_app(&ctx, &synthetic, loader);
    let generation = app.generation;
    press_tab(&mut app, &ctx, 6);
    assert!(app.mpr_pending.is_some());
    app.process_early_input(&[press(egui::Key::F5, Some(egui::Key::F5))], ms(7), &ctx);
    assert!(matches!(app.state, ViewState::Picker));
    assert_eq!(app.generation, generation + 1);
    assert!(app.mpr.is_none());
    assert!(app.mpr_pending.is_none());
    assert!(app.mpr_origin().is_none());
    for attempt in 0..100 {
        app.poll_mpr(&ctx, ms(200 + attempt));
        if app.mpr.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(matches!(app.state, ViewState::Picker));
    assert!(app.mpr.is_none());
}

#[test]
fn n17g_single_and_pair_modes_are_mutually_exclusive() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::anisotropic([5, 4, 4]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n17g-exclusive", || {}, synthetic.reader())
            .unwrap();
    let mut app = grid_mpr_app(&ctx, &synthetic, loader);
    press_tab(&mut app, &ctx, 1);
    assert!(app.mpr_pending.is_some());
    assert!(app.mpr.is_none());
    assert!(app.pair_pending.is_none());
    assert!(app.pair.is_none());
    // A direct pair attempt while a single opening is pending is refused; it
    // cannot submit a second request or replace the pending one.
    assert!(app.try_start_pair_mpr(PairMprStart::Pair));
    assert!(app.mpr_pending.is_some());
    assert!(app.pair_pending.is_none());
    assert!(app.pair.is_none());
    assert!(app
        .pair_notice
        .as_deref()
        .is_some_and(|notice| notice.contains("одиночный MPR")));
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(2),
        &ctx,
    );
    assert!(app.mpr_pending.is_none());
    assert!(app.mpr_origin().is_none());
    assert!(app.pair.is_none());
    assert!(app.pair_pending.is_none());

    // A direct pair attempt while single MPR is active keeps the active MPR.
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n17g-exclusive-active", || {}, synthetic.reader())
            .unwrap();
    let mut app = grid_mpr_app(&ctx, &synthetic, loader);
    enter_mpr(&mut app, &ctx);
    let projection = app.mpr.as_ref().unwrap().view.active_projection();
    assert!(app.try_start_pair_mpr(PairMprStart::Correction));
    assert!(app.mpr.is_some());
    assert!(app.pair.is_none());
    assert!(app.pair_pending.is_none());
    assert!(app
        .pair_notice
        .as_deref()
        .is_some_and(|notice| notice.contains("одиночный MPR")));
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        projection
    );
}
