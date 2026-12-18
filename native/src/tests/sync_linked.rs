//! N15c linked plans, deferred hidden requests, coverage and addressed
//! decode responses through the existing workspace/session/UI routes.

use super::common::*;
use super::sync_common::{pending_address, tap};
use crate::*;
use kddv_native::decode::{
    DecodeDispatcher, DecodeFailure, DecodeLimits, FrameDecoder, RequestAddress, WorkerResponse,
    DECODE_SOURCE_BUFFER_BYTES,
};
use kddv_native::measure::{FrameKey, LineMeasurement, Measurement};
use kddv_native::series::{Catalog, FrameRef, Series, StudyDate};
use kddv_native::slice_geometry::SliceStack;
use kddv_native::source::FrameSource;
use kddv_native::sync::{SyncController, SyncMember};
use kddv_native::view_grid::PlaceDisplay;
use kddv_native::workspace::{Layout, PlaceId, Workspace};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const ROWS: usize = 4;
const COLUMNS: usize = 4;
const IMAGE_PIXELS: usize = ROWS * COLUMNS;

fn image_for(series: usize, slice: usize) -> kddv_native::frame::Image {
    let hu = vec![(series * 100 + slice) as f64; IMAGE_PIXELS];
    kddv_native::frame::Image::new(COLUMNS, ROWS, [1.0, 1.0], hu)
        .expect("synthetic sync image")
        .with_instance_number(Some(slice as i64 + 1))
}

fn sync_series(index: usize, frames: usize, date: &str, number: i64) -> Series {
    let frames = (0..frames)
        .map(|slice| {
            let path = PathBuf::from(format!("s{index}-f{slice}.dcm"));
            FrameRef {
                path,
                source: FrameSource::File(PathBuf::from(format!("s{index}-f{slice}.dcm"))),
                sop_instance_uid: format!("sop.{index}.{slice}"),
                instance_number: Some(slice as i64 + 1),
                projection_mm: slice as f64,
                position: [index as f64 * 10.0, -(index as f64) * 5.0, slice as f64],
                orientation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
                pixel_spacing: [1.0, 1.0],
                rows: ROWS,
                columns: COLUMNS,
            }
        })
        .collect();
    Series {
        study_instance_uid: format!("study.{date}"),
        series_instance_uid: format!("series.{index}"),
        series_number: Some(number),
        study_date: StudyDate::Date(date.to_string()),
        frames,
        ..Series::default()
    }
}

/// Four compatible series with one long and one short series per date:
/// depths are frame indices in millimetres, anchors sit on frame 1 (depth 1).
fn sync_catalog() -> Catalog {
    Catalog {
        series: vec![
            sync_series(0, 9, "20240115", 1),
            sync_series(1, 3, "20240115", 2),
            sync_series(2, 7, "20240220", 1),
            sync_series(3, 3, "20240220", 2),
        ],
        skipped: 0,
        sources_total: 1,
        sources_failed: 0,
    }
}

fn parse_source(source: &FrameSource) -> Result<(usize, usize), LoadError> {
    let FrameSource::File(path) = source else {
        return Err(LoadError::Io);
    };
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(LoadError::Corrupt)?;
    let stem = name.strip_suffix(".dcm").unwrap_or(name);
    let (series_part, slice_part) = stem.split_once("-f").ok_or(LoadError::Corrupt)?;
    let series = series_part
        .strip_prefix('s')
        .and_then(|value| value.parse::<usize>().ok())
        .ok_or(LoadError::Corrupt)?;
    let slice = slice_part.parse::<usize>().ok().ok_or(LoadError::Corrupt)?;
    Ok((series, slice))
}

fn immediate_decoder(failing: Arc<Mutex<HashSet<String>>>) -> FrameDecoder {
    Arc::new(move |source, _cancel| {
        let FrameSource::File(path) = source else {
            return Err(LoadError::Io);
        };
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(LoadError::Corrupt)?;
        if failing.lock().expect("failing lock").contains(name) {
            return Err(LoadError::Corrupt);
        }
        let (series, slice) = parse_source(source)?;
        Ok(image_for(series, slice))
    })
}

fn generous_limits() -> DecodeLimits {
    DecodeLimits::with_reserves(DECODE_SOURCE_BUFFER_BYTES + 2 * 1024 * 1024, 0, 0)
}

fn build_controller(catalog: &Catalog, places: &[PlaceId]) -> SyncController {
    let members = places
        .iter()
        .map(|&place| {
            let series_index = place.index();
            let series = &catalog.series[series_index];
            let stack = SliceStack::from_series(series).expect("series stack");
            SyncMember::new(place, stack, 1, [1.5, 1.5]).expect("sync member")
        })
        .collect();
    SyncController::new(places[0], members).expect("sync controller")
}

fn linked_app(
    ctx: &egui::Context,
    catalog: &Catalog,
    places: &[PlaceId],
    layout: Layout,
    worker: Option<(FrameDecoder, DecodeLimits)>,
) -> KddvApp {
    let mut app = directory_app_with_series(&[1]);
    let mut workspace = Workspace::new(app.generation, catalog.clone());
    assert!(workspace.set_layout(layout));
    for &place in places {
        assert!(workspace.assign_series(place, place.index()));
    }
    if let ViewState::Directory(directory) = &mut app.state {
        directory.workspace = workspace;
        directory.shown = None;
        directory.other_views = [None, None, None];
    }
    if let Some((decoder, limits)) = worker {
        let wake_ctx = ctx.clone();
        app.decode_worker =
            DecodeDispatcher::spawn_with(move || wake_ctx.request_repaint(), decoder, limits);
        assert!(app.decode_worker.is_some());
    }
    let controller = build_controller(catalog, places);
    if let ViewState::Directory(directory) = &mut app.state {
        directory
            .workspace
            .install_sync(controller)
            .expect("install sync");
    }
    app.sync_directory_now(ms(0), None);
    app
}

pub(super) fn wait_idle(app: &mut KddvApp, ctx: &egui::Context, now: &mut u64) -> bool {
    for _ in 0..5000 {
        app.poll_decode(ctx, ms(*now));
        *now += 1;
        let worker_idle = app.decode_worker.as_ref().is_some_and(|worker| {
            worker.pending_len() == 0
                && worker.result_len() == 0
                && worker.stats().in_flight_cpu_bytes == 0
        });
        let sessions_idle = match &app.state {
            ViewState::Directory(directory) => PlaceId::ALL.iter().all(|&place| {
                let session = directory.workspace.place(place).session();
                !session.is_loading() || session.is_out_of_coverage()
            }),
            _ => false,
        };
        if worker_idle && sessions_idle {
            return true;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    false
}

fn viewer_tap(app: &mut KddvApp, key: egui::Key, now: &mut u64) -> (bool, Option<u64>) {
    let result = dispatch_viewer_events(app, &[press(key, Some(key)), release_key(key)], ms(*now));
    *now += 1;
    result
}

fn respond(
    app: &mut KddvApp,
    ctx: &egui::Context,
    address: &RequestAddress,
    result: Result<kddv_native::frame::Image, DecodeFailure>,
    now: u64,
) {
    app.finish_worker_response(
        ctx,
        ms(now),
        WorkerResponse {
            address: address.clone(),
            result,
        },
    );
}

fn respond_ok(app: &mut KddvApp, ctx: &egui::Context, place: PlaceId, now: &mut u64) {
    let address = pending_address(app, place);
    let image = image_for(address.position.series, address.position.slice);
    respond(app, ctx, &address, Ok(image), *now);
    *now += 1;
}

fn respond_pending(app: &mut KddvApp, ctx: &egui::Context, places: &[PlaceId], now: &mut u64) {
    for &place in places {
        let pending = match &app.state {
            ViewState::Directory(directory) => directory
                .workspace
                .place(place)
                .session()
                .outstanding_id()
                .is_some(),
            _ => false,
        };
        if pending {
            respond_ok(app, ctx, place, now);
        }
    }
}

fn place_hu(app: &KddvApp, place: PlaceId) -> Option<f64> {
    let ViewState::Directory(directory) = &app.state else {
        return None;
    };
    directory
        .view(place)
        .and_then(|view| view.frame.image().hu_at(0, 0))
}

fn view_count(app: &KddvApp) -> usize {
    match &app.state {
        ViewState::Directory(directory) => PlaceId::ALL
            .iter()
            .filter(|&&place| directory.view(place).is_some())
            .count(),
        _ => 0,
    }
}

fn session_state(
    app: &KddvApp,
    place: PlaceId,
) -> (Option<usize>, Option<usize>, Option<usize>, bool) {
    let ViewState::Directory(directory) = &app.state else {
        panic!("not a directory");
    };
    let session = directory.workspace.place(place).session();
    (
        session.assigned_series(),
        session.requested().map(|position| position.slice),
        session.shown().map(|shown| shown.position.slice),
        session.is_out_of_coverage(),
    )
}

#[test]
fn n15c_all_outside_return_to_nearest_edge_without_alt() {
    let ctx = egui::Context::default();
    let catalog = sync_catalog();
    let places = &[PlaceId::ONE, PlaceId::TWO];
    let mut app = linked_app(&ctx, &catalog, places, Layout::Pair, None);
    let ViewState::Directory(directory) = &mut app.state else {
        panic!("directory");
    };
    let workspace = &mut directory.workspace;
    assert!(workspace.focus_place(PlaceId::TWO));
    for (offset, inward, edge) in [(12.0, -1, 8), (-4.0, 1, 0)] {
        workspace
            .sync_controller_mut()
            .unwrap()
            .set_common_depth(offset)
            .unwrap();
        workspace.apply_sync_plan();
        assert!(places
            .iter()
            .all(|&p| workspace.place(p).session().is_out_of_coverage()));
        assert_eq!(workspace.sync_step_from_active(-inward), Some(0));
        assert_eq!(workspace.sync_step_from_active(inward), Some(inward));
        assert_eq!(workspace.active(), PlaceId::TWO);
        let session = workspace.place(PlaceId::ONE).session();
        assert!(!session.is_out_of_coverage());
        assert_eq!(session.requested().unwrap().slice, edge);
        assert!(workspace.has_sync());
    }
}

#[test]
fn n15c_two_and_four_places_keep_targets_coverage_labels_and_measurements() {
    let ctx = egui::Context::default();
    let catalog = sync_catalog();
    for (places, layout) in [
        (&[PlaceId::ONE, PlaceId::TWO][..], Layout::Pair),
        (&PlaceId::ALL[..], Layout::Grid),
    ] {
        let mut app = linked_app(&ctx, &catalog, places, layout, None);
        let mut now = 1u64;
        respond_pending(&mut app, &ctx, places, &mut now);
        for &place in places {
            assert_eq!(
                place_hu(&app, place),
                Some((place.index() * 100 + 1) as f64),
                "{place:?} initial HU"
            );
            assert_eq!(
                session_state(&app, place),
                (Some(place.index()), Some(1), Some(1), false)
            );
        }
        assert_eq!(view_count(&app), places.len());

        // Pinned measurement on short-series slice 2 must hide at OOC and
        // come back with the same key when coverage is restored.
        let short_place = PlaceId::TWO;
        let short_key_slice2 = FrameKey::Series {
            generation: app.generation,
            series: 1,
            slice: 2,
        };
        let short_key_slice1 = FrameKey::Series {
            generation: app.generation,
            series: 1,
            slice: 1,
        };
        assert!(app.measurements.push(
            short_key_slice2,
            Measurement::Line(LineMeasurement::new([0.0, 0.0], [2.0, 0.0]).unwrap())
        ));
        assert!(app.measurements.push(
            short_key_slice1,
            Measurement::Line(LineMeasurement::new([0.0, 0.0], [3.0, 0.0]).unwrap())
        ));

        // One step: all places request slice 2; the short series stays covered.
        let (changed, _) = viewer_tap(&mut app, egui::Key::K, &mut now);
        assert!(changed);
        respond_pending(&mut app, &ctx, places, &mut now);
        for &place in places {
            assert_eq!(
                session_state(&app, place),
                (Some(place.index()), Some(2), Some(2), false),
                "{place:?} slice 2"
            );
            assert_eq!(
                place_hu(&app, place),
                Some((place.index() * 100 + 2) as f64)
            );
        }
        let overlays = app.prepare_directory_overlays();
        assert_eq!(overlays[short_place.index()].fixed.len(), 1);

        // Two steps from the anchor: short series leave coverage while the
        // long series still advance and keep their pixels.
        let (changed, _) = viewer_tap(&mut app, egui::Key::K, &mut now);
        assert!(changed);
        let long_places: Vec<PlaceId> = places
            .iter()
            .copied()
            .filter(|&place| place == PlaceId::ONE || place == PlaceId::THREE)
            .collect();
        for &place in places {
            let (assigned, requested, shown, ooc) = session_state(&app, place);
            if place == PlaceId::ONE || place == PlaceId::THREE {
                assert_eq!(
                    (assigned, requested, shown, ooc),
                    (Some(place.index()), Some(3), Some(2), false)
                );
            } else {
                assert_eq!(
                    (assigned, requested, shown, ooc),
                    (Some(place.index()), None, None, true)
                );
                assert_eq!(place_hu(&app, place), None, "{place:?} no pixels at OOC");
                let ViewState::Directory(directory) = &app.state else {
                    panic!("not directory");
                };
                assert_eq!(
                    PlaceDisplay::from_session(directory.workspace.place(place).session()),
                    PlaceDisplay::OutOfCoverage
                );
                assert!(directory.workspace.place(place).is_filled());
            }
        }
        // Measurements remain stored but are not drawn for out-of-coverage.
        let overlays = app.prepare_directory_overlays();
        assert!(overlays[short_place.index()].fixed.is_empty());
        assert_eq!(app.measurements.get(short_key_slice2).len(), 1);
        assert_eq!(app.measurements.get(short_key_slice1).len(), 1);

        // Long pending response can still arrive and publish only its place.
        respond_pending(&mut app, &ctx, &long_places, &mut now);
        assert_eq!(place_hu(&app, PlaceId::ONE), Some(3.0));
        if places.len() == 4 {
            assert_eq!(place_hu(&app, PlaceId::THREE), Some(203.0));
        }

        // Focus on an OOC place: date/series stays, no image key or draft.
        assert!(app.focus_view_place(short_place, ms(now)));
        now += 1;
        assert!(app.current_frame_key().is_none());
        assert!(app.current_image_ref().is_none());
        let expected_label = kddv_native::series_list::compact_series_label(&catalog, 1)
            .expect("short series label");
        assert_eq!(
            app.current_info_prefix().as_deref(),
            Some(expected_label.as_str())
        );
        assert_eq!(
            app.prepare_directory_overlays()[short_place.index()]
                .fixed
                .len(),
            0
        );

        // Previous from the OOC leader returns short series to slice 2.
        let (changed, _) = viewer_tap(&mut app, egui::Key::J, &mut now);
        assert!(changed);
        respond_pending(&mut app, &ctx, places, &mut now);
        for &place in places {
            assert_eq!(
                session_state(&app, place),
                (Some(place.index()), Some(2), Some(2), false),
                "{place:?} returned"
            );
            assert_eq!(
                place_hu(&app, place),
                Some((place.index() * 100 + 2) as f64)
            );
        }
        let overlays = app.prepare_directory_overlays();
        assert_eq!(overlays[short_place.index()].fixed.len(), 1);
        assert_eq!(app.measurements.get(short_key_slice2).len(), 1);
    }
}

#[test]
fn n15c_reversal_late_success_error_and_budget_follow_addresses() {
    let ctx = egui::Context::default();
    let catalog = sync_catalog();
    let places = &PlaceId::ALL[..];
    let mut app = linked_app(&ctx, &catalog, places, Layout::Grid, None);
    let mut now = 1u64;
    respond_pending(&mut app, &ctx, places, &mut now);
    assert_eq!(view_count(&app), 4);

    // Target slice 2 without answering, then reverse to shown slice 1.
    viewer_tap(&mut app, egui::Key::K, &mut now);
    let two_slice2 = pending_address(&app, PlaceId::TWO);
    viewer_tap(&mut app, egui::Key::J, &mut now);
    assert_eq!(
        session_state(&app, PlaceId::TWO),
        (Some(1), Some(1), Some(1), false)
    );
    // Shown slice equals requested again: no duplicate request is issued.
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    assert!(directory
        .workspace
        .place(PlaceId::TWO)
        .session()
        .outstanding_id()
        .is_none());
    // Late success of the reversed target is stale and keeps slice 1.
    respond(&mut app, &ctx, &two_slice2, Ok(image_for(1, 2)), now);
    now += 1;
    assert_eq!(
        session_state(&app, PlaceId::TWO),
        (Some(1), Some(1), Some(1), false)
    );
    assert_eq!(place_hu(&app, PlaceId::TWO), Some(101.0));

    // Two forward steps without answers: short places leave coverage; the
    // earlier pending slice-2 success must be stale after OOC.
    viewer_tap(&mut app, egui::Key::K, &mut now);
    let two_slice2_new = pending_address(&app, PlaceId::TWO);
    let one_slice2_new = pending_address(&app, PlaceId::ONE);
    viewer_tap(&mut app, egui::Key::K, &mut now);
    assert_eq!(
        session_state(&app, PlaceId::TWO),
        (Some(1), None, None, true)
    );
    respond(&mut app, &ctx, &two_slice2_new, Ok(image_for(1, 2)), now);
    now += 1;
    assert_eq!(
        session_state(&app, PlaceId::TWO),
        (Some(1), None, None, true)
    );
    assert_eq!(place_hu(&app, PlaceId::TWO), None);
    // Old slice-2 error/budget/success must not clear or publish the new
    // slice-3 request.
    respond(
        &mut app,
        &ctx,
        &one_slice2_new,
        Err(DecodeFailure::Load(LoadError::Corrupt)),
        now,
    );
    now += 1;
    respond(
        &mut app,
        &ctx,
        &one_slice2_new,
        Err(DecodeFailure::Budget {
            required_bytes: 1,
            budget_bytes: 0,
        }),
        now,
    );
    now += 1;
    respond(&mut app, &ctx, &two_slice2, Ok(image_for(1, 2)), now);
    now += 1;
    let (assigned, requested, shown, ooc) = session_state(&app, PlaceId::ONE);
    assert_eq!(
        (assigned, requested, shown, ooc),
        (Some(0), Some(3), Some(1), false)
    );
    assert_eq!(place_hu(&app, PlaceId::ONE), Some(1.0));
    assert!(matches!(
        &app.state,
        ViewState::Directory(directory)
            if directory.workspace.place(PlaceId::ONE).session().outstanding_id().is_some()
    ));
    respond_ok(&mut app, &ctx, PlaceId::ONE, &mut now);
    assert_eq!(place_hu(&app, PlaceId::ONE), Some(3.0));

    // Back to slice 2: current request fails distinctly from OOC, then a new
    // request at the same target is allowed after navigating away and back.
    viewer_tap(&mut app, egui::Key::J, &mut now);
    let one_slice2_current = pending_address(&app, PlaceId::ONE);
    respond(
        &mut app,
        &ctx,
        &one_slice2_current,
        Err(DecodeFailure::Load(LoadError::Corrupt)),
        now,
    );
    now += 1;
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    let failed = directory.workspace.place(PlaceId::ONE).session();
    assert_eq!(failed.assigned_series(), Some(0));
    assert_eq!(failed.requested().map(|position| position.slice), Some(2));
    assert!(!failed.is_out_of_coverage());
    assert_eq!(failed.error_message(), Some(LoadError::Corrupt.message()));
    assert_eq!(PlaceDisplay::from_session(failed), PlaceDisplay::Failed);
    assert_eq!(place_hu(&app, PlaceId::ONE), None);

    viewer_tap(&mut app, egui::Key::J, &mut now);
    respond_ok(&mut app, &ctx, PlaceId::ONE, &mut now);
    assert_eq!(place_hu(&app, PlaceId::ONE), Some(1.0));
    assert_eq!(
        session_state(&app, PlaceId::ONE),
        (Some(0), Some(1), Some(1), false)
    );
    viewer_tap(&mut app, egui::Key::K, &mut now);
    respond_ok(&mut app, &ctx, PlaceId::ONE, &mut now);
    assert_eq!(place_hu(&app, PlaceId::ONE), Some(2.0));

    // Budget refusal for a stale request leaves the newer request intact;
    // a matching refusal is an error (not OOC) and can be retried.
    viewer_tap(&mut app, egui::Key::K, &mut now);
    let one_slice3_stale = pending_address(&app, PlaceId::ONE);
    viewer_tap(&mut app, egui::Key::J, &mut now);
    // Back at shown slice 2 cancels the pending slice-3 request.
    viewer_tap(&mut app, egui::Key::K, &mut now);
    let one_slice3_current = pending_address(&app, PlaceId::ONE);
    respond(
        &mut app,
        &ctx,
        &one_slice3_stale,
        Err(DecodeFailure::Budget {
            required_bytes: 1,
            budget_bytes: 0,
        }),
        now,
    );
    now += 1;
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    let pending = directory.workspace.place(PlaceId::ONE).session();
    assert_eq!(pending.error_message(), None);
    assert!(pending.outstanding_id().is_some());
    assert_eq!(pending.requested().map(|position| position.slice), Some(3));
    respond(
        &mut app,
        &ctx,
        &one_slice3_current,
        Err(DecodeFailure::Budget {
            required_bytes: 1,
            budget_bytes: 0,
        }),
        now,
    );
    now += 1;
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    let refused = directory.workspace.place(PlaceId::ONE).session();
    assert_eq!(refused.assigned_series(), Some(0));
    assert!(refused.error_message().is_some());
    assert!(!refused.is_out_of_coverage());
    // Retry after moving away: error clears and a fresh request can succeed.
    viewer_tap(&mut app, egui::Key::J, &mut now);
    viewer_tap(&mut app, egui::Key::K, &mut now);
    respond_ok(&mut app, &ctx, PlaceId::ONE, &mut now);
    assert_eq!(place_hu(&app, PlaceId::ONE), Some(3.0));
}

#[test]
fn n15c_expanded_hidden_targets_defer_focus_steps_and_collapse_shows_new_level() {
    let ctx = egui::Context::default();
    let catalog = sync_catalog();
    let places = &PlaceId::ALL[..];
    let mut app = linked_app(&ctx, &catalog, places, Layout::Grid, None);
    let mut now = 1u64;
    respond_pending(&mut app, &ctx, places, &mut now);
    // A measurement pinned to the old hidden level must not be shown as the
    // new level after the target moved while hidden.
    let old_two_key = FrameKey::Series {
        generation: app.generation,
        series: 1,
        slice: 1,
    };
    assert!(app.measurements.push(
        old_two_key,
        Measurement::Line(LineMeasurement::new([0.0, 0.0], [2.0, 0.0]).unwrap())
    ));

    // Expand the active long place; hidden views are not decoded while hidden.
    assert!(app.toggle_view_expand(ms(now)));
    now += 1;
    viewer_tap(&mut app, egui::Key::K, &mut now);
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    assert!(directory.workspace.expanded());
    assert_eq!(
        session_state(&app, PlaceId::ONE),
        (Some(0), Some(2), Some(1), false)
    );
    for &place in &PlaceId::ALL[1..] {
        let (_, requested, shown, ooc) = session_state(&app, place);
        assert_eq!((requested, shown, ooc), (Some(2), Some(1), false));
        assert!(
            directory
                .workspace
                .place(place)
                .session()
                .outstanding_id()
                .is_none(),
            "{place:?} hidden place must not be queued for decode"
        );
        assert_eq!(
            place_hu(&app, place),
            Some((place.index() * 100 + 1) as f64)
        );
    }
    assert_eq!(view_count(&app), 4);
    respond_ok(&mut app, &ctx, PlaceId::ONE, &mut now);
    assert_eq!(place_hu(&app, PlaceId::ONE), Some(2.0));

    // Focus another hidden filled place in expanded mode: targets do not jump
    // and the newly active place requests its updated target.
    let before_targets: Vec<(PlaceId, Option<usize>, Option<usize>)> = PlaceId::ALL
        .iter()
        .map(|&place| {
            let (_, requested, shown, _) = session_state(&app, place);
            (place, requested, shown)
        })
        .collect();
    assert!(app.step_view_focus(1, ms(now)));
    now += 1;
    let after_targets: Vec<(PlaceId, Option<usize>, Option<usize>)> = PlaceId::ALL
        .iter()
        .map(|&place| {
            let (_, requested, shown, _) = session_state(&app, place);
            (place, requested, shown)
        })
        .collect();
    assert_eq!(before_targets, after_targets);
    assert!(matches!(
        &app.state,
        ViewState::Directory(directory) if directory.workspace.active() == PlaceId::TWO
    ));
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    assert!(directory
        .workspace
        .place(PlaceId::TWO)
        .session()
        .outstanding_id()
        .is_some());
    respond_ok(&mut app, &ctx, PlaceId::TWO, &mut now);
    assert_eq!(place_hu(&app, PlaceId::TWO), Some(102.0));

    // Collapse: hidden places request their deferred slice 2, while ONE
    // already showing the required slice is not decoded again.
    assert!(app.toggle_view_expand(ms(now)));
    now += 1;
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    assert!(!directory.workspace.expanded());
    assert_eq!(session_state(&app, PlaceId::ONE).1, Some(2));
    assert!(directory
        .workspace
        .place(PlaceId::ONE)
        .session()
        .outstanding_id()
        .is_none());
    assert!(directory
        .workspace
        .place(PlaceId::THREE)
        .session()
        .outstanding_id()
        .is_some());
    assert!(directory
        .workspace
        .place(PlaceId::FOUR)
        .session()
        .outstanding_id()
        .is_some());
    // Before the new response, the shown key still describes the old level.
    assert_eq!(
        app.frame_key_for_place(PlaceId::THREE),
        Some(FrameKey::Series {
            generation: app.generation,
            series: 2,
            slice: 1,
        })
    );
    let overlays = app.prepare_directory_overlays();
    assert_eq!(overlays[PlaceId::TWO.index()].fixed.len(), 0);
    respond_pending(&mut app, &ctx, &[PlaceId::THREE, PlaceId::FOUR], &mut now);
    assert_eq!(
        app.frame_key_for_place(PlaceId::THREE),
        Some(FrameKey::Series {
            generation: app.generation,
            series: 2,
            slice: 2,
        })
    );
    for &place in places {
        assert_eq!(
            place_hu(&app, place),
            Some((place.index() * 100 + 2) as f64),
            "{place:?} after collapse"
        );
    }
    assert_eq!(app.measurements.get(old_two_key).len(), 1);
    let overlays = app.prepare_directory_overlays();
    assert_eq!(overlays[PlaceId::TWO.index()].fixed.len(), 0);
}

#[test]
fn n15c_real_dispatcher_stress_f5_and_budget_stay_bounded() {
    let ctx = egui::Context::default();
    let catalog = sync_catalog();
    let places = &PlaceId::ALL[..];
    let failing = Arc::new(Mutex::new(HashSet::new()));
    let limits = generous_limits();
    let mut app = linked_app(
        &ctx,
        &catalog,
        places,
        Layout::Grid,
        Some((immediate_decoder(Arc::clone(&failing)), limits)),
    );
    let mut now = 1u64;
    assert!(wait_idle(&mut app, &ctx, &mut now));
    assert_eq!(view_count(&app), 4);

    #[derive(Default)]
    struct Peaks {
        pending: usize,
        results: usize,
        views: usize,
        textures: usize,
        used: usize,
        limit: usize,
    }
    let mut peaks = Peaks::default();
    let sample = |app: &KddvApp, peaks: &mut Peaks| {
        let worker = app.decode_worker.as_ref().expect("worker");
        let stats = worker.stats();
        let views = view_count(app);
        let textures = views + app.thumbnail_textures.len();
        peaks.pending = peaks.pending.max(worker.pending_len());
        peaks.results = peaks.results.max(worker.result_len());
        peaks.views = peaks.views.max(views);
        peaks.textures = peaks.textures.max(textures);
        peaks.used = peaks.used.max(stats.used_cpu_bytes);
        peaks.limit = stats.limit_bytes;
        assert!(worker.pending_len() <= 4);
        assert!(worker.result_len() <= 4);
        assert!(views <= 4);
        assert!(textures <= 4);
        assert!(stats.used_cpu_bytes <= stats.limit_bytes);
        assert_eq!(peaks.limit, stats.limit_bytes);
    };
    sample(&app, &mut peaks);
    for cycle in 0..16 {
        for key in [egui::Key::K, egui::Key::K, egui::Key::J] {
            viewer_tap(&mut app, key, &mut now);
            sample(&app, &mut peaks);
        }
        // Expanded focus and collapse exercise hidden/deferred places.
        tap(&mut app, &ctx, egui::Key::Enter, &mut now);
        sample(&app, &mut peaks);
        if cycle % 2 == 0 {
            assert!(app.step_view_focus(1, ms(now)));
            now += 1;
            sample(&app, &mut peaks);
        }
        tap(&mut app, &ctx, egui::Key::Enter, &mut now);
        sample(&app, &mut peaks);
    }
    assert!(wait_idle(&mut app, &ctx, &mut now));
    // Return active place and short places consistently through real planes.
    for _ in 0..10 {
        viewer_tap(&mut app, egui::Key::J, &mut now);
    }
    assert!(wait_idle(&mut app, &ctx, &mut now));
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    assert!(directory.workspace.has_sync());
    sample(&app, &mut peaks);
    for place in PlaceId::ALL {
        assert_eq!(
            session_state(&app, place),
            (Some(place.index()), Some(0), Some(0), false)
        );
        assert_eq!(place_hu(&app, place), Some((100 * place.index()) as f64));
    }
    println!(
        "N15G_STRESS pending={} results={} views={} textures={} cpu_bytes={} limit_bytes={}",
        peaks.pending, peaks.results, peaks.views, peaks.textures, peaks.used, peaks.limit
    );

    // F5 during a new linked request cancels work and clears the group/views.
    viewer_tap(&mut app, egui::Key::K, &mut now);
    tap(&mut app, &ctx, egui::Key::F5, &mut now);
    assert!(matches!(app.state, ViewState::Picker));
    for _ in 0..2000 {
        let worker = app.decode_worker.as_ref().expect("worker");
        if worker.pending_len() == 0
            && worker.result_len() == 0
            && worker.stats().in_flight_cpu_bytes == 0
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let worker = app.decode_worker.as_ref().expect("worker");
    assert_eq!(worker.pending_len(), 0);
    assert_eq!(worker.result_len(), 0);
    let stats = worker.stats();
    assert_eq!(stats.in_flight_cpu_bytes, 0);
    assert_eq!(stats.displayed_cpu_bytes, 0);
    assert_eq!(stats.used_cpu_bytes, stats.source_reserve_bytes);
    assert!(app.thumbnail_textures.is_empty());
    assert!(app.measurements.is_empty());
    assert!(app.ellipse_cache.is_empty());

    // Reopening starts without a link and with a single fresh place.
    app.apply_loaded_target(&ctx, LoadedTarget::Directory(Ok(catalog.clone())));
    assert!(wait_idle(&mut app, &ctx, &mut now));
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    assert_eq!(directory.workspace.layout(), Layout::Single);
    assert!(!directory.workspace.has_sync());
    assert!(PlaceId::ALL.iter().all(|&place| {
        let session = directory.workspace.place(place).session();
        !session.is_out_of_coverage()
    }));
    assert_eq!(view_count(&app), 1);
    assert_eq!(
        directory
            .workspace
            .place(PlaceId::ONE)
            .session()
            .assigned_series(),
        Some(0)
    );
    assert!(peaks.pending <= 4);
    assert!(peaks.results <= 4);
    assert!(peaks.views <= 4);
    assert!(peaks.textures <= 4);
    assert!(peaks.used <= peaks.limit);
}

#[test]
fn n15c_real_dispatcher_budget_refusal_keeps_assignment_and_is_retryable() {
    let ctx = egui::Context::default();
    let catalog = sync_catalog();
    let places = &[PlaceId::ONE, PlaceId::TWO][..];
    let failing = Arc::new(Mutex::new(HashSet::new()));
    // Only the source reserve fits: every frame request is refused by the
    // real dispatcher before decoding.
    let limits = DecodeLimits::with_reserves(DECODE_SOURCE_BUFFER_BYTES + 64, 0, 0);
    let mut app = linked_app(
        &ctx,
        &catalog,
        places,
        Layout::Pair,
        Some((immediate_decoder(failing), limits)),
    );
    let mut now = 1u64;
    assert!(wait_idle(&mut app, &ctx, &mut now));
    for &place in places {
        let ViewState::Directory(directory) = &app.state else {
            panic!("not directory");
        };
        let session = directory.workspace.place(place).session();
        assert_eq!(session.assigned_series(), Some(place.index()));
        assert!(!session.is_out_of_coverage());
        assert_eq!(session.error_message(), Some(DECODE_BUDGET_MESSAGE));
        assert_eq!(PlaceDisplay::from_session(session), PlaceDisplay::Failed);
        assert_eq!(place_hu(&app, place), None);
        assert!(directory.view(place).is_none());
    }
    // Navigation clears the error and attempts a fresh addressed request,
    // which is refused again without changing the assigned series or link.
    let (changed, _) = viewer_tap(&mut app, egui::Key::K, &mut now);
    assert!(changed);
    assert!(wait_idle(&mut app, &ctx, &mut now));
    let ViewState::Directory(directory) = &app.state else {
        panic!("not directory");
    };
    assert!(directory.workspace.has_sync());
    for &place in places {
        let session = directory.workspace.place(place).session();
        assert_eq!(session.assigned_series(), Some(place.index()));
        assert_eq!(session.requested().map(|position| position.slice), Some(2));
        assert_eq!(session.error_message(), Some(DECODE_BUDGET_MESSAGE));
        assert!(!session.is_out_of_coverage());
    }
    let worker = app.decode_worker.as_ref().expect("worker");
    assert_eq!(worker.pending_len(), 0);
    assert_eq!(worker.result_len(), 0);
    let stats = worker.stats();
    assert_eq!(stats.in_flight_cpu_bytes, 0);
    assert_eq!(stats.displayed_cpu_bytes, 0);
    assert_eq!(stats.used_cpu_bytes, stats.source_reserve_bytes);
}
