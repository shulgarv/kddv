//! N14g rapid grid switching/shrink-expand stress and F5 cleanup.

use super::common::*;
use crate::*;
use kddv_native::decode::{
    DecodeDispatcher, DecodeLimits, FrameDecoder, DECODE_SOURCE_BUFFER_BYTES,
};
use kddv_native::series::{Catalog, FrameRef, Series};
use kddv_native::source::FrameSource;
use kddv_native::workspace::{Layout, PlaceId, Workspace};
use std::sync::Arc;
use std::time::Duration;

fn stress_catalog() -> Catalog {
    let series = (0..4)
        .map(|index| Series {
            study_instance_uid: "study.stress".into(),
            series_instance_uid: format!("series.{}", index + 1),
            series_number: Some(index as i64 + 1),
            frames: (0..8)
                .map(|slice| FrameRef {
                    path: PathBuf::from(format!("s{index}-f{slice}.dcm")),
                    source: FrameSource::File(PathBuf::from(format!("s{index}-f{slice}.dcm"))),
                    sop_instance_uid: format!("sop.{index}.{slice}"),
                    instance_number: Some(slice as i64 + 1),
                    projection_mm: slice as f64,
                    position: [0.0, 0.0, slice as f64],
                    orientation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
                    pixel_spacing: [0.8, 0.6],
                    rows: 64,
                    columns: 64,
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

fn stress_decoder() -> FrameDecoder {
    Arc::new(|source, _cancel| {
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
        std::thread::sleep(Duration::from_millis(2));
        let hu = vec![(series * 100 + slice) as f64; 64 * 64];
        kddv_native::frame::Image::new(64, 64, [1.0, 1.0], hu)
            .map(|image| image.with_instance_number(Some(slice as i64 + 1)))
            .map_err(|_| LoadError::Corrupt)
    })
}

fn stress_app(ctx: &egui::Context, catalog: &Catalog) -> KddvApp {
    let mut app = directory_app_with_series(&[1]);
    let mut workspace = Workspace::new(app.generation, catalog.clone());
    for place in PlaceId::ALL {
        assert!(workspace.assign_series(place, place.index()));
    }
    assert!(workspace.set_layout(Layout::Grid));
    if let ViewState::Directory(directory) = &mut app.state {
        directory.workspace = workspace;
        directory.shown = None;
        directory.other_views = [None, None, None];
    }
    let wake_ctx = ctx.clone();
    let limits = DecodeLimits::with_reserves(DECODE_SOURCE_BUFFER_BYTES + 2 * 1024 * 1024, 0, 0);
    app.decode_worker =
        DecodeDispatcher::spawn_with(move || wake_ctx.request_repaint(), stress_decoder(), limits);
    assert!(app.decode_worker.is_some());
    app.sync_directory_now(ms(0), None);
    app
}

fn tap(app: &mut KddvApp, ctx: &egui::Context, key: egui::Key, now: &mut u64) {
    app.process_early_input(&[press(key, Some(key)), release_key(key)], ms(*now), ctx);
    *now += 1;
}

fn wait_idle(app: &mut KddvApp, ctx: &egui::Context, now: &mut u64) -> bool {
    for _ in 0..5000 {
        app.poll_decode(ctx, ms(*now));
        *now += 1;
        let worker_idle = app.decode_worker.as_ref().is_some_and(|worker| {
            worker.pending_len() == 0
                && worker.result_len() == 0
                && worker.stats().in_flight_cpu_bytes == 0
        });
        let sessions_idle = match &app.state {
            ViewState::Directory(directory) => PlaceId::ALL
                .iter()
                .all(|&place| !directory.workspace.place(place).session().is_loading()),
            _ => false,
        };
        if worker_idle && sessions_idle {
            return true;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    false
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

#[derive(Default)]
struct StressPeaks {
    pending: usize,
    results: usize,
    queued: usize,
    frames: usize,
    textures: usize,
    used_cpu: usize,
    gpu_estimate: usize,
    limit: usize,
}

impl StressPeaks {
    fn sample(&mut self, app: &KddvApp) {
        let (pending, results, stats) = match &app.decode_worker {
            Some(worker) => (worker.pending_len(), worker.result_len(), worker.stats()),
            None => (0, 0, Default::default()),
        };
        let frames = view_count(app);
        let textures = frames + app.thumbnail_textures.len();
        self.pending = self.pending.max(pending);
        self.results = self.results.max(results);
        self.queued = self.queued.max(pending + results);
        self.frames = self.frames.max(frames);
        self.textures = self.textures.max(textures);
        self.used_cpu = self.used_cpu.max(stats.used_cpu_bytes);
        self.gpu_estimate = self.gpu_estimate.max(stats.gpu_estimate_bytes);
        self.limit = stats.limit_bytes;
        assert!(
            stats.used_cpu_bytes <= stats.limit_bytes,
            "decode budget exceeded: {stats:?}"
        );
        assert!(pending <= 4, "pending decode queue exceeded four places");
        assert!(results <= 4, "finished decode results exceeded four places");
        assert!(frames <= 4, "loaded frames exceeded four places");
        assert!(textures <= 4, "frame/thumbnail textures exceeded bounds");
    }
}

#[test]
fn n14g_rapid_switches_shrink_expand_and_f5_stay_bounded() {
    let ctx = egui::Context::default();
    let catalog = stress_catalog();
    let mut app = stress_app(&ctx, &catalog);
    let mut now = 10u64;
    assert!(wait_idle(&mut app, &ctx, &mut now), "initial four frames");
    assert_eq!(view_count(&app), 4);

    let mut peaks = StressPeaks::default();
    peaks.sample(&app);
    for cycle in 0..12 {
        for key in [egui::Key::K, egui::Key::L, egui::Key::K] {
            tap(&mut app, &ctx, key, &mut now);
            peaks.sample(&app);
        }
        // Series switch through the real temporary list: S, J, Enter.
        tap(&mut app, &ctx, egui::Key::S, &mut now);
        tap(&mut app, &ctx, egui::Key::J, &mut now);
        tap(&mut app, &ctx, egui::Key::Enter, &mut now);
        peaks.sample(&app);
        // Shrink/expand layout through V and the chooser digits.
        tap(&mut app, &ctx, egui::Key::V, &mut now);
        let layout_key = match cycle % 3 {
            0 => egui::Key::Num2,
            1 => egui::Key::Num4,
            _ => egui::Key::Num1,
        };
        tap(&mut app, &ctx, layout_key, &mut now);
        peaks.sample(&app);
        if cycle % 2 == 0 {
            tap(&mut app, &ctx, egui::Key::Enter, &mut now);
            peaks.sample(&app);
        }
        for _ in 0..3 {
            app.poll_decode(&ctx, ms(now));
            now += 1;
            peaks.sample(&app);
        }
    }
    assert!(
        wait_idle(&mut app, &ctx, &mut now),
        "stress loop must settle without stale requests"
    );
    peaks.sample(&app);

    // F5 during decoding cancels the whole generation and releases all work.
    tap(&mut app, &ctx, egui::Key::K, &mut now);
    peaks.sample(&app);
    assert!(
        matches!(&app.state, ViewState::Directory(directory)
            if PlaceId::ALL.iter().any(|&place| directory
                .workspace
                .place(place)
                .session()
                .is_loading())),
        "a decode request must be pending before F5"
    );
    tap(&mut app, &ctx, egui::Key::F5, &mut now);
    assert!(matches!(app.state, ViewState::Picker));
    for _ in 0..1000 {
        let worker = app.decode_worker.as_ref().expect("worker");
        if worker.pending_len() == 0
            && worker.result_len() == 0
            && worker.stats().in_flight_cpu_bytes == 0
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let stats = app.decode_worker.as_ref().expect("worker").stats();
    assert_eq!(stats.in_flight_cpu_bytes, 0);
    assert_eq!(stats.displayed_cpu_bytes, 0);
    assert_eq!(stats.used_cpu_bytes, stats.source_reserve_bytes);
    let worker = app.decode_worker.as_ref().expect("worker");
    assert_eq!(worker.pending_len(), 0);
    assert_eq!(worker.result_len(), 0);
    assert!(app.thumbnail_textures.is_empty());
    assert_eq!(app.thumbnails.cache_len(), 0);
    assert!(app.measurements.is_empty());
    assert!(app.ellipse_cache.is_empty());
    assert!(app.mpr.is_none());

    let reopen_used = |app: &mut KddvApp, ctx: &egui::Context, now: &mut u64| -> usize {
        app.apply_loaded_target(ctx, LoadedTarget::Directory(Ok(catalog.clone())));
        assert!(matches!(app.state, ViewState::Directory(_)));
        assert!(wait_idle(app, ctx, now), "reopened frame decode");
        assert_eq!(view_count(app), 1);
        assert!(app.thumbnail_textures.is_empty());
        assert!(app.measurements.is_empty());
        let stats = app.decode_worker.as_ref().expect("worker").stats();
        assert_eq!(stats.in_flight_cpu_bytes, 0);
        let worker = app.decode_worker.as_ref().expect("worker");
        assert_eq!(worker.pending_len(), 0);
        assert_eq!(worker.result_len(), 0);
        assert_eq!(
            stats.used_cpu_bytes,
            stats.source_reserve_bytes + stats.displayed_cpu_bytes
        );
        stats.used_cpu_bytes
    };
    let first_reopen = reopen_used(&mut app, &ctx, &mut now);
    tap(&mut app, &ctx, egui::Key::F5, &mut now);
    assert!(matches!(app.state, ViewState::Picker));
    let second_reopen = reopen_used(&mut app, &ctx, &mut now);
    assert_eq!(
        first_reopen, second_reopen,
        "F5 must not accumulate decode budget or textures"
    );

    println!(
        "N14G_STRESS pending_max={} result_max={} queued_max={} frames_max={} textures_max={} used_cpu_max={} budget_limit={} gpu_estimate_max={} f5_clean=1 reopen_used_cpu={} reopen_frames=1",
        peaks.pending,
        peaks.results,
        peaks.queued,
        peaks.frames,
        peaks.textures,
        peaks.used_cpu,
        peaks.limit,
        peaks.gpu_estimate,
        second_reopen
    );
}
