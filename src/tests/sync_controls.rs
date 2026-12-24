//! N15f link controls: temporary menu through keys and pointer, common
//! navigation, per-place correction, explicit link endings and MPR boundaries
//! through real egui events.

mod pair_acceptance;

use super::common::*;
use super::sync_common::{
    active_place, camera_of, is_out_of_coverage, pending_address, respond_error,
    set_place_camera_to_pixel, setup_app, shown_slice, tap, workspace_of,
};
use crate::*;
use kddv_native::decode::{RequestAddress, WorkerResponse};
use kddv_native::dicom::LoadError;
use kddv_native::mpr_load::{FrameReader, MprLoader};
use kddv_native::series::{Catalog, FrameRef, Series};
use kddv_native::slice_geometry::SliceStack;
use kddv_native::source::FrameSource;
use kddv_native::sync::{SyncController, SyncMember, SyncSliceTarget};
use kddv_native::sync_route::{LinkStatus, SyncMenuAction};
use kddv_native::view_route::{PointerAction, PointerRegionKind};
use kddv_native::workspace::{Layout, PlaceId};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone, Copy)]
struct Spec {
    frames: usize,
    step: f64,
    spacing: [f64; 2],
    columns: usize,
    rows: usize,
    first: [f64; 3],
    anchor_slice: usize,
    anchor_pixel: [f64; 2],
}

fn specs() -> [Spec; 4] {
    [
        Spec {
            frames: 9,
            step: 1.25,
            spacing: [1.0, 1.0],
            columns: 16,
            rows: 16,
            first: [2.0, -13.0, -5.0],
            anchor_slice: 4,
            anchor_pixel: [10.0, 5.0],
        },
        Spec {
            frames: 7,
            step: 2.0,
            spacing: [1.5, 1.25],
            columns: 24,
            rows: 16,
            first: [4.5, -24.5, -6.0],
            anchor_slice: 3,
            anchor_pixel: [6.0, 11.0],
        },
        Spec {
            frames: 11,
            step: 1.5,
            spacing: [0.8, 1.2],
            columns: 20,
            rows: 20,
            first: [-3.6, -13.6, -7.5],
            anchor_slice: 5,
            anchor_pixel: [13.0, 7.0],
        },
        Spec {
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

fn series(index: usize) -> Series {
    let spec = specs()[index];
    let frames = (0..spec.frames)
        .map(|slice| {
            let z = spec.first[2] + slice as f64 * spec.step;
            let path = PathBuf::from(format!("n15f-{index}-{slice}.dcm"));
            FrameRef {
                path: path.clone(),
                source: FrameSource::File(path),
                sop_instance_uid: format!("n15f.{index}.{slice}"),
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
        series_instance_uid: format!("series.n15f.{index}"),
        series_number: Some(if index % 2 == 0 { 1 } else { 2 }),
        frames,
        ..Series::default()
    }
}

fn catalog() -> Catalog {
    Catalog {
        series: (0..4).map(series).collect(),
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
    .expect("valid sync control image")
    .with_instance_number(Some(slice as i64 + 1))
}

fn respond_ok(
    app: &mut KddvApp,
    ctx: &egui::Context,
    catalog: &Catalog,
    place: PlaceId,
    now: &mut u64,
) {
    let address = pending_address(app, place);
    respond_at(app, ctx, catalog, address, now);
}

fn respond_at(
    app: &mut KddvApp,
    ctx: &egui::Context,
    catalog: &Catalog,
    address: RequestAddress,
    now: &mut u64,
) {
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

fn requested_slice(app: &KddvApp, place: PlaceId) -> Option<usize> {
    workspace_of(app)
        .place(place)
        .session()
        .requested()
        .map(|position| position.slice)
}

fn build_controller(catalog: &Catalog, places: &[PlaceId]) -> SyncController {
    let specs = specs();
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

fn install_link(
    app: &mut KddvApp,
    ctx: &egui::Context,
    catalog: &Catalog,
    places: &[PlaceId],
    scale: f64,
    now: &mut u64,
) {
    let controller = build_controller(catalog, places);
    if let ViewState::Directory(directory) = &mut app.state {
        directory
            .workspace
            .install_sync_with_scale(controller, Some(scale))
            .expect("install sync view");
    }
    let slot = app.window_slot();
    let values = app.current_window_values();
    app.apply_window_to_views(slot, values);
    app.sync_directory_now(ms(*now), None);
    *now += 1;
    respond_pending(app, ctx, catalog, places, now);
}

fn render_grid(ctx: &egui::Context, app: &mut KddvApp, screen: egui::Vec2) {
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
            anchor_setup: None,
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

fn screen_rect() -> egui::Rect {
    egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0))
}

fn grid_rect_to_egui(rect: kddv_native::view_grid::GridRect) -> egui::Rect {
    egui::Rect::from_min_max(
        egui::pos2(rect.min_x as f32, rect.min_y as f32),
        egui::pos2(rect.max_x as f32, rect.max_y as f32),
    )
}

fn action_rect(app: &KddvApp, action: PointerAction) -> Option<egui::Rect> {
    app.pointer_map
        .regions()
        .iter()
        .find_map(|region| match region.kind {
            PointerRegionKind::Action(kind) if kind == action => {
                Some(grid_rect_to_egui(region.rect))
            }
            _ => None,
        })
}

fn click_pos(app: &mut KddvApp, ctx: &egui::Context, pos: egui::Pos2, now: &mut u64) {
    app.process_early_input(
        &[
            pointer_moved(pos),
            pointer_button(pos, egui::PointerButton::Primary, true),
        ],
        ms(*now),
        ctx,
    );
    *now += 1;
    app.process_early_input(
        &[pointer_button(pos, egui::PointerButton::Primary, false)],
        ms(*now),
        ctx,
    );
    *now += 1;
}

pub(super) fn menu_click_action(
    ctx: &egui::Context,
    app: &KddvApp,
    wanted: SyncMenuAction,
) -> Option<SyncMenuAction> {
    let screen = screen_rect();
    let caption = match &app.state {
        ViewState::Directory(directory) => {
            LinkStatus::from_workspace(&directory.workspace).caption()
        }
        _ => "Связь: нет".to_string(),
    };
    let state = app.sync_route.menu().clone();
    let pos = sync_menu_button_center(screen, &state, wanted)?;
    let frames = [
        Vec::new(),
        vec![pointer_moved(pos)],
        vec![
            pointer_moved(pos),
            pointer_button(pos, egui::PointerButton::Primary, true),
        ],
        vec![
            pointer_moved(pos),
            pointer_button(pos, egui::PointerButton::Primary, false),
        ],
    ];
    let mut action = None;
    for events in frames {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            },
            |ui| {
                let step = draw_sync_menu(ui.ctx(), &state, &caption);
                if step.is_some() {
                    action = step;
                }
            },
        );
        output.textures_delta.clear();
    }
    action
}

fn keyboard_alt_key(
    app: &mut KddvApp,
    ctx: &egui::Context,
    key: egui::Key,
    modifiers: egui::Modifiers,
    now: &mut u64,
) {
    let events = [
        egui::Event::ModifiersChanged(modifiers),
        key_event(key, Some(key), true, modifiers),
        key_event(key, Some(key), false, modifiers),
        egui::Event::ModifiersChanged(egui::Modifiers::NONE),
    ];
    app.process_early_input(&events, ms(*now), ctx);
    *now += 1;
}

fn loader_for(catalog: &Catalog, fail: bool) -> MprLoader {
    let catalog = catalog.clone();
    let reader: FrameReader = Arc::new(move |frame: &FrameRef, _cancel| {
        if fail {
            return Err(LoadError::Corrupt);
        }
        for (series_index, series) in catalog.series.iter().enumerate() {
            if let Some(slice) = series
                .frames
                .iter()
                .position(|candidate| candidate.sop_instance_uid == frame.sop_instance_uid)
            {
                return Ok(image_for(&catalog, series_index, slice));
            }
        }
        Err(LoadError::Corrupt)
    });
    MprLoader::spawn_with_reader("kddv-test-n15f-mpr", || {}, reader).expect("mpr loader")
}

fn wait_for_mpr(app: &mut KddvApp, ctx: &egui::Context) -> bool {
    for step in 0..600 {
        app.poll_mpr(ctx, ms(100 + step));
        if app.mpr.is_some() || app.mpr_pending.is_none() {
            return app.mpr.is_some();
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    false
}

#[test]
fn tilted_pair_requires_explicit_choice_before_setup() {
    let ctx = egui::Context::default();
    let mut catalog = catalog();
    let (s, c) = 2.0_f64.to_radians().sin_cos();
    for frame in &mut catalog.series[1].frames {
        frame.orientation = [c, s, 0.0, -s, c, 0.0];
    }
    let places = &[PlaceId::ONE, PlaceId::TWO][..];
    let mut app = setup_app(&catalog, places, Layout::Pair, PlaceId::ONE, [4, 3, 0, 0]);
    let mut now = 1u64;
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));
    tap(&mut app, &ctx, egui::Key::C, &mut now);
    assert!(app.sync_setup.is_none());
    assert!(app.sync_route.menu().warning().unwrap().contains("2.000°"));
    tap(&mut app, &ctx, egui::Key::Escape, &mut now);
    assert!(app.sync_setup.is_none());
    tap(&mut app, &ctx, egui::Key::C, &mut now);
    assert_eq!(
        app.sync_route.menu_confirm(),
        Some(SyncMenuAction::ConfirmTilt)
    );
    tap(&mut app, &ctx, egui::Key::Enter, &mut now);
    assert!(app.sync_setup.is_some());
    assert!(!workspace_of(&app).has_sync());
}

#[test]
fn n15f_menu_both_ways_setup_replace_cancel_and_disconnect() {
    let ctx = egui::Context::default();
    let catalog = catalog();
    let specs = specs();
    let places = &[PlaceId::ONE, PlaceId::TWO][..];
    let initial = [specs[0].anchor_slice, specs[1].anchor_slice, 0, 0];
    let mut app = setup_app(&catalog, places, Layout::Pair, PlaceId::ONE, initial);
    let mut now = 1u64;
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));
    assert!(!workspace_of(&app).has_sync());
    assert!(workspace_of(&app).sync_controller().is_none());

    // Click on the compact link state opens the same menu as C.
    let badge = action_rect(&app, PointerAction::OpenSyncMenu).expect("link state badge");
    click_pos(&mut app, &ctx, badge.center(), &mut now);
    assert!(app.sync_route.menu_is_open());
    assert_eq!(
        app.sync_route.menu().actions(),
        &[SyncMenuAction::SetAnchors, SyncMenuAction::Cancel]
    );
    assert!(app.series_list_modal.is_none());
    assert!(!workspace_of(&app).expanded());
    assert_eq!(active_place(&app), PlaceId::ONE);
    tap(&mut app, &ctx, egui::Key::Escape, &mut now);
    assert!(!app.sync_route.menu_is_open());

    // C opens the menu; Enter starts anchor placement and does not also
    // commit a tool or expand a place.
    tap(&mut app, &ctx, egui::Key::C, &mut now);
    assert!(app.sync_route.menu_is_open());
    tap(&mut app, &ctx, egui::Key::Enter, &mut now);
    assert!(!app.sync_route.menu_is_open());
    assert!(app.sync_setup.is_some());
    assert!(!workspace_of(&app).expanded());
    assert!(app.active_tool.is_none());
    set_place_camera_to_pixel(&mut app, PlaceId::ONE, specs[0].anchor_pixel);
    tap(&mut app, &ctx, egui::Key::Enter, &mut now);
    assert_eq!(
        app.sync_setup.as_ref().expect("draft").current_place(),
        PlaceId::TWO
    );
    assert!(!workspace_of(&app).has_sync());
    set_place_camera_to_pixel(&mut app, PlaceId::TWO, specs[1].anchor_pixel);
    tap(&mut app, &ctx, egui::Key::Enter, &mut now);
    assert!(app.sync_setup.is_none());
    assert!(workspace_of(&app).has_sync());
    let original_controller = workspace_of(&app)
        .sync_controller()
        .expect("installed")
        .clone();
    assert_eq!(original_controller.members().count(), 2);
    assert_eq!(active_place(&app), PlaceId::ONE);

    // Replacing anchors starts from the menu and keeps the old group until
    // the last point; Esc on the second step restores everything.
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));
    tap(&mut app, &ctx, egui::Key::C, &mut now);
    assert_eq!(
        app.sync_route.menu().actions(),
        &[
            SyncMenuAction::SetAnchors,
            SyncMenuAction::Disconnect,
            SyncMenuAction::Correction,
            SyncMenuAction::Cancel
        ]
    );
    let replace =
        menu_click_action(&ctx, &app, SyncMenuAction::SetAnchors).expect("replace action");
    assert_eq!(replace, SyncMenuAction::SetAnchors);
    app.apply_sync_menu_action(replace, ms(now));
    now += 1;
    assert!(app.sync_setup.is_some());
    assert_eq!(
        workspace_of(&app).sync_controller(),
        Some(&original_controller)
    );
    set_place_camera_to_pixel(&mut app, PlaceId::ONE, [5.0, 5.0]);
    tap(&mut app, &ctx, egui::Key::Enter, &mut now);
    assert_eq!(
        app.sync_setup.as_ref().expect("draft").current_place(),
        PlaceId::TWO
    );
    tap(&mut app, &ctx, egui::Key::Escape, &mut now);
    assert!(app.sync_setup.is_none());
    assert_eq!(
        workspace_of(&app).sync_controller(),
        Some(&original_controller)
    );
    assert_eq!(active_place(&app), PlaceId::ONE);

    // Cancel from the mouse menu keeps the group.
    tap(&mut app, &ctx, egui::Key::C, &mut now);
    let cancel = menu_click_action(&ctx, &app, SyncMenuAction::Cancel).expect("cancel action");
    app.apply_sync_menu_action(cancel, ms(now));
    now += 1;
    assert!(!app.sync_route.menu_is_open());
    assert_eq!(
        workspace_of(&app).sync_controller(),
        Some(&original_controller)
    );

    // Keyboard Disconnect ends the group without a mouse.
    tap(&mut app, &ctx, egui::Key::C, &mut now);
    tap(&mut app, &ctx, egui::Key::J, &mut now);
    assert_eq!(app.sync_route.menu().focus_index(), 1);
    tap(&mut app, &ctx, egui::Key::Enter, &mut now);
    assert!(!app.sync_route.menu_is_open());
    assert!(!workspace_of(&app).has_sync());
    assert!(!workspace_of(&app).has_suspended_sync());
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);
}

#[test]
fn four_linked_places_keep_useful_requests_across_idle_peer_completion_and_reversal() {
    let ctx = egui::Context::default();
    let catalog = catalog();
    let places = &PlaceId::ALL[..];
    let anchors = specs().map(|spec| spec.anchor_slice);
    let mut app = setup_app(&catalog, places, Layout::Grid, PlaceId::ONE, anchors);
    let mut now = 1u64;
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));
    install_link(&mut app, &ctx, &catalog, places, 5.0, &mut now);

    let scroll = |app: &mut KddvApp, delta, now: &mut u64| {
        app.process_early_input(&[wheel(delta, egui::Modifiers::NONE)], ms(*now), &ctx);
        *now += 1;
    };
    scroll(&mut app, 1.0, &mut now);
    let first = pending_address(&app, PlaceId::ONE);
    let peer = pending_address(&app, PlaceId::TWO);
    scroll(&mut app, 1.0, &mut now);
    app.process_early_input(&[], ms(now), &ctx);
    now += 1;
    scroll(&mut app, 1.0, &mut now);
    assert_eq!(requested_slice(&app, PlaceId::ONE), Some(7));
    assert_eq!(requested_slice(&app, PlaceId::TWO), Some(5));
    assert!(is_out_of_coverage(&app, PlaceId::FOUR));
    respond_at(&mut app, &ctx, &catalog, first, &mut now);
    assert_eq!(shown_slice(&app, PlaceId::ONE), Some(5));
    respond_at(&mut app, &ctx, &catalog, peer, &mut now);
    assert_eq!(shown_slice(&app, PlaceId::TWO), Some(4));

    let stale = pending_address(&app, PlaceId::ONE);
    assert_eq!(stale.position.slice, 7);
    for _ in 0..3 {
        scroll(&mut app, -1.0, &mut now);
    }
    respond_at(&mut app, &ctx, &catalog, stale, &mut now);
    assert_eq!(shown_slice(&app, PlaceId::ONE), Some(5));
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);
    for &place in places {
        assert_eq!(shown_slice(&app, place), Some(anchors[place.index()]));
    }
}

#[test]
fn linked_wheel_keeps_one_useful_frame_and_drag_survives_camera_update() {
    let ctx = egui::Context::default();
    let catalog = catalog();
    let places = &[PlaceId::ONE, PlaceId::TWO][..];
    let mut app = setup_app(&catalog, places, Layout::Pair, PlaceId::ONE, [4, 3, 5, 1]);
    let mut now = 1u64;
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));
    install_link(&mut app, &ctx, &catalog, places, 5.0, &mut now);
    let place = PlaceId::ONE;
    app.process_early_input(&[wheel(1.0, egui::Modifiers::NONE)], ms(now), &ctx);
    now += 1;
    // Capture the submitted position before the next wheel event changes requested().
    let first = pending_address(&app, place);
    assert_eq!(first.position.slice, 5);
    app.process_early_input(&[wheel(1.0, egui::Modifiers::NONE)], ms(now), &ctx);
    now += 1;
    assert_eq!(requested_slice(&app, place), Some(6));
    let session = workspace_of(&app).place(place).session();
    assert_eq!(session.outstanding_id(), Some(first.request_id));
    assert!(session.pending_on_drag_path());
    respond_at(&mut app, &ctx, &catalog, first, &mut now);
    assert_eq!(shown_slice(&app, place), Some(5));
    assert_eq!(pending_address(&app, place).position.slice, 6);
    app.pointer_gesture = Some(PointerGesture::Scroll {
        last_y: 120.0,
        remainder: 1.0,
    });
    if let ViewState::Directory(directory) = &mut app.state {
        // Simulate camera reprojection due to a shifted origin.
        *directory.workspace.place_mut(place).camera_mut() = Camera::default();
    }
    respond_ok(&mut app, &ctx, &catalog, place, &mut now);
    assert_eq!(shown_slice(&app, place), Some(6));
    assert!(matches!(
        app.pointer_gesture,
        Some(PointerGesture::Scroll { .. })
    ));
}

#[test]
fn n15f_common_navigation_leader_bounds_expand_and_disconnect_restores_ooc() {
    let ctx = egui::Context::default();
    let catalog = catalog();
    let specs = specs();
    let places = &PlaceId::ALL[..];
    let initial = [
        specs[0].anchor_slice,
        specs[1].anchor_slice,
        specs[2].anchor_slice,
        specs[3].anchor_slice,
    ];
    let mut app = setup_app(&catalog, places, Layout::Grid, PlaceId::ONE, initial);
    let mut now = 1u64;
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));
    install_link(&mut app, &ctx, &catalog, places, 5.0, &mut now);
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));

    // Wheel, keys and LMB drag all move the common target.
    let before = workspace_of(&app)
        .sync_controller()
        .expect("controller")
        .common_offset_mm();
    app.process_early_input(&[wheel(1.0, egui::Modifiers::NONE)], ms(now), &ctx);
    now += 1;
    let after_wheel = workspace_of(&app)
        .sync_controller()
        .expect("controller")
        .common_offset_mm();
    assert!(after_wheel[2] > before[2]);
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);

    let before_key = after_wheel[2];
    tap(&mut app, &ctx, egui::Key::K, &mut now);
    let after_key = workspace_of(&app)
        .sync_controller()
        .expect("controller")
        .common_offset_mm()[2];
    assert!(after_key > before_key);
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);

    let geometry = app.view_geometries[PlaceId::ONE.index()].expect("geometry");
    let start = geometry.area.center();
    let before_drag = workspace_of(&app)
        .sync_controller()
        .expect("controller")
        .common_offset_mm()[2];
    app.process_pointer_events(
        &[
            pointer_button(start, egui::PointerButton::Primary, true),
            pointer_moved(egui::pos2(start.x, start.y + 60.0)),
            pointer_button(
                egui::pos2(start.x, start.y + 60.0),
                egui::PointerButton::Primary,
                false,
            ),
        ],
        ms(now),
    );
    now += 1;
    assert!(
        workspace_of(&app)
            .sync_controller()
            .expect("controller")
            .common_offset_mm()[2]
            < before_drag
    );
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);

    // Camera and W/C stay common without changing preset definitions.
    let scale_before = camera_of(&app, PlaceId::ONE)
        .physical_scale()
        .expect("scale");
    app.process_early_input(
        &[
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
        ],
        ms(now),
        &ctx,
    );
    now += 1;
    let scale_one = camera_of(&app, PlaceId::ONE)
        .physical_scale()
        .expect("scale one");
    assert!(scale_one > scale_before);
    for &place in places {
        assert!(close(
            camera_of(&app, place).physical_scale().expect("scale"),
            scale_one
        ));
    }
    let levels_before = app.window_levels.clone();
    tap(&mut app, &ctx, egui::Key::Num2, &mut now);
    for &place in places {
        assert_eq!(
            workspace_of(&app).place(place).window_choice().preset(),
            WindowSlot::Two
        );
    }
    let custom = WindowValues::new(1234, 77).expect("custom window");
    assert!(app.apply_manual_window(custom));
    for &place in places {
        assert_eq!(
            workspace_of(&app).place(place).window_choice().manual(),
            Some(custom)
        );
    }
    assert_eq!(app.window_levels, levels_before);

    // Jump to last plane through gg and first through Shift+G.
    app.process_early_input(&[press(egui::Key::G, Some(egui::Key::G))], ms(now), &ctx);
    now += 1;
    app.process_early_input(&[press(egui::Key::G, Some(egui::Key::G))], ms(now), &ctx);
    now += 1;
    let last_depth = workspace_of(&app)
        .sync_controller()
        .expect("controller")
        .plan()
        .expect("plan")
        .target(PlaceId::ONE)
        .expect("target")
        .target_mm[2];
    assert!(close(last_depth, 8.0 * specs[0].step));
    let shift_g = key_event(
        egui::Key::G,
        Some(egui::Key::G),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_g], ms(now), &ctx);
    now += 1;
    let first_depth = workspace_of(&app)
        .sync_controller()
        .expect("controller")
        .plan()
        .expect("plan")
        .target(PlaceId::ONE)
        .expect("target")
        .target_mm[2];
    assert!(close(first_depth, 0.0));
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);

    // Move the long leader past the short place so it goes out of range,
    // focus it, and continue with the covering series as leader.
    for _ in 0..7 {
        tap(&mut app, &ctx, egui::Key::K, &mut now);
    }
    assert!(is_out_of_coverage(&app, PlaceId::FOUR));
    assert_eq!(workspace_of(&app).active(), PlaceId::ONE);
    for _ in 0..3 {
        tap(&mut app, &ctx, egui::Key::L, &mut now);
    }
    assert_eq!(active_place(&app), PlaceId::FOUR);
    assert!(workspace_of(&app).has_sync());
    let leader_before = workspace_of(&app)
        .sync_controller()
        .expect("controller")
        .leader();
    let depth_before = workspace_of(&app)
        .sync_controller()
        .expect("controller")
        .common_offset_mm()[2];
    tap(&mut app, &ctx, egui::Key::K, &mut now);
    assert!(is_out_of_coverage(&app, PlaceId::FOUR));
    let controller = workspace_of(&app).sync_controller().expect("controller");
    assert_ne!(controller.leader(), leader_before);
    assert_ne!(controller.leader(), PlaceId::FOUR);
    assert!(controller.common_offset_mm()[2] > depth_before);

    // Expansion and focus changes keep the link and update hidden targets.
    tap(&mut app, &ctx, egui::Key::Enter, &mut now);
    assert!(workspace_of(&app).expanded());
    assert!(workspace_of(&app).has_sync());
    let hidden_before = (
        requested_slice(&app, PlaceId::ONE),
        requested_slice(&app, PlaceId::TWO),
        requested_slice(&app, PlaceId::THREE),
    );
    tap(&mut app, &ctx, egui::Key::J, &mut now);
    assert!(workspace_of(&app).expanded());
    assert!(workspace_of(&app).has_sync());
    let hidden_after = (
        requested_slice(&app, PlaceId::ONE),
        requested_slice(&app, PlaceId::TWO),
        requested_slice(&app, PlaceId::THREE),
    );
    assert_ne!(hidden_before, hidden_after);
    let plan = workspace_of(&app)
        .sync_controller()
        .expect("controller")
        .plan()
        .expect("plan");
    for place in [PlaceId::ONE, PlaceId::TWO, PlaceId::THREE, PlaceId::FOUR] {
        let target = plan.target(place).expect("target");
        if let SyncSliceTarget::Frame { index, .. } = target.slice {
            assert_eq!(requested_slice(&app, place), Some(index));
        }
    }
    tap(&mut app, &ctx, egui::Key::Enter, &mut now);
    assert!(!workspace_of(&app).expanded());
    assert!(workspace_of(&app).has_sync());

    // Double click on a cell expands it while the link survives.
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));
    let rect = app
        .view_place_rects
        .as_ref()
        .and_then(|rects| rects.rect(PlaceId::TWO))
        .expect("place rect");
    let center = egui::pos2(
        ((rect.min_x + rect.max_x) * 0.5) as f32,
        ((rect.min_y + rect.max_y) * 0.5) as f32,
    );
    let click = [
        pointer_button(center, egui::PointerButton::Primary, true),
        pointer_button(center, egui::PointerButton::Primary, false),
    ];
    app.process_pointer_events(&click, ms(now));
    now += 1;
    app.process_pointer_events(&click, ms(now));
    now += 1;
    assert!(workspace_of(&app).expanded());
    assert_eq!(active_place(&app), PlaceId::TWO);
    assert!(workspace_of(&app).has_sync());
    tap(&mut app, &ctx, egui::Key::Enter, &mut now);
    assert!(!workspace_of(&app).expanded());

    // Make the short place out of range, then disconnect from the menu:
    // it must return to a real frame and scroll independently.
    for _ in 0..4 {
        if active_place(&app) == PlaceId::ONE {
            break;
        }
        tap(&mut app, &ctx, egui::Key::L, &mut now);
    }
    assert_eq!(active_place(&app), PlaceId::ONE);
    for _ in 0..5 {
        tap(&mut app, &ctx, egui::Key::K, &mut now);
    }
    assert!(is_out_of_coverage(&app, PlaceId::FOUR));
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));
    assert_eq!(active_place(&app), PlaceId::ONE);
    tap(&mut app, &ctx, egui::Key::C, &mut now);
    tap(&mut app, &ctx, egui::Key::J, &mut now);
    tap(&mut app, &ctx, egui::Key::Enter, &mut now);
    assert!(!workspace_of(&app).has_sync());
    assert!(!is_out_of_coverage(&app, PlaceId::FOUR));
    let restored = workspace_of(&app)
        .place(PlaceId::FOUR)
        .session()
        .requested()
        .expect("real frame restored");
    assert_eq!(restored.series, 3);
    assert!(restored.slice < specs[3].frames);
    respond_pending(
        &mut app,
        &ctx,
        &catalog,
        &[PlaceId::ONE, PlaceId::FOUR][..],
        &mut now,
    );
    assert_eq!(shown_slice(&app, PlaceId::FOUR), Some(restored.slice));

    // Independent scrolling after disconnect moves only the active place.
    let one_before = requested_slice(&app, PlaceId::ONE);
    for _ in 0..3 {
        if active_place(&app) == PlaceId::FOUR {
            break;
        }
        tap(&mut app, &ctx, egui::Key::L, &mut now);
    }
    assert_eq!(active_place(&app), PlaceId::FOUR);
    let four_before = requested_slice(&app, PlaceId::FOUR);
    tap(&mut app, &ctx, egui::Key::J, &mut now);
    assert_ne!(requested_slice(&app, PlaceId::FOUR), four_before);
    assert_eq!(requested_slice(&app, PlaceId::ONE), one_before);
}

#[test]
fn n15f_correction_modifier_latch_neighbors_focus_loss_and_tool_guard() {
    let ctx = egui::Context::default();
    let catalog = catalog();
    let specs = specs();
    let places = &[PlaceId::ONE, PlaceId::TWO][..];
    let initial = [specs[0].anchor_slice, specs[1].anchor_slice, 0, 0];
    let mut app = setup_app(&catalog, places, Layout::Pair, PlaceId::ONE, initial);
    let mut now = 1u64;
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));
    install_link(&mut app, &ctx, &catalog, places, 5.0, &mut now);
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));

    let two_camera = camera_of(&app, PlaceId::TWO);
    let two_target = workspace_of(&app)
        .sync_controller()
        .expect("controller")
        .plan()
        .expect("plan")
        .target(PlaceId::TWO)
        .expect("target")
        .target_mm;
    keyboard_alt_key(&mut app, &ctx, egui::Key::J, egui::Modifiers::ALT, &mut now);
    let correction_one = workspace_of(&app)
        .sync_controller()
        .expect("controller")
        .correction_mm(PlaceId::ONE)
        .expect("correction");
    assert!(correction_one[2] < -1.0);
    assert_eq!(
        workspace_of(&app)
            .sync_controller()
            .expect("controller")
            .correction_mm(PlaceId::TWO),
        Some([0.0; 3])
    );
    assert_eq!(
        workspace_of(&app)
            .sync_controller()
            .expect("controller")
            .plan()
            .expect("plan")
            .target(PlaceId::TWO)
            .expect("target")
            .target_mm,
        two_target
    );
    assert_eq!(camera_of(&app, PlaceId::TWO), two_camera);
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);

    // Releasing Alt keeps the correction; K with Alt walks back to the anchor.
    assert!(close(
        workspace_of(&app)
            .sync_controller()
            .expect("controller")
            .correction_mm(PlaceId::ONE)
            .expect("correction")[2],
        -specs[0].step
    ));
    keyboard_alt_key(&mut app, &ctx, egui::Key::K, egui::Modifiers::ALT, &mut now);
    assert_eq!(
        workspace_of(&app)
            .sync_controller()
            .expect("controller")
            .correction_mm(PlaceId::ONE),
        Some([0.0; 3])
    );
    assert_eq!(
        workspace_of(&app)
            .sync_controller()
            .expect("controller")
            .correction_mm(PlaceId::TWO),
        Some([0.0; 3])
    );

    // Alt+wheel changes depth only for the active place.
    app.process_early_input(
        &[
            egui::Event::ModifiersChanged(egui::Modifiers::ALT),
            wheel(1.0, egui::Modifiers::ALT),
            egui::Event::ModifiersChanged(egui::Modifiers::NONE),
        ],
        ms(now),
        &ctx,
    );
    now += 1;
    assert!(close(
        workspace_of(&app)
            .sync_controller()
            .expect("controller")
            .correction_mm(PlaceId::ONE)
            .expect("correction")[2],
        specs[0].step
    ));
    assert_eq!(
        workspace_of(&app)
            .sync_controller()
            .expect("controller")
            .correction_mm(PlaceId::TWO),
        Some([0.0; 3])
    );
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);

    // Alt+LMB drag changes depth only for the active place.
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));
    let geometry = app.view_geometries[PlaceId::ONE.index()].expect("geometry");
    let start = geometry.area.center();
    let moved = egui::pos2(start.x, start.y - 120.0);
    let drag_depth = [
        egui::Event::ModifiersChanged(egui::Modifiers::ALT),
        pointer_button_with_modifiers(
            start,
            egui::PointerButton::Primary,
            true,
            egui::Modifiers::ALT,
        ),
        pointer_moved(moved),
        pointer_button_with_modifiers(
            moved,
            egui::PointerButton::Primary,
            false,
            egui::Modifiers::ALT,
        ),
        egui::Event::ModifiersChanged(egui::Modifiers::NONE),
    ];
    let before_drag = workspace_of(&app)
        .sync_controller()
        .expect("controller")
        .correction_mm(PlaceId::ONE)
        .expect("correction");
    app.process_pointer_events(&drag_depth, ms(now));
    now += 1;
    let after_drag = workspace_of(&app)
        .sync_controller()
        .expect("controller")
        .correction_mm(PlaceId::ONE)
        .expect("correction");
    assert!(after_drag[2] > before_drag[2]);
    assert_eq!(
        workspace_of(&app)
            .sync_controller()
            .expect("controller")
            .correction_mm(PlaceId::TWO),
        Some([0.0; 3])
    );
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);

    // Alt+Ctrl+H shifts the active place in-plane, leaving the neighbor's
    // camera and target untouched.
    let two_camera = camera_of(&app, PlaceId::TWO);
    let two_target = workspace_of(&app)
        .sync_controller()
        .expect("controller")
        .plan()
        .expect("plan")
        .target(PlaceId::TWO)
        .expect("target")
        .target_mm;
    keyboard_alt_key(
        &mut app,
        &ctx,
        egui::Key::H,
        egui::Modifiers::ALT | egui::Modifiers::CTRL,
        &mut now,
    );
    let shifted = workspace_of(&app)
        .sync_controller()
        .expect("controller")
        .correction_mm(PlaceId::ONE)
        .expect("correction");
    assert!(shifted[0] > 0.0);
    assert_eq!(
        workspace_of(&app)
            .sync_controller()
            .expect("controller")
            .correction_mm(PlaceId::TWO),
        Some([0.0; 3])
    );
    assert_eq!(
        workspace_of(&app)
            .sync_controller()
            .expect("controller")
            .plan()
            .expect("plan")
            .target(PlaceId::TWO)
            .expect("target")
            .target_mm,
        two_target
    );
    assert_eq!(camera_of(&app, PlaceId::TWO), two_camera);

    // Alt+middle drag shifts only the active place from its drag baseline.
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));
    let geometry = app.view_geometries[PlaceId::ONE.index()].expect("geometry");
    let start = geometry.area.center();
    let moved = egui::pos2(start.x + 50.0, start.y);
    let base = workspace_of(&app)
        .sync_controller()
        .expect("controller")
        .correction_mm(PlaceId::ONE)
        .expect("correction");
    app.process_pointer_events(
        &[
            egui::Event::ModifiersChanged(egui::Modifiers::ALT),
            pointer_button_with_modifiers(
                start,
                egui::PointerButton::Middle,
                true,
                egui::Modifiers::ALT,
            ),
            pointer_moved(moved),
            pointer_button_with_modifiers(
                moved,
                egui::PointerButton::Middle,
                false,
                egui::Modifiers::ALT,
            ),
            egui::Event::ModifiersChanged(egui::Modifiers::NONE),
        ],
        ms(now),
    );
    now += 1;
    let shifted_middle = workspace_of(&app)
        .sync_controller()
        .expect("controller")
        .correction_mm(PlaceId::ONE)
        .expect("correction");
    assert!(close(shifted_middle[0], base[0] - 50.0 / 5.0));
    assert_eq!(
        workspace_of(&app)
            .sync_controller()
            .expect("controller")
            .correction_mm(PlaceId::TWO),
        Some([0.0; 3])
    );

    // Focus loss cancels a live correction capture and clears the held state,
    // without losing the saved correction.
    let saved_correction = shifted_middle;
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));
    let geometry = app.view_geometries[PlaceId::ONE.index()].expect("geometry");
    let start = geometry.area.center();
    app.process_pointer_events(
        &[
            egui::Event::ModifiersChanged(egui::Modifiers::ALT),
            pointer_button_with_modifiers(
                start,
                egui::PointerButton::Middle,
                true,
                egui::Modifiers::ALT,
            ),
        ],
        ms(now),
    );
    assert!(matches!(
        app.pointer_gesture,
        Some(PointerGesture::CorrectionShift { .. })
    ));
    assert!(app.view_route.captured().is_some());
    app.process_pointer_events(&[egui::Event::WindowFocused(false)], ms(now));
    now += 1;
    assert!(app.pointer_gesture.is_none());
    assert_eq!(app.view_route.captured(), None);
    assert!(!app.sync_alt_held);
    assert!(!app.sync_alt_active);
    assert_eq!(
        workspace_of(&app)
            .sync_controller()
            .expect("controller")
            .correction_mm(PlaceId::ONE),
        Some(saved_correction)
    );

    // The menu correction latch is the mouse/keyboard path without Alt.
    tap(&mut app, &ctx, egui::Key::C, &mut now);
    tap(&mut app, &ctx, egui::Key::J, &mut now);
    tap(&mut app, &ctx, egui::Key::J, &mut now);
    assert_eq!(app.sync_route.menu().focus_index(), 2);
    tap(&mut app, &ctx, egui::Key::Enter, &mut now);
    assert!(!app.sync_route.menu_is_open());
    assert_eq!(app.sync_route.correction_latched(), Some(PlaceId::ONE));
    let depth_before_latch = workspace_of(&app)
        .sync_controller()
        .expect("controller")
        .correction_mm(PlaceId::ONE)
        .expect("correction")[2];
    app.process_early_input(&[wheel(1.0, egui::Modifiers::NONE)], ms(now), &ctx);
    now += 1;
    assert!(
        workspace_of(&app)
            .sync_controller()
            .expect("controller")
            .correction_mm(PlaceId::ONE)
            .expect("correction")[2]
            > depth_before_latch
    );
    assert_eq!(
        workspace_of(&app)
            .sync_controller()
            .expect("controller")
            .correction_mm(PlaceId::TWO),
        Some([0.0; 3])
    );
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));
    let geometry = app.view_geometries[PlaceId::ONE.index()].expect("geometry");
    let start = geometry.area.center();
    let latch_base = workspace_of(&app)
        .sync_controller()
        .expect("controller")
        .correction_mm(PlaceId::ONE)
        .expect("correction");
    app.process_pointer_events(
        &[
            pointer_button(start, egui::PointerButton::Middle, true),
            pointer_moved(egui::pos2(start.x + 30.0, start.y)),
            pointer_button(
                egui::pos2(start.x + 30.0, start.y),
                egui::PointerButton::Middle,
                false,
            ),
        ],
        ms(now),
    );
    now += 1;
    assert!(close(
        workspace_of(&app)
            .sync_controller()
            .expect("controller")
            .correction_mm(PlaceId::ONE)
            .expect("correction")[0],
        latch_base[0] - 30.0 / 5.0
    ));
    assert_eq!(
        workspace_of(&app)
            .sync_controller()
            .expect("controller")
            .correction_mm(PlaceId::TWO),
        Some([0.0; 3])
    );

    // Esc ends the latch; a plain wheel step becomes a common move again.
    let common_before = workspace_of(&app)
        .sync_controller()
        .expect("controller")
        .common_offset_mm()[2];
    tap(&mut app, &ctx, egui::Key::Escape, &mut now);
    assert_eq!(app.sync_route.correction_latched(), None);
    app.process_early_input(&[wheel(1.0, egui::Modifiers::NONE)], ms(now), &ctx);
    now += 1;
    assert!(
        workspace_of(&app)
            .sync_controller()
            .expect("controller")
            .common_offset_mm()[2]
            > common_before
    );
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);

    // An active measurement tool keeps C and clicks away from the link menu.
    app.process_early_input(
        &[key_event(
            egui::Key::D,
            Some(egui::Key::D),
            true,
            egui::Modifiers::SHIFT,
        )],
        ms(now),
        &ctx,
    );
    now += 1;
    assert!(app.active_tool.is_some());
    tap(&mut app, &ctx, egui::Key::C, &mut now);
    assert!(!app.sync_route.menu_is_open());
    assert!(app.active_tool.is_some());
    assert!(workspace_of(&app).has_sync());
}

#[test]
fn n15f_terminations_series_failure_cancel_success_fill_empty_mpr_and_f5() {
    let ctx = egui::Context::default();
    let catalog = catalog();
    let specs = specs();
    let places = &[PlaceId::ONE, PlaceId::TWO][..];
    let initial = [specs[0].anchor_slice, specs[1].anchor_slice, 0, 0];
    let mut app = setup_app(&catalog, places, Layout::Pair, PlaceId::ONE, initial);
    let mut now = 1u64;
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);
    install_link(&mut app, &ctx, &catalog, places, 5.0, &mut now);
    render_grid(&ctx, &mut app, egui::vec2(1000.0, 700.0));

    // Series change on a member: failed replacement restores the same group.
    let original_controller = workspace_of(&app)
        .sync_controller()
        .expect("installed")
        .clone();
    app.open_series_list_for(PlaceId::TWO, ms(now));
    now += 1;
    assert!(app.link_warning_for_place(PlaceId::TWO));
    let series_two = SeriesKey::new(&catalog.series[2]);
    app.apply_series_list_action(SeriesListModalAction::Commit(series_two.clone()), ms(now));
    now += 1;
    assert!(!workspace_of(&app).has_sync());
    assert!(workspace_of(&app).has_suspended_sync());
    assert!(margin_pending(&app, PlaceId::TWO));
    respond_error(&mut app, &ctx, PlaceId::TWO, &mut now);
    assert!(workspace_of(&app).has_sync());
    assert_eq!(
        workspace_of(&app).sync_controller(),
        Some(&original_controller)
    );
    assert_eq!(
        workspace_of(&app)
            .place(PlaceId::TWO)
            .session()
            .assigned_series(),
        Some(1)
    );
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);

    // Cancelling a pending replacement by choosing the shown series restores
    // the group immediately, without a decode.
    app.open_series_list_for(PlaceId::TWO, ms(now));
    now += 1;
    app.apply_series_list_action(SeriesListModalAction::Commit(series_two.clone()), ms(now));
    now += 1;
    assert!(!workspace_of(&app).has_sync());
    assert!(workspace_of(&app).has_suspended_sync());
    let original_key = SeriesKey::new(&catalog.series[1]);
    app.open_series_list_for(PlaceId::TWO, ms(now));
    now += 1;
    app.apply_series_list_action(SeriesListModalAction::Commit(original_key), ms(now));
    now += 1;
    assert!(workspace_of(&app).has_sync());
    assert!(!workspace_of(&app).has_suspended_sync());
    assert_eq!(
        workspace_of(&app).sync_controller(),
        Some(&original_controller)
    );

    // Successful replacement explicitly ends the group.
    app.open_series_list_for(PlaceId::TWO, ms(now));
    now += 1;
    app.apply_series_list_action(SeriesListModalAction::Commit(series_two.clone()), ms(now));
    now += 1;
    assert!(!workspace_of(&app).has_sync());
    assert!(workspace_of(&app).has_suspended_sync());
    respond_ok(&mut app, &ctx, &catalog, PlaceId::TWO, &mut now);
    assert!(!workspace_of(&app).has_sync());
    assert!(!workspace_of(&app).has_suspended_sync());
    assert_eq!(
        workspace_of(&app)
            .place(PlaceId::TWO)
            .session()
            .assigned_series(),
        Some(2)
    );
    assert!(shown_slice(&app, PlaceId::TWO).is_some());

    // Filling an empty place changes grid composition and ends the group.
    let mut fill_app = setup_app(&catalog, places, Layout::Grid, PlaceId::ONE, initial);
    let mut fill_now = 1u64;
    respond_pending(&mut fill_app, &ctx, &catalog, places, &mut fill_now);
    install_link(&mut fill_app, &ctx, &catalog, places, 5.0, &mut fill_now);
    fill_app.open_series_list_for(PlaceId::THREE, ms(fill_now));
    fill_now += 1;
    assert!(fill_app.link_warning_for_place(PlaceId::THREE));
    fill_app.apply_series_list_action(
        SeriesListModalAction::Commit(series_two.clone()),
        ms(fill_now),
    );
    assert!(!workspace_of(&fill_app).has_sync());
    assert!(!workspace_of(&fill_app).has_suspended_sync());

    // Layout change through V ends the link and restores availability.
    let mut layout_app = setup_app(&catalog, places, Layout::Grid, PlaceId::ONE, initial);
    let mut layout_now = 1u64;
    respond_pending(&mut layout_app, &ctx, &catalog, places, &mut layout_now);
    install_link(
        &mut layout_app,
        &ctx,
        &catalog,
        places,
        5.0,
        &mut layout_now,
    );
    tap(&mut layout_app, &ctx, egui::Key::V, &mut layout_now);
    assert!(layout_app.view_route.chooser_open());
    tap(&mut layout_app, &ctx, egui::Key::Num2, &mut layout_now);
    assert_eq!(workspace_of(&layout_app).layout(), Layout::Pair);
    assert!(!workspace_of(&layout_app).has_sync());
    assert!(!layout_app.view_route.chooser_open());

    // Linked 2×2 never starts pair MPR automatically: it explains the 1×2
    // requirement and leaves the grid and link unchanged.
    let grid_places = &PlaceId::ALL[..];
    let grid_initial = [
        specs[0].anchor_slice,
        specs[1].anchor_slice,
        specs[2].anchor_slice,
        specs[3].anchor_slice,
    ];
    let linked_short = &[PlaceId::ONE, PlaceId::FOUR][..];
    let mut mpr_app = setup_app(
        &catalog,
        grid_places,
        Layout::Grid,
        PlaceId::ONE,
        grid_initial,
    );
    let mut mpr_now = 1u64;
    respond_pending(&mut mpr_app, &ctx, &catalog, grid_places, &mut mpr_now);
    install_link(
        &mut mpr_app,
        &ctx,
        &catalog,
        linked_short,
        5.0,
        &mut mpr_now,
    );
    for _ in 0..3 {
        tap(&mut mpr_app, &ctx, egui::Key::K, &mut mpr_now);
        respond_pending(&mut mpr_app, &ctx, &catalog, grid_places, &mut mpr_now);
    }
    assert!(is_out_of_coverage(&mpr_app, PlaceId::FOUR));
    mpr_app.mpr_loader = Some(loader_for(&catalog, false));
    tap(&mut mpr_app, &ctx, egui::Key::Tab, &mut mpr_now);
    assert!(mpr_app.mpr.is_none());
    assert!(mpr_app.mpr_pending.is_none());
    assert!(mpr_app.pair.is_none());
    assert!(mpr_app.pair_pending.is_none());
    assert!(mpr_app
        .pair_notice
        .as_deref()
        .is_some_and(|text| text.contains("1×2")));
    assert!(workspace_of(&mpr_app).has_sync());
    assert!(!workspace_of(&mpr_app).has_suspended_sync());
    assert_eq!(workspace_of(&mpr_app).layout(), Layout::Grid);
    assert!(is_out_of_coverage(&mpr_app, PlaceId::FOUR));
    tap(&mut mpr_app, &ctx, egui::Key::Escape, &mut mpr_now);
    assert!(workspace_of(&mpr_app).has_sync());
    assert!(is_out_of_coverage(&mpr_app, PlaceId::FOUR));

    // Without a link the same 2×2 grid keeps the ordinary single-series MPR
    // path and its Tab/M/C meanings.
    if let ViewState::Directory(directory) = &mut mpr_app.state {
        assert!(directory.workspace.disconnect_sync());
    }
    mpr_app.sync_directory_now(ms(mpr_now), None);
    respond_pending(&mut mpr_app, &ctx, &catalog, grid_places, &mut mpr_now);
    tap(&mut mpr_app, &ctx, egui::Key::Tab, &mut mpr_now);
    assert!(wait_for_mpr(&mut mpr_app, &ctx));
    assert!(mpr_app.mpr.is_some());
    assert!(mpr_app.pair.is_none());
    assert!(!mpr_app.sync_route.menu_is_open());
    let crosshair_before = mpr_app.mpr.as_ref().expect("mpr").crosshair_visible;
    tap(&mut mpr_app, &ctx, egui::Key::C, &mut mpr_now);
    assert!(!mpr_app.sync_route.menu_is_open());
    assert_eq!(
        mpr_app.mpr.as_ref().expect("mpr").crosshair_visible,
        !crosshair_before
    );
    let projection_before = mpr_app.mpr.as_ref().expect("mpr").view.active_projection();
    tap(&mut mpr_app, &ctx, egui::Key::Tab, &mut mpr_now);
    assert_ne!(
        mpr_app.mpr.as_ref().expect("mpr").view.active_projection(),
        projection_before
    );
    tap(&mut mpr_app, &ctx, egui::Key::M, &mut mpr_now);
    assert!(mpr_app.mpr.as_ref().expect("mpr").layout.is_triptych());

    // Modals over the link menu close it; F5 resets the link and menu.
    let mut menu_app = setup_app(&catalog, places, Layout::Pair, PlaceId::ONE, initial);
    let mut menu_now = 1u64;
    respond_pending(&mut menu_app, &ctx, &catalog, places, &mut menu_now);
    render_grid(&ctx, &mut menu_app, egui::vec2(1000.0, 700.0));
    install_link(&mut menu_app, &ctx, &catalog, places, 5.0, &mut menu_now);
    tap(&mut menu_app, &ctx, egui::Key::C, &mut menu_now);
    assert!(menu_app.sync_route.menu_is_open());
    tap(&mut menu_app, &ctx, egui::Key::F1, &mut menu_now);
    assert!(menu_app.help_modal.is_some());
    assert!(!menu_app.sync_route.menu_is_open());
    tap(&mut menu_app, &ctx, egui::Key::Escape, &mut menu_now);
    assert!(menu_app.help_modal.is_none());
    tap(&mut menu_app, &ctx, egui::Key::C, &mut menu_now);
    assert!(menu_app.sync_route.menu_is_open());
    tap(&mut menu_app, &ctx, egui::Key::F12, &mut menu_now);
    assert!(menu_app.settings_modal.is_some());
    assert!(!menu_app.sync_route.menu_is_open());
    tap(&mut menu_app, &ctx, egui::Key::Escape, &mut menu_now);
    tap(&mut menu_app, &ctx, egui::Key::C, &mut menu_now);
    assert!(menu_app.sync_route.menu_is_open());
    let generation_before = menu_app.generation;
    tap(&mut menu_app, &ctx, egui::Key::F5, &mut menu_now);
    assert!(matches!(menu_app.state, ViewState::Picker));
    assert_eq!(menu_app.generation, generation_before + 1);
    assert!(!menu_app.sync_route.menu_is_open());
    assert_eq!(menu_app.sync_route.correction_latched(), None);
    assert!(!menu_app.sync_alt_held);
}

fn margin_pending(app: &KddvApp, place: PlaceId) -> bool {
    workspace_of(app)
        .place(place)
        .session()
        .outstanding_id()
        .is_some()
}

fn loader_failing_second(catalog: &Catalog) -> MprLoader {
    let catalog = catalog.clone();
    let reader: FrameReader = Arc::new(move |frame: &FrameRef, _cancel| {
        for (series_index, series) in catalog.series.iter().enumerate() {
            if let Some(slice) = series
                .frames
                .iter()
                .position(|candidate| candidate.sop_instance_uid == frame.sop_instance_uid)
            {
                if series_index == 1 {
                    return Err(LoadError::Corrupt);
                }
                return Ok(image_for(&catalog, series_index, slice));
            }
        }
        Err(LoadError::Corrupt)
    });
    MprLoader::spawn_with_reader("kddv-test-n16g-fail-second", || {}, reader).expect("mpr loader")
}

fn install_link_with_anchors(
    app: &mut KddvApp,
    ctx: &egui::Context,
    catalog: &Catalog,
    places: &[PlaceId],
    anchors: &[(usize, [f64; 2])],
    scale: f64,
    now: &mut u64,
) {
    let members = places
        .iter()
        .enumerate()
        .map(|(index, &place)| {
            let stack =
                SliceStack::from_series(&catalog.series[place.index()]).expect("series stack");
            SyncMember::new(place, stack, anchors[index].0, anchors[index].1).expect("sync member")
        })
        .collect();
    let controller = SyncController::new(places[0], members).expect("sync controller");
    if let ViewState::Directory(directory) = &mut app.state {
        directory
            .workspace
            .install_sync_with_scale(controller, Some(scale))
            .expect("install sync view");
    }
    let slot = app.window_slot();
    let values = app.current_window_values();
    app.apply_window_to_views(slot, values);
    app.sync_directory_now(ms(*now), None);
    *now += 1;
    respond_pending(app, ctx, catalog, places, now);
}

fn assert_point_close(actual: [f64; 3], expected: [f64; 3], what: &str) {
    for axis in 0..3 {
        assert!(
            (actual[axis] - expected[axis]).abs() <= 1e-7,
            "{what}[{axis}]: expected {}, got {}",
            expected[axis],
            actual[axis]
        );
    }
}

pub(super) fn wait_for_pair(app: &mut KddvApp, ctx: &egui::Context) -> bool {
    for step in 0..600 {
        app.poll_pair_mpr(ctx, ms(100 + step));
        if app.pair.is_some() || app.pair_pending.is_none() {
            return app.pair.is_some();
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    false
}

pub(super) fn render_pair(
    ctx: &egui::Context,
    app: &mut KddvApp,
    screen: egui::Vec2,
) -> ([Option<ViewGeometry>; 2], [Option<ViewGeometry>; 3], bool) {
    let correction = app.pair_correction_active();
    let overlays_pane = if !correction {
        Some(app.prepare_pair_pane_overlays())
    } else {
        None
    };
    let overlays_correction = if correction {
        Some(app.prepare_pair_correction_overlays())
    } else {
        None
    };
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
        ..Default::default()
    };
    let mut pane_geometries = [None, None];
    let mut correction_geometries = [None, None, None];
    let mut showed = false;
    let mut pointer_map = PointerMap::default();
    let mut output = ctx.run_ui(input, |ui| {
        let pair = app.pair.as_ref().expect("pair");
        let outcome = draw_pair_mode(
            ui,
            pair,
            overlays_pane.as_ref(),
            overlays_correction.as_ref(),
            false,
            None,
            &mut pointer_map,
        );
        pane_geometries = outcome.panel_geometries.unwrap_or([None; 2]);
        correction_geometries = outcome.correction_geometries.unwrap_or([None; 3]);
        showed = outcome.showed;
    });
    output.textures_delta.clear();
    if let Some(pair) = app.pair.as_mut() {
        if correction {
            if let Some(correction) = pair.correction.as_mut() {
                correction.ui.panel_geometries = correction_geometries;
            }
        } else {
            pair.ui.panel_geometries = pane_geometries;
        }
    }
    let mut active_geometry = None;
    if let Some(pair) = app.pair.as_ref() {
        if let Some(correction) = pair.correction.as_ref() {
            active_geometry = correction
                .ui
                .panel_geometries
                .get(correction.ui.active_projection().index())
                .copied()
                .flatten();
        } else {
            active_geometry = pair
                .ui
                .view
                .place_index(pair.active_place())
                .and_then(|index| pane_geometries[index]);
        }
    }
    app.view_geometry = active_geometry;
    app.pointer_map = pointer_map;
    if let ViewState::Directory(directory) = &app.state {
        app.view_geometry_layout = Some(directory.workspace.layout());
        app.view_geometry_expanded = directory.workspace.expanded();
        app.view_place_rects = None;
    }
    (pane_geometries, correction_geometries, showed)
}

fn drag_pointer(
    app: &mut KddvApp,
    ctx: &egui::Context,
    from: egui::Pos2,
    to: egui::Pos2,
    button: egui::PointerButton,
    now: &mut u64,
) {
    app.process_early_input(
        &[pointer_moved(from), pointer_button(from, button, true)],
        ms(*now),
        ctx,
    );
    *now += 1;
    app.process_early_input(&[pointer_moved(to)], ms(*now), ctx);
    *now += 1;
    app.process_early_input(&[pointer_button(to, button, false)], ms(*now), ctx);
    *now += 1;
}

#[test]
fn pair_expand_by_click_and_enter_keeps_both_dates_and_the_2d_layout() {
    let ctx = egui::Context::default();
    let catalog = catalog();
    let places = &[PlaceId::ONE, PlaceId::TWO][..];
    let mut app = setup_app(&catalog, places, Layout::Pair, PlaceId::ONE, [4, 3, 0, 0]);
    let mut now = 1u64;
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);
    install_link(&mut app, &ctx, &catalog, places, 4.5, &mut now);
    app.mpr_loader = Some(loader_for(&catalog, false));
    tap(&mut app, &ctx, egui::Key::Tab, &mut now);
    assert!(wait_for_pair(&mut app, &ctx));
    let screen = egui::vec2(900.0, 700.0);
    let (panes, _, _) = render_pair(&ctx, &mut app, screen);
    let left = panes[0].unwrap().area;
    let right = panes[1].unwrap().area;
    let full = left.union(right);
    let snapshot = |app: &KddvApp| {
        let pair = app.pair.as_ref().unwrap();
        (
            pair.model().clone(),
            pair.ui.cameras,
            pair.ui.view.sample_builds,
        )
    };

    click_pos(&mut app, &ctx, right.center(), &mut now);
    assert_eq!(app.pair.as_ref().unwrap().active_place(), PlaceId::TWO);
    assert!(!app.pair.as_ref().unwrap().ui.expanded);
    let before = snapshot(&app);
    click_pos(&mut app, &ctx, right.center(), &mut now);
    assert!(app.active_view_geometry().is_none());
    let (panes, _, _) = render_pair(&ctx, &mut app, screen);
    assert!(panes[0].is_none());
    assert_eq!(panes[1].unwrap().area, full);
    assert_eq!(app.pair_date_at(left.center()), Some(PlaceId::TWO));
    assert_eq!(snapshot(&app), before);
    assert!(!workspace_of(&app).expanded());

    tap(&mut app, &ctx, egui::Key::H, &mut now);
    assert_eq!(app.pair_date_at(right.center()), None);
    let (panes, _, _) = render_pair(&ctx, &mut app, screen);
    assert_eq!(panes[0].unwrap().area, full);
    assert!(panes[1].is_none());
    let before = snapshot(&app);
    tap(&mut app, &ctx, egui::Key::Enter, &mut now);
    let (panes, _, _) = render_pair(&ctx, &mut app, screen);
    assert_eq!(panes[0].unwrap().area, left);
    assert_eq!(panes[1].unwrap().area, right);
    assert_eq!(snapshot(&app), before);

    tap(&mut app, &ctx, egui::Key::Enter, &mut now);
    let (panes, _, _) = render_pair(&ctx, &mut app, screen);
    assert_eq!(panes[0].unwrap().area, full);
    let center = full.center();
    drag_pointer(
        &mut app,
        &ctx,
        center,
        center + egui::vec2(20.0, 0.0),
        egui::PointerButton::Primary,
        &mut now,
    );
    click_pos(&mut app, &ctx, center, &mut now);
    assert!(app.pair.as_ref().unwrap().ui.expanded);
    click_pos(&mut app, &ctx, center, &mut now);
    assert!(!app.pair.as_ref().unwrap().ui.expanded);
    assert_eq!(snapshot(&app), before);
    tap(&mut app, &ctx, egui::Key::Enter, &mut now);
    tap(&mut app, &ctx, egui::Key::V, &mut now);
    assert!(app.pair.is_none());
    assert!(!workspace_of(&app).expanded());
    assert!(workspace_of(&app).has_sync());
}

#[test]
fn n16g_pair_mouse_bursts_sample_once_per_direction() {
    let ctx = egui::Context::default();
    let catalog = catalog();
    let places = &[PlaceId::ONE, PlaceId::TWO][..];
    let mut app = setup_app(&catalog, places, Layout::Pair, PlaceId::ONE, [4, 3, 0, 0]);
    let mut now = 1u64;
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);
    install_link(&mut app, &ctx, &catalog, places, 4.5, &mut now);
    app.mpr_loader = Some(loader_for(&catalog, false));
    tap(&mut app, &ctx, egui::Key::Tab, &mut now);
    assert!(wait_for_pair(&mut app, &ctx));
    let (panes, _, _) = render_pair(&ctx, &mut app, egui::vec2(900.0, 700.0));
    let area = panes[0].unwrap().area;
    let start = area.center();
    let builds = |app: &KddvApp| app.pair.as_ref().unwrap().ui.view.sample_builds;
    let points = |app: &KddvApp| {
        let model = app.pair.as_ref().unwrap().model();
        model
            .places()
            .map(|place| model.point_local(place).unwrap())
    };
    let initial = points(&app);
    let before = builds(&app);
    let tick = |delta| wheel(delta, egui::Modifiers::NONE);
    app.process_early_input(&[tick(1.0), tick(1.0)], ms(now), &ctx);
    assert_eq!(builds(&app), before.map(|n| n + 1));
    let after_two = points(&app);
    assert_ne!(after_two, initial);

    // Reversing within one update must not cancel the two runs algebraically.
    now += 1;
    app.process_early_input(&[tick(1.0), tick(-1.0)], ms(now), &ctx);
    assert_eq!(builds(&app), before.map(|n| n + 3));
    assert_eq!(points(&app), after_two);
    for _ in 0..2 {
        now += 1;
        app.process_early_input(&[tick(-1.0)], ms(now), &ctx);
    }
    assert_eq!(points(&app), initial);

    let step = area.height() / specs()[0].frames as f32;
    let end = start - egui::vec2(0.0, 2.25 * step);
    let before = builds(&app);
    now += 1;
    app.process_early_input(
        &[
            pointer_moved(start),
            pointer_button(start, egui::PointerButton::Primary, true),
            pointer_moved(start - egui::vec2(0.0, 1.25 * step)),
            pointer_moved(end),
            pointer_button(end, egui::PointerButton::Primary, false),
        ],
        ms(now),
        &ctx,
    );
    assert_eq!(builds(&app), before.map(|n| n + 1));
    assert_eq!(points(&app), after_two);
    assert_eq!(app.pair.as_ref().unwrap().pending_steps(), 0);

    // Empty first pane must neither hide the second hit area nor end a drag.
    let pair = app.pair.as_mut().unwrap();
    pair.correct_depth(PlaceId::ONE, 100).unwrap();
    let (panes, _, _) = render_pair(&ctx, &mut app, egui::vec2(900.0, 700.0));
    assert!(panes[0].is_none());
    let other = panes[1].unwrap().area.center();
    assert_eq!(app.pair_date_at(other), Some(PlaceId::TWO));
    let before = points(&app);
    drag_pointer(
        &mut app,
        &ctx,
        start,
        start + egui::vec2(0.0, 1.25 * step),
        egui::PointerButton::Primary,
        &mut now,
    );
    assert_ne!(points(&app)[1], before[1]);
}

#[test]
fn n16g_pair_entry_keyboard_mouse_correction_and_return_without_drift() {
    let ctx = egui::Context::default();
    let catalog = catalog();
    let specs = specs();
    let places = &[PlaceId::ONE, PlaceId::TWO][..];
    let initial = [4usize, 3, 0, 0];
    let mut app = setup_app(&catalog, places, Layout::Pair, PlaceId::ONE, initial);
    let mut now = 1u64;
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);
    install_link_with_anchors(
        &mut app,
        &ctx,
        &catalog,
        places,
        &[(4, [10.25, 5.75]), (3, [6.75, 11.25])],
        4.5,
        &mut now,
    );
    tap(&mut app, &ctx, egui::Key::Num2, &mut now);
    assert_eq!(app.window_slot(), WindowSlot::Two);
    let original_sync = workspace_of(&app)
        .sync_controller()
        .expect("linked")
        .clone();
    app.mpr_loader = Some(loader_for(&catalog, false));

    // Tab from linked 1×2 opens two coronal panels and keeps the link.
    tap(&mut app, &ctx, egui::Key::Tab, &mut now);
    assert!(app.pair_pending.is_some());
    assert!(wait_for_pair(&mut app, &ctx));
    assert!(app.pair.is_some());
    assert!(app.mpr.is_none());
    assert!(workspace_of(&app).has_sync());
    assert_eq!(workspace_of(&app).layout(), Layout::Pair);
    assert_eq!(
        app.pair.as_ref().unwrap().projection(),
        MprProjection::Coronal
    );
    for label in app.pair.as_ref().unwrap().ui.labels() {
        assert_eq!(label.projection, MprProjection::Coronal);
    }
    let (pane_geometry, _, showed) = render_pair(&ctx, &mut app, egui::vec2(900.0, 700.0));
    assert!(showed);
    assert!(pane_geometry.iter().all(Option::is_some));

    // Keyboard and mouse choose the date; C toggles the crosshair.
    tap(&mut app, &ctx, egui::Key::L, &mut now);
    assert_eq!(app.pair.as_ref().unwrap().active_place(), PlaceId::TWO);
    assert_eq!(workspace_of(&app).active(), PlaceId::TWO);
    tap(&mut app, &ctx, egui::Key::H, &mut now);
    assert_eq!(app.pair.as_ref().unwrap().active_place(), PlaceId::ONE);
    let second_panel = pane_geometry[1].expect("second panel").area.center();
    click_pos(&mut app, &ctx, second_panel, &mut now);
    assert_eq!(app.pair.as_ref().unwrap().active_place(), PlaceId::TWO);
    let first_panel = pane_geometry[0].expect("first panel").area.center();
    click_pos(&mut app, &ctx, first_panel, &mut now);
    assert_eq!(app.pair.as_ref().unwrap().active_place(), PlaceId::ONE);
    tap(&mut app, &ctx, egui::Key::C, &mut now);
    assert!(app.pair.as_ref().unwrap().ui.crosshair_visible());
    tap(&mut app, &ctx, egui::Key::C, &mut now);
    assert!(!app.pair.as_ref().unwrap().ui.crosshair_visible());

    let points_before = [
        app.pair
            .as_ref()
            .unwrap()
            .model()
            .point_patient(PlaceId::ONE)
            .unwrap(),
        app.pair
            .as_ref()
            .unwrap()
            .model()
            .point_patient(PlaceId::TWO)
            .unwrap(),
    ];
    tap(&mut app, &ctx, egui::Key::Tab, &mut now);
    assert_eq!(
        app.pair.as_ref().unwrap().projection(),
        MprProjection::Axial
    );
    assert_point_close(
        app.pair
            .as_ref()
            .unwrap()
            .model()
            .point_patient(PlaceId::ONE)
            .unwrap(),
        points_before[0],
        "projection cycle keeps older point",
    );
    assert_point_close(
        app.pair
            .as_ref()
            .unwrap()
            .model()
            .point_patient(PlaceId::TWO)
            .unwrap(),
        points_before[1],
        "projection cycle keeps newer point",
    );

    // Mouse pan and zoom act on the common pair camera without moving points.
    let center = pane_geometry[0].expect("active panel").area.center();
    let pan_before = app.pair.as_ref().unwrap().pan_mm();
    drag_pointer(
        &mut app,
        &ctx,
        center,
        center + egui::vec2(18.0, 10.0),
        egui::PointerButton::Middle,
        &mut now,
    );
    assert_ne!(app.pair.as_ref().unwrap().pan_mm(), pan_before);
    assert_point_close(
        app.pair
            .as_ref()
            .unwrap()
            .model()
            .point_patient(PlaceId::ONE)
            .unwrap(),
        points_before[0],
        "pan keeps pair point",
    );
    let scale_before_zoom = app.pair.as_ref().unwrap().view_scale();
    drag_pointer(
        &mut app,
        &ctx,
        center,
        center - egui::vec2(0.0, 40.0),
        egui::PointerButton::Secondary,
        &mut now,
    );
    let scale_before_return = app.pair.as_ref().unwrap().view_scale();
    assert_ne!(scale_before_return, scale_before_zoom);

    // M opens the active-date correction; H/L and click select panels.
    tap(&mut app, &ctx, egui::Key::M, &mut now);
    tap(&mut app, &ctx, egui::Key::Enter, &mut now);
    assert!(!app.pair.as_ref().unwrap().ui.expanded);
    assert!(app.pair_correction_active());
    assert_eq!(app.pair.as_ref().unwrap().active_place(), PlaceId::ONE);
    let (_, correction_geometry, showed) = render_pair(&ctx, &mut app, egui::vec2(900.0, 700.0));
    assert!(showed);
    assert!(correction_geometry.iter().all(Option::is_some));
    let axial_center = correction_geometry[0].expect("axial panel").area.center();
    click_pos(&mut app, &ctx, axial_center, &mut now);
    assert_eq!(
        app.pair
            .as_ref()
            .unwrap()
            .correction
            .as_ref()
            .unwrap()
            .ui
            .active_projection(),
        MprProjection::Axial
    );
    tap(&mut app, &ctx, egui::Key::L, &mut now);
    assert_eq!(
        app.pair
            .as_ref()
            .unwrap()
            .correction
            .as_ref()
            .unwrap()
            .ui
            .active_projection(),
        MprProjection::Sagittal
    );

    // Correction rotation by keyboard R+H/L and by the mouse toolbar.
    let correction_point_before = app
        .pair
        .as_ref()
        .unwrap()
        .correction
        .as_ref()
        .unwrap()
        .point_patient();
    app.process_early_input(
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::H, Some(egui::Key::H)),
            release_key(egui::Key::H),
            release_key(egui::Key::R),
        ],
        ms(now),
        &ctx,
    );
    now += 1;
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
    let (_, _, _) = render_pair(&ctx, &mut app, egui::vec2(900.0, 700.0));
    let reset = action_rect(&app, PointerAction::PairResetRotation).expect("reset button");
    click_pos(&mut app, &ctx, reset.center(), &mut now);
    assert!(!app
        .pair
        .as_ref()
        .unwrap()
        .correction
        .as_ref()
        .unwrap()
        .ui
        .view
        .is_oblique());
    let (_, _, _) = render_pair(&ctx, &mut app, egui::vec2(900.0, 700.0));
    let rotate_right = action_rect(&app, PointerAction::PairRotateRight).expect("rotate button");
    click_pos(&mut app, &ctx, rotate_right.center(), &mut now);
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
    // Shift+L moves the active date's point; the pair is accepted on V.
    app.process_early_input(
        &[
            key_event(
                egui::Key::L,
                Some(egui::Key::L),
                true,
                egui::Modifiers::SHIFT,
            ),
            key_event(
                egui::Key::L,
                Some(egui::Key::L),
                false,
                egui::Modifiers::SHIFT,
            ),
        ],
        ms(now),
        &ctx,
    );
    now += 1;
    let moved_point = app
        .pair
        .as_ref()
        .unwrap()
        .correction
        .as_ref()
        .unwrap()
        .point_patient();
    assert_ne!(moved_point, correction_point_before);
    app.apply_manual_window(WindowValues::new(400, 40).expect("manual window"));
    let manual_values = app.current_window_values();
    let (accepted_places, accepted_points) = app
        .pair
        .as_mut()
        .unwrap()
        .accepted_points_local()
        .expect("accepted points");
    let scale_before_return = app.pair.as_ref().unwrap().view_scale();
    tap(&mut app, &ctx, egui::Key::V, &mut now);
    assert!(app.pair.is_none());
    assert!(app.pair_pending.is_none());
    assert_eq!(workspace_of(&app).layout(), Layout::Pair);
    assert_eq!(workspace_of(&app).active(), PlaceId::ONE);
    assert_eq!(
        workspace_of(&app)
            .sync_view()
            .map(|view| view.points_per_mm()),
        Some(scale_before_return.points_per_mm())
    );
    for place in [PlaceId::ONE, PlaceId::TWO] {
        let choice = workspace_of(&app).place(place).window_choice();
        assert_eq!(choice.preset(), WindowSlot::Two);
        assert_eq!(choice.values(&app.window_levels), manual_values);
    }
    for (index, place) in [PlaceId::ONE, PlaceId::TWO].into_iter().enumerate() {
        let stack = SliceStack::from_series(&catalog.series[index]).expect("series stack");
        assert_eq!(
            workspace_of(&app)
                .sync_controller()
                .expect("link")
                .member(place)
                .expect("member")
                .stack(),
            &stack,
            "2D keeps the real stack without oblique axes"
        );
    }
    let plan = workspace_of(&app)
        .sync_controller()
        .expect("link preserved")
        .plan()
        .expect("plan after return");
    for (place, expected) in accepted_places.iter().zip(accepted_points) {
        let target = plan.target(*place).expect("target").target_mm;
        for axis in 0..3 {
            assert!(
                (target[axis] - expected[axis]).abs() <= 1e-6,
                "place {place:?} axis {axis}: expected {}, got {}",
                expected[axis],
                target[axis]
            );
        }
    }
    assert!(
        plan.target(PlaceId::ONE).unwrap().target_mm[0]
            .fract()
            .abs()
            > 1e-3
            || plan.target(PlaceId::ONE).unwrap().target_mm[1]
                .fract()
                .abs()
                > 1e-3
    );
    assert_ne!(
        workspace_of(&app).sync_controller().unwrap().clone(),
        original_sync
    );

    // Nearest real frames are requested; a next linked step and re-entry do
    // not drift from the accepted exact targets.
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);
    let target_one = plan.target(PlaceId::ONE).unwrap();
    assert!(matches!(
        target_one.slice,
        kddv_native::sync::SyncSliceTarget::Frame { .. }
    ));
    let before_step = workspace_of(&app)
        .sync_controller()
        .unwrap()
        .plan()
        .unwrap();
    let before_one = before_step.target(PlaceId::ONE).unwrap().target_mm;
    tap(&mut app, &ctx, egui::Key::K, &mut now);
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);
    let after_step = workspace_of(&app)
        .sync_controller()
        .unwrap()
        .plan()
        .unwrap();
    assert_ne!(
        after_step.target(PlaceId::ONE).unwrap().target_mm,
        before_one
    );
    let after_targets = after_step
        .participants
        .iter()
        .map(|participant| (participant.place, participant.target_mm))
        .collect::<Vec<_>>();
    tap(&mut app, &ctx, egui::Key::Tab, &mut now);
    assert!(wait_for_pair(&mut app, &ctx));
    for (place, target) in &after_targets {
        let local = app
            .pair
            .as_ref()
            .unwrap()
            .model()
            .point_local(*place)
            .expect("pair point");
        for axis in 0..3 {
            assert!(
                (local[axis] - target[axis]).abs() <= 1e-6,
                "re-entry drift axis {axis}: expected {}, got {}",
                target[axis],
                local[axis]
            );
        }
    }
    // The compact 2D button returns from the pair too.
    let (pane_geometry, _, _) = render_pair(&ctx, &mut app, egui::vec2(900.0, 700.0));
    assert!(pane_geometry.iter().all(Option::is_some));
    let return_button = action_rect(&app, PointerAction::ReturnTo2D).expect("2D button");
    click_pos(&mut app, &ctx, return_button.center(), &mut now);
    assert!(app.pair.is_none());
    assert_eq!(workspace_of(&app).layout(), Layout::Pair);
    assert_eq!(workspace_of(&app).active(), PlaceId::ONE);
    let replanned = workspace_of(&app)
        .sync_controller()
        .unwrap()
        .plan()
        .unwrap();
    for (place, target) in &after_targets {
        let replanned_target = replanned.target(*place).unwrap().target_mm;
        for axis in 0..3 {
            assert!((replanned_target[axis] - target[axis]).abs() <= 1e-6);
        }
    }
    assert!(specs[0].frames >= 8);
}

#[test]
fn n16g_m_entry_second_date_failure_esc_cancel_series_and_f5() {
    let ctx = egui::Context::default();
    let catalog = catalog();
    let specs = specs();
    let places = &[PlaceId::ONE, PlaceId::TWO][..];
    let initial = [specs[0].anchor_slice, specs[1].anchor_slice, 0, 0];
    let mut app = setup_app(&catalog, places, Layout::Pair, PlaceId::ONE, initial);
    let mut now = 1u64;
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);
    install_link(&mut app, &ctx, &catalog, places, 5.0, &mut now);
    let original = workspace_of(&app).sync_controller().unwrap().clone();

    // Second date failure names its place and leaves the 2D link intact.
    app.mpr_loader = Some(loader_failing_second(&catalog));
    tap(&mut app, &ctx, egui::Key::Tab, &mut now);
    assert!(!wait_for_pair(&mut app, &ctx));
    assert!(app.pair.is_none());
    assert!(app.mpr.is_none());
    assert!(app
        .pair_notice
        .as_deref()
        .is_some_and(|text| text.contains("место 2")));
    assert_eq!(workspace_of(&app).sync_controller(), Some(&original));
    assert_eq!(workspace_of(&app).layout(), Layout::Pair);
    assert_eq!(workspace_of(&app).active(), PlaceId::ONE);

    // Esc cancels an in-flight pair preparation before any publication.
    app.pair_notice = None;
    app.mpr_loader = Some(loader_for(&catalog, false));
    tap(&mut app, &ctx, egui::Key::Tab, &mut now);
    assert!(app.pair_pending.is_some());
    tap(&mut app, &ctx, egui::Key::Escape, &mut now);
    assert!(app.pair_pending.is_none());
    assert!(app.pair.is_none());
    assert_eq!(
        app.pair_session.phase(),
        kddv_native::session::PairMprPhase::Idle
    );
    assert_eq!(workspace_of(&app).sync_controller(), Some(&original));

    // M from 2D opens the active-date correction with the pair behind it.
    tap(&mut app, &ctx, egui::Key::M, &mut now);
    assert!(wait_for_pair(&mut app, &ctx));
    assert!(app.pair_correction_active());
    assert_eq!(
        app.pair
            .as_ref()
            .unwrap()
            .correction
            .as_ref()
            .unwrap()
            .active_place,
        PlaceId::ONE
    );
    let (_, correction_geometry, _) = render_pair(&ctx, &mut app, egui::vec2(900.0, 700.0));
    assert!(correction_geometry.iter().all(Option::is_some));
    tap(&mut app, &ctx, egui::Key::M, &mut now);
    assert!(!app.pair_correction_active());
    assert!(app.pair.is_some());

    // Cancelling the series dialog keeps the pair and its exact state.
    let pair_model_before = app.pair.as_ref().unwrap().model().clone();
    app.open_series_list_for(PlaceId::ONE, ms(now));
    now += 1;
    assert!(app.series_list_modal.is_some());
    app.apply_series_list_action(SeriesListModalAction::Cancel, ms(now));
    now += 1;
    assert!(app.series_list_modal.is_none());
    assert_eq!(app.pair.as_ref().unwrap().model(), &pair_model_before);

    // Successful participant replacement exits the pair and breaks the link.
    let replacement = SeriesKey::new(&catalog.series[2]);
    app.open_series_list_for(PlaceId::ONE, ms(now));
    now += 1;
    app.apply_series_list_action(SeriesListModalAction::Commit(replacement), ms(now));
    now += 1;
    assert!(app.pair.is_none());
    assert!(app.pair_pending.is_none());
    assert!(!workspace_of(&app).has_sync());
    assert!(workspace_of(&app).has_suspended_sync());
    respond_ok(&mut app, &ctx, &catalog, PlaceId::ONE, &mut now);
    assert!(!workspace_of(&app).has_sync());
    assert!(!workspace_of(&app).has_suspended_sync());
    assert_eq!(
        workspace_of(&app)
            .place(PlaceId::ONE)
            .session()
            .assigned_series(),
        Some(2)
    );

    // F5 during a pending pair preparation clears everything; a late result
    // cannot publish into the picker.
    let mut fresh = setup_app(
        &catalog,
        &[PlaceId::ONE, PlaceId::TWO],
        Layout::Pair,
        PlaceId::ONE,
        initial,
    );
    let mut f5_now = 1u64;
    respond_pending(&mut fresh, &ctx, &catalog, places, &mut f5_now);
    install_link(&mut fresh, &ctx, &catalog, places, 5.0, &mut f5_now);
    fresh.mpr_loader = Some(loader_for(&catalog, false));
    tap(&mut fresh, &ctx, egui::Key::Tab, &mut f5_now);
    assert!(fresh.pair_pending.is_some());
    let generation = fresh.generation;
    tap(&mut fresh, &ctx, egui::Key::F5, &mut f5_now);
    assert!(matches!(fresh.state, ViewState::Picker));
    assert_eq!(fresh.generation, generation + 1);
    assert!(fresh.pair.is_none());
    assert!(fresh.pair_pending.is_none());
    assert_eq!(
        fresh.pair_session.phase(),
        kddv_native::session::PairMprPhase::Idle
    );
    fresh.poll_pair_mpr(&ctx, ms(f5_now));
    assert!(matches!(fresh.state, ViewState::Picker));
    assert!(fresh.pair.is_none());
}

#[test]
fn n16g_expanded_pair_out_of_coverage_return_and_mouse_2d() {
    let ctx = egui::Context::default();
    let catalog = catalog();
    let specs = specs();
    let places = &[PlaceId::ONE, PlaceId::TWO][..];
    let initial = [6usize, 5, 0, 0];
    let mut app = setup_app(&catalog, places, Layout::Pair, PlaceId::ONE, initial);
    let mut now = 1u64;
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.workspace.expand());
    }
    install_link_with_anchors(
        &mut app,
        &ctx,
        &catalog,
        places,
        &[(6, [10.25, 5.75]), (5, [6.75, 11.25])],
        4.5,
        &mut now,
    );
    app.mpr_loader = Some(loader_for(&catalog, false));
    tap(&mut app, &ctx, egui::Key::Tab, &mut now);
    assert!(wait_for_pair(&mut app, &ctx));
    assert!(workspace_of(&app).expanded());
    assert!(app.pair.is_some());
    tap(&mut app, &ctx, egui::Key::Tab, &mut now);
    assert_eq!(
        app.pair.as_ref().unwrap().projection(),
        MprProjection::Axial
    );

    // Two common steps put the newer date beyond its depth coverage while
    // the older date stays covered.
    tap(&mut app, &ctx, egui::Key::K, &mut now);
    tap(&mut app, &ctx, egui::Key::K, &mut now);
    assert!(app.pair.as_ref().unwrap().place_in_coverage(PlaceId::ONE));
    assert!(!app.pair.as_ref().unwrap().place_in_coverage(PlaceId::TWO));
    // A blank expanded date still accepts a double click, but exposes
    // neither the hidden neighbour's image nor its hit area.
    tap(&mut app, &ctx, egui::Key::L, &mut now);
    assert_eq!(app.pair.as_ref().unwrap().active_place(), PlaceId::TWO);
    tap(&mut app, &ctx, egui::Key::Enter, &mut now);
    let (panes, _, _) = render_pair(&ctx, &mut app, egui::vec2(900.0, 700.0));
    assert_eq!(panes, [None; 2]);
    for _ in 0..2 {
        click_pos(&mut app, &ctx, egui::pos2(450.0, 350.0), &mut now);
    }
    assert!(!app.pair.as_ref().unwrap().ui.expanded);
    // The mouse 2D button restores the independently expanded 1×2 grid.
    let (_, _, _) = render_pair(&ctx, &mut app, egui::vec2(900.0, 700.0));
    let return_button = action_rect(&app, PointerAction::ReturnTo2D).expect("2D button");
    click_pos(&mut app, &ctx, return_button.center(), &mut now);
    assert!(app.pair.is_none());
    assert_eq!(workspace_of(&app).layout(), Layout::Pair);
    assert!(workspace_of(&app).expanded());
    assert_eq!(workspace_of(&app).active(), PlaceId::TWO);
    assert!(workspace_of(&app).has_sync());
    assert!(workspace_of(&app).has_sync_view());
    let plan = workspace_of(&app)
        .sync_controller()
        .unwrap()
        .plan()
        .unwrap();
    let old_target = match plan.target(PlaceId::ONE).unwrap().slice {
        kddv_native::sync::SyncSliceTarget::Frame { index, .. } => index,
        kddv_native::sync::SyncSliceTarget::OutOfCoverage { .. } => {
            panic!("older date should stay covered")
        }
    };
    assert!(matches!(
        plan.target(PlaceId::TWO).unwrap().slice,
        kddv_native::sync::SyncSliceTarget::OutOfCoverage { .. }
    ));
    assert!(is_out_of_coverage(&app, PlaceId::TWO));
    assert!(!is_out_of_coverage(&app, PlaceId::ONE));
    let requested = workspace_of(&app)
        .place(PlaceId::ONE)
        .session()
        .requested()
        .expect("covered date keeps its exact request");
    assert_eq!(requested.slice, old_target);
    assert_eq!(specs[0].frames, 9);
}

#[test]
fn n16g_pair_mpr_cobb_angle_isolated_by_date_and_projection() {
    let ctx = egui::Context::default();
    let catalog = catalog();
    let places = &[PlaceId::ONE, PlaceId::TWO][..];
    let mut app = setup_app(&catalog, places, Layout::Pair, PlaceId::ONE, [4, 3, 0, 0]);
    let mut now = 1u64;
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);
    install_link_with_anchors(
        &mut app,
        &ctx,
        &catalog,
        places,
        &[(4, [10.25, 5.75]), (3, [6.75, 11.25])],
        4.5,
        &mut now,
    );
    app.mpr_loader = Some(loader_for(&catalog, false));
    tap(&mut app, &ctx, egui::Key::Tab, &mut now);
    assert!(wait_for_pair(&mut app, &ctx));
    let (panes, _, showed) = render_pair(&ctx, &mut app, egui::vec2(900.0, 700.0));
    assert!(showed && panes.iter().all(Option::is_some));
    assert_eq!(app.pair.as_ref().unwrap().active_place(), PlaceId::ONE);
    let key_one = app.current_frame_key().expect("pair older key");
    assert!(matches!(key_one, FrameKey::Mpr { .. }));

    for key in [
        egui::Key::B,
        egui::Key::H,
        egui::Key::Space,
        egui::Key::J,
        egui::Key::Enter,
    ] {
        tap(&mut app, &ctx, key, &mut now);
    }
    assert!(app.active_tool.is_none());
    assert_eq!(app.measurements.get(key_one).len(), 1);
    assert!(!app.pair.as_ref().unwrap().ui.expanded);
    let measurement = match app.measurements.get(key_one)[0] {
        Measurement::CobbAngle(cobb) => cobb,
        _ => panic!("expected pair cobb"),
    };
    let overlays = app.prepare_pair_pane_overlays();
    assert_eq!(overlays[0].fixed.len(), 1);
    assert_eq!(
        overlays[0].fixed[0].measurement,
        Measurement::CobbAngle(measurement)
    );
    assert!(overlays[1].fixed.is_empty());

    // The other date is a different frame key and never shares the angle.
    tap(&mut app, &ctx, egui::Key::L, &mut now);
    assert_eq!(app.pair.as_ref().unwrap().active_place(), PlaceId::TWO);
    let key_two = app.current_frame_key().expect("pair newer key");
    assert_ne!(key_two, key_one);
    assert!(app.measurements.get(key_two).is_empty());
    let overlays = app.prepare_pair_pane_overlays();
    assert_eq!(overlays[0].fixed.len(), 1);
    assert!(overlays[1].fixed.is_empty());
    tap(&mut app, &ctx, egui::Key::H, &mut now);
    assert_eq!(app.pair.as_ref().unwrap().active_place(), PlaceId::ONE);

    // Another projection has distinct plane keys; cycling back restores the
    // fixed Cobb on its original date and plane.
    tap(&mut app, &ctx, egui::Key::Tab, &mut now);
    assert_ne!(
        app.pair.as_ref().unwrap().projection(),
        MprProjection::Coronal
    );
    let overlays = app.prepare_pair_pane_overlays();
    assert!(overlays[0].fixed.is_empty());
    assert!(overlays[1].fixed.is_empty());
    tap(&mut app, &ctx, egui::Key::Tab, &mut now);
    tap(&mut app, &ctx, egui::Key::Tab, &mut now);
    assert_eq!(
        app.pair.as_ref().unwrap().projection(),
        MprProjection::Coronal
    );
    assert_eq!(app.current_frame_key(), Some(key_one));
    let overlays = app.prepare_pair_pane_overlays();
    assert_eq!(overlays[0].fixed.len(), 1);
    assert_eq!(
        overlays[0].fixed[0].measurement,
        Measurement::CobbAngle(measurement)
    );
    assert!(overlays[1].fixed.is_empty());

    // V returns to the 1×2 grid; the pair-plane Cobb stays bound to its key
    // and is not copied to the ordinary 2D series frames.
    tap(&mut app, &ctx, egui::Key::V, &mut now);
    assert!(app.pair.is_none());
    assert_eq!(app.measurements.get(key_one).len(), 1);
    let key_2d = app.current_frame_key().expect("2d key");
    assert!(matches!(key_2d, FrameKey::Series { .. }));
    assert!(app.measurements.get(key_2d).is_empty());
}

#[test]
fn n17f_pair_mpr_texture_limit_keeps_2d_previous_pair_and_retries() {
    let ctx = egui::Context::default();
    let catalog = catalog();
    let places = &[PlaceId::ONE, PlaceId::TWO][..];
    let mut app = setup_app(&catalog, places, Layout::Pair, PlaceId::ONE, [4, 3, 0, 0]);
    let mut now = 1u64;
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);
    install_link_with_anchors(
        &mut app,
        &ctx,
        &catalog,
        places,
        &[(4, [10.25, 5.75]), (3, [6.75, 11.25])],
        4.5,
        &mut now,
    );
    let original_sync = workspace_of(&app).sync_controller().unwrap().clone();
    let original_info = app.current_info_prefix();
    let original_requested = [
        requested_slice(&app, PlaceId::ONE),
        requested_slice(&app, PlaceId::TWO),
    ];
    let original_cameras = [camera_of(&app, PlaceId::ONE), camera_of(&app, PlaceId::TWO)];
    app.mpr_loader = Some(loader_for(&catalog, false));

    // Initial pair entry refused by the texture limit leaves the 2D link,
    // requested slices, labels and cameras untouched and releases the request.
    ctx.input_mut(|input| input.max_texture_side = 2);
    tap(&mut app, &ctx, egui::Key::Tab, &mut now);
    assert!(!wait_for_pair(&mut app, &ctx));
    assert!(app.pair.is_none());
    assert!(app.pair_pending.is_none());
    assert!(app.pair_origin().is_none());
    assert_eq!(
        app.pair_session.phase(),
        kddv_native::session::PairMprPhase::Idle
    );
    assert!(app
        .pair_notice
        .as_deref()
        .is_some_and(|message| message.contains("лимит GPU")));
    assert_eq!(workspace_of(&app).sync_controller(), Some(&original_sync));
    assert_eq!(workspace_of(&app).layout(), Layout::Pair);
    assert_eq!(workspace_of(&app).active(), PlaceId::ONE);
    assert_eq!(app.current_info_prefix(), original_info);
    assert_eq!(
        [
            requested_slice(&app, PlaceId::ONE),
            requested_slice(&app, PlaceId::TWO)
        ],
        original_requested
    );
    assert_eq!(
        [camera_of(&app, PlaceId::ONE), camera_of(&app, PlaceId::TWO)],
        original_cameras
    );

    // Restoring the limit lets the same entry succeed.
    ctx.input_mut(|input| input.max_texture_side = 8192);
    tap(&mut app, &ctx, egui::Key::Tab, &mut now);
    assert!(wait_for_pair(&mut app, &ctx));
    app.ensure_pair_textures(&ctx);
    assert!(app.pair.is_some());
    assert!(app
        .pair_notice
        .as_deref()
        .is_none_or(|message| !message.contains("лимит GPU")));

    // A projection change refused by the texture limit keeps the previous
    // pair, its labels, keys, cameras and model exactly.
    let projection_before = app.pair.as_ref().unwrap().projection();
    let model_before = app.pair.as_ref().unwrap().model().clone();
    let keys_before = app.pair.as_ref().unwrap().ui.view.shown_plane_keys();
    let labels_before = app.pair.as_ref().unwrap().ui.labels();
    let cameras_before = app.pair.as_ref().unwrap().ui.cameras;
    ctx.input_mut(|input| input.max_texture_side = 2);
    tap(&mut app, &ctx, egui::Key::Tab, &mut now);
    app.ensure_pair_textures(&ctx);
    let pair = app.pair.as_ref().expect("previous pair kept");
    assert_eq!(pair.projection(), projection_before);
    assert_eq!(pair.model(), &model_before);
    assert_eq!(pair.ui.view.shown_plane_keys(), keys_before);
    assert_eq!(pair.ui.labels(), labels_before);
    assert_eq!(pair.ui.cameras, cameras_before);
    assert!(app
        .pair_notice
        .as_deref()
        .is_some_and(|message| message.contains("лимит GPU")));

    // Retry after restoring the limit succeeds and clears the notice.
    ctx.input_mut(|input| input.max_texture_side = 8192);
    tap(&mut app, &ctx, egui::Key::Tab, &mut now);
    app.ensure_pair_textures(&ctx);
    assert_ne!(app.pair.as_ref().unwrap().projection(), projection_before);
    assert!(app
        .pair_notice
        .as_deref()
        .is_none_or(|message| !message.contains("лимит GPU")));
}

#[test]
fn n17g_pair_opening_keeps_context_and_modes_mutually_exclusive() {
    use crate::mpr_pair_mode::{PairMprStart, PairOrigin};

    let ctx = egui::Context::default();
    let catalog = catalog();
    let specs = specs();
    let places = &[PlaceId::ONE, PlaceId::TWO][..];
    let initial = [specs[0].anchor_slice, specs[1].anchor_slice, 0, 0];
    let setup_linked = |now: &mut u64, app: &mut KddvApp| {
        respond_pending(app, &ctx, &catalog, places, now);
        install_link(app, &ctx, &catalog, places, 5.0, now);
        app.mpr_loader = Some(loader_for(&catalog, false));
    };

    // Repeated Tab/M while loading only change the start view; no second
    // request and no single MPR request are created. Esc cancels only loading.
    let mut app = setup_app(&catalog, places, Layout::Pair, PlaceId::ONE, initial);
    let mut now = 1u64;
    setup_linked(&mut now, &mut app);
    let original_sync = workspace_of(&app).sync_controller().unwrap().clone();
    tap(&mut app, &ctx, egui::Key::Tab, &mut now);
    assert!(app.pair_pending.is_some());
    assert_eq!(
        app.pair_origin(),
        Some(PairOrigin {
            place: PlaceId::ONE,
            layout: Layout::Pair,
            expanded: false,
        })
    );
    assert!(app.pair.is_none());
    assert!(app.mpr.is_none());
    assert!(app.mpr_pending.is_none());
    let pending_id = app.pair_pending.as_ref().unwrap().address.request_id;
    assert!(app.try_start_pair_mpr(PairMprStart::Correction));
    assert_eq!(
        app.pair_pending.as_ref().unwrap().address.request_id,
        pending_id
    );
    assert!(app.pair_pending.as_ref().unwrap().start == PairMprStart::Pair);
    tap(&mut app, &ctx, egui::Key::M, &mut now);
    assert!(app.pair_pending.as_ref().unwrap().start == PairMprStart::Correction);
    assert_eq!(
        app.pair_pending.as_ref().unwrap().address.request_id,
        pending_id
    );
    tap(&mut app, &ctx, egui::Key::Tab, &mut now);
    assert!(app.pair_pending.as_ref().unwrap().start == PairMprStart::Pair);
    assert_eq!(
        app.pair_pending.as_ref().unwrap().address.request_id,
        pending_id
    );
    tap(&mut app, &ctx, egui::Key::Escape, &mut now);
    assert!(app.pair_pending.is_none());
    assert!(app.pair.is_none());
    assert!(app.pair_origin().is_none());
    assert!(app.mpr.is_none());
    assert!(app.mpr_pending.is_none());
    assert_eq!(
        app.pair_session.phase(),
        kddv_native::session::PairMprPhase::Idle
    );
    assert_eq!(workspace_of(&app).sync_controller(), Some(&original_sync));
    assert_eq!(workspace_of(&app).layout(), Layout::Pair);

    // The active pair owns the same return context and V clears it with the pair.
    tap(&mut app, &ctx, egui::Key::Tab, &mut now);
    assert!(app.pair_pending.is_some());
    assert!(app.pair_origin().is_some());
    assert!(wait_for_pair(&mut app, &ctx));
    assert!(app.pair.is_some());
    assert!(app.pair_pending.is_none());
    assert_eq!(
        app.pair_origin(),
        Some(PairOrigin {
            place: PlaceId::ONE,
            layout: Layout::Pair,
            expanded: false,
        })
    );
    tap(&mut app, &ctx, egui::Key::V, &mut now);
    assert!(app.pair.is_none());
    assert!(app.pair_pending.is_none());
    assert!(app.pair_origin().is_none());

    // Active-place change while loading rejects the late pair response.
    let mut app = setup_app(&catalog, places, Layout::Pair, PlaceId::ONE, initial);
    let mut now = 1u64;
    setup_linked(&mut now, &mut app);
    tap(&mut app, &ctx, egui::Key::Tab, &mut now);
    assert!(app.pair_pending.is_some());
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.workspace.focus_place(PlaceId::TWO));
    }
    assert!(!wait_for_pair(&mut app, &ctx));
    assert!(app.pair.is_none());
    assert!(app.pair_pending.is_none());
    assert!(app.pair_origin().is_none());
    assert_eq!(
        app.pair_session.phase(),
        kddv_native::session::PairMprPhase::Idle
    );
    assert_eq!(workspace_of(&app).layout(), Layout::Pair);
    assert!(workspace_of(&app).has_sync());

    // Expansion change while loading rejects the late pair response.
    let mut app = setup_app(&catalog, places, Layout::Pair, PlaceId::ONE, initial);
    let mut now = 1u64;
    setup_linked(&mut now, &mut app);
    tap(&mut app, &ctx, egui::Key::Tab, &mut now);
    assert!(app.pair_pending.is_some());
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.workspace.expand());
    }
    assert!(!wait_for_pair(&mut app, &ctx));
    assert!(app.pair.is_none());
    assert!(app.pair_pending.is_none());
    assert!(app.pair_origin().is_none());
    assert!(workspace_of(&app).expanded());
    assert!(workspace_of(&app).has_sync());

    // Layout change while loading also drops the late result.
    let mut app = setup_app(&catalog, places, Layout::Pair, PlaceId::ONE, initial);
    let mut now = 1u64;
    setup_linked(&mut now, &mut app);
    tap(&mut app, &ctx, egui::Key::Tab, &mut now);
    assert!(app.pair_pending.is_some());
    if let ViewState::Directory(directory) = &mut app.state {
        assert!(directory.workspace.set_layout(Layout::Grid));
    }
    assert!(!wait_for_pair(&mut app, &ctx));
    assert!(app.pair.is_none());
    assert!(app.pair_pending.is_none());
    assert!(app.pair_origin().is_none());
    assert_eq!(workspace_of(&app).layout(), Layout::Grid);

    // F5 raises the generation and cancels the pending pair request.
    let mut fresh = setup_app(&catalog, places, Layout::Pair, PlaceId::ONE, initial);
    let mut f5_now = 1u64;
    setup_linked(&mut f5_now, &mut fresh);
    tap(&mut fresh, &ctx, egui::Key::Tab, &mut f5_now);
    assert!(fresh.pair_pending.is_some());
    let generation = fresh.generation;
    tap(&mut fresh, &ctx, egui::Key::F5, &mut f5_now);
    assert!(matches!(fresh.state, ViewState::Picker));
    assert_eq!(fresh.generation, generation + 1);
    assert!(fresh.pair.is_none());
    assert!(fresh.pair_pending.is_none());
    assert!(fresh.pair_origin().is_none());
    assert_eq!(
        fresh.pair_session.phase(),
        kddv_native::session::PairMprPhase::Idle
    );
    fresh.poll_pair_mpr(&ctx, ms(f5_now + 1));
    assert!(matches!(fresh.state, ViewState::Picker));
    assert!(fresh.pair.is_none());
}

#[test]
fn n17g_pair_navigation_move_dispatch_is_preserved() {
    let ctx = egui::Context::default();
    let catalog = catalog();
    let specs = specs();
    let places = &[PlaceId::ONE, PlaceId::TWO][..];
    let initial = [specs[0].anchor_slice, specs[1].anchor_slice, 0, 0];
    let mut app = setup_app(&catalog, places, Layout::Pair, PlaceId::ONE, initial);
    let mut now = 1u64;
    respond_pending(&mut app, &ctx, &catalog, places, &mut now);
    install_link(&mut app, &ctx, &catalog, places, 5.0, &mut now);
    app.mpr_loader = Some(loader_for(&catalog, false));
    tap(&mut app, &ctx, egui::Key::Tab, &mut now);
    assert!(wait_for_pair(&mut app, &ctx));
    assert!(app.pair.is_some());
    assert!(app.mpr.is_none());
    assert!(app.mpr_pending.is_none());
    let active = app.pair.as_ref().unwrap().active_place();
    let before = app
        .pair
        .as_ref()
        .unwrap()
        .model()
        .point_patient(active)
        .unwrap();
    app.process_early_input(
        &[
            key_event(
                egui::Key::L,
                Some(egui::Key::L),
                true,
                egui::Modifiers::SHIFT,
            ),
            release_key(egui::Key::L),
        ],
        ms(now),
        &ctx,
    );
    let after = app
        .pair
        .as_ref()
        .unwrap()
        .model()
        .point_patient(active)
        .unwrap();
    assert_ne!(after, before);
    assert!(app.pair.is_some());
    assert!(app.mpr.is_none());
    assert!(app.mpr_pending.is_none());
    assert!(!app.pair_correction_active());
}
