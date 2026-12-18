//! N15d temporary anchor placement draft: test entry, readiness, shown-frame
//! acceptance, draft isolation and rollback through real egui events.

use super::common::*;
use crate::*;
use kddv_native::decode::{DecodeFailure, RequestAddress, WorkerResponse};
use kddv_native::dicom::LoadError;
use kddv_native::series::{Catalog, FrameRef, Series};
use kddv_native::slice_geometry::SliceStack;
use kddv_native::source::FrameSource;
use kddv_native::sync::{SyncController, SyncError, SyncMember, SyncSliceTarget};
use kddv_native::sync_setup::SetupError;
use kddv_native::view_route::{PointerAction, PointerRegionKind};
use kddv_native::workspace::{Layout, PlaceId, Workspace};
use std::path::PathBuf;

#[derive(Clone, Copy)]
struct AnchorSpec {
    frames: usize,
    step: f64,
    spacing: [f64; 2],
    columns: usize,
    rows: usize,
    first: [f64; 3],
    anchor_slice: usize,
    anchor_pixel: [f64; 2],
}

fn n15a_specs() -> [AnchorSpec; 4] {
    [
        AnchorSpec {
            frames: 9,
            step: 1.25,
            spacing: [1.0, 1.0],
            columns: 16,
            rows: 16,
            first: [2.0, -13.0, -5.0],
            anchor_slice: 4,
            anchor_pixel: [10.0, 5.0],
        },
        AnchorSpec {
            frames: 7,
            step: 2.0,
            spacing: [1.5, 1.25],
            columns: 24,
            rows: 16,
            first: [4.5, -24.5, -6.0],
            anchor_slice: 3,
            anchor_pixel: [6.0, 11.0],
        },
        AnchorSpec {
            frames: 11,
            step: 1.5,
            spacing: [0.8, 1.2],
            columns: 20,
            rows: 20,
            first: [-3.6, -13.6, -7.5],
            anchor_slice: 5,
            anchor_pixel: [13.0, 7.0],
        },
        AnchorSpec {
            frames: 3,
            step: 2.5,
            spacing: [1.25, 0.75],
            columns: 16,
            rows: 20,
            first: [9.0, -25.5, -2.5],
            anchor_slice: 1,
            anchor_pixel: [4.0, 14.0],
        },
    ]
}

fn n15a_series(index: usize) -> Series {
    let spec = n15a_specs()[index];
    let frames = (0..spec.frames)
        .map(|slice| {
            let z = spec.first[2] + slice as f64 * spec.step;
            let path = PathBuf::from(format!("n15a-{index}-{slice}.dcm"));
            FrameRef {
                path: path.clone(),
                source: FrameSource::File(path),
                sop_instance_uid: format!("n15a.{index}.{slice}"),
                instance_number: Some(slice as i64 + 1),
                projection_mm: z,
                position: [spec.first[0], spec.first[1], z],
                orientation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
                pixel_spacing: spec.spacing,
                rows: spec.rows,
                columns: spec.columns,
            }
        })
        .collect();
    Series {
        study_instance_uid: if index < 2 {
            "study.20240115".into()
        } else {
            "study.20240220".into()
        },
        series_instance_uid: format!("series.n15a.{index}"),
        series_number: Some(if index % 2 == 0 { 1 } else { 2 }),
        frames,
        ..Series::default()
    }
}

fn n15a_catalog() -> Catalog {
    Catalog {
        series: (0..4).map(n15a_series).collect(),
        skipped: 0,
        sources_total: 1,
        sources_failed: 0,
    }
}

fn incompatible_catalog() -> Catalog {
    let mut catalog = n15a_catalog();
    let spec = n15a_specs()[1];
    let frames = (0..spec.frames)
        .map(|slice| {
            let path = PathBuf::from(format!("incompatible-{slice}.dcm"));
            FrameRef {
                path: path.clone(),
                source: FrameSource::File(path),
                sop_instance_uid: format!("incompatible.{slice}"),
                instance_number: Some(slice as i64 + 1),
                projection_mm: -(slice as f64 * spec.step),
                position: [
                    spec.first[0],
                    spec.first[1],
                    spec.first[2] - slice as f64 * spec.step,
                ],
                orientation: [-1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
                pixel_spacing: spec.spacing,
                rows: spec.rows,
                columns: spec.columns,
            }
        })
        .collect();
    catalog.series[1].frames = frames;
    catalog
}

fn image_for_frame(catalog: &Catalog, series_index: usize, slice: usize) -> frame::Image {
    let frame = &catalog.series[series_index].frames[slice];
    let value = series_index as f64 * 1000.0 + slice as f64;
    frame::Image::new(
        frame.columns,
        frame.rows,
        frame.pixel_spacing,
        vec![value; frame.columns * frame.rows],
    )
    .expect("valid sync setup image")
    .with_instance_number(Some(slice as i64 + 1))
}

fn setup_app(catalog: &Catalog, places: &[PlaceId], layout: Layout, active: PlaceId) -> KddvApp {
    let mut app = directory_app_with_series(&[1]);
    let mut workspace = Workspace::new(app.generation, catalog.clone());
    if layout != Layout::Single {
        assert!(workspace.set_layout(layout));
    }
    for &place in places {
        assert!(workspace.assign_series(place, place.index()));
    }
    if workspace.active() != active {
        assert!(workspace.focus_place(active));
    }
    if let ViewState::Directory(directory) = &mut app.state {
        directory.workspace = workspace;
        directory.shown = None;
        directory.other_views = [None, None, None];
    }
    app
}

fn show_initial(
    app: &mut KddvApp,
    ctx: &egui::Context,
    catalog: &Catalog,
    place: PlaceId,
    now: u64,
) {
    let levels = app.window_levels.clone();
    let (id, slot, values, outcome) = {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        let session = directory.workspace.place_mut(place).session_mut();
        let request = session.sync().expect("initial decode request");
        let image = image_for_frame(catalog, request.position.series, request.position.slice);
        let outcome = session.handle_response(
            DecodeResponse {
                generation: request.generation,
                id: request.id,
                result: Ok(image),
            },
            8192,
        );
        assert!(matches!(&outcome, ResponseOutcome::Shown { .. }));
        let choice = directory.workspace.place(place).window_choice();
        (request.id, choice.preset(), choice.values(&levels), outcome)
    };
    app.apply_decode_outcome_for_place(ctx, place, id, outcome, slot, values, ms(now));
}

fn pending_address(app: &KddvApp, place: PlaceId) -> RequestAddress {
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    let session = directory.workspace.place(place).session();
    let position = session.requested().expect("requested position");
    let request_id = session.outstanding_id().expect("outstanding request");
    RequestAddress {
        generation: session.generation(),
        place,
        assignment_revision: session.assignment_revision(),
        request_id,
        position,
    }
}

fn respond_ok(
    app: &mut KddvApp,
    ctx: &egui::Context,
    catalog: &Catalog,
    place: PlaceId,
    now: &mut u64,
) {
    let address = pending_address(app, place);
    let image = image_for_frame(catalog, address.position.series, address.position.slice);
    app.finish_worker_response(
        ctx,
        ms(*now),
        WorkerResponse {
            address,
            result: Ok(image),
        },
    );
    *now += 1;
}

fn respond_error(app: &mut KddvApp, ctx: &egui::Context, place: PlaceId, now: &mut u64) {
    let address = pending_address(app, place);
    app.finish_worker_response(
        ctx,
        ms(*now),
        WorkerResponse {
            address,
            result: Err(DecodeFailure::Load(LoadError::Corrupt)),
        },
    );
    *now += 1;
}

fn tap(app: &mut KddvApp, ctx: &egui::Context, key: egui::Key, now: &mut u64) {
    app.process_early_input(&[press(key, Some(key)), release_key(key)], ms(*now), ctx);
    *now += 1;
}

fn requested(app: &KddvApp, place: PlaceId) -> Option<kddv_native::session::Position> {
    match &app.state {
        ViewState::Directory(directory) => directory.workspace.place(place).session().requested(),
        _ => None,
    }
}

fn shown_slice(app: &KddvApp, place: PlaceId) -> Option<usize> {
    match &app.state {
        ViewState::Directory(directory) => directory
            .workspace
            .place(place)
            .session()
            .shown()
            .map(|shown| shown.position.slice),
        _ => None,
    }
}

fn camera_of(app: &KddvApp, place: PlaceId) -> Camera {
    match &app.state {
        ViewState::Directory(directory) => directory.workspace.place(place).camera(),
        _ => panic!("not directory"),
    }
}

fn camera_key_of(app: &KddvApp, place: PlaceId) -> Option<CameraKey> {
    match &app.state {
        ViewState::Directory(directory) => directory.workspace.place(place).camera_key(),
        _ => panic!("not directory"),
    }
}

fn active_place(app: &KddvApp) -> PlaceId {
    match &app.state {
        ViewState::Directory(directory) => directory.workspace.active(),
        _ => panic!("not directory"),
    }
}

fn render_grid(ctx: &egui::Context, app: &mut KddvApp, screen: egui::Vec2) {
    let overlay = app.sync_setup.as_ref().map(|setup| AnchorSetupOverlay {
        place: setup.current_place(),
        step: setup.current_index(),
        total: setup.places().len(),
        error: setup.error().map(|error| error.message()),
    });
    let show_info = app.show_info;
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
        ..Default::default()
    };
    let tool_overlay = ToolOverlay::default();
    let window_display = "тест".to_string();
    let mut outcome: Option<PlacesDrawOutcome> = None;
    let mut output = ctx.run_ui(input, |ui| {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        let mut options = PlaceDrawOptions {
            show_info,
            compact_labels: true,
            show_zoom_frame: false,
            overlay: &tool_overlay,
            anchor_setup: overlay,
            overlays: None,
            info_prefix: None,
            window_display: &window_display,
            actions: None,
        };
        outcome = Some(draw_directory_places(ui, directory, &mut options));
    });
    output.textures_delta.clear();
    let outcome = outcome.expect("places drawn");
    let (layout, expanded) = match &app.state {
        ViewState::Directory(directory) => {
            (directory.workspace.layout(), directory.workspace.expanded())
        }
        _ => panic!("not directory"),
    };
    app.view_geometry = outcome.active_geometry;
    app.view_geometries = outcome.geometries;
    app.view_geometry_layout = Some(layout);
    app.view_geometry_expanded = expanded;
    app.view_place_rects = outcome.rects;
    app.pointer_map = outcome.pointer_map;
}

fn set_place_camera_to_pixel(app: &mut KddvApp, place: PlaceId, pixel: [f64; 2]) {
    let geometry = app.view_geometries[place.index()].expect("place view geometry");
    let (spacing, display_width, display_height) = {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        let session = directory.workspace.place(place).session();
        let series_index = session.assigned_series().expect("series");
        let position = session.requested().expect("requested");
        let frame = &directory.workspace.catalog().series[series_index].frames[position.slice];
        (
            frame.pixel_spacing,
            frame.columns as f64 * frame.pixel_spacing[1],
            frame.rows as f64 * frame.pixel_spacing[0],
        )
    };
    assert!(close(geometry.image_width, display_width));
    assert!(close(geometry.image_height, display_height));
    let viewport_width = geometry.viewport_width();
    let viewport_height = geometry.viewport_height();
    let mut camera = camera_of(app, place);
    let scale = camera
        .scale(
            viewport_width,
            viewport_height,
            geometry.image_width,
            geometry.image_height,
        )
        .expect("camera scale");
    let desired = kddv_native::measure::pixel_to_physical(pixel, spacing);
    let center = camera.center();
    camera.pan_by_points(
        (center[0] - desired[0]) * scale,
        (center[1] - desired[1]) * scale,
        geometry.image_width,
        geometry.image_height,
        viewport_width,
        viewport_height,
    );
    assert!(close(camera.center()[0], desired[0]));
    assert!(close(camera.center()[1], desired[1]));
    let ViewState::Directory(directory) = &mut app.state else {
        panic!("not directory");
    };
    *directory.workspace.place_mut(place).camera_mut() = camera;
}

fn navigate_current_to(
    app: &mut KddvApp,
    ctx: &egui::Context,
    catalog: &Catalog,
    target: usize,
    now: &mut u64,
) {
    let place = app
        .sync_setup
        .as_ref()
        .expect("active setup")
        .current_place();
    let current = requested(app, place).expect("requested slice").slice;
    let delta = target as i64 - current as i64;
    assert!(target < catalog.series[place.index()].frames.len());
    if delta == 0 {
        return;
    }
    let key = if delta > 0 {
        egui::Key::K
    } else {
        egui::Key::J
    };
    let mut events = Vec::new();
    for _ in 0..delta.abs() {
        events.push(press(key, Some(key)));
        events.push(release_key(key));
    }
    app.process_early_input(&events, ms(*now), ctx);
    *now += 1;
    respond_ok(app, ctx, catalog, place, now);
}

fn action_rect(app: &KddvApp, action: PointerAction) -> Option<egui::Rect> {
    app.pointer_map
        .regions()
        .iter()
        .find(|region| region.kind == PointerRegionKind::Action(action))
        .map(|region| {
            egui::Rect::from_min_max(
                egui::pos2(region.rect.min_x as f32, region.rect.min_y as f32),
                egui::pos2(region.rect.max_x as f32, region.rect.max_y as f32),
            )
        })
}

fn click_at(app: &mut KddvApp, ctx: &egui::Context, pos: egui::Pos2, now: &mut u64) {
    let events = [
        pointer_button(pos, egui::PointerButton::Primary, true),
        pointer_button(pos, egui::PointerButton::Primary, false),
    ];
    app.process_early_input(&events, ms(*now), ctx);
    *now += 1;
}

fn assert_plan(
    controller: &SyncController,
    places: &[PlaceId],
    offset: f64,
    expected: &[Option<usize>],
) {
    let mut controller = controller.clone();
    controller.set_common_depth(offset).expect("depth offset");
    let plan = controller.plan().expect("sync plan");
    for (&place, expected_index) in places.iter().zip(expected.iter().copied()) {
        let entry = plan.target(place).expect("participant plan");
        match (expected_index, entry.slice) {
            (Some(index), SyncSliceTarget::Frame { index: actual, .. }) => {
                assert_eq!(actual, index, "offset {offset} place {place:?}");
            }
            (None, SyncSliceTarget::OutOfCoverage { .. }) => {}
            (expected, actual) => {
                panic!("offset {offset} place {place:?}: expected {expected:?}, got {actual:?}")
            }
        }
    }
}

#[test]
fn n15d_two_and_four_places_apply_anchors_and_match_n15a_mm() {
    let ctx = egui::Context::default();
    let catalog = n15a_catalog();
    let specs = n15a_specs();
    for (places, layout) in [
        (&[PlaceId::ONE, PlaceId::TWO][..], Layout::Pair),
        (&PlaceId::ALL[..], Layout::Grid),
    ] {
        let mut app = setup_app(&catalog, places, layout, places[0]);
        let mut now = 1u64;
        for &place in places {
            show_initial(&mut app, &ctx, &catalog, place, now);
            now += 1;
        }
        render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));
        app.start_sync_anchor_setup(ms(now)).expect("start setup");
        now += 1;
        render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));

        let total = places.len();
        for step in 0..total {
            let current = app
                .sync_setup
                .as_ref()
                .expect("setup draft")
                .current_place();
            assert_eq!(current, places[step]);
            assert_eq!(
                app.sync_setup.as_ref().expect("setup").current_index(),
                step
            );
            let neighbors: Vec<(PlaceId, Option<kddv_native::session::Position>)> = places
                .iter()
                .copied()
                .filter(|&place| place != current)
                .map(|place| (place, requested(&app, place)))
                .collect();
            let spec = specs[current.index()];
            navigate_current_to(&mut app, &ctx, &catalog, spec.anchor_slice, &mut now);
            assert_eq!(
                requested(&app, current).expect("requested").slice,
                spec.anchor_slice
            );
            for (neighbor, before) in &neighbors {
                assert_eq!(
                    requested(&app, *neighbor),
                    *before,
                    "neighbor {neighbor:?} moved"
                );
            }
            set_place_camera_to_pixel(&mut app, current, spec.anchor_pixel);
            tap(&mut app, &ctx, egui::Key::Enter, &mut now);
            let expected_index = if step + 1 < total {
                Some(step + 1)
            } else {
                None
            };
            assert_eq!(
                app.sync_setup.as_ref().map(|setup| setup.current_index()),
                expected_index
            );
        }
        assert!(app.sync_setup.is_none());
        let (leader, controller) = match &app.state {
            ViewState::Directory(directory) => (
                directory.workspace.active(),
                directory
                    .workspace
                    .sync_controller()
                    .expect("installed sync")
                    .clone(),
            ),
            _ => panic!("not directory"),
        };
        assert_eq!(leader, places[0]);
        assert_eq!(controller.leader(), places[0]);
        for &place in places {
            let spec = specs[place.index()];
            let member = controller.member(place).expect("sync member");
            let anchor = member.anchor();
            assert_eq!(anchor.frame_index, spec.anchor_slice);
            assert!(close(anchor.pixel[0], spec.anchor_pixel[0]));
            assert!(close(anchor.pixel[1], spec.anchor_pixel[1]));
            for (actual, expected) in anchor.patient_mm.into_iter().zip([12.0, -8.0, 0.0]) {
                assert!(
                    (actual - expected).abs() <= 1e-9,
                    "place {place:?} patient mm {actual} vs {expected}"
                );
            }
            assert_eq!(
                requested(&app, place).expect("requested").slice,
                spec.anchor_slice
            );
        }
        if places.len() == 4 {
            let cases: &[(f64, [Option<usize>; 4])] = &[
                (-7.6, [None, None, None, None]),
                (-6.0, [None, Some(0), Some(1), None]),
                (-2.5, [Some(2), Some(2), Some(3), Some(0)]),
                (-1.25, [Some(3), Some(2), Some(4), Some(0)]),
                (0.0, [Some(4), Some(3), Some(5), Some(1)]),
                (2.5, [Some(6), Some(4), Some(7), Some(2)]),
                (2.6, [Some(6), Some(4), Some(7), None]),
                (5.0, [Some(8), Some(5), Some(8), None]),
                (6.0, [None, Some(6), Some(9), None]),
                (7.5, [None, None, Some(10), None]),
                (7.6, [None, None, None, None]),
            ];
            for (offset, expected) in cases {
                assert_plan(&controller, places, *offset, expected);
            }
        }
    }
}

#[test]
fn n15d_readiness_and_cyclic_order_skip_empty_places() {
    let catalog = n15a_catalog();
    let mut now = 1u64;

    let mut single = setup_app(&catalog, &[PlaceId::ONE], Layout::Single, PlaceId::ONE);
    assert_eq!(
        single.start_sync_anchor_setup(ms(now)),
        Err(SetupError::GridRequired)
    );
    now += 1;

    let mut one_filled = setup_app(&catalog, &[PlaceId::ONE], Layout::Pair, PlaceId::ONE);
    assert_eq!(
        one_filled.start_sync_anchor_setup(ms(now)),
        Err(SetupError::GroupSize)
    );
    now += 1;

    let mut active_empty = setup_app(
        &catalog,
        &[PlaceId::ONE, PlaceId::THREE],
        Layout::Grid,
        PlaceId::TWO,
    );
    assert_eq!(
        active_empty.start_sync_anchor_setup(ms(now)),
        Err(SetupError::ActiveEmpty)
    );
    now += 1;

    let mut cyclic = setup_app(
        &catalog,
        &[PlaceId::ONE, PlaceId::TWO, PlaceId::FOUR],
        Layout::Grid,
        PlaceId::TWO,
    );
    cyclic
        .start_sync_anchor_setup(ms(now))
        .expect("cyclic start");
    now += 1;
    {
        let setup = cyclic.sync_setup.as_ref().expect("draft");
        assert_eq!(setup.places(), &[PlaceId::TWO, PlaceId::FOUR, PlaceId::ONE]);
        assert_eq!(setup.current_place(), PlaceId::TWO);
        assert_eq!(setup.leader(), PlaceId::TWO);
    }
    assert!(cyclic.cancel_sync_anchor_setup(ms(now)));
    now += 1;
    assert!(cyclic.sync_setup.is_none());
    assert_eq!(active_place(&cyclic), PlaceId::TWO);
    assert!(!matches!(&cyclic.state, ViewState::Directory(d) if d.workspace.has_sync()));

    let incompatible = incompatible_catalog();
    let mut bad = setup_app(
        &incompatible,
        &[PlaceId::ONE, PlaceId::TWO],
        Layout::Pair,
        PlaceId::ONE,
    );
    assert_eq!(
        bad.start_sync_anchor_setup(ms(now)),
        Err(SetupError::Sync(SyncError::IncompatibleAxes))
    );
    assert!(bad.sync_setup.is_none());
}

#[test]
fn n15d_invalid_point_waiting_error_and_cancel_button() {
    let ctx = egui::Context::default();
    let catalog = n15a_catalog();
    let places = &[PlaceId::ONE, PlaceId::TWO][..];
    let mut app = setup_app(&catalog, places, Layout::Pair, PlaceId::ONE);
    let mut now = 1u64;
    for &place in places {
        show_initial(&mut app, &ctx, &catalog, place, now);
        now += 1;
    }
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));
    app.start_sync_anchor_setup(ms(now)).expect("start setup");
    now += 1;
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));

    let place = PlaceId::ONE;
    let saved_camera = camera_of(&app, place);
    let saved_key = camera_key_of(&app, place);
    // Move the image so the fixed centre crosshair leaves the pixel centres.
    {
        let geometry = app.view_geometries[place.index()].expect("geometry");
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        let camera = directory.workspace.place_mut(place).camera_mut();
        camera.pan_by_points(
            1_000_000.0,
            0.0,
            geometry.image_width,
            geometry.image_height,
            geometry.viewport_width(),
            geometry.viewport_height(),
        );
    }
    tap(&mut app, &ctx, egui::Key::Enter, &mut now);
    assert_eq!(
        app.sync_setup.as_ref().and_then(|setup| setup.error()),
        Some(SetupError::OutsideImage)
    );
    assert_eq!(app.sync_setup.as_ref().expect("draft").current_index(), 0);

    // Restore a valid anchor pixel, then start loading another slice and try
    // to accept the old shown frame while the new request is unanswered.
    set_place_camera_to_pixel(&mut app, place, [5.0, 5.0]);
    let events = [
        press(egui::Key::K, Some(egui::Key::K)),
        release_key(egui::Key::K),
    ];
    app.process_early_input(&events, ms(now), &ctx);
    now += 1;
    assert_eq!(requested(&app, place).expect("requested").slice, 1);
    assert_eq!(shown_slice(&app, place), Some(0));
    tap(&mut app, &ctx, egui::Key::Enter, &mut now);
    assert_eq!(
        app.sync_setup.as_ref().and_then(|setup| setup.error()),
        Some(SetupError::FrameNotCurrent)
    );
    assert_eq!(app.sync_setup.as_ref().expect("draft").current_index(), 0);

    respond_error(&mut app, &ctx, place, &mut now);
    assert_eq!(shown_slice(&app, place), None);
    tap(&mut app, &ctx, egui::Key::Enter, &mut now);
    assert_eq!(
        app.sync_setup.as_ref().and_then(|setup| setup.error()),
        Some(SetupError::FrameNotShown)
    );

    // Cancel through the temporary button: previous request, camera and
    // focus come back, and the restored slice is requested again.
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));
    let cancel = action_rect(&app, PointerAction::CancelAnchorSetup).expect("cancel button");
    click_at(&mut app, &ctx, cancel.center(), &mut now);
    assert!(app.sync_setup.is_none());
    assert_eq!(requested(&app, place).expect("requested").slice, 0);
    assert_eq!(active_place(&app), PlaceId::ONE);
    assert_eq!(camera_of(&app, place), saved_camera);
    assert_eq!(camera_key_of(&app, place), saved_key);
    respond_ok(&mut app, &ctx, &catalog, place, &mut now);
    assert_eq!(shown_slice(&app, place), Some(0));
}

#[test]
fn setup_boundary_commands_only_move_the_current_place() {
    let ctx = egui::Context::default();
    let catalog = n15a_catalog();
    let places = &[PlaceId::ONE, PlaceId::TWO][..];
    let mut app = setup_app(&catalog, places, Layout::Pair, PlaceId::ONE);
    for &place in places {
        show_initial(&mut app, &ctx, &catalog, place, 1);
    }
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));
    app.start_sync_anchor_setup(ms(2)).expect("setup");
    let other = requested(&app, PlaceId::TWO);
    let g = egui::Key::G;
    let mut now = 3;
    tap(&mut app, &ctx, g, &mut now);
    tap(&mut app, &ctx, g, &mut now);
    assert_eq!(requested(&app, PlaceId::ONE).unwrap().slice, 8);
    respond_ok(&mut app, &ctx, &catalog, PlaceId::ONE, &mut now);
    app.process_early_input(
        &[key_event(g, Some(g), true, egui::Modifiers::SHIFT)],
        ms(now),
        &ctx,
    );
    assert_eq!(requested(&app, PlaceId::ONE).unwrap().slice, 0);
    assert_eq!(requested(&app, PlaceId::TWO), other);
}

#[test]
fn n15d_zoom_resize_wheel_pan_and_temporary_accept_button() {
    let ctx = egui::Context::default();
    let catalog = n15a_catalog();
    let places = &[PlaceId::ONE, PlaceId::TWO][..];
    let specs = n15a_specs();
    let mut app = setup_app(&catalog, places, Layout::Pair, PlaceId::ONE);
    let mut now = 1u64;
    for &place in places {
        show_initial(&mut app, &ctx, &catalog, place, now);
        now += 1;
    }
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));
    app.start_sync_anchor_setup(ms(now)).expect("start setup");
    now += 1;

    let current = PlaceId::ONE;
    // Zoom in with held Z+J around the fixed centre: the physical centre does
    // not move and the neighbour keeps its camera.
    let neighbor_camera = camera_of(&app, PlaceId::TWO);
    let zoom_before = camera_of(&app, current).zoom();
    let center_before = camera_of(&app, current).center();
    let zoom_events = [
        key_event(
            egui::Key::Z,
            Some(egui::Key::Z),
            true,
            egui::Modifiers::NONE,
        ),
        key_event(
            egui::Key::J,
            Some(egui::Key::J),
            true,
            egui::Modifiers::NONE,
        ),
        key_event(
            egui::Key::J,
            Some(egui::Key::J),
            false,
            egui::Modifiers::NONE,
        ),
        key_event(
            egui::Key::Z,
            Some(egui::Key::Z),
            false,
            egui::Modifiers::NONE,
        ),
    ];
    app.process_early_input(&zoom_events, ms(now), &ctx);
    now += 1;
    let after_zoom = camera_of(&app, current);
    assert!(after_zoom.zoom() > zoom_before);
    assert!(close(after_zoom.center()[0], center_before[0]));
    assert!(close(after_zoom.center()[1], center_before[1]));
    assert_eq!(camera_of(&app, PlaceId::TWO), neighbor_camera);

    // Window resize keeps the physical centre and the rendered geometry
    // follows the new cell size.
    render_grid(&ctx, &mut app, egui::vec2(640.0, 900.0));
    let after_resize = camera_of(&app, current);
    assert!(close(after_resize.center()[0], center_before[0]));
    assert!(close(after_resize.center()[1], center_before[1]));
    let resized_geometry = app.view_geometries[current.index()].expect("resized geometry");
    assert!(resized_geometry.area.width() > 0.0);

    // Wheel scrolls only the current setup place.
    let before_wheel = requested(&app, current).expect("requested").slice;
    app.process_early_input(&[wheel(1.0, egui::Modifiers::NONE)], ms(now), &ctx);
    now += 1;
    assert_eq!(
        requested(&app, current).expect("requested").slice,
        before_wheel + 1
    );
    assert_eq!(requested(&app, PlaceId::TWO).expect("requested").slice, 0);
    respond_ok(&mut app, &ctx, &catalog, current, &mut now);

    // Left-button drag scrolls the setup place too, without moving focus.
    let geometry = app.view_geometries[current.index()].expect("geometry");
    let start = geometry.area.center();
    let drag_events = [
        pointer_button(start, egui::PointerButton::Primary, true),
        pointer_moved(egui::pos2(start.x, start.y - 400.0)),
        pointer_button(
            egui::pos2(start.x, start.y - 400.0),
            egui::PointerButton::Primary,
            false,
        ),
    ];
    app.process_early_input(&drag_events, ms(now), &ctx);
    now += 1;
    let after_drag = requested(&app, current).expect("requested").slice;
    assert!(after_drag > 0);
    assert_eq!(requested(&app, PlaceId::TWO).expect("requested").slice, 0);
    respond_ok(&mut app, &ctx, &catalog, current, &mut now);

    // Q+J pans only the active setup place; its neighbour is unchanged.
    let neighbor_before_pan = camera_of(&app, PlaceId::TWO);
    let camera_before_pan = camera_of(&app, current);
    let pan_events = [
        press(egui::Key::Q, Some(egui::Key::Q)),
        key_event(
            egui::Key::J,
            Some(egui::Key::J),
            true,
            egui::Modifiers::NONE,
        ),
        key_event(
            egui::Key::J,
            Some(egui::Key::J),
            false,
            egui::Modifiers::NONE,
        ),
        key_event(
            egui::Key::Q,
            Some(egui::Key::Q),
            false,
            egui::Modifiers::NONE,
        ),
    ];
    app.process_early_input(&pan_events, ms(now), &ctx);
    now += 1;
    assert!(camera_of(&app, current) != camera_before_pan);
    assert_eq!(camera_of(&app, PlaceId::TWO), neighbor_before_pan);

    // Accept the first anchor through the temporary button.
    navigate_current_to(
        &mut app,
        &ctx,
        &catalog,
        specs[current.index()].anchor_slice,
        &mut now,
    );
    set_place_camera_to_pixel(&mut app, current, specs[current.index()].anchor_pixel);
    render_grid(&ctx, &mut app, egui::vec2(640.0, 900.0));
    let accept = action_rect(&app, PointerAction::AcceptAnchorSetup).expect("accept button");
    click_at(&mut app, &ctx, accept.center(), &mut now);
    assert_eq!(
        app.sync_setup.as_ref().expect("draft").current_place(),
        PlaceId::TWO
    );

    // Complete the last point with Enter; the anchor survives zoom and resize.
    let second = PlaceId::TWO;
    navigate_current_to(
        &mut app,
        &ctx,
        &catalog,
        specs[second.index()].anchor_slice,
        &mut now,
    );
    set_place_camera_to_pixel(&mut app, second, specs[second.index()].anchor_pixel);
    tap(&mut app, &ctx, egui::Key::Enter, &mut now);
    assert!(app.sync_setup.is_none());
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    let controller = directory
        .workspace
        .sync_controller()
        .expect("installed sync");
    for &place in places {
        let spec = specs[place.index()];
        let anchor = controller.member(place).expect("member").anchor();
        assert_eq!(anchor.frame_index, spec.anchor_slice);
        assert!(close(anchor.pixel[0], spec.anchor_pixel[0]));
        assert!(close(anchor.pixel[1], spec.anchor_pixel[1]));
    }
}

fn install_initial_link(
    app: &mut KddvApp,
    ctx: &egui::Context,
    catalog: &Catalog,
    places: &[PlaceId],
    anchor_slice: usize,
    anchor_pixel: [f64; 2],
    now: &mut u64,
) {
    let controller = {
        let members = places
            .iter()
            .map(|&place| {
                let series = &catalog.series[place.index()];
                let stack = SliceStack::from_series(series).expect("stack");
                SyncMember::new(place, stack, anchor_slice, anchor_pixel).expect("member")
            })
            .collect();
        SyncController::new(places[0], members).expect("controller")
    };
    {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        directory
            .workspace
            .install_sync(controller)
            .expect("install sync");
    }
    app.sync_directory_now(ms(*now), None);
    *now += 1;
    for &place in places {
        respond_ok(app, ctx, catalog, place, now);
    }
}

#[test]
fn n15d_cancel_on_last_step_of_resetup_restores_link_positions_cameras_and_focus() {
    let ctx = egui::Context::default();
    let catalog = n15a_catalog();
    let places = &[PlaceId::ONE, PlaceId::TWO][..];
    let mut app = setup_app(&catalog, places, Layout::Pair, PlaceId::ONE);
    let mut now = 1u64;
    install_initial_link(&mut app, &ctx, &catalog, places, 1, [1.5, 1.5], &mut now);
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));

    let (original_focus, original_controller) = match &app.state {
        ViewState::Directory(directory) => (
            directory.workspace.active(),
            directory
                .workspace
                .sync_controller()
                .expect("initial link")
                .clone(),
        ),
        _ => panic!("not directory"),
    };
    let saved: Vec<_> = places
        .iter()
        .map(|&place| {
            (
                place,
                requested(&app, place),
                camera_of(&app, place),
                camera_key_of(&app, place),
            )
        })
        .collect();

    app.start_sync_anchor_setup(ms(now))
        .expect("re-setup start");
    now += 1;
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));
    let first = PlaceId::ONE;
    navigate_current_to(&mut app, &ctx, &catalog, 2, &mut now);
    set_place_camera_to_pixel(&mut app, first, [5.0, 5.0]);
    tap(&mut app, &ctx, egui::Key::Enter, &mut now);
    assert_eq!(
        app.sync_setup.as_ref().expect("draft").current_place(),
        PlaceId::TWO
    );
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    assert_eq!(
        directory.workspace.sync_controller(),
        Some(&original_controller),
        "draft must not change the installed link before the last point"
    );

    // Last step: change slice and camera, then cancel with Esc.
    let last = PlaceId::TWO;
    let events = [
        press(egui::Key::K, Some(egui::Key::K)),
        release_key(egui::Key::K),
    ];
    app.process_early_input(&events, ms(now), &ctx);
    now += 1;
    set_place_camera_to_pixel(&mut app, last, [4.0, 4.0]);
    tap(&mut app, &ctx, egui::Key::Escape, &mut now);
    assert!(app.sync_setup.is_none());

    assert_eq!(active_place(&app), original_focus);
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    assert!(directory.workspace.has_sync());
    assert_eq!(
        directory.workspace.sync_controller(),
        Some(&original_controller)
    );
    for &(place, position, camera, key) in &saved {
        assert_eq!(requested(&app, place), position, "place {place:?}");
        assert_eq!(camera_of(&app, place), camera, "place {place:?}");
        assert_eq!(camera_key_of(&app, place), key, "place {place:?}");
    }

    // Restored frames that lost their pixels are requested again and the
    // old link resumes on the saved slices.
    for &(place, position, _, _) in &saved {
        let expected_slice = position.expect("saved requested").slice;
        if shown_slice(&app, place) != Some(expected_slice) {
            if match &app.state {
                ViewState::Directory(directory) => directory
                    .workspace
                    .place(place)
                    .session()
                    .outstanding_id()
                    .is_some(),
                _ => false,
            } {
                respond_ok(&mut app, &ctx, &catalog, place, &mut now);
            }
        }
        assert_eq!(shown_slice(&app, place), Some(expected_slice));
    }
}

#[test]
fn n15d_f5_and_generation_change_destroy_draft_without_restore() {
    let ctx = egui::Context::default();
    let catalog = n15a_catalog();
    let places = &[PlaceId::ONE, PlaceId::TWO][..];
    let mut now = 1u64;

    let mut app = setup_app(&catalog, places, Layout::Pair, PlaceId::ONE);
    for &place in places {
        show_initial(&mut app, &ctx, &catalog, place, now);
        now += 1;
    }
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));
    app.start_sync_anchor_setup(ms(now)).expect("start setup");
    now += 1;
    let events = [
        press(egui::Key::K, Some(egui::Key::K)),
        release_key(egui::Key::K),
    ];
    app.process_early_input(&events, ms(now), &ctx);
    now += 1;
    let generation_before = app.generation;
    tap(&mut app, &ctx, egui::Key::F5, &mut now);
    assert!(matches!(app.state, ViewState::Picker));
    assert!(app.sync_setup.is_none());
    assert_eq!(app.generation, generation_before + 1);

    // A workspace generation change also drops the draft without restoring
    // the old positions, cameras or sessions.
    let mut app = setup_app(&catalog, places, Layout::Pair, PlaceId::ONE);
    for &place in places {
        show_initial(&mut app, &ctx, &catalog, place, now);
        now += 1;
    }
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));
    app.start_sync_anchor_setup(ms(now)).expect("start setup");
    now += 1;
    set_place_camera_to_pixel(&mut app, PlaceId::ONE, [5.0, 5.0]);
    let ViewState::Directory(directory) = &mut app.state else {
        panic!("not directory");
    };
    let next_generation = directory.workspace.generation() + 1;
    directory
        .workspace
        .reset_generation(next_generation, catalog.clone());
    app.process_early_input(&[], ms(now), &ctx);
    assert!(app.sync_setup.is_none());
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    for &place in &PlaceId::ALL {
        let session = directory.workspace.place(place).session();
        assert_eq!(session.assigned_series(), None);
        assert_eq!(session.requested(), None);
        assert_eq!(directory.workspace.place(place).camera(), Camera::default());
    }
    assert_eq!(directory.workspace.generation(), next_generation);
}
