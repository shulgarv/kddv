//! N15e common physical scale, local shift and W/C through the real
//! setup, camera, window and expansion routes.

use super::common::*;
use crate::*;
use kddv_native::camera::{drag_zoom_factor, zoom_factor, MAX_POINTS_PER_MM, MIN_POINTS_PER_MM};
use kddv_native::decode::WorkerResponse;
use kddv_native::measure::{FrameKey, LineMeasurement, Measurement};
use kddv_native::series::{Catalog, FrameRef, Series};
use kddv_native::session::Position;
use kddv_native::slice_geometry::SliceStack;
use kddv_native::source::FrameSource;
use kddv_native::sync::{SyncController, SyncMember};
use kddv_native::sync_view;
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
            let path = PathBuf::from(format!("n15e-{index}-{slice}.dcm"));
            FrameRef {
                path: path.clone(),
                source: FrameSource::File(path),
                sop_instance_uid: format!("n15e.{index}.{slice}"),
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
        series_instance_uid: format!("series.n15e.{index}"),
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

fn image_for(catalog: &Catalog, series_index: usize, slice: usize) -> frame::Image {
    let frame = &catalog.series[series_index].frames[slice];
    let value = series_index as f64 * 1000.0 + slice as f64;
    frame::Image::new(
        frame.columns,
        frame.rows,
        frame.pixel_spacing,
        vec![value; frame.columns * frame.rows],
    )
    .expect("valid sync view image")
    .with_instance_number(Some(slice as i64 + 1))
}

fn setup_app(
    catalog: &Catalog,
    places: &[PlaceId],
    layout: Layout,
    active: PlaceId,
    initial_slices: &[usize],
) -> KddvApp {
    let mut app = directory_app_with_series(&[1]);
    let mut workspace = Workspace::new(app.generation, catalog.clone());
    if layout != Layout::Single {
        assert!(workspace.set_layout(layout));
    }
    for &place in places {
        let series = place.index();
        assert!(workspace.assign_series(place, series));
        let slice = initial_slices[place.index()];
        let session = workspace.place_mut(place).session_mut();
        if slice != 0 {
            assert!(session.restore_navigation_state(Some(Position { series, slice }), false,));
        }
    }
    if workspace.active() != active {
        assert!(workspace.focus_place(active));
    }
    if let ViewState::Directory(directory) = &mut app.state {
        directory.workspace = workspace;
        directory.shown = None;
        directory.other_views = [None, None, None];
    }
    app.sync_directory_now(ms(0), None);
    app
}

fn pending_address(app: &KddvApp, place: PlaceId) -> kddv_native::decode::RequestAddress {
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    let session = directory.workspace.place(place).session();
    let position = session.requested().expect("requested position");
    let request_id = session.outstanding_id().expect("outstanding request");
    kddv_native::decode::RequestAddress {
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
    let image = image_for(catalog, address.position.series, address.position.slice);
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

fn respond_pending(
    app: &mut KddvApp,
    ctx: &egui::Context,
    catalog: &Catalog,
    places: &[PlaceId],
    now: &mut u64,
) {
    for &place in places {
        let pending = match &app.state {
            ViewState::Directory(directory) => {
                let session = directory.workspace.place(place).session();
                session.outstanding_id().is_some() && !session.is_out_of_coverage()
            }
            _ => false,
        };
        if pending {
            respond_ok(app, ctx, catalog, place, now);
        }
    }
}

fn camera_of(app: &KddvApp, place: PlaceId) -> Camera {
    match &app.state {
        ViewState::Directory(directory) => directory.workspace.place(place).camera(),
        _ => panic!("not directory"),
    }
}

fn choice_of(app: &KddvApp, place: PlaceId) -> WindowChoice {
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    directory.workspace.place(place).window_choice()
}

fn active_place(app: &KddvApp) -> PlaceId {
    match &app.state {
        ViewState::Directory(directory) => directory.workspace.active(),
        _ => panic!("not directory"),
    }
}

fn shown_slice(app: &KddvApp, place: PlaceId) -> Option<usize> {
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    directory
        .workspace
        .place(place)
        .session()
        .shown()
        .map(|shown| shown.position.slice)
}

fn is_out_of_coverage(app: &KddvApp, place: PlaceId) -> bool {
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    directory
        .workspace
        .place(place)
        .session()
        .is_out_of_coverage()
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

fn physical_scale(app: &KddvApp, place: PlaceId) -> f64 {
    let geometry = app.view_geometries[place.index()].expect("geometry");
    let (width, height) = match &app.state {
        ViewState::Directory(directory) => directory
            .view(place)
            .map(|view| {
                let image = view.frame.image();
                (image.display_width(), image.display_height())
            })
            .unwrap_or((geometry.image_width, geometry.image_height)),
        _ => (geometry.image_width, geometry.image_height),
    };
    camera_of(app, place)
        .scale(
            geometry.viewport_width(),
            geometry.viewport_height(),
            width,
            height,
        )
        .expect("physical scale")
}

fn frame_key_of(app: &KddvApp, place: PlaceId) -> FrameKey {
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    let shown = directory
        .workspace
        .place(place)
        .session()
        .shown()
        .expect("shown frame");
    FrameKey::Series {
        generation: app.generation,
        series: shown.position.series,
        slice: shown.position.slice,
    }
}

fn build_controller(catalog: &Catalog, places: &[PlaceId]) -> SyncController {
    let specs = n15a_specs();
    let members = places
        .iter()
        .map(|&place| {
            let spec = specs[place.index()];
            let stack =
                SliceStack::from_series(&catalog.series[place.index()]).expect("series stack");
            SyncMember::new(place, stack, spec.anchor_slice, spec.anchor_pixel)
                .expect("sync member")
        })
        .collect();
    SyncController::new(places[0], members).expect("sync controller")
}

fn install_link(app: &mut KddvApp, controller: SyncController, scale: f64) {
    {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        directory
            .workspace
            .install_sync_with_scale(controller, Some(scale))
            .expect("install sync view");
    }
    let slot = app.window_slot();
    let values = app.current_window_values();
    app.apply_window_to_views(slot, values);
}

fn tap(app: &mut KddvApp, ctx: &egui::Context, key: egui::Key, now: &mut u64) {
    app.process_early_input(&[press(key, Some(key)), release_key(key)], ms(*now), ctx);
    *now += 1;
}

fn keyboard_zoom(app: &mut KddvApp, ctx: &egui::Context, inward: bool, now: &mut u64) {
    let step_key = if inward { egui::Key::J } else { egui::Key::K };
    let events = [
        key_event(
            egui::Key::Z,
            Some(egui::Key::Z),
            true,
            egui::Modifiers::NONE,
        ),
        key_event(step_key, Some(step_key), true, egui::Modifiers::NONE),
        key_event(step_key, Some(step_key), false, egui::Modifiers::NONE),
        key_event(
            egui::Key::Z,
            Some(egui::Key::Z),
            false,
            egui::Modifiers::NONE,
        ),
    ];
    app.process_early_input(&events, ms(*now), ctx);
    *now += 1;
}

fn pointer_zoom_drag(app: &mut KddvApp, pos: egui::Pos2, vertical_delta: f32, now: &mut u64) {
    let moved = egui::pos2(pos.x, pos.y + vertical_delta);
    let events = [
        pointer_button(pos, egui::PointerButton::Secondary, true),
        pointer_moved(moved),
        pointer_button(moved, egui::PointerButton::Secondary, false),
    ];
    app.process_pointer_events(&events, ms(*now));
    *now += 1;
}

fn pointer_pan_drag(app: &mut KddvApp, pos: egui::Pos2, dx: f32, dy: f32, now: &mut u64) {
    let moved = egui::pos2(pos.x + dx, pos.y + dy);
    let events = [
        pointer_button(pos, egui::PointerButton::Middle, true),
        pointer_moved(moved),
        pointer_button(moved, egui::PointerButton::Middle, false),
    ];
    app.process_pointer_events(&events, ms(*now));
    *now += 1;
}

fn assert_cameras_close(actual: &[(PlaceId, Camera)], expected: &[(PlaceId, Camera)]) {
    assert_eq!(actual.len(), expected.len());
    for ((a_place, a), (e_place, e)) in actual.iter().zip(expected.iter()) {
        assert_eq!(a_place, e_place);
        assert!(
            close(a.center()[0], e.center()[0]) && close(a.center()[1], e.center()[1]),
            "center {a_place:?}: {a:?} vs {e:?}"
        );
        match (a.physical_scale(), e.physical_scale()) {
            (Some(actual), Some(expected)) => {
                assert!(
                    close(actual, expected),
                    "scale {a_place:?}: {actual} vs {expected}"
                )
            }
            (actual, expected) => assert_eq!(actual, expected, "scale {a_place:?}"),
        }
    }
}

#[test]
fn n15e_confirmation_takes_leader_scale_windows_and_aligns_anchors() {
    let ctx = egui::Context::default();
    let catalog = n15a_catalog();
    let specs = n15a_specs();
    let places = &PlaceId::ALL[..];
    let initial_slices: Vec<usize> = specs.iter().map(|spec| spec.anchor_slice).collect();
    let mut app = setup_app(
        &catalog,
        places,
        Layout::Grid,
        PlaceId::ONE,
        &initial_slices,
    );
    let mut now = 1u64;
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));

    // Leader has a non-default manual W/C; another member starts with a
    // different preset. Confirmation must take the leader's choice.
    let manual = WindowValues::new(777, -123).expect("manual window");
    assert!(app.apply_manual_window(manual));
    {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        assert!(directory
            .workspace
            .place_mut(PlaceId::TWO)
            .window_choice_mut()
            .set_preset(WindowSlot::Two));
    }
    let levels_before = app.window_levels.clone();

    app.start_sync_anchor_setup(ms(now)).expect("start setup");
    now += 1;
    let mut expected_scale = None;
    for &expected_place in places {
        let current = app
            .sync_setup
            .as_ref()
            .expect("setup draft")
            .current_place();
        assert_eq!(current, expected_place);
        if current == PlaceId::ONE {
            let geometry = app.view_geometries[current.index()].expect("geometry");
            let mut camera = camera_of(&app, current);
            assert!(camera.zoom_by_steps(
                1,
                10,
                2,
                geometry.image_width,
                geometry.image_height,
                geometry.viewport_width(),
                geometry.viewport_height(),
                geometry.center_anchor(),
            ));
            let ViewState::Directory(directory) = &mut app.state else {
                panic!("not directory");
            };
            *directory.workspace.place_mut(current).camera_mut() = camera;
        }
        set_place_camera_to_pixel(&mut app, current, specs[current.index()].anchor_pixel);
        if current == PlaceId::ONE {
            expected_scale = Some(physical_scale(&app, current));
        }
        tap(&mut app, &ctx, egui::Key::Enter, &mut now);
    }
    assert!(app.sync_setup.is_none());
    let expected_scale = expected_scale.expect("leader scale");
    assert!((MIN_POINTS_PER_MM..=MAX_POINTS_PER_MM).contains(&expected_scale));
    assert_eq!(app.window_levels, levels_before);

    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    let controller = directory
        .workspace
        .sync_controller()
        .expect("installed controller")
        .clone();
    let expected_choice = {
        let mut choice = WindowChoice::new(WindowSlot::One);
        assert!(choice.set_manual(manual));
        choice
    };
    for &place in places {
        assert_eq!(choice_of(&app, place), expected_choice, "choice {place:?}");
        let view = directory.view(place).expect("view");
        assert_eq!(view.frame.slot(), WindowSlot::One);
        assert_eq!(view.frame.values(), manual);
        let scale = physical_scale(&app, place);
        assert!(close(scale, expected_scale), "scale {place:?}: {scale}");
        assert_eq!(camera_of(&app, place).physical_scale(), Some(scale));

        let spec = specs[place.index()];
        let member = controller.member(place).expect("member");
        let anchor = member.anchor().local_mm;
        let slice = shown_slice(&app, place).expect("shown");
        let expected_center =
            sync_view::local_mm_to_image_physical(member, slice, [anchor[0], anchor[1]])
                .expect("anchor center");
        let camera = camera_of(&app, place);
        assert!(close(camera.center()[0], expected_center[0]));
        assert!(close(camera.center()[1], expected_center[1]));
        assert_eq!(slice, spec.anchor_slice);

        // A known 7.5 mm length occupies the same screen segment in every
        // series regardless of pixel spacing and image size.
        let geometry = app.view_geometries[place.index()].expect("geometry");
        let view_center = camera
            .viewport_point_of(
                camera.center(),
                geometry.viewport_width(),
                geometry.viewport_height(),
                geometry.image_width,
                geometry.image_height,
            )
            .expect("center point");
        assert!(close(view_center[0], geometry.viewport_width() * 0.5));
        assert!(close(view_center[1], geometry.viewport_height() * 0.5));
        for delta in [[7.5, 0.0], [0.0, 7.5]] {
            let other = camera
                .viewport_point_of(
                    [camera.center()[0] + delta[0], camera.center()[1] + delta[1]],
                    geometry.viewport_width(),
                    geometry.viewport_height(),
                    geometry.image_width,
                    geometry.image_height,
                )
                .expect("length point");
            let screen_length = (other[0] - view_center[0]).hypot(other[1] - view_center[1]);
            assert!(close(screen_length, 7.5 * expected_scale), "{place:?}");
        }
    }
}

#[test]
fn n15e_zoom_pan_reset_bounds_leader_and_independent_places() {
    let ctx = egui::Context::default();
    let catalog = n15a_catalog();
    let specs = n15a_specs();
    let places = &PlaceId::ALL[..];
    let initial_slices: Vec<usize> = specs.iter().map(|spec| spec.anchor_slice).collect();
    let mut app = setup_app(
        &catalog,
        places,
        Layout::Grid,
        PlaceId::ONE,
        &initial_slices,
    );
    let mut now = 1u64;
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));
    {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        assert!(directory
            .workspace
            .place_mut(PlaceId::THREE)
            .window_choice_mut()
            .set_preset(WindowSlot::Two));
    }
    let independent_before: Vec<(PlaceId, Camera)> = [PlaceId::THREE, PlaceId::FOUR]
        .iter()
        .map(|&place| (place, camera_of(&app, place)))
        .collect();

    // Link only ONE and TWO; THREE and FOUR stay independent.
    let linked = &[PlaceId::ONE, PlaceId::TWO][..];
    let controller = build_controller(&catalog, linked);
    let leader_scale = physical_scale(&app, PlaceId::ONE);
    install_link(&mut app, controller, leader_scale);
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));
    let initial: Vec<(PlaceId, Camera)> = linked
        .iter()
        .map(|&place| (place, camera_of(&app, place)))
        .collect();
    for &place in linked {
        assert!(close(physical_scale(&app, place), leader_scale));
    }
    for (place, camera) in &independent_before {
        assert_eq!(camera_of(&app, *place), *camera, "independent {place:?}");
    }

    // Keyboard zoom around the centre changes one common physical scale and
    // leaves every linked centre and the independent places untouched.
    let step_percent = app.viewer_settings.zoom_step_percent;
    keyboard_zoom(&mut app, &ctx, true, &mut now);
    let factor = zoom_factor(1, 1, step_percent);
    for &place in linked {
        assert!(close(physical_scale(&app, place), leader_scale * factor));
        assert!(close(
            camera_of(&app, place).center()[0],
            initial[linked.iter().position(|p| *p == place).unwrap()]
                .1
                .center()[0]
        ));
        assert!(close(
            camera_of(&app, place).center()[1],
            initial[linked.iter().position(|p| *p == place).unwrap()]
                .1
                .center()[1]
        ));
    }
    for (place, camera) in &independent_before {
        assert_eq!(
            camera_of(&app, *place),
            *camera,
            "independent zoom {place:?}"
        );
    }

    // Repeated reciprocal zoom returns to the same view without accumulating
    // a fit-relative coefficient error.
    for _ in 0..10 {
        keyboard_zoom(&mut app, &ctx, false, &mut now);
        keyboard_zoom(&mut app, &ctx, true, &mut now);
    }
    // One final zoom-out pairs with the initial zoom-in above.
    keyboard_zoom(&mut app, &ctx, false, &mut now);
    let after_repeat: Vec<(PlaceId, Camera)> = linked
        .iter()
        .map(|&place| (place, camera_of(&app, place)))
        .collect();
    for ((place, expected), (_, actual)) in initial.iter().zip(after_repeat.iter()) {
        assert!(close(actual.center()[0], expected.center()[0]), "{place:?}");
        assert!(close(actual.center()[1], expected.center()[1]), "{place:?}");
        assert!(close(physical_scale(&app, *place), leader_scale));
    }
    for (place, camera) in &independent_before {
        assert_eq!(
            camera_of(&app, *place),
            *camera,
            "independent repeat {place:?}"
        );
    }

    // Pointer zoom keeps the active image point under the pointer and moves
    // the whole group; dragging back restores the exact previous view.
    let geometry = app.view_geometries[PlaceId::ONE.index()].expect("geometry");
    let pointer = egui::pos2(
        geometry.area.min.x + geometry.area.width() * 0.3,
        geometry.area.min.y + geometry.area.height() * 0.4,
    );
    let local_anchor = [
        f64::from(pointer.x - geometry.area.min.x),
        f64::from(pointer.y - geometry.area.min.y),
    ];
    let active_before = camera_of(&app, PlaceId::ONE);
    let image_point_before = active_before
        .image_point_at(
            local_anchor,
            geometry.viewport_width(),
            geometry.viewport_height(),
            geometry.image_width,
            geometry.image_height,
        )
        .expect("image point");
    let before_pointer: Vec<(PlaceId, Camera)> = linked
        .iter()
        .map(|&place| (place, camera_of(&app, place)))
        .collect();
    pointer_zoom_drag(&mut app, pointer, -100.0, &mut now);
    let active_after = camera_of(&app, PlaceId::ONE);
    let image_point_after = active_after
        .image_point_at(
            local_anchor,
            geometry.viewport_width(),
            geometry.viewport_height(),
            geometry.image_width,
            geometry.image_height,
        )
        .expect("image point after");
    assert!(close(image_point_after[0], image_point_before[0]));
    assert!(close(image_point_after[1], image_point_before[1]));
    let drag_factor = drag_zoom_factor(-100.0);
    for &place in linked {
        assert!(close(
            physical_scale(&app, place),
            leader_scale * drag_factor
        ));
    }
    for (place, camera) in &independent_before {
        assert_eq!(
            camera_of(&app, *place),
            *camera,
            "independent pointer {place:?}"
        );
    }
    pointer_zoom_drag(&mut app, pointer, 100.0, &mut now);
    let reversed: Vec<(PlaceId, Camera)> = linked
        .iter()
        .map(|&place| (place, camera_of(&app, place)))
        .collect();
    assert_cameras_close(&reversed, &before_pointer);

    // Common pointer pan: every linked local centre moves by the same screen
    // delta divided by the common physical scale.
    let scale = physical_scale(&app, PlaceId::ONE);
    let active_before = camera_of(&app, PlaceId::ONE);
    let dx = 120.0;
    let dy = -50.0;
    pointer_pan_drag(&mut app, pointer, dx as f32, dy as f32, &mut now);
    let active_after = camera_of(&app, PlaceId::ONE);
    assert!(close(
        active_after.center()[0],
        active_before.center()[0] - dx / scale
    ));
    assert!(close(
        active_after.center()[1],
        active_before.center()[1] - dy / scale
    ));
    let controller = match &app.state {
        ViewState::Directory(directory) => directory
            .workspace
            .sync_controller()
            .expect("controller")
            .clone(),
        _ => panic!("not directory"),
    };
    for &place in linked {
        let member = controller.member(place).expect("member");
        let slice = shown_slice(&app, place).expect("shown");
        let before_local = sync_view::image_physical_to_local_mm(
            member,
            slice,
            before_pointer[linked.iter().position(|p| *p == place).unwrap()]
                .1
                .center(),
        )
        .expect("before local");
        let after_local =
            sync_view::image_physical_to_local_mm(member, slice, camera_of(&app, place).center())
                .expect("after local");
        assert!(close(after_local[0] - before_local[0], -dx / scale));
        assert!(close(after_local[1] - before_local[1], -dy / scale));
        assert!(close(physical_scale(&app, place), scale));
    }
    for (place, camera) in &independent_before {
        assert_eq!(
            camera_of(&app, *place),
            *camera,
            "independent pan {place:?}"
        );
    }
    pointer_pan_drag(&mut app, pointer, -dx as f32, -dy as f32, &mut now);
    let reversed: Vec<(PlaceId, Camera)> = linked
        .iter()
        .map(|&place| (place, camera_of(&app, place)))
        .collect();
    assert_cameras_close(&reversed, &before_pointer);

    // Leader change keeps the current view; common reset fits the active
    // member's image and returns every member to its anchor plus correction.
    let before_focus: Vec<(PlaceId, Camera)> = linked
        .iter()
        .map(|&place| (place, camera_of(&app, place)))
        .collect();
    assert!(app.focus_view_place(PlaceId::TWO, ms(now)));
    now += 1;
    let after_focus: Vec<(PlaceId, Camera)> = linked
        .iter()
        .map(|&place| (place, camera_of(&app, place)))
        .collect();
    assert_eq!(after_focus, before_focus);
    assert_eq!(active_place(&app), PlaceId::TWO);

    tap(&mut app, &ctx, egui::Key::Space, &mut now);
    let two_geometry = app.view_geometries[PlaceId::TWO.index()].expect("geometry");
    let (two_width, two_height) = match &app.state {
        ViewState::Directory(directory) => {
            let image = directory.view(PlaceId::TWO).expect("view").frame.image();
            (image.display_width(), image.display_height())
        }
        _ => panic!("not directory"),
    };
    let expected_fit = Camera::fit_scale(
        two_geometry.viewport_width(),
        two_geometry.viewport_height(),
        two_width,
        two_height,
    )
    .expect("fit")
    .clamp(MIN_POINTS_PER_MM, MAX_POINTS_PER_MM);
    for &place in linked {
        assert!(close(physical_scale(&app, place), expected_fit));
        let member = controller.member(place).expect("member");
        let anchor = member.anchor().local_mm;
        let slice = shown_slice(&app, place).expect("shown");
        let expected_center =
            sync_view::local_mm_to_image_physical(member, slice, [anchor[0], anchor[1]])
                .expect("anchor center");
        assert!(close(
            camera_of(&app, place).center()[0],
            expected_center[0]
        ));
        assert!(close(
            camera_of(&app, place).center()[1],
            expected_center[1]
        ));
    }
    for (place, camera) in &independent_before {
        assert_eq!(
            camera_of(&app, *place),
            *camera,
            "independent reset {place:?}"
        );
    }

    // Common zoom bounds clamp one physical scale for all linked members.
    assert!(app.zoom_camera(1, 10_000));
    for &place in linked {
        assert!(close(physical_scale(&app, place), MAX_POINTS_PER_MM));
    }
    assert!(app.zoom_camera(-1, 10_000));
    for &place in linked {
        assert!(close(physical_scale(&app, place), MIN_POINTS_PER_MM));
    }
    assert!(!app.zoom_camera(-1, 1));
    for (place, camera) in &independent_before {
        assert_eq!(
            camera_of(&app, *place),
            *camera,
            "independent bounds {place:?}"
        );
    }
}

#[test]
fn n15e_expand_resize_ooc_windows_and_break_preserve_views() {
    let ctx = egui::Context::default();
    let catalog = n15a_catalog();
    let specs = n15a_specs();
    let places = &PlaceId::ALL[..];
    let initial_slices: Vec<usize> = specs.iter().map(|spec| spec.anchor_slice).collect();
    let mut app = setup_app(
        &catalog,
        places,
        Layout::Grid,
        PlaceId::ONE,
        &initial_slices,
    );
    let mut now = 1u64;
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));

    let key_one = frame_key_of(&app, PlaceId::ONE);
    let key_four = frame_key_of(&app, PlaceId::FOUR);
    let line = LineMeasurement::new([1.0, 1.0], [3.0, 1.0]).expect("line");
    assert!(app.measurements.push(key_one, Measurement::Line(line)));

    // Independent TWO starts with another preset and must stay untouched.
    {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        assert!(directory
            .workspace
            .place_mut(PlaceId::TWO)
            .window_choice_mut()
            .set_preset(WindowSlot::Two));
    }
    let linked = &[PlaceId::ONE, PlaceId::FOUR][..];
    let controller = build_controller(&catalog, linked);
    let scale = 5.0;
    install_link(&mut app, controller, scale);
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));
    assert_eq!(choice_of(&app, PlaceId::ONE), WindowChoice::default());
    assert_eq!(choice_of(&app, PlaceId::FOUR), WindowChoice::default());
    assert_eq!(choice_of(&app, PlaceId::TWO).preset(), WindowSlot::Two);
    assert_eq!(choice_of(&app, PlaceId::THREE), WindowChoice::default());
    assert_eq!(app.measurements.get(key_one).len(), 1);
    assert!(app.measurements.get(key_four).is_empty());

    let custom1 = WindowValues::new(900, -40).expect("manual");
    assert!(app.apply_manual_window(custom1));
    let levels_before = app.window_levels.clone();
    for &place in linked {
        assert_eq!(choice_of(&app, place).manual(), Some(custom1));
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        let view = directory.view(place).expect("view");
        assert_eq!(view.frame.slot(), WindowSlot::One);
        assert_eq!(view.frame.values(), custom1);
    }
    assert_eq!(choice_of(&app, PlaceId::TWO).preset(), WindowSlot::Two);
    assert_eq!(choice_of(&app, PlaceId::THREE), WindowChoice::default());
    assert_eq!(app.window_levels, levels_before);
    let hu_one = match &app.state {
        ViewState::Directory(directory) => directory
            .view(PlaceId::ONE)
            .expect("view")
            .frame
            .image()
            .hu_at(0, 0),
        _ => None,
    };
    assert_eq!(hu_one, Some(specs[0].anchor_slice as f64));

    // Expand: physical scale and centre survive the larger active viewport
    // and the hidden linked place keeps its own camera and target W/C.
    let before_expand_one = camera_of(&app, PlaceId::ONE);
    let before_expand_four = camera_of(&app, PlaceId::FOUR);
    let scale_one = physical_scale(&app, PlaceId::ONE);
    let geometry_before = app.view_geometries[PlaceId::ONE.index()].expect("geometry");
    assert!(app.toggle_view_expand(ms(now)));
    now += 1;
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));
    let geometry_expanded = app.view_geometries[PlaceId::ONE.index()].expect("geometry");
    assert!(geometry_expanded.area.width() > geometry_before.area.width());
    assert_eq!(camera_of(&app, PlaceId::ONE), before_expand_one);
    assert_eq!(camera_of(&app, PlaceId::FOUR), before_expand_four);
    assert!(close(physical_scale(&app, PlaceId::ONE), scale_one));

    let custom2 = WindowValues::new(1300, 250).expect("manual");
    assert!(app.apply_manual_window(custom2));
    assert_eq!(choice_of(&app, PlaceId::FOUR).manual(), Some(custom2));
    {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        let hidden = directory.view(PlaceId::FOUR).expect("hidden view");
        assert_eq!(hidden.frame.values(), custom2);
    }
    assert_eq!(choice_of(&app, PlaceId::TWO).preset(), WindowSlot::Two);
    assert_eq!(app.window_levels, levels_before);

    assert!(app.toggle_view_expand(ms(now)));
    now += 1;
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));
    assert_eq!(camera_of(&app, PlaceId::ONE), before_expand_one);
    assert_eq!(camera_of(&app, PlaceId::FOUR), before_expand_four);

    // Window resize preserves the common physical scale and physical centre.
    render_grid(&ctx, &mut app, egui::vec2(640.0, 900.0));
    assert_eq!(camera_of(&app, PlaceId::ONE), before_expand_one);
    assert_eq!(camera_of(&app, PlaceId::FOUR), before_expand_four);
    for &place in linked {
        let geometry = app.view_geometries[place.index()].expect("resized geometry");
        let camera = camera_of(&app, place);
        let center = camera
            .image_point_at(
                [
                    geometry.viewport_width() * 0.5,
                    geometry.viewport_height() * 0.5,
                ],
                geometry.viewport_width(),
                geometry.viewport_height(),
                geometry.image_width,
                geometry.image_height,
            )
            .expect("viewport centre");
        assert!(close(center[0], camera.center()[0]));
        assert!(close(center[1], camera.center()[1]));
    }
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));

    // Step the long leader past the short linked series: FOUR goes out of
    // coverage, loses pixels, keeps its remembered W/C and camera target.
    for _ in 0..3 {
        tap(&mut app, &ctx, egui::Key::K, &mut now);
        respond_pending(&mut app, &ctx, &catalog, linked, &mut now);
    }
    assert!(is_out_of_coverage(&app, PlaceId::FOUR));
    {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        assert!(directory.view(PlaceId::FOUR).is_none());
    }
    assert_eq!(choice_of(&app, PlaceId::FOUR).manual(), Some(custom2));
    let short_camera_ooc = camera_of(&app, PlaceId::FOUR);

    let custom3 = WindowValues::new(1600, 300).expect("manual");
    assert!(app.apply_manual_window(custom3));
    assert_eq!(choice_of(&app, PlaceId::FOUR).manual(), Some(custom3));
    assert_eq!(choice_of(&app, PlaceId::TWO).preset(), WindowSlot::Two);

    tap(&mut app, &ctx, egui::Key::J, &mut now);
    respond_pending(&mut app, &ctx, &catalog, linked, &mut now);
    assert!(!is_out_of_coverage(&app, PlaceId::FOUR));
    assert_eq!(shown_slice(&app, PlaceId::FOUR), Some(2));
    {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        let view = directory.view(PlaceId::FOUR).expect("returned view");
        assert_eq!(view.frame.slot(), WindowSlot::One);
        assert_eq!(view.frame.values(), custom3);
        assert_eq!(view.frame.image().hu_at(0, 0), Some(3002.0));
    }
    let controller = match &app.state {
        ViewState::Directory(directory) => directory
            .workspace
            .sync_controller()
            .expect("controller")
            .clone(),
        _ => panic!("not directory"),
    };
    let member = controller.member(PlaceId::FOUR).expect("member");
    let plan = controller.plan().expect("plan");
    let target = plan.target(PlaceId::FOUR).expect("participant");
    let expected_center = sync_view::local_mm_to_image_physical(
        member,
        2,
        [target.target_mm[0], target.target_mm[1]],
    )
    .expect("returned center");
    let returned = camera_of(&app, PlaceId::FOUR);
    assert!(close(returned.center()[0], expected_center[0]));
    assert!(close(returned.center()[1], expected_center[1]));
    assert!(close(physical_scale(&app, PlaceId::FOUR), scale));
    assert!(close(returned.center()[0], short_camera_ooc.center()[0]));
    assert!(close(returned.center()[1], short_camera_ooc.center()[1]));
    assert!(close(
        physical_scale(&app, PlaceId::FOUR),
        short_camera_ooc.physical_scale().expect("scale")
    ));
    assert_eq!(app.measurements.get(key_one).len(), 1);
    assert!(app.measurements.get(key_four).is_empty());

    // Breaking the link leaves every current camera and W/C in place, then
    // the places become independent again.
    let before_break: Vec<(PlaceId, Camera)> = linked
        .iter()
        .map(|&place| (place, camera_of(&app, place)))
        .collect();
    let before_break_choices: Vec<(PlaceId, WindowChoice)> = linked
        .iter()
        .map(|&place| (place, choice_of(&app, place)))
        .collect();
    {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        assert!(directory.workspace.clear_sync());
    }
    for ((place, camera), (choice_place, choice)) in
        before_break.iter().zip(before_break_choices.iter())
    {
        assert_eq!(place, choice_place);
        assert_eq!(camera_of(&app, *place), *camera);
        assert_eq!(choice_of(&app, *place), *choice);
    }
    let custom4 = WindowValues::new(2000, 500).expect("manual");
    assert!(app.apply_manual_window(custom4));
    assert_eq!(choice_of(&app, PlaceId::ONE).manual(), Some(custom4));
    assert_eq!(choice_of(&app, PlaceId::FOUR).manual(), Some(custom3));
    let four_before = camera_of(&app, PlaceId::FOUR);
    let one_scale_before = physical_scale(&app, PlaceId::ONE);
    assert!(app.zoom_camera(1, 3));
    assert!(physical_scale(&app, PlaceId::ONE) > one_scale_before);
    assert_eq!(camera_of(&app, PlaceId::FOUR), four_before);
    assert_eq!(app.measurements.get(key_one).len(), 1);
    assert!(app.measurements.get(key_four).is_empty());
}
