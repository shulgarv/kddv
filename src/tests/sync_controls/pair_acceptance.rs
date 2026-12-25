//! N16h: only the in-memory catalog and decoder replace file I/O.
use super::*;
use crate::tests::mpr::pair_input_fixture;
use egui::Key;
use kddv_native::cancel::CancelFlag;
use kddv_native::measure::{LineMeasurement, Measurement};
use kddv_native::mpr_slab::{SlabProjection, SlabSpec};
use kddv_native::mpr_view::MprSlabMode;
use kddv_native::sync::SyncError;
use kddv_native::sync_setup::{SetupError, SyncSetupDraft};

const BOTH: [PlaceId; 2] = [PlaceId::ONE, PlaceId::TWO];

#[test]
fn n16h_original_rotation_is_not_linkable() {
    let (catalog, _) = pair_input_fixture(false);
    let app = setup_app(&catalog, &BOTH, Layout::Pair, BOTH[0], [4, 2]);
    assert_eq!(
        SyncSetupDraft::preview_tilt(workspace_of(&app)),
        Err(SetupError::Sync(SyncError::IncompatibleAxes))
    );
}

fn verify_pair(app: &KddvApp) {
    let view = &app.pair.as_ref().unwrap().ui.view;
    for place in BOTH {
        let pane = view.pane(place).unwrap().ready().unwrap();
        let mut count = 0;
        for row in 0..pane.image().rows() {
            for col in 0..pane.image().columns() {
                if let Some(hu) = pane.image().hu_at(col, row) {
                    let [x, y, z] = pane.plane.pixel_patient_position(col as f64, row as f64);
                    assert!((hu - (100.5 + 2.0 * x - 3.0 * y + 4.0 * z)).abs() < 1e-6);
                    count += 1;
                }
            }
        }
        assert!(count > 0);
    }
}

fn round_trip(mouse: bool) {
    let ctx = egui::Context::default();
    let screen = egui::vec2(1000.0, 700.0);
    let (catalog, reader) = pair_input_fixture(true);
    let mut app = setup_app(&catalog, &BOTH[..1], Layout::Single, BOTH[0], [4]);
    let mut now = 1;
    let decode = |app: &mut KddvApp, now: &mut u64| {
        for place in BOTH {
            if workspace_of(app)
                .place(place)
                .session()
                .outstanding_id()
                .is_none()
            {
                continue;
            }
            let address = pending_address(app, place);
            let pos = address.position;
            let frame = &catalog.series[pos.series].frames[pos.slice];
            let result = Ok(reader(frame, &CancelFlag::new()).expect("synthetic frame"));
            app.finish_worker_response(&ctx, ms(*now), WorkerResponse { address, result });
            *now += 1;
        }
    };
    decode(&mut app, &mut now);
    if mouse {
        crate::tests::grid_acceptance::mouse_choose_layout(&mut app, &ctx, Layout::Pair, &mut now);
    } else {
        tap(&mut app, &ctx, Key::V, &mut now);
        tap(&mut app, &ctx, Key::Num2, &mut now);
    }
    if active_place(&app) != BOTH[1] {
        tap(&mut app, &ctx, Key::L, &mut now);
    }
    assert_eq!(active_place(&app), BOTH[1]);
    tap(&mut app, &ctx, Key::S, &mut now);
    let target = SeriesKey::new(&catalog.series[1]);
    if app.series_list_modal.as_ref().unwrap().focused_key() != Some(target.clone()) {
        tap(&mut app, &ctx, Key::J, &mut now);
    }
    assert_eq!(
        app.series_list_modal.as_ref().unwrap().focused_key(),
        Some(target)
    );
    tap(&mut app, &ctx, Key::Enter, &mut now);
    decode(&mut app, &mut now);
    assert_eq!(
        workspace_of(&app)
            .place(BOTH[1])
            .session()
            .assigned_series(),
        Some(1)
    );
    if active_place(&app) != BOTH[0] {
        tap(&mut app, &ctx, Key::H, &mut now);
    }
    render_grid(&ctx, &mut app, screen);
    if mouse {
        let badge = action_rect(&app, PointerAction::OpenSyncMenu).unwrap();
        click_pos(&mut app, &ctx, badge.center(), &mut now);
        let action = menu_click_action(&ctx, &app, SyncMenuAction::SetAnchors).unwrap();
        app.apply_sync_menu_action(action, ms(now));
        now += 1;
    } else {
        tap(&mut app, &ctx, Key::C, &mut now);
        tap(&mut app, &ctx, Key::Enter, &mut now);
    }
    for (place, index) in [(BOTH[0], 4), (BOTH[1], 2)] {
        assert_eq!(app.sync_setup.as_ref().unwrap().current_place(), place);
        for _ in 0..8 {
            let shown = shown_slice(&app, place).unwrap();
            if shown == index {
                break;
            }
            let key = if shown < index { Key::K } else { Key::J };
            tap(&mut app, &ctx, key, &mut now);
            decode(&mut app, &mut now);
        }
        assert_eq!(shown_slice(&app, place), Some(index));
        render_grid(&ctx, &mut app, screen);
        tap(&mut app, &ctx, Key::Enter, &mut now);
    }
    assert!(workspace_of(&app).has_sync());
    app.mpr_loader =
        Some(MprLoader::spawn_with_reader("test-n16h", || {}, reader.clone()).unwrap());
    tap(&mut app, &ctx, Key::Tab, &mut now);
    assert!(wait_for_pair(&mut app, &ctx));
    let command = |app: &mut KddvApp, now: &mut u64, key, action| {
        render_pair(&ctx, app, screen);
        if mouse {
            let button = action_rect(app, action).unwrap();
            click_pos(app, &ctx, button.center(), now);
        } else {
            tap(app, &ctx, key, now);
        }
    };
    let step = |app: &mut KddvApp, now: &mut u64, forward: bool| {
        if mouse {
            let tick = wheel(if forward { 1.0 } else { -1.0 }, egui::Modifiers::NONE);
            app.process_early_input(&[tick], ms(*now), &ctx);
            *now += 1;
        } else {
            tap(app, &ctx, if forward { Key::K } else { Key::J }, now);
        }
    };
    let points =
        |app: &KddvApp| BOTH.map(|p| app.pair.as_ref().unwrap().model().point_local(p).unwrap());
    let initial = points(&app);
    assert_eq!(
        app.pair.as_ref().unwrap().projection(),
        MprProjection::Coronal
    );
    for place in BOTH {
        let pane = app
            .pair
            .as_ref()
            .unwrap()
            .ui
            .view
            .pane(place)
            .unwrap()
            .ready()
            .unwrap();
        assert_point_close(pane.plane.column_dir, [1.0, 0.0, 0.0], "left");
        assert_point_close(pane.plane.row_dir, [0.0, 0.0, -1.0], "inferior");
    }
    verify_pair(&app);
    for projection in [MprProjection::Axial, MprProjection::Sagittal] {
        command(
            &mut app,
            &mut now,
            Key::Tab,
            PointerAction::PairCycleProjection,
        );
        assert_eq!(app.pair.as_ref().unwrap().projection(), projection);
        assert_eq!(points(&app), initial);
    }
    verify_pair(&app);
    for place in BOTH {
        let pane = app
            .pair
            .as_ref()
            .unwrap()
            .ui
            .view
            .pane(place)
            .unwrap()
            .ready()
            .unwrap();
        assert_point_close(pane.plane.row_dir, [0.0, 0.0, -1.0], "inferior");
    }
    let keys = app.pair.as_ref().unwrap().ui.view.shown_plane_keys();
    let mark = keys[1].unwrap();
    assert!(app.measurements.push(
        mark,
        Measurement::Line(LineMeasurement::new([1.0, 1.0], [2.0, 1.0]).unwrap())
    ));
    let mut steps = 0;
    while app.pair.as_ref().unwrap().place_in_coverage(BOTH[1]) {
        assert!(steps < 8);
        step(&mut app, &mut now, true);
        steps += 1;
    }
    let pair = app.pair.as_ref().unwrap();
    assert!(pair.place_in_coverage(BOTH[0]));
    assert!(pair.ui.view.shown_plane_key(BOTH[1]).is_none());
    for _ in 0..steps {
        step(&mut app, &mut now, false);
    }
    assert_eq!(app.pair.as_ref().unwrap().ui.view.shown_plane_keys(), keys);
    assert_eq!(app.measurements.get(mark).len(), 1);
    command(
        &mut app,
        &mut now,
        Key::M,
        PointerAction::PairToggleCorrection,
    );
    assert!(app.pair_correction_active());
    render_pair(&ctx, &mut app, screen);
    step(&mut app, &mut now, true);
    if mouse {
        let button = action_rect(&app, PointerAction::PairRotateRight).unwrap();
        click_pos(&mut app, &ctx, button.center(), &mut now);
    } else {
        app.process_early_input(
            &[
                press(Key::R, Some(Key::R)),
                press(Key::L, Some(Key::L)),
                release_key(Key::L),
                release_key(Key::R),
            ],
            ms(now),
            &ctx,
        );
        now += 1;
    }
    assert!(app
        .pair
        .as_ref()
        .unwrap()
        .correction
        .as_ref()
        .unwrap()
        .ui
        .view
        .is_oblique());
    command(
        &mut app,
        &mut now,
        Key::M,
        PointerAction::PairToggleCorrection,
    );
    assert!(!app.pair_correction_active());
    let corrected = points(&app);
    assert_ne!(corrected[0], initial[0]);
    assert_point_close(corrected[1], initial[1], "peer preserved");
    step(&mut app, &mut now, false);
    let accepted = points(&app);
    for i in 0..2 {
        assert_ne!(corrected[i], accepted[i]);
    }
    verify_pair(&app);
    command(&mut app, &mut now, Key::V, PointerAction::ReturnTo2D);
    assert!(app.pair.is_none());
    decode(&mut app, &mut now);
    let plan = workspace_of(&app)
        .sync_controller()
        .unwrap()
        .plan()
        .unwrap();
    for (i, place) in BOTH.into_iter().enumerate() {
        assert_point_close(
            plan.target(place).unwrap().target_mm,
            accepted[i],
            "linked target",
        );
        let slice = (accepted[i][2] / [1.25, 2.0][i]).round() as usize;
        assert_eq!(shown_slice(&app, place), Some(slice));
    }
    tap(&mut app, &ctx, Key::Tab, &mut now);
    assert!(wait_for_pair(&mut app, &ctx));
    for (point, expected) in points(&app).into_iter().zip(accepted) {
        assert_point_close(point, expected, "re-entry");
    }
}

#[test]
fn n16h_keyboard_round_trip() {
    round_trip(false);
}

#[test]
fn n16h_pointer_round_trip() {
    round_trip(true);
}

fn wait_pair_slab(app: &mut KddvApp, ctx: &egui::Context) {
    for step in 0..800 {
        app.poll_pair_mpr(ctx, ms(2000 + step));
        app.poll_pair_slab();
        if !app.pair.as_ref().is_some_and(|pair| pair.slab_pending()) {
            app.flush_pair_target();
            app.poll_pair_slab();
            app.ensure_pair_textures(ctx);
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("pair slab request did not finish");
}

fn assert_app_pair_slab(app: &KddvApp, projection: SlabProjection, thickness_mm: f64) {
    let spec = SlabSpec {
        projection,
        thickness_mm,
    };
    let pair = app.pair.as_ref().expect("pair");
    for place in BOTH {
        let pane = pair
            .ui
            .view
            .pane(place)
            .and_then(|state| state.ready())
            .expect("ready slab");
        assert_eq!(pane.slab, Some(spec));
        assert!(pane.frame_key.is_slab());
        assert!(pane.image().columns() > 0);
    }
    for label in pair.ui.labels() {
        assert_eq!(label.slab, Some(spec));
        let text = pair_label_text(&label);
        let expected = if projection == SlabProjection::Average {
            "Среднее"
        } else {
            "MIP"
        };
        assert!(text.contains(expected), "{text}");
        assert!(text.contains("мм"), "{text}");
    }
}

#[test]
fn n17k_pair_slab_keys_mouse_help_and_return_to_2d() {
    let ctx = egui::Context::default();
    let screen = egui::vec2(1000.0, 700.0);
    let (catalog, reader) = pair_input_fixture(true);
    let mut app = setup_app(&catalog, &BOTH, Layout::Pair, BOTH[0], [4, 2]);
    let mut now = 1u64;
    respond_pending(&mut app, &ctx, &catalog, &BOTH, &mut now);
    install_link_with_anchors(
        &mut app,
        &ctx,
        &catalog,
        &BOTH,
        &[(4, [3.0, 4.0]), (2, [3.0, 3.0])],
        4.5,
        &mut now,
    );
    app.mpr_loader =
        Some(MprLoader::spawn_with_reader("test-n17k", || {}, reader.clone()).unwrap());
    tap(&mut app, &ctx, Key::Tab, &mut now);
    assert!(wait_for_pair(&mut app, &ctx));
    let ordinary_keys = app.pair.as_ref().unwrap().ui.view.shown_plane_keys();
    render_pair(&ctx, &mut app, screen);

    tap(&mut app, &ctx, Key::X, &mut now);
    assert!(app.pair.as_ref().unwrap().slab_dialog.is_none());
    // Ordinary slices have no thickness header. Right-click Projection instead.
    let projection = action_rect(&app, PointerAction::PairCycleProjection)
        .expect("pair projection control")
        .center();
    drag_pointer(
        &mut app,
        &ctx,
        projection,
        projection,
        egui::PointerButton::Secondary,
        &mut now,
    );
    assert_eq!(
        app.pair
            .as_ref()
            .unwrap()
            .slab_dialog
            .as_ref()
            .unwrap()
            .mode,
        MprSlabMode::Normal
    );
    tap(&mut app, &ctx, Key::Num3, &mut now);
    tap(&mut app, &ctx, Key::Enter, &mut now);
    assert!(app.pair.as_ref().unwrap().slab_pending());
    assert_eq!(
        app.pair.as_ref().unwrap().ui.view.shown_plane_keys(),
        ordinary_keys
    );
    wait_pair_slab(&mut app, &ctx);
    assert_eq!(app.pair.as_ref().unwrap().slab_mode(), MprSlabMode::Mip);
    assert_eq!(app.pair.as_ref().unwrap().slab_thickness_mm(), 10.0);
    assert_app_pair_slab(&app, SlabProjection::Mip, 10.0);

    // F1 opens thematic help over the pair and Esc closes only help.
    tap(&mut app, &ctx, Key::F1, &mut now);
    assert!(app.help_modal.is_some());
    assert_app_pair_slab(&app, SlabProjection::Mip, 10.0);
    tap(&mut app, &ctx, Key::Escape, &mut now);
    assert!(app.help_modal.is_none());

    // The header opens the menu and X+K changes the shared thickness.
    tap(&mut app, &ctx, Key::Period, &mut now);
    wait_pair_slab(&mut app, &ctx);
    assert_eq!(app.pair.as_ref().unwrap().slab_thickness_mm(), 20.0);
    assert_app_pair_slab(&app, SlabProjection::Mip, 20.0);
    render_pair(&ctx, &mut app, screen);
    let open = action_rect(&app, PointerAction::OpenMprSlabMenu).expect("published slab header");
    click_pos(&mut app, &ctx, open.center(), &mut now);
    assert_eq!(
        app.pair
            .as_ref()
            .unwrap()
            .slab_dialog
            .as_ref()
            .unwrap()
            .thickness_text,
        "20"
    );
    tap(&mut app, &ctx, Key::Escape, &mut now);
    assert!(app.pair.as_ref().unwrap().slab_dialog.is_none());
    render_pair(&ctx, &mut app, screen);
    app.process_early_input(
        &[
            press(Key::X, Some(Key::X)),
            press(Key::K, Some(Key::K)),
            release_key(Key::K),
            release_key(Key::X),
        ],
        ms(now),
        &ctx,
    );
    now += 1;
    assert_eq!(app.pair.as_ref().unwrap().slab_thickness_mm(), 20.5);
    wait_pair_slab(&mut app, &ctx);
    assert_app_pair_slab(&app, SlabProjection::Mip, 20.5);

    // Shift+R returns to ordinary slices and restores the ordinary keys;
    // then a fresh slab is active while V returns to the linked 2D grid.
    app.process_early_input(
        &[
            key_event(Key::R, Some(Key::R), true, egui::Modifiers::SHIFT),
            release_key(Key::R),
        ],
        ms(now),
        &ctx,
    );
    now += 1;
    app.ensure_pair_textures(&ctx);
    assert_eq!(app.pair.as_ref().unwrap().slab_mode(), MprSlabMode::Normal);
    assert_eq!(
        app.pair.as_ref().unwrap().ui.view.shown_plane_keys(),
        ordinary_keys
    );
    assert!(app.open_layer_menu(ms(now)));
    tap(&mut app, &ctx, Key::Num2, &mut now);
    tap(&mut app, &ctx, Key::Enter, &mut now);
    wait_pair_slab(&mut app, &ctx);
    assert_app_pair_slab(&app, SlabProjection::Average, 20.5);
    assert!(app.current_frame_key().is_some_and(|key| key.is_slab()));
    tap(&mut app, &ctx, Key::V, &mut now);
    assert!(app.pair.is_none());
    assert!(app.pair_pending.is_none());
    assert_eq!(workspace_of(&app).layout(), Layout::Pair);
    assert!(workspace_of(&app).has_sync());
    respond_pending(&mut app, &ctx, &catalog, &BOTH, &mut now);
    for place in BOTH {
        assert!(shown_slice(&app, place).is_some());
    }
}
