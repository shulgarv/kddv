//! N14g synthetic grid scroll preparation probe (not screen FPS / GPU).

use super::common::*;
use crate::*;
use kddv_native::measure::{FrameKey, LineMeasurement, Measurement};
use kddv_native::series::{Catalog, FrameRef, Series};
use kddv_native::source::FrameSource;
use kddv_native::workspace::{Layout, Workspace};

const FRAME_COLUMNS: usize = 512;
const FRAME_ROWS: usize = 512;
const SERIES_SLICES: usize = 8;

fn probe_image(series: usize, slice: usize) -> frame::Image {
    let mut hu = Vec::with_capacity(FRAME_COLUMNS * FRAME_ROWS);
    for y in 0..FRAME_ROWS {
        for x in 0..FRAME_COLUMNS {
            hu.push(
                1000.0
                    + series as f64 * 100.0
                    + slice as f64
                    + (x % 16) as f64
                    + (y % 8) as f64 * 0.25,
            );
        }
    }
    frame::Image::new(FRAME_COLUMNS, FRAME_ROWS, [0.8, 0.6], hu)
        .expect("probe image")
        .with_instance_number(Some(slice as i64 + 1))
}

fn probe_catalog() -> Catalog {
    let series = (0..4)
        .map(|index| Series {
            study_instance_uid: "study.probe".into(),
            series_instance_uid: format!("series.{}", index + 1),
            series_number: Some(index as i64 + 1),
            frames: (0..SERIES_SLICES)
                .map(|slice| FrameRef {
                    path: PathBuf::from(format!("probe-{index}-{slice}.dcm")),
                    source: FrameSource::File(PathBuf::from(format!("probe-{index}-{slice}.dcm"))),
                    sop_instance_uid: format!("probe.sop.{index}.{slice}"),
                    instance_number: Some(slice as i64 + 1),
                    projection_mm: slice as f64 * 1.25,
                    position: [0.0, 0.0, slice as f64 * 1.25],
                    orientation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
                    pixel_spacing: [0.8, 0.6],
                    rows: FRAME_ROWS,
                    columns: FRAME_COLUMNS,
                })
                .collect(),
            ..Series::default()
        })
        .collect();
    Catalog {
        series,
        skipped: 0,
        sources_total: 1,
        sources_failed: 0,
    }
}

fn probe_show_place(
    app: &mut KddvApp,
    ctx: &egui::Context,
    place: PlaceId,
    image: frame::Image,
    now: Duration,
) {
    let levels = app.window_levels.clone();
    let (request_id, slot, values, outcome) = {
        let ViewState::Directory(directory) = &mut app.state else {
            panic!("not directory");
        };
        let place_ref = directory.workspace.place_mut(place);
        let choice = place_ref.window_choice();
        let session = place_ref.session_mut();
        let request = session.sync().expect("probe place request");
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
    app.apply_decode_outcome_for_place(ctx, place, request_id, outcome, slot, values, now);
}

fn probe_app(ctx: &egui::Context, layout: Layout) -> KddvApp {
    let mut app = directory_app(1);
    let mut workspace = Workspace::new(app.generation, probe_catalog());
    for place in PlaceId::ALL {
        assert!(workspace.assign_series(place, place.index()));
    }
    if layout != Layout::Single {
        assert!(workspace.set_layout(layout));
    } else {
        assert_eq!(workspace.layout(), Layout::Single);
    }
    if let ViewState::Directory(directory) = &mut app.state {
        directory.workspace = workspace;
        directory.shown = None;
        directory.other_views = [None, None, None];
    }
    for place in PlaceId::ALL {
        let image = probe_image(place.index(), 0);
        probe_show_place(&mut app, ctx, place, image, ms(place.index() as u64));
    }
    let line = LineMeasurement::new([8.0, 8.0], [500.0, 400.0]).expect("probe line");
    for place in PlaceId::ALL {
        for slice in 0..2 {
            let key = FrameKey::Series {
                generation: app.generation,
                series: place.index(),
                slice,
            };
            assert!(app.measurements.push(key, Measurement::Line(line)));
        }
    }
    app
}

#[test]
#[ignore = "release N14g 2D grid scroll preparation probe"]
fn n14g_scroll_prep_timing() {
    for layout in Layout::ALL {
        let ctx = egui::Context::default();
        let mut app = probe_app(&ctx, layout);
        let mut slice = 0usize;
        let mut times = Vec::with_capacity(crate::timing::RUNS);
        for sample in 0..crate::timing::RUNS {
            let direction = if sample % 2 == 0 { 1 } else { -1 };
            let next_slice = (slice as i32 + direction) as usize;
            assert!(next_slice < SERIES_SLICES);
            let key = if direction > 0 {
                egui::Key::K
            } else {
                egui::Key::J
            };
            let now = ms(100 + sample as u64 * 4);
            let started = std::time::Instant::now();
            app.process_early_input(&[press(key, Some(key))], now, &ctx);
            let id = match &app.state {
                ViewState::Directory(directory) => directory
                    .workspace
                    .active_session()
                    .outstanding_id()
                    .expect("probe scroll request"),
                _ => panic!("probe directory expected"),
            };
            let image = probe_image(0, next_slice);
            app.finish_decode(
                &ctx,
                now,
                DecodeResponse {
                    generation: app.generation,
                    id,
                    result: Ok(image),
                },
            );
            let overlays = app.prepare_directory_overlays();
            assert_eq!(
                overlays
                    .iter()
                    .filter(|overlay| !overlay.fixed.is_empty())
                    .count(),
                layout.visible_count()
            );
            times.push(started.elapsed().as_micros());
            slice = next_slice;
            let ViewState::Directory(directory) = &app.state else {
                panic!("probe directory expected");
            };
            assert_eq!(
                directory
                    .workspace
                    .place(PlaceId::ONE)
                    .session()
                    .shown()
                    .expect("probe shown")
                    .position
                    .slice,
                slice
            );
            for place in PlaceId::ALL.into_iter().skip(1) {
                let session = directory.workspace.place(place).session();
                assert_eq!(session.requested().expect("neighbor requested").slice, 0);
                assert_eq!(session.shown().expect("neighbor shown").position.slice, 0);
                assert!(directory.view(place).is_some());
            }
            app.process_early_input(&[release_key(key)], now + ms(1), &ctx);
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900.0, 720.0),
                    )),
                    ..Default::default()
                },
                |_| {},
            );
            output.textures_delta.clear();
        }
        let profile = if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        };
        let layout_label = match layout {
            Layout::Single => "Single",
            Layout::Pair => "Pair",
            Layout::Grid => "Grid",
        };
        println!(
            "N14G_SCROLL_PREP visible={} layout={} frame={}x{} series_slices={} places=4 profile={} stage=prepare_no_draw gpu=not_measured {}",
            layout.visible_count(),
            layout_label,
            FRAME_COLUMNS,
            FRAME_ROWS,
            SERIES_SLICES,
            profile,
            crate::timing::summary(&times)
        );
    }
}

// Input, physical plan, publication of already decoded frames, overlay preparation.
// Synthetic image construction, egui draining and result checks stay outside timing.
#[test]
#[ignore = "release N15g linked 2D batch preparation"]
fn n15g_linked_batch_timing() {
    use super::sync_common::{pending_address, shown_slice, tap, workspace_of};
    use kddv_native::decode::WorkerResponse;
    use kddv_native::sync::{SyncController, SyncMember};

    for layout in [Layout::Pair, Layout::Grid] {
        let ctx = egui::Context::default();
        let mut app = probe_app(&ctx, layout);
        let places = &PlaceId::ALL[..layout.visible_count()];
        let members = places
            .iter()
            .map(|&place| {
                let series = &workspace_of(&app).catalog().series[place.index()];
                SyncMember::from_series(place, series, 0, [255.5, 255.5]).unwrap()
            })
            .collect();
        let controller = SyncController::new(PlaceId::ONE, members).unwrap();
        let ViewState::Directory(directory) = &mut app.state else {
            unreachable!()
        };
        directory
            .workspace
            .install_sync_with_scale(controller, Some(1.0))
            .unwrap();
        let mut times = Vec::with_capacity(crate::timing::RUNS);
        let mut now = 100;
        for sample in 0..crate::timing::RUNS {
            let slice = 1 - sample % 2;
            let images: Vec<_> = places
                .iter()
                .map(|p| probe_image(p.index(), slice))
                .collect();
            let key = if slice == 1 {
                egui::Key::K
            } else {
                egui::Key::J
            };
            let started = std::time::Instant::now();
            tap(&mut app, &ctx, key, &mut now);
            for (&place, image) in places.iter().zip(images) {
                let address = pending_address(&app, place);
                app.finish_worker_response(
                    &ctx,
                    ms(now),
                    WorkerResponse {
                        address,
                        result: Ok(image),
                    },
                );
                now += 1;
            }
            let overlays = app.prepare_directory_overlays();
            times.push(started.elapsed().as_micros());
            assert_eq!(
                overlays.iter().filter(|o| !o.fixed.is_empty()).count(),
                places.len()
            );
            for &place in places {
                assert_eq!(shown_slice(&app, place), Some(slice));
            }
            let _ = ctx.run_ui(egui::RawInput::default(), |_| {});
        }
        println!(
            "N15G_BATCH linked={} frame=512x512 stage=prepared_hu_to_overlays decode=no gpu=no {}",
            places.len(),
            crate::timing::summary(&times)
        );
    }
}
