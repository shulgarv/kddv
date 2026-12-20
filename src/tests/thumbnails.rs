//! On-demand series-list thumbnail tests (N13e).

use super::common::*;
use crate::*;
use kddv_native::cancel::CancelFlag;
use kddv_native::dicom::LoadError;
use kddv_native::pool::JobFn;
use kddv_native::series::{self, Catalog, FrameRef, Series};
use kddv_native::source::FrameSource;
use kddv_native::thumbnail::{
    fit_dimensions, middle_frame_index, Thumbnail, ThumbnailJob, ThumbnailOutcome, Thumbnails,
};
use kddv_native::zip;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
use std::sync::{Arc, Condvar, Mutex};

fn key_for(uid: &str) -> SeriesKey {
    SeriesKey {
        study_instance_uid: "study.1".into(),
        series_instance_uid: uid.into(),
    }
}

fn key(series: usize) -> SeriesKey {
    SeriesKey {
        study_instance_uid: "study.test".into(),
        series_instance_uid: format!("series.{series}"),
    }
}

fn tiny_thumb(value: u8) -> Thumbnail {
    Thumbnail::from_gray(2, 2, vec![value; 4]).expect("tiny thumbnail")
}

fn make_series(study: &str, uid: &str, frames: usize) -> Series {
    Series {
        study_instance_uid: study.into(),
        series_instance_uid: uid.into(),
        series_number: Some(1),
        frames: (0..frames)
            .map(|index| {
                FrameRef::file(
                    format!("{study}-{uid}-{index}.dcm"),
                    format!("sop.{study}.{uid}.{index}"),
                    index as f64,
                )
            })
            .collect(),
        ..Series::default()
    }
}

fn two_series_catalog() -> Catalog {
    Catalog {
        series: vec![
            make_series("study.1", "series.1", 3),
            make_series("study.1", "series.2", 3),
        ],
        skipped: 0,
        sources_total: 1,
        sources_failed: 0,
    }
}

fn job_for(generation: u64, key: &SeriesKey) -> ThumbnailJob {
    ThumbnailJob {
        generation,
        key: key.clone(),
        frame_index: 0,
        source: FrameSource::File(PathBuf::from("thumb-test.dcm")),
    }
}

fn batch(ids: &[usize], generation: u64) -> Vec<ThumbnailJob> {
    ids.iter()
        .map(|&id| ThumbnailJob {
            generation,
            key: key(id),
            frame_index: 0,
            source: FrameSource::File(PathBuf::from(format!("thumb-{id}.dcm"))),
        })
        .collect()
}

fn series_id(key: &SeriesKey) -> usize {
    key.series_instance_uid
        .rsplit('.')
        .next()
        .and_then(|text| text.parse().ok())
        .unwrap_or(usize::MAX)
}

fn render_list(app: &mut KddvApp, ctx: &egui::Context, size: egui::Vec2) {
    for _ in 0..2 {
        let input = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input(), |ui| {
            let action = app.draw_series_list(ui.ctx());
            assert_eq!(action, SeriesListModalAction::None);
        });
        output.textures_delta.clear();
    }
}

fn wait_thumbnails(app: &mut KddvApp, ctx: &egui::Context) {
    for _ in 0..600 {
        app.poll_thumbnails(ctx);
        if app.thumbnails.inflight_len() == 0 {
            std::thread::sleep(ms(2));
            app.poll_thumbnails(ctx);
            if app.thumbnails.inflight_len() == 0 {
                return;
            }
        }
        std::thread::sleep(ms(2));
    }
    panic!("thumbnail work did not finish");
}

fn wait_service(thumbs: &mut Thumbnails, condition: impl Fn(&Thumbnails) -> bool) -> bool {
    for _ in 0..600 {
        thumbs.poll();
        if condition(thumbs) {
            return true;
        }
        std::thread::sleep(ms(2));
    }
    false
}

#[test]
fn visible_rows_requested_with_counters_and_reopen_uses_cache() {
    let ctx = egui::Context::default();
    let frames = vec![3usize; 40];
    let mut app = directory_app_with_series(&frames);
    let counts = Arc::new(Mutex::new(HashMap::<SeriesKey, usize>::new()));
    let job_counts = Arc::clone(&counts);
    let frames_seen = Arc::new(Mutex::new(Vec::<usize>::new()));
    let job_frames = Arc::clone(&frames_seen);
    let job: JobFn<ThumbnailJob, ThumbnailOutcome> = Arc::new(move |job, _cancel| {
        *job_counts
            .lock()
            .unwrap()
            .entry(job.key.clone())
            .or_insert(0) += 1;
        job_frames.lock().unwrap().push(job.frame_index);
        Some(ThumbnailOutcome {
            generation: job.generation,
            key: job.key.clone(),
            result: Ok(tiny_thumb(42)),
        })
    });
    app.thumbnails = Thumbnails::spawn_with(app.generation, || {}, 2, 16, job);
    app.open_series_list(ms(0));
    assert!(app.series_list_modal.is_some());
    render_list(&mut app, &ctx, egui::vec2(360.0, 280.0));
    wait_thumbnails(&mut app, &ctx);

    let total: usize = counts.lock().unwrap().values().sum();
    assert!(total > 0, "visible rows must request thumbnails");
    assert!(total < 40, "opening must not decode all series: {total}");
    assert_eq!(app.thumbnails.cache_len(), total);
    assert!(app.thumbnail_textures.len() <= app.thumbnails.cache_len());
    assert!(frames_seen
        .lock()
        .unwrap()
        .iter()
        .all(|&index| index == middle_frame_index(3).unwrap()));
    let focus_before = app
        .series_list_modal
        .as_ref()
        .and_then(SeriesListDialog::focused_key);
    assert_eq!(focus_before, Some(key_for("series.1")));

    // Closing keeps available thumbnails and cancels in-flight work.
    app.apply_series_list_action(SeriesListModalAction::Cancel, ms(1));
    assert!(app.series_list_modal.is_none());
    assert_eq!(app.thumbnails.inflight_len(), 0);
    let cache_before = app.thumbnails.cache_len();

    // Reopening uses the cache: cached visible rows are not decoded again.
    app.open_series_list(ms(2));
    render_list(&mut app, &ctx, egui::vec2(360.0, 280.0));
    wait_thumbnails(&mut app, &ctx);
    let total_after: usize = counts.lock().unwrap().values().sum();
    assert_eq!(
        total_after, total,
        "repeated open must reuse still available thumbnails"
    );
    assert_eq!(app.thumbnails.cache_len(), cache_before);
}

#[test]
fn fast_scrolling_prunes_offscreen_queue_and_bounds_workers() {
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let gate_job = Arc::clone(&gate);
    let (started_tx, started_rx) = std::sync::mpsc::channel::<SeriesKey>();
    let decoded = Arc::new(Mutex::new(Vec::<SeriesKey>::new()));
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let first_key = key(0);
    let job: JobFn<ThumbnailJob, ThumbnailOutcome> = {
        let decoded = Arc::clone(&decoded);
        let active = Arc::clone(&active);
        let peak = Arc::clone(&peak);
        Arc::new(move |request, _cancel| {
            let current = active.fetch_add(1, AtomicOrdering::SeqCst) + 1;
            peak.fetch_max(current, AtomicOrdering::SeqCst);
            decoded.lock().unwrap().push(request.key.clone());
            if request.key == first_key {
                let _ = started_tx.send(request.key.clone());
                let (lock, condvar) = &*gate_job;
                let mut released = lock.lock().unwrap();
                while !*released {
                    released = condvar.wait(released).unwrap();
                }
            }
            active.fetch_sub(1, AtomicOrdering::SeqCst);
            Some(ThumbnailOutcome {
                generation: request.generation,
                key: request.key.clone(),
                result: Ok(tiny_thumb(7)),
            })
        })
    };
    let mut thumbs = Thumbnails::spawn_with(1, || {}, 1, 4, job);
    thumbs.request_visible(&batch(&[0, 1, 2, 3, 4, 5, 6, 7], 1));
    started_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("first visible row started");
    // Fast scroll to a disjoint window before the blocked worker finishes.
    thumbs.request_visible(&batch(&[20, 21, 22, 23, 24, 25, 26, 27], 1));
    {
        let (lock, condvar) = &*gate;
        *lock.lock().unwrap() = true;
        condvar.notify_all();
    }
    assert!(
        wait_service(&mut thumbs, |thumbs| thumbs.inflight_len() == 0),
        "pruned queue must finish"
    );
    assert!(peak.load(AtomicOrdering::SeqCst) <= 1);
    let decoded_keys = decoded.lock().unwrap().clone();
    let decoded_ids: Vec<usize> = decoded_keys.iter().map(series_id).collect();
    assert_eq!(decoded_ids.len(), 5);
    assert!(decoded_ids
        .iter()
        .all(|id| [0, 20, 21, 22, 23].contains(id)));
    assert!(decoded_ids.iter().all(|id| !(1..=7).contains(id)));
    assert_eq!(thumbs.cache_len(), 5);
}

#[test]
fn failure_keeps_selection_usable_and_reopen_reuses_ready_rows() {
    let ctx = egui::Context::default();
    let frames = vec![3usize, 3];
    let mut app = directory_app_with_series(&frames);
    let counts = Arc::new(Mutex::new(HashMap::<SeriesKey, usize>::new()));
    let job_counts = Arc::clone(&counts);
    let failed_key = key_for("series.1");
    let failed_for_job = failed_key.clone();
    let job: JobFn<ThumbnailJob, ThumbnailOutcome> = Arc::new(move |job, _cancel| {
        *job_counts
            .lock()
            .unwrap()
            .entry(job.key.clone())
            .or_insert(0) += 1;
        let result = if job.key == failed_for_job {
            Err(LoadError::Corrupt)
        } else {
            Ok(tiny_thumb(33))
        };
        Some(ThumbnailOutcome {
            generation: job.generation,
            key: job.key.clone(),
            result,
        })
    });
    app.thumbnails = Thumbnails::spawn_with(app.generation, || {}, 2, 8, job);
    app.open_series_list(ms(0));
    render_list(&mut app, &ctx, egui::vec2(900.0, 720.0));
    wait_thumbnails(&mut app, &ctx);
    assert!(app.thumbnails.is_failed(&failed_key));
    assert!(app.thumbnails.cache_contains(&key_for("series.2")));
    assert_eq!(counts.lock().unwrap().get(&failed_key).copied(), Some(1));
    assert_eq!(
        counts.lock().unwrap().get(&key_for("series.2")).copied(),
        Some(1)
    );

    // Re-rendering the open list does not retry a failed row.
    render_list(&mut app, &ctx, egui::vec2(900.0, 720.0));
    wait_thumbnails(&mut app, &ctx);
    assert_eq!(counts.lock().unwrap().get(&failed_key).copied(), Some(1));

    // The failed row does not block keyboard selection.
    app.process_early_input(&[press(egui::Key::J, Some(egui::Key::J))], ms(1), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(2),
        &ctx,
    );
    assert!(app.series_list_modal.is_none());
    assert_eq!(requested_position(&app).series, 1);

    // Reopen: the ready row is reused and the failed row is retried once.
    app.open_series_list(ms(3));
    render_list(&mut app, &ctx, egui::vec2(900.0, 720.0));
    wait_thumbnails(&mut app, &ctx);
    assert_eq!(counts.lock().unwrap().get(&failed_key).copied(), Some(2));
    assert_eq!(
        counts.lock().unwrap().get(&key_for("series.2")).copied(),
        Some(1)
    );
    assert!(app.thumbnails.is_failed(&failed_key));
}

#[test]
fn publication_requires_generation_and_inflight_series_key() {
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let gate_job = Arc::clone(&gate);
    let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
    let job: JobFn<ThumbnailJob, ThumbnailOutcome> = Arc::new(move |request, _cancel| {
        let _ = started_tx.send(());
        let (lock, condvar) = &*gate_job;
        let mut released = lock.lock().unwrap();
        while !*released {
            released = condvar.wait(released).unwrap();
        }
        Some(ThumbnailOutcome {
            generation: request.generation,
            key: request.key.clone(),
            result: Ok(tiny_thumb(9)),
        })
    });
    let mut thumbs = Thumbnails::spawn_with(2, || {}, 1, 4, job);
    let target = key(0);
    let other = key(1);
    thumbs.request_visible(&[job_for(2, &target)]);
    started_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("job started");

    // Previous generation with the same series key is not published.
    thumbs.publish(ThumbnailOutcome {
        generation: 1,
        key: target.clone(),
        result: Ok(tiny_thumb(1)),
    });
    assert!(!thumbs.cache_contains(&target));
    // Same generation but another series key is not published either.
    thumbs.publish(ThumbnailOutcome {
        generation: 2,
        key: other.clone(),
        result: Ok(tiny_thumb(2)),
    });
    assert!(!thumbs.cache_contains(&other));
    assert_eq!(thumbs.inflight_len(), 1);

    {
        let (lock, condvar) = &*gate;
        *lock.lock().unwrap() = true;
        condvar.notify_all();
    }
    assert!(wait_service(&mut thumbs, |thumbs| {
        thumbs.cache_contains(&target)
    }));
    assert_eq!(thumbs.peek(&target).unwrap().pixels()[0], 9);
    assert!(!thumbs.cache_contains(&other));
}

#[test]
fn f5_cancels_old_generation_and_same_row_number_gets_new_thumbnail() {
    let ctx = egui::Context::default();
    let frames = vec![3usize, 3];
    let mut app = directory_app_with_series(&frames);
    let target_key = key_for("series.1");
    let target_for_job = target_key.clone();
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let gate_job = Arc::clone(&gate);
    let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
    let job: JobFn<ThumbnailJob, ThumbnailOutcome> = Arc::new(move |request, _cancel| {
        if request.generation == 0 && request.key == target_for_job {
            let _ = started_tx.send(());
            let (lock, condvar) = &*gate_job;
            let mut released = lock.lock().unwrap();
            while !*released {
                released = condvar.wait(released).unwrap();
            }
            // Ignore cancellation on purpose: the pool/gate must still drop
            // this late old-generation response.
            return Some(ThumbnailOutcome {
                generation: 0,
                key: request.key.clone(),
                result: Ok(tiny_thumb(1)),
            });
        }
        let value = if request.generation == 0 { 110 } else { 222 };
        Some(ThumbnailOutcome {
            generation: request.generation,
            key: request.key.clone(),
            result: Ok(tiny_thumb(value)),
        })
    });
    app.thumbnails = Thumbnails::spawn_with(app.generation, || {}, 2, 4, job);
    app.open_series_list(ms(0));
    render_list(&mut app, &ctx, egui::vec2(360.0, 300.0));
    started_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("old row started");

    // F5: generation changes, cache/textures are dropped and old work is
    // cancelled. The new catalog keeps the same keys at the same row numbers.
    app.return_to_picker(&ctx);
    assert_eq!(app.generation, 1);
    assert_eq!(app.thumbnails.generation(), 1);
    assert_eq!(app.thumbnails.inflight_len(), 0);
    assert_eq!(app.thumbnails.cache_len(), 0);
    assert!(app.thumbnail_textures.is_empty());

    let wake_ctx = ctx.clone();
    app.decode_worker = DecodeWorker::spawn(move || wake_ctx.request_repaint());
    app.apply_loaded_target(&ctx, LoadedTarget::Directory(Ok(two_series_catalog())));
    app.open_series_list(ms(1));
    render_list(&mut app, &ctx, egui::vec2(360.0, 300.0));
    wait_thumbnails(&mut app, &ctx);
    let fresh = app
        .thumbnails
        .peek(&target_key)
        .expect("new generation thumbnail");
    assert_eq!(fresh.pixels()[0], 222);

    // Release the old blocked request; its late response must not overwrite.
    {
        let (lock, condvar) = &*gate;
        *lock.lock().unwrap() = true;
        condvar.notify_all();
    }
    std::thread::sleep(ms(30));
    app.poll_thumbnails(&ctx);
    let after = app
        .thumbnails
        .peek(&target_key)
        .expect("fresh thumbnail remains");
    assert_eq!(after.pixels()[0], 222);
    assert_eq!(app.thumbnails.generation(), 1);
}

fn elem_short(group: u16, element: u16, vr: &[u8; 2], value: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&group.to_le_bytes());
    out.extend_from_slice(&element.to_le_bytes());
    out.extend_from_slice(vr);
    out.extend_from_slice(&(value.len() as u16).to_le_bytes());
    out.extend_from_slice(value);
    out
}

fn elem_long(group: u16, element: u16, vr: &[u8; 2], value: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&group.to_le_bytes());
    out.extend_from_slice(&element.to_le_bytes());
    out.extend_from_slice(vr);
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&(value.len() as u32).to_le_bytes());
    out.extend_from_slice(value);
    out
}

fn text_bytes(text: &str, pad: u8) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    if bytes.len() % 2 != 0 {
        bytes.push(pad);
    }
    bytes
}

fn text_elem(group: u16, element: u16, vr: &[u8; 2], text: &str, pad: u8) -> Vec<u8> {
    elem_short(group, element, vr, &text_bytes(text, pad))
}

fn us_elem(group: u16, element: u16, value: u16) -> Vec<u8> {
    elem_short(group, element, b"US", &value.to_le_bytes())
}

fn synthetic_dicom(z: f64, columns: u16, rows: u16, pixel_value: u16) -> Vec<u8> {
    const CT_IMAGE_STORAGE: &str = "1.2.840.10008.5.1.4.1.1.2";
    const EXPLICIT_LE: &str = "1.2.840.10008.1.2.1";
    let sop = format!("1.2.826.0.1.3680043.10.543.9.1.{}", z as i64 + 1);
    let mut meta_body = Vec::new();
    meta_body.extend(text_elem(0x0002, 0x0002, b"UI", CT_IMAGE_STORAGE, 0));
    meta_body.extend(text_elem(0x0002, 0x0003, b"UI", &sop, 0));
    meta_body.extend(text_elem(0x0002, 0x0010, b"UI", EXPLICIT_LE, 0));
    let mut meta = elem_short(
        0x0002,
        0x0000,
        b"UL",
        &(meta_body.len() as u32).to_le_bytes(),
    );
    meta.extend(meta_body);

    let mut dataset = Vec::new();
    dataset.extend(text_elem(0x0008, 0x0016, b"UI", CT_IMAGE_STORAGE, 0));
    dataset.extend(text_elem(0x0008, 0x0018, b"UI", &sop, 0));
    dataset.extend(text_elem(0x0008, 0x0020, b"DA", "20240115", b' '));
    dataset.extend(text_elem(0x0008, 0x0060, b"CS", "CT", b' '));
    dataset.extend(text_elem(
        0x0020,
        0x000D,
        b"UI",
        "1.2.826.0.1.3680043.10.543.9",
        0,
    ));
    dataset.extend(text_elem(
        0x0020,
        0x000E,
        b"UI",
        "1.2.826.0.1.3680043.10.543.9.1",
        0,
    ));
    dataset.extend(text_elem(
        0x0020,
        0x0032,
        b"DS",
        &format!("0\\0\\{z}"),
        b' ',
    ));
    dataset.extend(text_elem(0x0020, 0x0037, b"DS", "1\\0\\0\\0\\1\\0", b' '));
    dataset.extend(us_elem(0x0028, 0x0002, 1));
    dataset.extend(text_elem(0x0028, 0x0004, b"CS", "MONOCHROME2", b' '));
    dataset.extend(us_elem(0x0028, 0x0010, rows));
    dataset.extend(us_elem(0x0028, 0x0011, columns));
    dataset.extend(text_elem(0x0028, 0x0030, b"DS", "1\\1", b' '));
    dataset.extend(us_elem(0x0028, 0x0100, 16));
    dataset.extend(us_elem(0x0028, 0x0101, 16));
    dataset.extend(us_elem(0x0028, 0x0102, 15));
    dataset.extend(us_elem(0x0028, 0x0103, 0));
    dataset.extend(text_elem(0x0028, 0x1052, b"DS", "-1024", b' '));
    dataset.extend(text_elem(0x0028, 0x1053, b"DS", "1", b' '));
    let count = usize::from(rows) * usize::from(columns);
    let mut pixel_bytes = Vec::with_capacity(count * 2);
    for _ in 0..count {
        pixel_bytes.extend_from_slice(&pixel_value.to_le_bytes());
    }
    dataset.extend(elem_long(0x7FE0, 0x0010, b"OW", &pixel_bytes));

    let mut file = vec![0u8; 128];
    file.extend_from_slice(b"DICM");
    file.extend_from_slice(&meta);
    file.extend_from_slice(&dataset);
    file
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let name_bytes = name.as_bytes();
        let offset = out.len() as u32;
        let crc = crc32(data);
        let size = data.len() as u32;
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }
    let central_offset = out.len() as u32;
    let central_size = central.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&central_size.to_le_bytes());
    out.extend_from_slice(&central_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn job_from_catalog(catalog: &Catalog, generation: u64) -> ThumbnailJob {
    let series = &catalog.series[0];
    let frame_index = middle_frame_index(series.frames.len()).expect("middle frame");
    ThumbnailJob {
        generation,
        key: SeriesKey::new(series),
        frame_index,
        source: series.frames[frame_index].source.clone(),
    }
}

#[test]
fn folder_and_zip_sources_decode_the_same_middle_thumbnail() {
    let dir = TestDir::new("thumb-sources");
    let folder = dir.path().join("folder");
    std::fs::create_dir_all(&folder).expect("create folder");
    let frames = [
        synthetic_dicom(0.0, 128, 64, 1024),
        synthetic_dicom(1.0, 128, 64, 1174),
        synthetic_dicom(2.0, 128, 64, 1324),
    ];
    for (index, bytes) in frames.iter().enumerate() {
        std::fs::write(folder.join(format!("frame-{index}.dcm")), bytes).expect("write frame");
    }
    let folder_catalog = series::index_directory(&folder).expect("index folder");
    assert_eq!(folder_catalog.series.len(), 1);
    assert_eq!(folder_catalog.series[0].frames.len(), 3);
    let folder_job = job_from_catalog(&folder_catalog, 7);
    assert_eq!(folder_job.frame_index, 1);
    assert!(matches!(folder_job.source, FrameSource::File(_)));
    let folder_outcome =
        kddv_native::thumbnail::decode_thumbnail_job(&folder_job, &CancelFlag::new())
            .expect("folder outcome");
    let folder_thumb = folder_outcome.result.expect("folder thumbnail");

    let archive_path = dir.path().join("study.zip");
    let entries = [
        ("frame-0.dcm", frames[0].as_slice()),
        ("frame-1.dcm", frames[1].as_slice()),
        ("frame-2.dcm", frames[2].as_slice()),
    ];
    std::fs::write(&archive_path, stored_zip(&entries)).expect("write zip");
    let zip_catalog = zip::index_archive(&archive_path).expect("index zip");
    assert_eq!(zip_catalog.series.len(), 1);
    assert_eq!(zip_catalog.series[0].frames.len(), 3);
    let zip_job = job_from_catalog(&zip_catalog, 7);
    assert!(matches!(zip_job.source, FrameSource::Zip(_)));
    let zip_outcome = kddv_native::thumbnail::decode_thumbnail_job(&zip_job, &CancelFlag::new())
        .expect("zip outcome");
    let zip_thumb = zip_outcome.result.expect("zip thumbnail");

    assert_eq!(fit_dimensions(128, 64), Some((64, 32)));
    assert_eq!((folder_thumb.width(), folder_thumb.height()), (64, 32));
    assert_eq!(folder_thumb, zip_thumb);
    assert_ne!(folder_thumb.pixels()[0], 0);
}
