//! MPR projection, navigation, cancellation and measurement tests for the
//! binary UI; pure geometry/loading has its own library tests.

use super::common::*;
use crate::*;
use kddv_native::cancel::CancelFlag;
use kddv_native::memory::{MemorySnapshot, MemorySource};
use kddv_native::mpr::{MprVolume, PlaneKind, VolumeGeometry};
use kddv_native::mpr_load::{FrameReader, MprLoader};
use kddv_native::mpr_view::MprProjection;
use kddv_native::series::{Catalog, FrameRef, Series};
use kddv_native::source::FrameSource;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone)]
struct Synthetic {
    dimensions: [usize; 3],
    spacing: [f64; 3],
    orientation: [f64; 6],
}

impl Synthetic {
    fn standard(dimensions: [usize; 3], spacing: [f64; 3]) -> Self {
        Self {
            dimensions,
            spacing,
            orientation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        }
    }

    fn hu(&self, index: [usize; 3]) -> f64 {
        1000.0 + 100.0 * index[2] as f64 + 10.0 * index[1] as f64 + index[0] as f64 + 0.5
    }

    fn columns(&self) -> usize {
        self.dimensions[0]
    }

    fn rows(&self) -> usize {
        self.dimensions[1]
    }

    fn slices(&self) -> usize {
        self.dimensions[2]
    }

    fn frames(&self, reverse_instance: bool) -> Vec<FrameRef> {
        let normal = kddv_native::series::normal_from_orientation(self.orientation)
            .expect("valid orientation");
        (0..self.slices())
            .map(|z| {
                let position = [
                    normal[0] * z as f64 * self.spacing[2],
                    normal[1] * z as f64 * self.spacing[2],
                    normal[2] * z as f64 * self.spacing[2],
                ];
                let instance = if reverse_instance {
                    (self.slices() - z) as i64
                } else {
                    z as i64 + 1
                };
                self.frame_with_position(z, instance, position)
            })
            .collect()
    }

    fn frame_with_position(&self, z: usize, instance: i64, position: [f64; 3]) -> FrameRef {
        FrameRef {
            path: PathBuf::from(format!("f{z}.dcm")),
            source: FrameSource::File(PathBuf::from(format!("f{z}.dcm"))),
            sop_instance_uid: format!("sop.{z}"),
            instance_number: Some(instance),
            projection_mm: z as f64 * self.spacing[2],
            position,
            orientation: self.orientation,
            pixel_spacing: [self.spacing[1], self.spacing[0]],
            rows: self.rows(),
            columns: self.columns(),
        }
    }

    fn series(&self, reverse_instance: bool) -> Series {
        Series {
            study_instance_uid: "study".into(),
            series_instance_uid: "series".into(),
            series_number: Some(1),
            frames: self.frames(reverse_instance),
        }
    }

    fn slice_hu(&self, z: usize) -> Vec<f64> {
        let mut hu = Vec::with_capacity(self.columns() * self.rows());
        for y in 0..self.rows() {
            for x in 0..self.columns() {
                hu.push(self.hu([x, y, z]));
            }
        }
        hu
    }

    fn image(&self, z: usize, instance: i64) -> frame::Image {
        self.image_with_instance(z, Some(instance))
    }

    fn image_with_instance(&self, z: usize, instance: Option<i64>) -> frame::Image {
        frame::Image::new(
            self.columns(),
            self.rows(),
            [self.spacing[1], self.spacing[0]],
            self.slice_hu(z),
        )
        .expect("valid image")
        .with_instance_number(instance)
    }

    fn reader(&self) -> FrameReader {
        let synthetic = self.clone();
        Arc::new(move |frame: &FrameRef, _cancel: &CancelFlag| {
            let z = frame
                .path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .and_then(|stem| stem.strip_prefix('f'))
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(0);
            Ok(synthetic.image_with_instance(z, frame.instance_number))
        })
    }

    #[allow(dead_code)]
    fn volume(&self, series: &Series) -> MprVolume {
        let geometry = VolumeGeometry::from_series(series).expect("geometry");
        let mut hu = Vec::with_capacity(self.columns() * self.rows() * self.slices());
        for z in 0..self.slices() {
            hu.extend(self.slice_hu(z));
        }
        MprVolume::new(geometry, hu).expect("volume")
    }
}

fn app_with_mpr_loader(
    ctx: &egui::Context,
    synthetic: &Synthetic,
    reverse_instance: bool,
    shown_slice: usize,
    loader: MprLoader,
) -> KddvApp {
    app_with_mpr_series(
        ctx,
        synthetic,
        vec![synthetic.series(reverse_instance)],
        shown_slice,
        loader,
    )
}

fn synthetic_series_image(catalog: &Catalog, synthetic: &Synthetic, slice: usize) -> frame::Image {
    let instance = catalog.series[0].frames[slice].instance_number;
    synthetic.image_with_instance(slice, instance)
}

fn app_with_mpr_series(
    ctx: &egui::Context,
    synthetic: &Synthetic,
    series_list: Vec<Series>,
    shown_slice: usize,
    loader: MprLoader,
) -> KddvApp {
    let mut app = directory_app_with_series(&[0]);
    app.mpr_loader = Some(loader);
    let catalog = Catalog {
        series: series_list,
        skipped: 0,
    };
    let img0 = synthetic_series_image(&catalog, synthetic, 0);
    let shown_image = synthetic_series_image(&catalog, synthetic, shown_slice);
    let mut session = kddv_native::session::Session::new(catalog);
    let req = session.sync().expect("initial request");
    assert!(matches!(
        session.handle_response(
            DecodeResponse {
                generation: 0,
                id: req.id,
                result: Ok(img0),
            },
            8192,
        ),
        ResponseOutcome::Shown { .. }
    ));
    if shown_slice != 0 {
        assert!(session.navigate_slice(shown_slice as i32));
        let req = session.sync().expect("next request");
        assert!(matches!(
            session.handle_response(
                DecodeResponse {
                    generation: 0,
                    id: req.id,
                    result: Ok(shown_image.clone()),
                },
                8192,
            ),
            ResponseOutcome::Shown { .. }
        ));
    }
    let frame = FrameState::from_image_with_window(
        shown_image,
        WindowSlot::default(),
        default_window_values(WindowSlot::default()),
    );
    let width = frame.image().display_width();
    let height = frame.image().display_height();
    let texture = ctx.load_texture(
        "mpr-test-shown",
        gray_image(&frame),
        egui::TextureOptions::LINEAR,
    );
    app.state = ViewState::Directory(DirectoryView {
        session,
        shown: Some(LoadedView { frame, texture }),
        skipped: 0,
    });
    app.view_geometry = Some(ViewGeometry {
        area: egui::Rect::from_min_size(egui::pos2(10.0, 40.0), egui::vec2(800.0, 600.0)),
        image_width: width,
        image_height: height,
    });
    app.camera.reset_fit(width, height);
    app.camera_key = Some(CameraKey::Series {
        generation: 0,
        series: 0,
    });
    app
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

fn press_tab(app: &mut KddvApp, ctx: &egui::Context, at: u64) {
    app.process_early_input(&[press(egui::Key::Tab, Some(egui::Key::Tab))], ms(at), ctx);
}

fn enter_mpr(app: &mut KddvApp, ctx: &egui::Context) {
    press_tab(app, ctx, 0);
    assert!(wait_for_mpr(app, ctx), "MPR should become ready");
}

#[test]
fn n10a_tab_enters_sagittal_from_visible_center_and_cycles_with_cameras() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([8, 6, 5], [0.6, 0.8, 1.25]);
    let reads = Arc::new(AtomicUsize::new(0));
    let reader_reads = Arc::clone(&reads);
    let base_reader = synthetic.reader();
    let reader: FrameReader = Arc::new(move |frame, cancel| {
        reader_reads.fetch_add(1, Ordering::SeqCst);
        base_reader(frame, cancel)
    });
    let loader = MprLoader::spawn_with_reader("kddv-test-n10a-center", || {}, reader).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 2, loader);
    // Shift the camera and place the pointer elsewhere: the entry point must
    // come from the visible image centre on the shown slice, not the cursor.
    assert!(app.zoom_camera(1, 4));
    assert!(app.pan_camera(1, -1, 2));
    app.last_pointer_pos = Some([777.0, 555.0]);
    let geometry = app.view_geometry.unwrap();
    let center = app
        .visible_image_center_pixel([0.8, 0.6], geometry)
        .expect("visible center");
    let expected_voxel = [
        center[0].round().clamp(0.0, 7.0) as usize,
        center[1].round().clamp(0.0, 5.0) as usize,
        2usize,
    ];
    press_tab(&mut app, &ctx, 0);
    assert!(app.mpr_pending.is_some());
    assert!(matches!(app.state, ViewState::Directory(_)));
    assert!(app.mpr.is_none());
    assert!(wait_for_mpr(&mut app, &ctx));
    assert_eq!(reads.load(Ordering::SeqCst), 5);
    let mpr = app.mpr.as_ref().expect("mpr active");
    assert_eq!(mpr.view.active_projection(), MprProjection::Sagittal);
    assert_eq!(mpr.view.nearest_voxel(), expected_voxel);
    let point = mpr.view.point_patient();
    assert_eq!(
        mpr.view.plane_index(MprProjection::Sagittal),
        expected_voxel[0]
    );
    assert_eq!(
        mpr.view.plane_index(MprProjection::Coronal),
        expected_voxel[1]
    );
    assert_eq!(
        mpr.view.plane_index(MprProjection::Axial),
        expected_voxel[2]
    );
    // Sagittal plane: columns along patient +Y (0.8 mm), rows down patient -Z
    // (1.25 mm), physical aspect preserved and source frame/Im unchanged.
    let pane = mpr.active_pane().expect("active pane");
    assert_eq!(pane.geometry.columns, 6);
    assert_eq!(pane.geometry.rows, 5);
    assert_eq!(pane.geometry.column_spacing_mm, 0.8);
    assert_eq!(pane.geometry.row_spacing_mm, 1.25);
    assert!(pane.geometry.orientation[1] > 0.99);
    assert!(pane.geometry.orientation[5] < -0.99);
    let image = pane.frame.image();
    assert_eq!(image.pixel_spacing(), [1.25, 0.8]);
    assert_eq!(image.columns(), 6);
    assert_eq!(image.rows(), 5);
    assert!((image.display_width() - 4.8).abs() < 1e-9);
    assert!((image.display_height() - 6.25).abs() < 1e-9);
    // HU comes from the shown plane voxels, not a rescaled/window copy.
    assert_eq!(
        *image.hu().first().unwrap(),
        synthetic.hu([expected_voxel[0], 0, 4])
    );
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some(
            format!(
                "Сагиттал {}/8 · Исх. срез 3/5 · Im 3",
                expected_voxel[0] + 1
            )
            .as_str()
        )
    );
    let expected_geometry = mpr
        .view
        .oblique_plane(MprProjection::Sagittal)
        .expect("sagittal plane")
        .identity();
    assert_eq!(
        app.current_frame_key(),
        Some(FrameKey::Mpr {
            generation: 0,
            series: 0,
            geometry: expected_geometry,
        })
    );
    let meta = app.current_image_meta().unwrap();
    assert_eq!(meta.1, [1.25, 0.8]);
    assert_eq!((meta.2, meta.3), (6, 5));
    if let ViewState::Directory(directory) = &app.state {
        assert_eq!(
            directory.session.requested_position().slice,
            expected_voxel[2]
        );
        assert_eq!(
            directory.session.shown().unwrap().position.slice,
            expected_voxel[2]
        );
    }
    assert_eq!(app.mpr_notice, None);

    // Separate per-projection cameras and no extra reads on Tab cycles.
    assert!(app.zoom_camera(1, 3));
    let sagittal_camera = app.camera;
    press_tab(&mut app, &ctx, 1);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Coronal
    );
    assert_ne!(app.camera, sagittal_camera);
    assert!(app.zoom_camera(-1, 2));
    let coronal_camera = app.camera;
    press_tab(&mut app, &ctx, 2);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    let axial_camera = app.camera;
    press_tab(&mut app, &ctx, 3);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    assert_eq!(app.camera, sagittal_camera);
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
    press_tab(&mut app, &ctx, 4);
    assert_eq!(app.camera, coronal_camera);
    press_tab(&mut app, &ctx, 5);
    assert_eq!(app.camera, axial_camera);
    assert_eq!(reads.load(Ordering::SeqCst), 5);
    assert!(app.mpr_pending.is_none());
}

#[test]
fn n10a_axial_navigation_updates_source_im_session_and_returns_same_frame() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([5, 4, 4], [0.6, 0.8, 1.25]);
    let reads = Arc::new(AtomicUsize::new(0));
    let rr = Arc::clone(&reads);
    let base = synthetic.reader();
    let reader: FrameReader = Arc::new(move |frame, cancel| {
        rr.fetch_add(1, Ordering::SeqCst);
        base(frame, cancel)
    });
    let loader = MprLoader::spawn_with_reader("kddv-test-n10a-scroll", || {}, reader).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, true, 0, loader);
    // Reverse instance numbers: source frame 0 is Im 4, last is Im 1.
    enter_mpr(&mut app, &ctx);
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Сагиттал 3/5 · Исх. срез 1/4 · Im 4")
    );
    let initial = app.mpr.as_ref().unwrap().view.nearest_voxel();
    // Tab from sagittal -> coronal -> axial.
    press_tab(&mut app, &ctx, 1);
    press_tab(&mut app, &ctx, 2);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Аксиал 1/4 · Исх. срез 1/4 · Im 4")
    );
    // K / arrow / wheel / pointer drag advance along the plane normal, keeping
    // x/y voxel coordinates and updating Session + Im together.
    app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(3), &ctx);
    app.process_early_input(&[release_key(egui::Key::K)], ms(4), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.nearest_voxel(),
        [initial[0], initial[1], 1]
    );
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Аксиал 2/4 · Исх. срез 2/4 · Im 3")
    );
    if let ViewState::Directory(directory) = &app.state {
        assert_eq!(directory.session.requested_position().slice, 1);
        assert_eq!(directory.session.shown().unwrap().position.slice, 1);
    }
    // Return to sagittal then axial without moving the point: same frame.
    press_tab(&mut app, &ctx, 5);
    press_tab(&mut app, &ctx, 6);
    press_tab(&mut app, &ctx, 7);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    assert_eq!(app.mpr.as_ref().unwrap().view.active_plane_index(), 1);
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Аксиал 2/4 · Исх. срез 2/4 · Im 3")
    );
    // Next step starts from this frame, not the old slice 0.
    app.process_early_input(
        &[press(egui::Key::ArrowDown, Some(egui::Key::ArrowDown))],
        ms(8),
        &ctx,
    );
    assert_eq!(
        app.mpr.as_ref().unwrap().view.nearest_voxel(),
        [initial[0], initial[1], 2]
    );
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Аксиал 3/4 · Исх. срез 3/4 · Im 2")
    );
    // Wheel moves to the last slice, and the boundary stops.
    app.process_early_input(&[wheel(-1.0, egui::Modifiers::NONE)], ms(9), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.nearest_voxel(),
        [initial[0], initial[1], 3]
    );
    app.process_early_input(&[wheel(-1.0, egui::Modifiers::NONE)], ms(10), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.nearest_voxel(),
        [initial[0], initial[1], 3]
    );
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Аксиал 4/4 · Исх. срез 4/4 · Im 1")
    );
    // Pointer drag and gg/Shift+G navigate the active plane as well.
    let geometry = app.view_geometry.unwrap();
    let start = geometry.area.min + egui::vec2(300.0, 300.0);
    let threshold = slice_drag_threshold(geometry.area.height() as f64, 4) as f32;
    let end = start + egui::vec2(0.0, threshold + 2.0);
    app.process_pointer_events(
        &[
            pointer_button(start, egui::PointerButton::Primary, true),
            pointer_moved(start),
            pointer_moved(
                end - egui::vec2(0.0, threshold + 2.0) + egui::vec2(0.0, threshold + 2.0),
            ),
        ],
        ms(11),
    );
    // Drag upward from the last slice cannot move, then jump to first with gg.
    app.process_pointer_events(
        &[pointer_button(end, egui::PointerButton::Primary, false)],
        ms(12),
    );
    app.process_early_input(&[press(egui::Key::G, Some(egui::Key::G))], ms(20), &ctx);
    app.process_early_input(&[press(egui::Key::G, Some(egui::Key::G))], ms(30), &ctx);
    let first = app.mpr.as_ref().unwrap().view.nearest_voxel();
    assert_eq!(first, [initial[0], initial[1], 0]);
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Аксиал 1/4 · Исх. срез 1/4 · Im 4")
    );
    let shift_g = key_event(
        egui::Key::G,
        Some(egui::Key::G),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_g], ms(40), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.nearest_voxel(),
        [initial[0], initial[1], 3]
    );
    assert_eq!(reads.load(Ordering::SeqCst), 4);
}

#[test]
fn n10a_unavailable_cancel_repeated_tab_and_retry_after_error() {
    let ctx = egui::Context::default();
    // Synthetic and single-file/frames are not volumes; 2D stays visible.
    let mut app = directory_app_with_series(&[1]);
    app.state = ViewState::Synthetic(LoadedView {
        frame: FrameState::new(),
        texture: ctx.load_texture(
            "mpr-unavailable",
            gray_image(&FrameState::new()),
            egui::TextureOptions::LINEAR,
        ),
    });
    app.camera.reset_fit(
        FrameState::new().image().display_width(),
        FrameState::new().image().display_height(),
    );
    press_tab(&mut app, &ctx, 0);
    assert!(app.mpr.is_none());
    assert!(app.mpr_pending.is_none());
    assert!(matches!(app.state, ViewState::Synthetic(_)));
    assert!(app
        .mpr_notice
        .as_deref()
        .is_some_and(|text| text.contains("MPR недоступна")));

    // One-slice directory: loader reports geometry refusal without replacing
    // the shown 2D frame.
    let single = Synthetic::standard([4, 4, 1], [1.0, 1.0, 1.0]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n10a-single", || {}, single.reader()).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &single, false, 0, loader);
    press_tab(&mut app, &ctx, 1);
    assert!(!wait_for_mpr(&mut app, &ctx));
    assert!(app.mpr.is_none());
    assert!(matches!(app.state, ViewState::Directory(_)));
    assert!(app
        .mpr_notice
        .as_deref()
        .is_some_and(|text| text.contains("MPR недоступна")));

    // Repeated Tab while preparation is blocked does not submit another load;
    // Esc cancels it and keeps 2D.
    struct Gate {
        started: (std::sync::Mutex<bool>, std::sync::Condvar),
        release: (std::sync::Mutex<bool>, std::sync::Condvar),
    }
    let gate = Arc::new(Gate {
        started: (std::sync::Mutex::new(false), std::sync::Condvar::new()),
        release: (std::sync::Mutex::new(false), std::sync::Condvar::new()),
    });
    let gate_reader = Arc::clone(&gate);
    let synthetic = Synthetic::standard([4, 4, 3], [1.0, 1.0, 1.0]);
    let base = synthetic.reader();
    let failed_first = Arc::new(AtomicUsize::new(0));
    let failed = Arc::clone(&failed_first);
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
        if failed.fetch_add(1, Ordering::SeqCst) == 0 {
            return Err(LoadError::Corrupt);
        }
        base(frame, cancel)
    });
    let loader = MprLoader::spawn_with_reader("kddv-test-n10a-cancel", || {}, reader).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 1, loader);
    press_tab(&mut app, &ctx, 10);
    let pending_id = app.mpr_pending.unwrap().request_id;
    for _ in 0..200 {
        if *gate.started.0.lock().unwrap() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    press_tab(&mut app, &ctx, 11);
    press_tab(&mut app, &ctx, 12);
    assert_eq!(app.mpr_pending.unwrap().request_id, pending_id);
    // Esc cancels preparation, no result is published after releasing A.
    let esc = [press(egui::Key::Escape, Some(egui::Key::Escape))];
    let early = app.process_early_input(&esc, ms(13), &ctx);
    assert!(early.blocking);
    assert!(!early.close_window);
    assert!(app.mpr_pending.is_none());
    *gate.release.0.lock().unwrap() = true;
    gate.release.1.notify_all();
    std::thread::sleep(Duration::from_millis(30));
    app.poll_mpr(&ctx, ms(200));
    assert!(app.mpr.is_none());
    assert!(matches!(app.state, ViewState::Directory(_)));

    // Retry after a preparation error works without restarting: first attempt
    // publishes an error notice, second builds the volume.
    press_tab(&mut app, &ctx, 14);
    assert!(!wait_for_mpr(&mut app, &ctx));
    assert!(app.mpr.is_none());
    assert!(app
        .mpr_notice
        .as_deref()
        .is_some_and(|text| text.contains("MPR недоступна")));
    press_tab(&mut app, &ctx, 15);
    assert!(wait_for_mpr(&mut app, &ctx));
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
}

#[test]
fn n10a_measurements_are_per_projection_frame_and_transitions_cancel_draft() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([5, 5, 4], [0.6, 0.8, 1.25]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n10a-measure", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 1, loader);
    enter_mpr(&mut app, &ctx);
    // Sagittal shown: physical steps are row=1.25 mm, column=0.8 mm.
    let meta = app.current_image_meta().unwrap();
    assert_eq!(meta.1, [1.25, 0.8]);
    let sagittal_geometry = app
        .mpr
        .as_ref()
        .unwrap()
        .view
        .oblique_plane(MprProjection::Sagittal)
        .expect("sagittal plane")
        .identity();
    let sagittal_key = app.current_frame_key().unwrap();
    assert_eq!(
        sagittal_key,
        FrameKey::Mpr {
            generation: 0,
            series: 0,
            geometry: sagittal_geometry,
        }
    );
    // Start an ellipse and check HU/statistics come from this plane.
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(1), &ctx);
    let ellipse = active_ellipse(&app);
    let image = app.current_image_ref().unwrap().clone();
    let expected_stats = measure::ellipse_stats(&image, &ellipse);
    let overlay = app.prepare_tool_overlay();
    assert_eq!(
        overlay.draft.as_ref().unwrap().ellipse_stats,
        Some(expected_stats)
    );
    // Transition cancels the draft/input capture but keeps fixed data.
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(2),
        &ctx,
    );
    assert_eq!(app.measurements.get(sagittal_key).len(), 1);
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(3), &ctx);
    assert!(app.active_tool.is_some());
    press_tab(&mut app, &ctx, 4);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Coronal
    );
    assert!(app.active_tool.is_none());
    assert!(app.pointer_gesture.is_none());
    assert_eq!(app.measurements.get(sagittal_key).len(), 1);
    let coronal_key = app.current_frame_key().unwrap();
    assert_ne!(coronal_key, sagittal_key);
    assert!(matches!(
        coronal_key,
        FrameKey::Mpr { geometry, .. } if geometry.kind() == PlaneKind::Coronal
    ));
    assert!(app.measurements.get(coronal_key).is_empty());
    assert!(app.prepare_tool_overlay().fixed.is_empty());
    // Axial and back to sagittal: the fixed measurement is visible on its
    // own plane/frame again.
    press_tab(&mut app, &ctx, 5);
    press_tab(&mut app, &ctx, 6);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    assert_eq!(app.current_frame_key(), Some(sagittal_key));
    let overlay = app.prepare_tool_overlay();
    assert_eq!(overlay.fixed.len(), 1);
    assert_eq!(app.measurements.get(sagittal_key).len(), 1);
    assert!(app.measurements.get(coronal_key).is_empty());
    // Another projection has a distinct quantized plane geometry key.
    let coronal_geometry = app
        .mpr
        .as_ref()
        .unwrap()
        .view
        .oblique_plane(MprProjection::Coronal)
        .expect("coronal plane")
        .identity();
    let key_coronal = FrameKey::Mpr {
        generation: 0,
        series: 0,
        geometry: coronal_geometry,
    };
    assert_eq!(coronal_key, key_coronal);
    assert_ne!(sagittal_key, key_coronal);
}
fn render_triptych(
    ctx: &egui::Context,
    app: &mut KddvApp,
    screen: egui::Vec2,
) -> ([Option<ViewGeometry>; 3], Option<ViewGeometry>, bool) {
    let overlays = app.prepare_mpr_triptych_overlays();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
        ..Default::default()
    };
    let mut result = None;
    let mut output = ctx.run_ui(input, |ui| {
        let mpr = app.mpr.as_ref().expect("mpr");
        result = Some(draw_mpr_triptych(ui, mpr, &overlays, false));
    });
    output.textures_delta.clear();
    let (showed, geometries, active_geometry) = result.expect("drawn");
    app.set_mpr_panel_geometries(geometries);
    (geometries, active_geometry, showed)
}

#[test]
fn n10b_m_direct_triptych_equal_panels_hl_tab_click_and_cameras() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([8, 6, 4], [0.6, 0.8, 1.25]);
    let reads = Arc::new(AtomicUsize::new(0));
    let rr = Arc::clone(&reads);
    let base = synthetic.reader();
    let reader: FrameReader = Arc::new(move |frame, cancel| {
        rr.fetch_add(1, Ordering::SeqCst);
        base(frame, cancel)
    });
    let loader = MprLoader::spawn_with_reader("kddv-test-n10b-m", || {}, reader).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 1, loader);
    assert!(app.zoom_camera(1, 3));
    assert!(app.pan_camera(1, -1, 1));
    let geometry = app.view_geometry.unwrap();
    let center = app
        .visible_image_center_pixel([0.8, 0.6], geometry)
        .expect("visible center");
    let expected_voxel = [
        center[0].round().clamp(0.0, 7.0) as usize,
        center[1].round().clamp(0.0, 5.0) as usize,
        1usize,
    ];
    // M from ordinary 2D opens the triptych directly, active axial.
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(0), &ctx);
    let pending = app.mpr_pending.expect("mpr pending");
    assert_eq!(pending.initial_projection, MprProjection::Axial);
    assert_eq!(
        pending.initial_layout,
        kddv_native::mpr_view::MprLayout::Triptych
    );
    assert!(wait_for_mpr(&mut app, &ctx));
    assert_eq!(reads.load(Ordering::SeqCst), 4);
    {
        let mpr = app.mpr.as_ref().unwrap();
        assert_eq!(mpr.layout, kddv_native::mpr_view::MprLayout::Triptych);
        assert_eq!(mpr.view.active_projection(), MprProjection::Axial);
        assert_eq!(mpr.view.nearest_voxel(), expected_voxel);
        let axial = mpr.pane_for(MprProjection::Axial).unwrap();
        let sagittal = mpr.pane_for(MprProjection::Sagittal).unwrap();
        let coronal = mpr.pane_for(MprProjection::Coronal).unwrap();
        assert_eq!((axial.geometry.columns, axial.geometry.rows), (8, 6));
        assert_eq!((sagittal.geometry.columns, sagittal.geometry.rows), (6, 4));
        assert_eq!((coronal.geometry.columns, coronal.geometry.rows), (8, 4));
        assert_eq!(axial.frame.image().pixel_spacing(), [0.8, 0.6]);
        assert_eq!(sagittal.frame.image().pixel_spacing(), [1.25, 0.8]);
        assert_eq!(coronal.frame.image().pixel_spacing(), [1.25, 0.6]);
        // Aspect follows physical spacing in every panel.
        assert!((sagittal.frame.image().display_width() - 6.0 * 0.8).abs() < 1e-9);
        assert!((sagittal.frame.image().display_height() - 4.0 * 1.25).abs() < 1e-9);
        assert!((coronal.frame.image().display_width() - 8.0 * 0.6).abs() < 1e-9);
        assert!((coronal.frame.image().display_height() - 4.0 * 1.25).abs() < 1e-9);
    }
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some(format!("Аксиал 2/4 · Исх. срез 2/4 · Im 2").as_str())
    );
    // Shared header source string and equal vertical columns in a normal and a
    // small window.
    let common = app.mpr_common_info_prefix().unwrap();
    assert_eq!(common, "MPR · Исх. срез 2/4 · Im 2");
    let (geometries, active_geometry, showed) =
        render_triptych(&ctx, &mut app, egui::vec2(900.0, 720.0));
    assert!(showed);
    let areas: Vec<_> = geometries
        .iter()
        .map(|geometry| geometry.expect("panel geometry").area)
        .collect();
    assert!((areas[0].width() - 300.0).abs() < 0.01);
    assert!((areas[1].width() - 300.0).abs() < 0.01);
    assert!((areas[2].width() - 300.0).abs() < 0.01);
    for area in &areas {
        assert!((area.height() - 720.0).abs() < 0.01);
    }
    assert_eq!(areas[0].min.x, 0.0);
    assert_eq!(areas[2].max.x, 900.0);
    assert_eq!(active_geometry.unwrap().area, areas[0]);
    let small = egui::Context::default();
    let (small_geometries, _, _) = render_triptych(&small, &mut app, egui::vec2(320.0, 220.0));
    let small_areas: Vec<_> = small_geometries
        .iter()
        .map(|geometry| geometry.expect("small panel").area)
        .collect();
    let width_sum: f32 = small_areas.iter().map(|area| area.width()).sum();
    assert!((width_sum - 320.0).abs() < 0.01);
    for area in &small_areas {
        assert!(area.width() > 100.0 && area.width() < 110.0);
        assert!(area.height() > 200.0);
    }
    // Re-render at the normal geometry for click tests.
    let (geometries, _, _) = render_triptych(&ctx, &mut app, egui::vec2(900.0, 720.0));
    let coronal_area = geometries[2].unwrap().area;
    let axial_area = geometries[0].unwrap().area;
    // Hover alone does not move keyboard focus.
    app.process_pointer_events(&[pointer_moved(coronal_area.center())], ms(1));
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    // Click activates a panel and gives it its own geometry/camera.
    app.process_pointer_events(
        &[
            pointer_button(coronal_area.center(), egui::PointerButton::Primary, true),
            pointer_button(coronal_area.center(), egui::PointerButton::Primary, false),
        ],
        ms(2),
    );
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Coronal
    );
    assert_eq!(app.view_geometry.unwrap().area, coronal_area);

    // H/L choose neighbouring panels without wrapping and preserve per-panel
    // cameras and the common point.
    let point = app.mpr.as_ref().unwrap().view.point_patient();
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(3), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    assert!(app.zoom_camera(1, 5));
    let sagittal_camera = app.camera;
    app.process_early_input(&[release_key(egui::Key::H)], ms(4), &ctx);
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(5), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    let axial_camera = app.camera;
    assert_ne!(axial_camera, sagittal_camera);
    app.process_early_input(&[release_key(egui::Key::H)], ms(6), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(7), &ctx);
    assert_eq!(app.camera, sagittal_camera);
    app.process_early_input(&[release_key(egui::Key::L)], ms(8), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(9), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Coronal
    );
    app.process_early_input(&[release_key(egui::Key::L)], ms(10), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(11), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Coronal
    );
    app.process_early_input(&[release_key(egui::Key::L)], ms(12), &ctx);
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(13), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(14), &ctx);
    assert_eq!(app.camera, sagittal_camera);
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);

    // Tab cycles the active panel in column order without changing layout,
    // point, source frame or volume reads.
    let active_before = app.mpr.as_ref().unwrap().view.active_projection();
    assert_eq!(active_before, MprProjection::Sagittal);
    press_tab(&mut app, &ctx, 15);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Coronal
    );
    press_tab(&mut app, &ctx, 16);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    press_tab(&mut app, &ctx, 17);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    assert_eq!(
        app.mpr.as_ref().unwrap().layout,
        kddv_native::mpr_view::MprLayout::Triptych
    );
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
    assert_eq!(reads.load(Ordering::SeqCst), 4);
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some(
            format!(
                "Сагиттал {}/8 · Исх. срез 2/4 · Im 2",
                expected_voxel[0] + 1
            )
            .as_str()
        )
    );

    // Repeated M collapses to the active projection without resetting point
    // or camera, then expands back to three panels.
    let camera_before = app.camera;
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(18), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().layout,
        kddv_native::mpr_view::MprLayout::Single
    );
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    assert_eq!(app.camera, camera_before);
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(19), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().layout,
        kddv_native::mpr_view::MprLayout::Triptych
    );
    assert_eq!(app.camera, camera_before);
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
    assert_eq!(reads.load(Ordering::SeqCst), 4);
    // Click on axial panel after layout toggles still uses correct geometry.
    let (geometries, _, _) = render_triptych(&ctx, &mut app, egui::vec2(900.0, 720.0));
    assert_eq!(geometries[0].unwrap().area, axial_area);

    // Measurement keys keep priority in tool mode; Ctrl/Z do not select
    // panels; modal windows block layout keys entirely.
    app.process_pointer_events(
        &[
            pointer_button(axial_area.center(), egui::PointerButton::Primary, true),
            pointer_button(axial_area.center(), egui::PointerButton::Primary, false),
        ],
        ms(20),
    );
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    app.process_early_input(&[press(egui::Key::D, Some(egui::Key::D))], ms(21), &ctx);
    let cross_before = active_cross(&app);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(22), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(23), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    assert!(active_cross(&app).center[0] > cross_before.center[0]);
    let camera_before_ctrl = app.camera;
    let ctrl_l = key_event(
        egui::Key::L,
        Some(egui::Key::L),
        true,
        egui::Modifiers::CTRL,
    );
    app.process_early_input(&[ctrl_l], ms(24), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(25), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    assert_ne!(app.camera, camera_before_ctrl);
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(26),
        &ctx,
    );
    assert!(app.active_tool.is_none());
    let active_snapshot = app.mpr.as_ref().unwrap().view.active_projection();
    let layout_snapshot = app.mpr.as_ref().unwrap().layout;
    app.process_early_input(&[press(egui::Key::F12, Some(egui::Key::F12))], ms(27), &ctx);
    assert!(app.settings_modal.is_some());
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(28), &ctx);
    app.process_early_input(&[press(egui::Key::Tab, Some(egui::Key::Tab))], ms(29), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        active_snapshot
    );
    assert_eq!(app.mpr.as_ref().unwrap().layout, layout_snapshot);
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(30),
        &ctx,
    );
    assert!(app.settings_modal.is_none());
}

#[test]
fn n10b_m_from_single_projection_preserves_active_camera_point_and_f5_resets() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([6, 5, 4], [0.5, 0.7, 1.25]);
    let reads = Arc::new(AtomicUsize::new(0));
    let rr = Arc::clone(&reads);
    let base = synthetic.reader();
    let reader: FrameReader = Arc::new(move |frame, cancel| {
        rr.fetch_add(1, Ordering::SeqCst);
        base(frame, cancel)
    });
    let loader = MprLoader::spawn_with_reader("kddv-test-n10b-single", || {}, reader).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 2, loader);
    enter_mpr(&mut app, &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    let point = app.mpr.as_ref().unwrap().view.point_patient();
    assert!(app.zoom_camera(1, 4));
    assert!(app.pan_camera(1, 1, 2));
    let camera = app.camera;
    // M from a single projection opens the triptych with the same active
    // projection, point and camera; another M collapses back.
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(1), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().layout,
        kddv_native::mpr_view::MprLayout::Triptych
    );
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    assert_eq!(app.camera, camera);
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
    assert!(app
        .mpr
        .as_ref()
        .unwrap()
        .pane_for(MprProjection::Axial)
        .is_some());
    assert!(app
        .mpr
        .as_ref()
        .unwrap()
        .pane_for(MprProjection::Coronal)
        .is_some());
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(2), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().layout,
        kddv_native::mpr_view::MprLayout::Single
    );
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    assert_eq!(app.camera, camera);
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
    assert_eq!(reads.load(Ordering::SeqCst), 4);
    // F5 discards MPR state and returns to the picker.
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(3), &ctx);
    app.process_early_input(&[press(egui::Key::F5, Some(egui::Key::F5))], ms(4), &ctx);
    assert!(app.mpr.is_none());
    assert!(app.mpr_pending.is_none());
    assert!(matches!(app.state, ViewState::Picker));
}

#[test]
fn n10b_overlays_are_not_copied_between_panels() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([5, 5, 4], [0.6, 0.8, 1.25]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n10b-overlay", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 1, loader);
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(0), &ctx);
    assert!(wait_for_mpr(&mut app, &ctx));
    render_triptych(&ctx, &mut app, egui::vec2(900.0, 720.0));
    // Activate sagittal with L and fix a ruler there.
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(1), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(2), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    let sagittal_key = app.current_frame_key().unwrap();
    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d], ms(3), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(4), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(5), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(6),
        &ctx,
    );
    assert_eq!(app.measurements.get(sagittal_key).len(), 1);
    let overlays = app.prepare_mpr_triptych_overlays();
    assert_eq!(overlays[MprProjection::Axial.index()].fixed.len(), 0);
    assert_eq!(overlays[MprProjection::Sagittal.index()].fixed.len(), 1);
    assert_eq!(overlays[MprProjection::Coronal.index()].fixed.len(), 0);
    // An active ellipse draft exists only on the active panel's overlay.
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(7), &ctx);
    let overlays = app.prepare_mpr_triptych_overlays();
    assert!(overlays[MprProjection::Axial.index()].draft.is_none());
    assert!(overlays[MprProjection::Sagittal.index()].draft.is_some());
    assert!(overlays[MprProjection::Coronal.index()].draft.is_none());
    // Fixed measurement remains stored when switching active panel via click.
    let (geometries, _, _) = render_triptych(&ctx, &mut app, egui::vec2(900.0, 720.0));
    app.process_pointer_events(
        &[
            pointer_button(
                geometries[2].unwrap().area.center(),
                egui::PointerButton::Primary,
                true,
            ),
            pointer_button(
                geometries[2].unwrap().area.center(),
                egui::PointerButton::Primary,
                false,
            ),
        ],
        ms(8),
    );
    assert!(app.active_tool.is_none());
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Coronal
    );
    assert_eq!(app.measurements.get(sagittal_key).len(), 1);
}
#[test]
fn n10c_c_toggles_only_crosshair_visibility_and_never_starts_from_2d() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([6, 6, 4], [0.6, 0.8, 1.25]);
    let reads = Arc::new(AtomicUsize::new(0));
    let rr = Arc::clone(&reads);
    let base = synthetic.reader();
    let reader: FrameReader = Arc::new(move |frame, cancel| {
        rr.fetch_add(1, Ordering::SeqCst);
        base(frame, cancel)
    });
    let loader = MprLoader::spawn_with_reader("kddv-test-n10c-c", || {}, reader).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 1, loader);
    // C in ordinary 2D never starts preparation and does not change 2D.
    app.process_early_input(&[press(egui::Key::C, Some(egui::Key::C))], ms(0), &ctx);
    assert!(app.mpr.is_none());
    assert!(app.mpr_pending.is_none());
    assert!(app.mpr_notice.is_none());
    assert_eq!(reads.load(Ordering::SeqCst), 0);
    assert!(matches!(app.state, ViewState::Directory(_)));

    enter_mpr(&mut app, &ctx);
    let mpr = app.mpr.as_ref().unwrap();
    assert!(!mpr.crosshair_visible);
    let point = mpr.view.point_patient();
    let voxel = mpr.view.nearest_voxel();
    let active = mpr.view.active_projection();
    let info = app.current_info_prefix().unwrap();
    let camera = app.camera;
    let frame_key = app.current_frame_key().unwrap();
    let session_slice = match &app.state {
        ViewState::Directory(directory) => directory.session.shown().unwrap().position.slice,
        _ => panic!("directory"),
    };
    let image_signature = app.current_image_ref().map(|image| {
        (
            image.columns(),
            image.rows(),
            image.pixel_spacing(),
            image.hu()[0],
            image.hu()[image.hu().len() / 2],
        )
    });
    // C toggles visibility only; point, cameras, Im/session and HU stay put.
    app.process_early_input(&[press(egui::Key::C, Some(egui::Key::C))], ms(1), &ctx);
    assert!(app.mpr.as_ref().unwrap().crosshair_visible);
    app.process_early_input(&[press(egui::Key::C, Some(egui::Key::C))], ms(2), &ctx);
    assert!(!app.mpr.as_ref().unwrap().crosshair_visible);
    // Holding C (repeat events) does not toggle repeatedly.
    app.process_early_input(&[press(egui::Key::C, Some(egui::Key::C))], ms(3), &ctx);
    app.process_early_input(
        &[repeat_key_event(egui::Key::C, Some(egui::Key::C))],
        ms(4),
        &ctx,
    );
    assert!(app.mpr.as_ref().unwrap().crosshair_visible);
    let mpr = app.mpr.as_ref().unwrap();
    assert_eq!(mpr.view.point_patient(), point);
    assert_eq!(mpr.view.nearest_voxel(), voxel);
    assert_eq!(mpr.view.active_projection(), active);
    assert_eq!(app.camera, camera);
    assert_eq!(app.current_info_prefix().unwrap(), info);
    assert_eq!(app.current_frame_key(), Some(frame_key));
    assert_eq!(
        app.current_image_ref().map(|image| (
            image.columns(),
            image.rows(),
            image.pixel_spacing(),
            image.hu()[0],
            image.hu()[image.hu().len() / 2]
        )),
        image_signature
    );
    if let ViewState::Directory(directory) = &app.state {
        assert_eq!(
            directory.session.shown().unwrap().position.slice,
            session_slice
        );
    }
    assert_eq!(reads.load(Ordering::SeqCst), 4);

    // Visibility persists across Tab and M inside the same prepared series.
    press_tab(&mut app, &ctx, 5);
    assert!(app.mpr.as_ref().unwrap().crosshair_visible);
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(6), &ctx);
    assert!(app.mpr.as_ref().unwrap().layout.is_triptych());
    assert!(app.mpr.as_ref().unwrap().crosshair_visible);
    press_tab(&mut app, &ctx, 7);
    assert!(app.mpr.as_ref().unwrap().crosshair_visible);
    app.process_early_input(&[press(egui::Key::C, Some(egui::Key::C))], ms(8), &ctx);
    assert!(!app.mpr.as_ref().unwrap().crosshair_visible);
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(9), &ctx);
    assert!(!app.mpr.as_ref().unwrap().crosshair_visible);
    assert!(!app.mpr.as_ref().unwrap().layout.is_triptych());
    assert_eq!(reads.load(Ordering::SeqCst), 4);

    // Synthetic view has no volume; C does nothing there either.
    let mut synthetic_app = directory_app_with_series(&[1]);
    synthetic_app.state = ViewState::Synthetic(LoadedView {
        frame: FrameState::new(),
        texture: ctx.load_texture(
            "n10c-synthetic",
            gray_image(&FrameState::new()),
            egui::TextureOptions::LINEAR,
        ),
    });
    synthetic_app.process_early_input(&[press(egui::Key::C, Some(egui::Key::C))], ms(10), &ctx);
    assert!(synthetic_app.mpr.is_none());
    assert!(synthetic_app.mpr_pending.is_none());
}

#[test]
fn n10c_crosshair_segments_clip_gap_edge_and_outside_center() {
    let clip = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 80.0));
    let segments = crosshair_segments(clip, egui::pos2(50.0, 40.0), 6.0).expect("segments");
    assert_eq!(segments.len(), 4);
    let has_segment = |a: egui::Pos2, b: egui::Pos2| {
        segments.iter().any(|segment| {
            (segment[0].distance(a) < 1e-4 && segment[1].distance(b) < 1e-4)
                || (segment[0].distance(b) < 1e-4 && segment[1].distance(a) < 1e-4)
        })
    };
    assert!(has_segment(egui::pos2(50.0, 0.0), egui::pos2(50.0, 34.0)));
    assert!(has_segment(egui::pos2(50.0, 46.0), egui::pos2(50.0, 80.0)));
    assert!(has_segment(egui::pos2(0.0, 40.0), egui::pos2(44.0, 40.0)));
    assert!(has_segment(egui::pos2(56.0, 40.0), egui::pos2(100.0, 40.0)));
    for segment in &segments {
        for point in segment {
            assert!(clip.contains(*point), "{point:?}");
        }
    }
    // A point outside the visible image/panel must not produce a fake center
    // clamped to the edge.
    assert!(crosshair_segments(clip, egui::pos2(-5.0, 40.0), 6.0).is_none());
    assert!(crosshair_segments(clip, egui::pos2(150.0, 40.0), 6.0).is_none());
    assert!(crosshair_segments(clip, egui::pos2(50.0, -1.0), 6.0).is_none());
    assert!(crosshair_segments(clip, egui::pos2(f32::NAN, 40.0), 6.0).is_none());
    // Near the corner the missing arms are omitted, nothing leaves the clip.
    let corner = crosshair_segments(clip, egui::pos2(5.0, 4.0), 6.0).expect("corner");
    assert!(corner.len() >= 2);
    for segment in &corner {
        for point in segment {
            assert!(clip.contains(*point), "{point:?}");
        }
    }
    assert!(!corner.iter().any(|[a, b]| a.y < 4.0 || b.y < 4.0));
}

#[test]
fn n10c_in_plane_shift_moves_point_with_hold_priority_and_clamps() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([6, 6, 4], [0.6, 0.8, 1.25]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n10c-move", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 1, loader);
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(0), &ctx);
    assert!(wait_for_mpr(&mut app, &ctx));
    let start = app.mpr.as_ref().unwrap().view.nearest_voxel();
    let camera_before = app.camera;
    let shift = |key: egui::Key| key_event(key, Some(key), true, egui::Modifiers::SHIFT);
    // Axial active: right/left x, down/up y, z and source frame unchanged.
    app.process_early_input(&[shift(egui::Key::L)], ms(1), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(2), &ctx);
    let moved = app.mpr.as_ref().unwrap().view.nearest_voxel();
    assert_eq!(moved, [start[0] + 1, start[1], start[2]]);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    assert_eq!(app.camera, camera_before);
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Аксиал 2/4 · Исх. срез 2/4 · Im 2")
    );
    app.process_early_input(&[shift(egui::Key::H)], ms(3), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(4), &ctx);
    assert_eq!(app.mpr.as_ref().unwrap().view.nearest_voxel(), start);
    app.process_early_input(&[shift(egui::Key::J)], ms(5), &ctx);
    app.process_early_input(&[release_key(egui::Key::J)], ms(6), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.nearest_voxel(),
        [start[0], start[1] + 1, start[2]]
    );
    app.process_early_input(&[shift(egui::Key::K)], ms(7), &ctx);
    app.process_early_input(&[release_key(egui::Key::K)], ms(8), &ctx);
    assert_eq!(app.mpr.as_ref().unwrap().view.nearest_voxel(), start);

    // Hold with A repeats the in-plane move without moving the slice.
    app.process_early_input(
        &[press(egui::Key::A, Some(egui::Key::A)), shift(egui::Key::L)],
        ms(10),
        &ctx,
    );
    assert_eq!(
        app.mpr.as_ref().unwrap().view.nearest_voxel(),
        [start[0] + 1, start[1], start[2]]
    );
    assert!(app.gestures.accelerated());
    let due = app.auto_scroll_step(ms(11)).expect("move repeat scheduled");
    app.auto_scroll_step(ms(11) + due);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.nearest_voxel(),
        [start[0] + 2, start[1], start[2]]
    );
    app.process_early_input(
        &[release_key(egui::Key::L), release_key(egui::Key::A)],
        ms(12),
        &ctx,
    );
    // Back to start with two H steps.
    app.process_early_input(&[shift(egui::Key::H)], ms(13), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(14), &ctx);
    app.process_early_input(&[shift(egui::Key::H)], ms(15), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(16), &ctx);
    assert_eq!(app.mpr.as_ref().unwrap().view.nearest_voxel(), start);

    // Sagittal active: right moves y, down moves z (source slice changes).
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(16), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(17), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    app.process_early_input(&[shift(egui::Key::L)], ms(18), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(19), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.nearest_voxel(),
        [start[0], start[1] + 1, start[2]]
    );
    app.process_early_input(&[shift(egui::Key::J)], ms(20), &ctx);
    app.process_early_input(&[release_key(egui::Key::J)], ms(21), &ctx);
    let sag_down = app.mpr.as_ref().unwrap().view.nearest_voxel();
    assert_eq!(sag_down, [start[0], start[1] + 1, start[2] - 1]);
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some(format!("Сагиттал {}/6 · Исх. срез 1/4 · Im 1", start[0] + 1).as_str())
    );
    if let ViewState::Directory(directory) = &app.state {
        assert_eq!(directory.session.shown().unwrap().position.slice, 0);
    }
    // Returning to axial shows exactly that source slice and Im.
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(21), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(21), &ctx);
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(21), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(21), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    assert_eq!(app.mpr.as_ref().unwrap().view.nearest_voxel()[2], 0);
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Аксиал 1/4 · Исх. срез 1/4 · Im 1")
    );
    // Back to Coronal for the remaining steps.
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(21), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(21), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(21), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(21), &ctx);
    // Coronal active: right moves x, down moves z.
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(22), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(23), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Coronal
    );
    app.process_early_input(&[shift(egui::Key::L)], ms(24), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(25), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.nearest_voxel(),
        [start[0] + 1, start[1] + 1, start[2] - 1]
    );
    // Boundaries clamp without wrapping; repeated hold stops at the edge.
    for step in 0..30 {
        let at = ms(30 + step * 2);
        app.process_early_input(&[shift(egui::Key::K)], at, &ctx);
        app.process_early_input(&[release_key(egui::Key::K)], ms(31 + step * 2), &ctx);
    }
    assert_eq!(app.mpr.as_ref().unwrap().view.nearest_voxel()[2], 3);

    // Tool mode and modal windows keep priority over in-plane movement.
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(100), &ctx);
    let point_before_tool = app.mpr.as_ref().unwrap().view.nearest_voxel();
    let ellipse_before = active_ellipse(&app);
    app.process_early_input(&[shift(egui::Key::J)], ms(101), &ctx);
    app.process_early_input(&[release_key(egui::Key::J)], ms(102), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.nearest_voxel(),
        point_before_tool
    );
    assert!(active_ellipse(&app).radii_mm[1] > ellipse_before.radii_mm[1]);
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(103),
        &ctx,
    );
    // D ruler rotates with Shift+H/L, point stays.
    app.process_early_input(&[press(egui::Key::D, Some(egui::Key::D))], ms(104), &ctx);
    let cross_before = active_cross(&app);
    app.process_early_input(&[shift(egui::Key::H)], ms(105), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(106), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.nearest_voxel(),
        point_before_tool
    );
    assert!(active_cross(&app).angle_deg != cross_before.angle_deg);
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(107),
        &ctx,
    );
    let point_before_modal = app.mpr.as_ref().unwrap().view.nearest_voxel();
    app.process_early_input(
        &[press(egui::Key::F12, Some(egui::Key::F12))],
        ms(108),
        &ctx,
    );
    app.process_early_input(&[shift(egui::Key::L)], ms(109), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.nearest_voxel(),
        point_before_modal
    );
}

#[derive(Debug, PartialEq)]
struct CrosshairScenario {
    point: [f64; 3],
    voxel: [usize; 3],
    active: MprProjection,
    layout: kddv_native::mpr_view::MprLayout,
    camera: Camera,
    cameras: [Camera; 3],
    info: String,
    frame_key: FrameKey,
    session_slice: usize,
    image_meta: (FrameKey, [f64; 2], usize, usize),
    center_hu: f64,
}

fn run_crosshair_scenario(crosshair: bool) -> CrosshairScenario {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([6, 6, 5], [0.6, 0.8, 1.25]);
    let loader = MprLoader::spawn_with_reader(
        &format!("kddv-test-n10c-same-{crosshair}"),
        || {},
        synthetic.reader(),
    )
    .unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 2, loader);
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(0), &ctx);
    assert!(wait_for_mpr(&mut app, &ctx));
    if crosshair {
        app.process_early_input(&[press(egui::Key::C, Some(egui::Key::C))], ms(1), &ctx);
    }
    assert!(app.zoom_camera(1, 3));
    assert!(app.pan_camera(1, 1, 1));
    let shift = |key: egui::Key| key_event(key, Some(key), true, egui::Modifiers::SHIFT);
    for (time, event) in [
        (ms(2), shift(egui::Key::L)),
        (ms(3), release_key(egui::Key::L)),
        (ms(4), shift(egui::Key::J)),
        (ms(5), release_key(egui::Key::J)),
        (ms(6), press(egui::Key::Tab, Some(egui::Key::Tab))),
        (ms(7), shift(egui::Key::L)),
        (ms(8), release_key(egui::Key::L)),
        (ms(9), shift(egui::Key::K)),
        (ms(10), release_key(egui::Key::K)),
        (ms(11), press(egui::Key::Tab, Some(egui::Key::Tab))),
        (ms(12), shift(egui::Key::H)),
        (ms(13), release_key(egui::Key::H)),
        (ms(14), shift(egui::Key::J)),
        (ms(15), release_key(egui::Key::J)),
        (ms(16), press(egui::Key::M, Some(egui::Key::M))),
        (ms(17), press(egui::Key::Tab, Some(egui::Key::Tab))),
    ] {
        app.process_early_input(&[event], time, &ctx);
    }
    let mpr = app.mpr.as_ref().unwrap();
    let image = app.current_image_ref().unwrap();
    let center_index = (image.rows() / 2) * image.columns() + image.columns() / 2;
    let session_slice = match &app.state {
        ViewState::Directory(directory) => directory.session.shown().unwrap().position.slice,
        _ => panic!("directory"),
    };
    CrosshairScenario {
        point: mpr.view.point_patient(),
        voxel: mpr.view.nearest_voxel(),
        active: mpr.view.active_projection(),
        layout: mpr.layout,
        camera: app.camera,
        cameras: mpr.cameras,
        info: app.current_info_prefix().unwrap(),
        frame_key: app.current_frame_key().unwrap(),
        session_slice,
        image_meta: app.current_image_meta().unwrap(),
        center_hu: image.hu()[center_index],
    }
}

#[test]
fn n10c_same_sequence_with_visible_or_hidden_lines_gives_same_state() {
    let hidden = run_crosshair_scenario(false);
    let visible = run_crosshair_scenario(true);
    assert_eq!(visible, hidden);
    // The sequence really moved and changed the source frame/Im at least once.
    assert_ne!(hidden.voxel, [0, 0, 0]);
}

#[test]
fn n10c_crosshair_projects_with_zoom_and_stays_outside_visible_area() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([6, 6, 5], [0.6, 0.8, 1.25]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n10c-project", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 1, loader);
    enter_mpr(&mut app, &ctx);
    let (spacing, pixel, point) = {
        let pane = app.mpr.as_ref().unwrap().active_pane().unwrap();
        let point = app.mpr.as_ref().unwrap().view.point_patient();
        (
            pane.frame.image().pixel_spacing(),
            pane.geometry.patient_to_pixel(point),
            point,
        )
    };
    let _ = point;
    let geometry = app.view_geometry.unwrap();
    let mut previous_screen: Option<[f32; 2]> = None;
    for (direction, steps) in [(1, 1), (1, 2), (-1, 3)] {
        assert!(app.zoom_camera(direction, steps));
        let physical = measure::pixel_to_physical(pixel, spacing);
        let local = app
            .camera
            .viewport_point_of(
                physical,
                geometry.viewport_width(),
                geometry.viewport_height(),
                geometry.image_width,
                geometry.image_height,
            )
            .unwrap();
        let screen = [
            geometry.area.min.x + local[0] as f32,
            geometry.area.min.y + local[1] as f32,
        ];
        if let Some(previous) = previous_screen {
            assert!(
                (screen[0] - previous[0]).abs() > 1e-4 || (screen[1] - previous[1]).abs() > 1e-4
            );
        }
        previous_screen = Some(screen);
        let clip = egui::Rect::from_min_max(geometry.area.min, geometry.area.max);
        let segments = crosshair_segments(clip, egui::pos2(screen[0], screen[1]), 6.0);
        assert!(segments.is_some());
    }
    // Zoom in and pan the common point far outside the visible panel: no fake edge lines.
    assert!(app.zoom_camera(1, 20));
    let _ = app.pan_camera(1, 1, 60);
    let _ = app.pan_camera(1, 1, 60);
    let geometry = app.view_geometry.unwrap();
    let physical = measure::pixel_to_physical(pixel, spacing);
    let local = app
        .camera
        .viewport_point_of(
            physical,
            geometry.viewport_width(),
            geometry.viewport_height(),
            geometry.image_width,
            geometry.image_height,
        )
        .unwrap();
    let screen_center = egui::pos2(
        geometry.area.min.x + local[0] as f32,
        geometry.area.min.y + local[1] as f32,
    );
    let clip = egui::Rect::from_min_max(geometry.area.min, geometry.area.max);
    assert!(!clip.contains(screen_center));
    assert!(crosshair_segments(clip, screen_center, 6.0).is_none());
}
#[test]
fn n10c_end_to_end_measurements_tab_m_c_move_m_source_f5() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([6, 6, 5], [0.6, 0.8, 1.25]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n10-e2e", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 1, loader);
    // Measurement in 2D before MPR; it must stay on its 2D frame only.
    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d.clone()], ms(0), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(1), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(2), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(3),
        &ctx,
    );
    assert_eq!(
        app.measurements.get(app.current_frame_key().unwrap()).len(),
        1
    );
    let source_before = app.current_info_prefix().unwrap();
    // Tab enters sagittal single panel; three more Tabs cycle sagittal ->
    // coronal -> axial -> sagittal without changing the source frame number.
    enter_mpr(&mut app, &ctx);
    for step in 0..3 {
        press_tab(&mut app, &ctx, 4 + step);
    }
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    let after_tabs = app.current_info_prefix().unwrap();
    assert!(after_tabs.contains("Исх. срез 2/5 · Im 2"), "{after_tabs}");
    let _ = source_before;
    // Measurement tool priority in MPR: fix a ruler on the sagittal plane;
    // its key is Mpr, not the 2D Series key.
    app.process_early_input(&[shift_d], ms(10), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(11), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(12), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(13),
        &ctx,
    );
    let mpr_key = app.current_frame_key().unwrap();
    assert!(matches!(mpr_key, FrameKey::Mpr { .. }));
    assert!(app.measurements.get(mpr_key).len() == 1);
    // M opens triptych; C shows crosshair; D still opens the separate ruler
    // tool and Shift+H/J/K/L move the common point.
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(14), &ctx);
    assert!(app.mpr.as_ref().unwrap().layout.is_triptych());
    app.process_early_input(&[press(egui::Key::C, Some(egui::Key::C))], ms(15), &ctx);
    assert!(app.mpr.as_ref().unwrap().crosshair_visible);
    app.process_early_input(&[press(egui::Key::D, Some(egui::Key::D))], ms(16), &ctx);
    assert_eq!(
        app.active_tool.as_ref().map(|tool| tool.kind),
        Some(ToolKind::CrossRuler)
    );
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(17),
        &ctx,
    );
    let point_before = app.mpr.as_ref().unwrap().view.nearest_voxel();
    let shift_l = key_event(
        egui::Key::L,
        Some(egui::Key::L),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_l], ms(18), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(19), &ctx);
    assert_ne!(app.mpr.as_ref().unwrap().view.nearest_voxel(), point_before);
    assert!(app.mpr.as_ref().unwrap().crosshair_visible);
    // M collapses back to the active projection; source frame/Im follow the
    // common point; F5 returns to the picker and clears transient MPR state.
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(20), &ctx);
    assert!(!app.mpr.as_ref().unwrap().layout.is_triptych());
    let info = app.current_info_prefix().unwrap();
    assert!(info.contains("Исх. срез"), "{info}");
    assert!(info.contains("Im "), "{info}");
    app.process_early_input(&[press(egui::Key::F5, Some(egui::Key::F5))], ms(21), &ctx);
    assert!(app.mpr.is_none());
    assert!(app.mpr_pending.is_none());
    assert!(app.measurements.is_empty());
    assert!(matches!(app.state, ViewState::Picker));
}

fn n11a_app(
    ctx: &egui::Context,
    name: &str,
    synthetic: &Synthetic,
    shown_slice: usize,
    triptych: bool,
) -> KddvApp {
    let loader = MprLoader::spawn_with_reader(name, || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_loader(ctx, synthetic, false, shown_slice, loader);
    enter_mpr(&mut app, ctx);
    if triptych {
        // Tab starts in a single sagittal pane. Expand it before drawing.
        app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(0), ctx);
        assert!(app.mpr.as_ref().unwrap().layout.is_triptych());
    }
    app.ensure_mpr_textures(ctx);
    if triptych {
        let (geometries, active, _) = render_triptych(ctx, &mut app, egui::vec2(900.0, 720.0));
        assert!(geometries.iter().all(Option::is_some));
        app.view_geometry = Some(active.expect("active panel geometry"));
    }
    n11a_reset_counts(&mut app);
    app
}

fn n11a_reset_counts(app: &mut KddvApp) {
    if let Some(mpr) = app.mpr.as_mut() {
        mpr.plane_builds = [0; 3];
        mpr.texture_loads = [0; 3];
    }
}

fn mpr_texture_ids(app: &KddvApp) -> [egui::TextureId; 3] {
    let mpr = app.mpr.as_ref().expect("mpr");
    MprProjection::ALL.map(|projection| {
        mpr.panes[projection.index()]
            .as_ref()
            .expect("pane")
            .texture
            .as_ref()
            .expect("texture")
            .id()
    })
}

fn capture_mpr_texture_updates(
    ctx: &egui::Context,
    app: &mut KddvApp,
    ids: &[egui::TextureId; 3],
) -> Vec<(egui::TextureId, egui::epaint::ImageDelta)> {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(900.0, 720.0),
        )),
        ..Default::default()
    };
    let mut updates = Vec::new();
    let mut output = ctx.run_ui(input, |_ui| {
        app.ensure_mpr_textures(ctx);
    });
    for (id, deltas) in output.textures_delta.set.iter() {
        if !ids.contains(id) {
            continue;
        }
        for delta in deltas {
            updates.push((*id, delta.clone()));
        }
    }
    output.textures_delta.clear();
    updates
}

#[test]
fn n11a_pointer_batch_matches_keys_and_split_packets_with_one_plane_build() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([20, 10, 8], [0.6, 0.8, 1.25]);
    let run_drag = |name: &str, chunks: &[usize]| {
        let mut app = n11a_app(&ctx, name, &synthetic, 2, false);
        let geometry = app.view_geometry.expect("geometry");
        let start = geometry.area.center();
        let threshold = slice_drag_threshold(f64::from(geometry.area.height()), 20) as f32;
        let step = threshold * 0.25;
        let start_voxel = app.mpr.as_ref().unwrap().view.nearest_voxel();
        let mut y = start.y;
        let mut builds_per_packet = Vec::new();
        for (packet, &count) in chunks.iter().enumerate() {
            let mut events = Vec::new();
            if packet == 0 {
                events.push(pointer_moved(start));
                events.push(pointer_button(start, egui::PointerButton::Primary, true));
            }
            for _ in 0..count {
                y += step;
                events.push(pointer_moved(egui::pos2(start.x, y)));
            }
            n11a_reset_counts(&mut app);
            app.process_early_input(&events, ms(10 + packet as u64), &ctx);
            builds_per_packet.push(app.mpr.as_ref().unwrap().plane_builds);
        }
        let mpr = app.mpr.as_ref().unwrap();
        let voxel = mpr.view.nearest_voxel();
        assert_eq!(voxel[0], start_voxel[0] + 5);
        assert_eq!(voxel[1], start_voxel[1]);
        assert_eq!(voxel[2], start_voxel[2]);
        let remainder = match app.pointer_gesture {
            Some(PointerGesture::Scroll { remainder, .. }) => remainder,
            other => panic!("expected scroll gesture, got {other:?}"),
        };
        let info = app.current_info_prefix().unwrap();
        let session_slice = match &app.state {
            ViewState::Directory(directory) => directory.session.shown().unwrap().position.slice,
            _ => panic!("directory expected"),
        };
        app.ensure_mpr_textures(&ctx);
        let loads = app.mpr.as_ref().unwrap().texture_loads;
        n11a_reset_counts(&mut app);
        let release = egui::pos2(start.x, y);
        app.process_early_input(
            &[pointer_button(release, egui::PointerButton::Primary, false)],
            ms(60),
            &ctx,
        );
        assert!(app.pointer_gesture.is_none());
        let mpr = app.mpr.as_ref().unwrap();
        assert_eq!(mpr.plane_builds, [0, 0, 0]);
        assert_eq!(mpr.view.nearest_voxel(), voxel);
        (
            builds_per_packet,
            loads,
            voxel,
            remainder,
            info,
            session_slice,
        )
    };

    let (one_builds, one_loads, one_voxel, one_rem, one_info, one_session) =
        run_drag("kddv-test-n11a-batch-one", &[20]);
    assert_eq!(one_builds, vec![[0, 1, 0]]);
    assert_eq!(one_loads, [0, 1, 0]);
    assert!(one_rem.abs() < 1e-3, "remainder {one_rem}");

    let (split_builds, split_loads, split_voxel, split_rem, split_info, split_session) =
        run_drag("kddv-test-n11a-batch-split", &[1, 4, 10, 5]);
    for builds in &split_builds {
        assert!(builds[MprProjection::Sagittal.index()] <= 1);
        assert_eq!(builds[MprProjection::Axial.index()], 0);
        assert_eq!(builds[MprProjection::Coronal.index()], 0);
    }
    assert_eq!(split_loads, [0, 1, 0]);
    assert_eq!(split_voxel, one_voxel);
    assert!(close(split_rem, one_rem));
    assert_eq!(split_info, one_info);
    assert_eq!(split_session, one_session);

    // J/K at the same start and end position prepare the same final frame.
    let mut keys = n11a_app(&ctx, "kddv-test-n11a-keys", &synthetic, 2, false);
    let key_start = keys.mpr.as_ref().unwrap().view.nearest_voxel();
    assert_eq!(key_start[0] + 5, one_voxel[0]);
    assert_eq!(key_start[1], one_voxel[1]);
    assert_eq!(key_start[2], one_voxel[2]);
    for step in 0..5u64 {
        let at = ms(100 + step * 2);
        keys.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], at, &ctx);
        keys.process_early_input(&[release_key(egui::Key::K)], at + ms(1), &ctx);
    }
    assert_eq!(keys.mpr.as_ref().unwrap().view.nearest_voxel(), one_voxel);
    assert_eq!(keys.current_info_prefix().unwrap(), one_info);
    let key_session_slice = match &keys.state {
        ViewState::Directory(directory) => directory.session.shown().unwrap().position.slice,
        _ => panic!("directory expected"),
    };
    assert_eq!(key_session_slice, one_session);
}

#[test]
fn n11a_return_to_shown_plane_in_one_packet_builds_nothing() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([20, 10, 8], [0.6, 0.8, 1.25]);
    let mut app = n11a_app(&ctx, "kddv-test-n11a-return", &synthetic, 2, false);
    let geometry = app.view_geometry.expect("geometry");
    let start = geometry.area.center();
    let threshold = slice_drag_threshold(f64::from(geometry.area.height()), 20) as f32;
    let step = threshold * 0.25;
    let start_voxel = app.mpr.as_ref().unwrap().view.nearest_voxel();
    let start_info = app.current_info_prefix().unwrap();
    let mut events = vec![
        pointer_moved(start),
        pointer_button(start, egui::PointerButton::Primary, true),
    ];
    let mut y = start.y;
    for _ in 0..12 {
        y += step;
        events.push(pointer_moved(egui::pos2(start.x, y)));
    }
    for _ in 0..12 {
        y -= step;
        events.push(pointer_moved(egui::pos2(start.x, y)));
    }
    events.push(pointer_button(
        egui::pos2(start.x, y),
        egui::PointerButton::Primary,
        false,
    ));
    n11a_reset_counts(&mut app);
    app.process_early_input(&events, ms(1), &ctx);
    app.ensure_mpr_textures(&ctx);
    let mpr = app.mpr.as_ref().unwrap();
    assert_eq!(mpr.plane_builds, [0, 0, 0]);
    assert_eq!(mpr.texture_loads, [0, 0, 0]);
    assert_eq!(mpr.view.nearest_voxel(), start_voxel);
    assert!(app.pointer_gesture.is_none());
    assert_eq!(app.current_info_prefix().unwrap(), start_info);
}

#[test]
fn n11a_boundary_reversal_keeps_no_debt_and_matches_split_packets() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([6, 4, 3], [0.6, 0.8, 1.25]);
    let run = |name: &str, chunks: &[usize]| {
        let mut app = n11a_app(&ctx, name, &synthetic, 1, false);
        // Six planes use the minimum divisor of eight: 80 / 8 = 10 points.
        set_view_area_height(&mut app, 80.0);
        assert!(app.mpr_scroll(-1, 100));
        app.flush_mpr_target();
        let geometry = app.view_geometry.expect("geometry");
        let start = geometry.area.center();
        let threshold = slice_drag_threshold(f64::from(geometry.area.height()), 6) as f32;
        assert!((threshold - 10.0).abs() < 1e-5);
        let start_voxel = app.mpr.as_ref().unwrap().view.nearest_voxel();
        assert_eq!(start_voxel[0], 0);
        let dys = [7.0_f32, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, -7.0, -7.0];
        let mut y = start.y;
        let mut cursor = 0usize;
        let mut builds_per_packet = Vec::new();
        for (packet, &count) in chunks.iter().enumerate() {
            let mut events = Vec::new();
            if packet == 0 {
                events.push(pointer_moved(start));
                events.push(pointer_button(start, egui::PointerButton::Primary, true));
            }
            for _ in 0..count {
                y += dys[cursor];
                cursor += 1;
                events.push(pointer_moved(egui::pos2(start.x, y)));
            }
            n11a_reset_counts(&mut app);
            app.process_early_input(&events, ms(10 + packet as u64), &ctx);
            builds_per_packet.push(app.mpr.as_ref().unwrap().plane_builds);
        }
        assert_eq!(cursor, dys.len());
        let mpr = app.mpr.as_ref().unwrap();
        let voxel = mpr.view.nearest_voxel();
        let remainder = match app.pointer_gesture {
            Some(PointerGesture::Scroll { remainder, .. }) => remainder,
            other => panic!("expected scroll gesture, got {other:?}"),
        };
        assert_eq!(voxel[0], start_voxel[0] + 4);
        assert_eq!(voxel[1], start_voxel[1]);
        assert_eq!(voxel[2], start_voxel[2]);
        assert!(close(remainder, -4.0), "remainder {remainder}");
        (builds_per_packet, voxel, remainder)
    };

    let (one_builds, one_voxel, one_rem) = run("kddv-test-n11a-boundary-one", &[10]);
    assert!(one_builds
        .iter()
        .all(|builds| builds[MprProjection::Sagittal.index()] <= 1));

    let (split_builds, split_voxel, split_rem) = run("kddv-test-n11a-boundary-split", &[4, 4, 2]);
    for builds in &split_builds {
        assert!(builds[MprProjection::Sagittal.index()] <= 1);
        assert_eq!(builds[MprProjection::Axial.index()], 0);
        assert_eq!(builds[MprProjection::Coronal.index()], 0);
    }
    assert_eq!(split_voxel, one_voxel);
    assert!(close(split_rem, one_rem));
}

#[test]
fn n11a_triptych_batch_builds_only_changed_panel_and_keeps_pointer_capture() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([20, 10, 8], [0.6, 0.8, 1.25]);
    let mut app = n11a_app(&ctx, "kddv-test-n11a-triptych", &synthetic, 2, true);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    let geometries = app.mpr.as_ref().unwrap().panel_geometries;
    let sagittal_area = geometries[MprProjection::Sagittal.index()]
        .expect("sagittal area")
        .area;
    let coronal_center = geometries[MprProjection::Coronal.index()]
        .expect("coronal area")
        .area
        .center();
    let start = sagittal_area.center();
    let threshold = slice_drag_threshold(f64::from(sagittal_area.height()), 20) as f32;
    let step = threshold * 0.25;
    let start_voxel = app.mpr.as_ref().unwrap().view.nearest_voxel();
    let mut events = vec![
        pointer_moved(start),
        pointer_button(start, egui::PointerButton::Primary, true),
    ];
    let mut y = start.y;
    for _ in 0..20 {
        y += step;
        events.push(pointer_moved(egui::pos2(coronal_center.x, y)));
    }
    n11a_reset_counts(&mut app);
    app.process_early_input(&events, ms(1), &ctx);
    app.ensure_mpr_textures(&ctx);
    let mpr = app.mpr.as_ref().unwrap();
    assert_eq!(mpr.plane_builds, [0, 1, 0]);
    assert_eq!(mpr.texture_loads, [0, 1, 0]);
    assert_eq!(mpr.view.active_projection(), MprProjection::Sagittal);
    assert_eq!(mpr.pointer_panel, Some(MprProjection::Sagittal));
    assert_eq!(
        mpr.view.nearest_voxel(),
        [start_voxel[0] + 5, start_voxel[1], start_voxel[2]]
    );
    assert_eq!(app.view_geometry.unwrap().area, sagittal_area);
    n11a_reset_counts(&mut app);
    let release = egui::pos2(coronal_center.x, y);
    app.process_early_input(
        &[pointer_button(release, egui::PointerButton::Primary, false)],
        ms(2),
        &ctx,
    );
    assert!(app.pointer_gesture.is_none());
    let mpr = app.mpr.as_ref().unwrap();
    assert_eq!(mpr.pointer_panel, None);
    assert_eq!(mpr.plane_builds, [0, 0, 0]);
}

#[test]
fn n11a_restore_gesture_panel_works_for_all_three_columns_with_one_build() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([12, 10, 8], [0.6, 0.8, 1.25]);
    for captured in MprProjection::ALL {
        let mut app = n11a_app(
            &ctx,
            &format!("kddv-test-n11a-restore-{}", captured.index()),
            &synthetic,
            2,
            true,
        );
        let geometries = app.mpr.as_ref().unwrap().panel_geometries;
        let geometry = geometries[captured.index()].expect("panel geometry");
        let start_voxel = app.mpr.as_ref().unwrap().view.nearest_voxel();
        let other = MprProjection::ALL[(captured.index() + 1) % 3];
        {
            let mpr = app.mpr.as_mut().unwrap();
            mpr.view.set_active_projection(other);
            mpr.pointer_panel = Some(captured);
        }
        app.view_geometry = Some(geometry);
        let start = geometry.area.center();
        app.pointer_gesture = Some(PointerGesture::Scroll {
            last_y: f64::from(start.y),
            remainder: 0.0,
        });
        let dimension = app.mpr.as_ref().unwrap().view.plane_dimension(captured);
        let threshold = slice_drag_threshold(f64::from(geometry.area.height()), dimension) as f32;
        let per_move = threshold * 0.25;
        let mut y = start.y;
        let mut events = Vec::new();
        for _ in 0..8 {
            y += per_move;
            events.push(pointer_moved(egui::pos2(start.x, y)));
        }
        n11a_reset_counts(&mut app);
        app.process_early_input(&events, ms(1), &ctx);
        app.ensure_mpr_textures(&ctx);
        let mpr = app.mpr.as_ref().unwrap();
        assert_eq!(mpr.view.active_projection(), captured);
        assert_eq!(mpr.pointer_panel, Some(captured));
        assert_eq!(app.view_geometry.unwrap().area, geometry.area);
        let axis = mpr.view.volume.geometry.plane_fixed_axis(captured.kind());
        let after = mpr.view.nearest_voxel();
        assert_eq!(after[axis], start_voxel[axis] + 2);
        for index in 0..3 {
            if index != axis {
                assert_eq!(after[index], start_voxel[index]);
            }
        }
        for projection in MprProjection::ALL {
            let expected = if projection == captured { 1 } else { 0 };
            assert_eq!(
                mpr.plane_builds[projection.index()],
                expected,
                "{captured:?} build {projection:?}"
            );
            assert_eq!(
                mpr.texture_loads[projection.index()],
                expected,
                "{captured:?} texture {projection:?}"
            );
        }
    }
}

#[test]
fn n11a_release_and_focus_loss_commit_final_step_and_ignore_later_moves() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([20, 10, 8], [0.6, 0.8, 1.25]);
    let mut app = n11a_app(&ctx, "kddv-test-n11a-release-focus", &synthetic, 2, false);
    let geometry = app.view_geometry.expect("geometry");
    let start = geometry.area.center();
    let threshold = slice_drag_threshold(f64::from(geometry.area.height()), 20) as f32;
    let step = threshold * 0.25;
    let start_voxel = app.mpr.as_ref().unwrap().view.nearest_voxel();
    let mut y = start.y;
    let mut events = vec![
        pointer_moved(start),
        pointer_button(start, egui::PointerButton::Primary, true),
    ];
    for _ in 0..8 {
        y += step;
        events.push(pointer_moved(egui::pos2(start.x, y)));
    }
    n11a_reset_counts(&mut app);
    app.process_early_input(&events, ms(1), &ctx);
    let after_move = app.mpr.as_ref().unwrap().view.nearest_voxel();
    assert_eq!(after_move[0], start_voxel[0] + 2);
    assert_eq!(app.mpr.as_ref().unwrap().plane_builds, [0, 1, 0]);

    n11a_reset_counts(&mut app);
    app.process_early_input(
        &[pointer_button(
            egui::pos2(start.x, y),
            egui::PointerButton::Primary,
            false,
        )],
        ms(2),
        &ctx,
    );
    assert!(app.pointer_gesture.is_none());
    assert_eq!(app.mpr.as_ref().unwrap().view.nearest_voxel(), after_move);
    assert_eq!(app.mpr.as_ref().unwrap().plane_builds, [0, 0, 0]);

    n11a_reset_counts(&mut app);
    app.process_early_input(
        &[pointer_moved(egui::pos2(start.x, y + 10.0 * threshold))],
        ms(3),
        &ctx,
    );
    assert_eq!(app.mpr.as_ref().unwrap().view.nearest_voxel(), after_move);
    assert_eq!(app.mpr.as_ref().unwrap().plane_builds, [0, 0, 0]);

    let mut y2 = start.y;
    let mut focus_events = vec![pointer_button(start, egui::PointerButton::Primary, true)];
    for _ in 0..8 {
        y2 += step;
        focus_events.push(pointer_moved(egui::pos2(start.x, y2)));
    }
    y2 += step * 4.0;
    focus_events.push(pointer_moved(egui::pos2(start.x, y2)));
    focus_events.push(egui::Event::WindowFocused(false));
    n11a_reset_counts(&mut app);
    app.process_early_input(&focus_events, ms(4), &ctx);
    let after_focus = app.mpr.as_ref().unwrap().view.nearest_voxel();
    assert_eq!(after_focus[0], after_move[0] + 3);
    assert_eq!(app.mpr.as_ref().unwrap().plane_builds, [0, 1, 0]);
    assert!(app.pointer_gesture.is_none());
    n11a_reset_counts(&mut app);
    app.process_early_input(
        &[pointer_moved(egui::pos2(start.x, y2 + 10.0 * threshold))],
        ms(5),
        &ctx,
    );
    assert_eq!(app.mpr.as_ref().unwrap().view.nearest_voxel(), after_focus);
    assert_eq!(app.mpr.as_ref().unwrap().plane_builds, [0, 0, 0]);
}

#[test]
fn n11a_tool_command_flushes_pending_drag_and_f5_cancels_deferred_target() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([20, 10, 8], [0.6, 0.8, 1.25]);
    let mut app = n11a_app(&ctx, "kddv-test-n11a-command", &synthetic, 2, false);
    let geometry = app.view_geometry.expect("geometry");
    let start = geometry.area.center();
    let threshold = slice_drag_threshold(f64::from(geometry.area.height()), 20) as f32;
    let step = threshold * 0.25;
    let start_voxel = app.mpr.as_ref().unwrap().view.nearest_voxel();
    let mut y = start.y;
    let mut events = vec![
        pointer_moved(start),
        pointer_button(start, egui::PointerButton::Primary, true),
    ];
    for _ in 0..8 {
        y += step;
        events.push(pointer_moved(egui::pos2(start.x, y)));
    }
    events.push(press(egui::Key::D, Some(egui::Key::D)));
    n11a_reset_counts(&mut app);
    app.process_early_input(&events, ms(1), &ctx);
    let target = app.mpr.as_ref().unwrap().view.nearest_voxel();
    assert_eq!(target[0], start_voxel[0] + 2);
    let mpr = app.mpr.as_ref().unwrap();
    assert_eq!(mpr.plane_builds, [0, 1, 0]);
    let tool = app.active_tool.as_ref().expect("cross ruler active");
    assert_eq!(tool.kind, ToolKind::CrossRuler);
    assert_eq!(Some(tool.key), app.current_frame_key());
    let expected_geometry = app
        .mpr
        .as_ref()
        .unwrap()
        .view
        .oblique_plane(MprProjection::Sagittal)
        .expect("sagittal plane")
        .identity();
    assert_eq!(
        tool.key,
        FrameKey::Mpr {
            generation: 0,
            series: 0,
            geometry: expected_geometry,
        }
    );
    assert_eq!(
        app.mpr
            .as_ref()
            .unwrap()
            .view
            .plane_index(MprProjection::Sagittal),
        target[0]
    );

    if let Some(mpr) = app.mpr.as_mut() {
        assert!(mpr.view.scroll_active(1, 1));
    }
    app.process_early_input(&[press(egui::Key::F5, Some(egui::Key::F5))], ms(2), &ctx);
    assert!(app.mpr.is_none());
    assert!(app.mpr_pending.is_none());
    assert!(matches!(app.state, ViewState::Picker));
}

#[test]
fn n11b_texture_reuse_dirty_updates_and_invisible_pane_headless() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([12, 8, 6], [0.6, 0.8, 1.25]);
    let mut app = n11a_app(&ctx, "kddv-test-n11b-texture", &synthetic, 2, true);
    let ids = mpr_texture_ids(&app);
    let sagittal = MprProjection::Sagittal;
    let axial = MprProjection::Axial;
    let coronal = MprProjection::Coronal;

    // A window that keeps neighboring planes distinguishable in gray bytes.
    // Ставим её через штатный вход (manual_window): прямой
    // apply_window_to_views не обновляет текущее окно, и пересобранная
    // после прокрутки панель получила бы прежние значения.
    assert!(app.apply_manual_window(WindowValues::new(400, 1400).unwrap()));
    let window_updates = capture_mpr_texture_updates(&ctx, &mut app, &ids);
    assert_eq!(window_updates.len(), 3);
    for (id, delta) in &window_updates {
        assert!(ids.contains(id));
        assert!(delta.pos.is_none());
    }
    assert_eq!(mpr_texture_ids(&app), ids);
    n11a_reset_counts(&mut app);

    let old_gray = gray_image(
        &app.mpr.as_ref().unwrap().panes[sagittal.index()]
            .as_ref()
            .unwrap()
            .frame,
    );
    {
        let mpr = app.mpr.as_mut().unwrap();
        let current = mpr.view.plane_index(sagittal);
        let dimension = mpr.view.plane_dimension(sagittal);
        let (direction, steps) = if current + 4 < dimension {
            (1, 4u32)
        } else if current >= 4 {
            (-1, 4u32)
        } else {
            (1, (dimension - 1 - current) as u32)
        };
        assert!(steps > 0);
        assert!(mpr.view.scroll_active(direction, steps));
    }
    app.flush_mpr_target();
    {
        let mpr = app.mpr.as_ref().unwrap();
        assert_eq!(mpr.plane_builds, [0, 1, 0]);
        let pane = mpr.panes[sagittal.index()].as_ref().unwrap();
        assert_eq!(pane.texture.as_ref().unwrap().id(), ids[sagittal.index()]);
        assert!(pane.texture_dirty);
        assert_eq!(
            mpr.panes[axial.index()]
                .as_ref()
                .unwrap()
                .texture
                .as_ref()
                .unwrap()
                .id(),
            ids[axial.index()]
        );
        assert_eq!(
            mpr.panes[coronal.index()]
                .as_ref()
                .unwrap()
                .texture
                .as_ref()
                .unwrap()
                .id(),
            ids[coronal.index()]
        );
    }
    let updates = capture_mpr_texture_updates(&ctx, &mut app, &ids);
    assert_eq!(
        updates.len(),
        1,
        "only the changed visible panel is uploaded"
    );
    assert_eq!(updates[0].0, ids[sagittal.index()]);
    assert!(updates[0].1.pos.is_none());
    let pane = app.mpr.as_ref().unwrap().panes[sagittal.index()]
        .as_ref()
        .unwrap();
    let new_gray = gray_image(&pane.frame);
    assert_ne!(old_gray, new_gray);
    assert!(updates[0].1.image == egui::ImageData::from(new_gray));
    assert!(!pane.texture_dirty);
    assert_eq!(app.mpr.as_ref().unwrap().texture_loads, [0, 1, 0]);
    assert_eq!(mpr_texture_ids(&app), ids);

    let no_updates = capture_mpr_texture_updates(&ctx, &mut app, &ids);
    assert!(no_updates.is_empty());
    assert_eq!(app.mpr.as_ref().unwrap().texture_loads, [0, 1, 0]);
    assert!(!app.apply_window_to_views(WindowSlot::One, WindowValues::new(400, 1400).unwrap(),));
    assert!(capture_mpr_texture_updates(&ctx, &mut app, &ids).is_empty());
    assert_eq!(app.mpr.as_ref().unwrap().plane_builds, [0, 1, 0]);

    // Collapse to the active sagittal pane; axial and coronal are hidden.
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(5), &ctx);
    assert!(!app.mpr.as_ref().unwrap().layout.is_triptych());
    assert!(app.apply_window_to_views(WindowSlot::One, WindowValues::new(500, 1400).unwrap(),));
    n11a_reset_counts(&mut app);
    let hidden_updates = capture_mpr_texture_updates(&ctx, &mut app, &ids);
    assert_eq!(hidden_updates.len(), 1);
    assert_eq!(hidden_updates[0].0, ids[sagittal.index()]);
    {
        let mpr = app.mpr.as_ref().unwrap();
        assert_eq!(mpr.texture_loads, [0, 1, 0]);
        assert!(!mpr.panes[sagittal.index()].as_ref().unwrap().texture_dirty);
        assert!(mpr.panes[axial.index()].as_ref().unwrap().texture_dirty);
        assert!(mpr.panes[coronal.index()].as_ref().unwrap().texture_dirty);
    }
    assert_eq!(mpr_texture_ids(&app), ids);

    n11a_reset_counts(&mut app);
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(6), &ctx);
    assert!(app.mpr.as_ref().unwrap().layout.is_triptych());
    let expanded_updates = capture_mpr_texture_updates(&ctx, &mut app, &ids);
    assert_eq!(expanded_updates.len(), 2);
    assert!(expanded_updates
        .iter()
        .any(|(id, _)| *id == ids[axial.index()]));
    assert!(expanded_updates
        .iter()
        .any(|(id, _)| *id == ids[coronal.index()]));
    assert!(!expanded_updates
        .iter()
        .any(|(id, _)| *id == ids[sagittal.index()]));
    let mpr = app.mpr.as_ref().unwrap();
    assert_eq!(mpr.texture_loads, [1, 0, 1]);
    for (id, delta) in expanded_updates {
        let projection = MprProjection::ALL
            .into_iter()
            .find(|projection| ids[projection.index()] == id)
            .unwrap();
        let pane = mpr.panes[projection.index()].as_ref().unwrap();
        let expected: egui::ImageData = gray_image(&pane.frame).into();
        assert!(delta.image == expected, "{projection:?}");
        assert!(!pane.texture_dirty);
    }
    assert_eq!(mpr_texture_ids(&app), ids);
}

#[test]
fn n11c_mpr_texture_failure_restores_exact_source_and_next_step() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([5, 4, 4], [0.6, 0.8, 1.25]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n11c-failure", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, true, 0, loader);

    // 2D on A: slice 0, Im 4, with a fixed measurement bound to A's key.
    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d], ms(0), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(1), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(2), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(3),
        &ctx,
    );
    let a_key = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 0,
    };
    assert_eq!(app.current_frame_key(), Some(a_key));
    assert_eq!(app.measurements.get(a_key).len(), 1);
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Серия 1/1 · Срез 1/4 · Im 4")
    );
    assert_eq!(
        app.current_image_ref().unwrap().hu(),
        synthetic.slice_hu(0).as_slice()
    );

    enter_mpr(&mut app, &ctx);
    press_tab(&mut app, &ctx, 10);
    press_tab(&mut app, &ctx, 11);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    // Move the MPR common point to B (slice 1, reverse Im 3) without decoding.
    app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(20), &ctx);
    app.process_early_input(&[release_key(egui::Key::K)], ms(21), &ctx);
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Аксиал 2/4 · Исх. срез 2/4 · Im 3")
    );
    if let ViewState::Directory(directory) = &app.state {
        assert_eq!(directory.session.requested_position().slice, 1);
        assert_eq!(directory.session.shown().unwrap().position.slice, 1);
        // The cached 2D frame is still A while MPR is active: the exact bug setup.
        assert_eq!(
            directory.shown.as_ref().unwrap().frame.image().hu(),
            synthetic.slice_hu(0).as_slice()
        );
    }
    app.pointer_gesture = Some(PointerGesture::Scroll {
        last_y: 0.0,
        remainder: 1.0,
    });
    assert!(app.gestures.mpr_plane_mode());

    // Force a GPU texture-limit failure after the session logically moved to B.
    ctx.input_mut(|input| input.max_texture_side = 2);
    app.ensure_mpr_textures(&ctx);
    ctx.input_mut(|input| input.max_texture_side = 8192);
    assert!(app.mpr.is_none());
    assert!(app
        .mpr_notice
        .as_deref()
        .is_some_and(|message| message.contains("лимит GPU")));
    assert!(app.pointer_gesture.is_none());
    assert!(!app.gestures.mpr_plane_mode());
    assert!(app.active_tool.is_none());

    // A's measurement must not appear on B.
    assert!(app.prepare_tool_overlay().fixed.is_empty());
    let expected_b = synthetic.slice_hu(1);
    let restored = app.current_image_ref().expect("restored B frame");
    assert_eq!(restored.hu(), expected_b.as_slice());
    assert_eq!(restored.instance_number(), Some(3));
    assert_eq!(restored.pixel_spacing(), [0.8, 0.6]);
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Серия 1/1 · Срез 2/4 · Im 3")
    );
    assert_eq!(
        app.current_frame_key(),
        Some(FrameKey::Series {
            generation: 0,
            series: 0,
            slice: 1,
        })
    );
    if let ViewState::Directory(directory) = &app.state {
        let view = directory.shown.as_ref().expect("restored view");
        assert_eq!(view.frame.image().hu(), expected_b.as_slice());
        assert_eq!(view.frame.image().instance_number(), Some(3));
        assert_eq!(view.texture.resolution(), [5, 4]);
    }
    assert_eq!(
        app.camera,
        Camera::fit(restored.display_width(), restored.display_height())
    );

    // Next K starts from B -> C (slice 2), not from the stale A position.
    app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(30), &ctx);
    app.process_early_input(&[release_key(egui::Key::K)], ms(31), &ctx);
    assert_eq!(requested_position(&app).slice, 2);
    let outstanding = current_outstanding(&app).expect("decode C requested");
    // While C is pending the restored B frame and its own header stay consistent.
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Серия 1/1 · Срез 2/4 · Im 3")
    );
    app.finish_decode(
        &ctx,
        ms(32),
        DecodeResponse {
            generation: 0,
            id: outstanding,
            result: Ok(synthetic.image(2, 2)),
        },
    );
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Серия 1/1 · Срез 3/4 · Im 2")
    );
    assert_eq!(
        app.current_image_ref().unwrap().hu(),
        synthetic.slice_hu(2).as_slice()
    );

    // A decode failure on the next slice clears pixels and shows the error;
    // the following J continues from the failed target's position.
    app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(40), &ctx);
    app.process_early_input(&[release_key(egui::Key::K)], ms(41), &ctx);
    let failing = current_outstanding(&app).expect("decode D requested");
    app.finish_decode(
        &ctx,
        ms(42),
        DecodeResponse {
            generation: 0,
            id: failing,
            result: Err(LoadError::Corrupt),
        },
    );
    assert_eq!(app.current_info_prefix(), None);
    assert_eq!(app.current_image_ref(), None);
    if let ViewState::Directory(directory) = &app.state {
        assert!(directory.shown.is_none());
        assert!(directory.session.shown().is_none());
        assert_eq!(
            directory.session.error_message(),
            Some(LoadError::Corrupt.message())
        );
    }
    app.process_early_input(&[press(egui::Key::J, Some(egui::Key::J))], ms(50), &ctx);
    app.process_early_input(&[release_key(egui::Key::J)], ms(51), &ctx);
    assert_eq!(requested_position(&app).slice, 2);
    let recovered = current_outstanding(&app).expect("decode after failure");
    app.finish_decode(
        &ctx,
        ms(52),
        DecodeResponse {
            generation: 0,
            id: recovered,
            result: Ok(synthetic.image(2, 2)),
        },
    );
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Серия 1/1 · Срез 3/4 · Im 2")
    );
}

#[test]
fn n11c_mpr_failure_after_a_b_a_restores_a_and_measurement_keys() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([5, 4, 4], [0.6, 0.8, 1.25]);
    let mut frames = synthetic.frames(false);
    frames[0].instance_number = None;
    frames[1].instance_number = Some(7);
    frames[2].instance_number = Some(7);
    frames[3].instance_number = Some(3);
    let mut series = synthetic.series(false);
    series.frames = frames;
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n11c-aba", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_series(&ctx, &synthetic, vec![series], 0, loader);
    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d], ms(0), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(1), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(2), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(3),
        &ctx,
    );
    assert_eq!(app.prepare_tool_overlay().fixed.len(), 1);
    // A has no Im value; the label stays explicit and never invents one.
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Серия 1/1 · Срез 1/4 · Im —")
    );

    enter_mpr(&mut app, &ctx);
    press_tab(&mut app, &ctx, 10);
    press_tab(&mut app, &ctx, 11);
    app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(20), &ctx);
    app.process_early_input(&[release_key(egui::Key::K)], ms(21), &ctx);
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Аксиал 2/4 · Исх. срез 2/4 · Im 7")
    );
    // Return the common point from B to A, then fail preparation.
    app.process_early_input(&[press(egui::Key::J, Some(egui::Key::J))], ms(22), &ctx);
    app.process_early_input(&[release_key(egui::Key::J)], ms(23), &ctx);
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Аксиал 1/4 · Исх. срез 1/4 · Im —")
    );
    ctx.input_mut(|input| input.max_texture_side = 2);
    app.ensure_mpr_textures(&ctx);
    ctx.input_mut(|input| input.max_texture_side = 8192);
    assert!(app.mpr.is_none());
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Серия 1/1 · Срез 1/4 · Im —")
    );
    assert_eq!(
        app.current_image_ref().unwrap().hu(),
        synthetic.slice_hu(0).as_slice()
    );
    assert_eq!(app.current_image_ref().unwrap().instance_number(), None);
    let a_key = FrameKey::Series {
        generation: 0,
        series: 0,
        slice: 0,
    };
    assert_eq!(app.current_frame_key(), Some(a_key));
    assert_eq!(app.prepare_tool_overlay().fixed.len(), 1);
    assert_eq!(
        app.camera,
        Camera::fit(
            app.current_image_ref().unwrap().display_width(),
            app.current_image_ref().unwrap().display_height()
        )
    );
    // Repeated Im values stay tied to their own frames after decoding too.
    app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(24), &ctx);
    app.process_early_input(&[release_key(egui::Key::K)], ms(25), &ctx);
    let outstanding = current_outstanding(&app).expect("B after fallback");
    app.finish_decode(
        &ctx,
        ms(26),
        DecodeResponse {
            generation: 0,
            id: outstanding,
            result: Ok(synthetic.image_with_instance(1, Some(7))),
        },
    );
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Серия 1/1 · Срез 2/4 · Im 7")
    );
    app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(27), &ctx);
    app.process_early_input(&[release_key(egui::Key::K)], ms(28), &ctx);
    let outstanding = current_outstanding(&app).expect("C repeated Im");
    app.finish_decode(
        &ctx,
        ms(29),
        DecodeResponse {
            generation: 0,
            id: outstanding,
            result: Ok(synthetic.image_with_instance(2, Some(7))),
        },
    );
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Серия 1/1 · Срез 3/4 · Im 7")
    );
    // F5 still returns to the picker with MPR and measurements cleared.
    app.process_early_input(&[press(egui::Key::F5, Some(egui::Key::F5))], ms(40), &ctx);
    assert!(app.mpr.is_none());
    assert!(app.mpr_pending.is_none());
    assert!(app.measurements.is_empty());
    assert!(matches!(app.state, ViewState::Picker));
}

#[test]
fn n11c_series_switch_from_mpr_restores_consistent_frame_and_ignores_late_response() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([5, 4, 4], [0.6, 0.8, 1.25]);
    let first = synthetic.series(true);
    let mut second = synthetic.series(false);
    second.series_instance_uid = "series.2".into();
    second.series_number = Some(2);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n11c-series", || {}, synthetic.reader()).unwrap();
    let mut app = app_with_mpr_series(&ctx, &synthetic, vec![first, second], 0, loader);
    enter_mpr(&mut app, &ctx);
    press_tab(&mut app, &ctx, 10);
    press_tab(&mut app, &ctx, 11);
    app.process_early_input(&[press(egui::Key::K, Some(egui::Key::K))], ms(20), &ctx);
    app.process_early_input(&[release_key(egui::Key::K)], ms(21), &ctx);
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Аксиал 2/4 · Исх. срез 2/4 · Im 3")
    );
    let shift_period = key_event(
        egui::Key::Period,
        Some(egui::Key::Period),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_period], ms(30), &ctx);
    assert!(app.mpr.is_none());
    let requested = requested_position(&app);
    assert_eq!(requested.series, 1);
    assert_eq!(requested.slice, 0);
    // Until the new series decodes, the restored old-series B frame and its
    // own header remain paired; no stale A pixels under B's identity.
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Серия 1/2 · Срез 2/4 · Im 3")
    );
    assert_eq!(
        app.current_image_ref().unwrap().hu(),
        synthetic.slice_hu(1).as_slice()
    );
    let outstanding = current_outstanding(&app).expect("series 2 request");
    let stale_id = outstanding.saturating_sub(1).max(1);
    app.finish_decode(
        &ctx,
        ms(31),
        DecodeResponse {
            generation: 0,
            id: stale_id,
            result: Ok(synthetic.image(0, 4)),
        },
    );
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Серия 1/2 · Срез 2/4 · Im 3")
    );
    assert_eq!(
        app.current_image_ref().unwrap().hu(),
        synthetic.slice_hu(1).as_slice()
    );
    app.finish_decode(
        &ctx,
        ms(32),
        DecodeResponse {
            generation: 0,
            id: outstanding,
            result: Ok(synthetic.image_with_instance(0, Some(1))),
        },
    );
    assert_eq!(
        app.current_info_prefix().as_deref(),
        Some("Серия 2/2 · Срез 1/4 · Im 1")
    );
    assert_eq!(
        app.current_image_ref().unwrap().hu(),
        synthetic.slice_hu(0).as_slice()
    );
}

#[test]
#[ignore]
fn n11a_large_synthetic_batch_builds_and_timing() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([512, 512, 341], [0.6, 0.8, 1.25]);
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n11a-large-probe", || {}, synthetic.reader())
            .unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 170, loader);
    enter_mpr(&mut app, &ctx);
    app.ensure_mpr_textures(&ctx);
    // Sagittal active, single panel. Threshold is 2 logical points.
    let geometry = app.view_geometry.expect("geometry");
    let start = geometry.area.center();
    let mut times = Vec::new();
    for sample in 0..5 {
        let direction = if sample % 2 == 0 { 1.0 } else { -1.0 };
        let mut events = vec![
            pointer_moved(start),
            pointer_button(start, egui::PointerButton::Primary, true),
        ];
        let mut y = start.y;
        // 20 moves × 4 points = 80 points, 40 steps.
        for _ in 0..20 {
            y += 4.0 * direction;
            events.push(pointer_moved(egui::pos2(start.x, y)));
        }
        n11a_reset_counts(&mut app);
        let started = std::time::Instant::now();
        app.process_early_input(&events, ms(2 + sample), &ctx);
        app.ensure_mpr_textures(&ctx);
        let elapsed = started.elapsed();
        let mpr = app.mpr.as_ref().unwrap();
        times.push(elapsed.as_micros());
        assert_eq!(mpr.plane_builds, [0, 1, 0], "sample {sample}");
        assert_eq!(mpr.texture_loads, [0, 1, 0], "sample {sample}");
        println!(
            "N11A_LARGE sample={sample} events={} builds={:?} loads={:?} voxel={:?} info={} elapsed_us={}",
            events.len(),
            mpr.plane_builds,
            mpr.texture_loads,
            mpr.view.nearest_voxel(),
            app.current_info_prefix().unwrap(),
            elapsed.as_micros()
        );
    }
    let mut sorted = times.clone();
    sorted.sort_unstable();
    println!("N11A_LARGE samples_us={times:?} sorted_us={sorted:?}");
}

#[test]
fn n11d_space_fits_single_mpr_camera_and_preserves_point_info_and_other_cameras() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([6, 5, 4], [0.5, 0.7, 1.25]);
    let mut app = n11a_app(&ctx, "kddv-test-n11d-single", &synthetic, 2, false);
    {
        let pane = app.mpr.as_ref().unwrap().active_pane().expect("pane");
        let width = pane.frame.image().display_width();
        let height = pane.frame.image().display_height();
        let area = app.view_geometry.unwrap().area;
        app.view_geometry = Some(ViewGeometry {
            area,
            image_width: width,
            image_height: height,
        });
    }
    let pane_image = app.current_image_ref().unwrap().clone();
    let fit = Camera::fit(pane_image.display_width(), pane_image.display_height());
    let point = app.mpr.as_ref().unwrap().view.point_patient();
    let voxel = app.mpr.as_ref().unwrap().view.nearest_voxel();
    let info = app.current_info_prefix().unwrap();
    let slot = app.window_slot;
    let session_slice = match &app.state {
        ViewState::Directory(directory) => directory.session.shown().unwrap().position.slice,
        _ => panic!("directory"),
    };
    let cameras_before = app.mpr.as_ref().unwrap().cameras;
    assert!(app.zoom_camera(1, 4));
    assert!(app.pan_camera(1, 1, 2));
    assert_ne!(app.camera, fit);

    let space = [press(egui::Key::Space, Some(egui::Key::Space))];
    app.process_early_input(&space, ms(10), &ctx);
    assert_eq!(app.camera, fit);
    {
        let mpr = app.mpr.as_ref().unwrap();
        let active = mpr.active_projection();
        assert_eq!(mpr.cameras[active.index()], fit);
        for projection in MprProjection::ALL {
            if projection != active {
                assert_eq!(
                    mpr.cameras[projection.index()],
                    cameras_before[projection.index()],
                    "{projection:?}"
                );
            }
        }
    }
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
    assert_eq!(app.mpr.as_ref().unwrap().view.nearest_voxel(), voxel);
    assert_eq!(app.current_info_prefix().unwrap(), info);
    assert_eq!(app.window_slot, slot);
    if let ViewState::Directory(directory) = &app.state {
        assert_eq!(
            directory.session.shown().unwrap().position.slice,
            session_slice
        );
    }
    assert_eq!(
        app.current_image_ref().unwrap().hu(),
        pane_image.hu(),
        "Space must not reread or rebuild the shown plane"
    );

    // The fitted active camera survives projection cycling in a single pane.
    press_tab(&mut app, &ctx, 11);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Coronal
    );
    press_tab(&mut app, &ctx, 12);
    press_tab(&mut app, &ctx, 13);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    assert_eq!(app.camera, fit);
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
    assert_eq!(app.current_info_prefix().unwrap(), info);
}

#[test]
fn n11d_space_fits_only_active_triptych_camera_and_keeps_it_after_focus_change() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([6, 5, 4], [0.5, 0.7, 1.25]);
    let mut app = n11a_app(&ctx, "kddv-test-n11d-triptych", &synthetic, 2, true);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    let panel_image_wh = |app: &KddvApp, projection: MprProjection| {
        let mpr = app.mpr.as_ref().unwrap();
        let pane = mpr.pane_for(projection).expect("pane");
        (
            pane.frame.image().display_width(),
            pane.frame.image().display_height(),
        )
    };
    let (sag_w, sag_h) = panel_image_wh(&app, MprProjection::Sagittal);
    let (axial_w, axial_h) = panel_image_wh(&app, MprProjection::Axial);
    let (cor_w, cor_h) = panel_image_wh(&app, MprProjection::Coronal);
    let sag_fit = Camera::fit(sag_w, sag_h);
    let axial_fit = Camera::fit(axial_w, axial_h);
    let cor_fit = Camera::fit(cor_w, cor_h);

    // Move the sagittal camera, then focus the axial panel and move it too.
    assert!(app.zoom_camera(1, 4));
    assert!(app.pan_camera(1, -1, 2));
    let sag_moved = app.camera;
    assert_ne!(sag_moved, sag_fit);
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(1), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(2), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    assert_eq!(app.camera, axial_fit);
    assert!(app.zoom_camera(1, 3));
    assert!(app.pan_camera(0, 1, 2));
    assert_ne!(app.camera, axial_fit);
    let cor_camera = app.mpr.as_ref().unwrap().cameras[MprProjection::Coronal.index()];
    assert_eq!(cor_camera, cor_fit);

    let point = app.mpr.as_ref().unwrap().view.point_patient();
    let voxel = app.mpr.as_ref().unwrap().view.nearest_voxel();
    let info = app.current_info_prefix().unwrap();
    let space = [press(egui::Key::Space, Some(egui::Key::Space))];
    app.process_early_input(&space, ms(10), &ctx);
    assert_eq!(app.camera, axial_fit);
    {
        let mpr = app.mpr.as_ref().unwrap();
        assert_eq!(mpr.cameras[MprProjection::Axial.index()], axial_fit);
        assert_eq!(mpr.cameras[MprProjection::Sagittal.index()], sag_moved);
        assert_eq!(mpr.cameras[MprProjection::Coronal.index()], cor_fit);
    }
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
    assert_eq!(app.mpr.as_ref().unwrap().view.nearest_voxel(), voxel);
    assert_eq!(app.current_info_prefix().unwrap(), info);
    assert_eq!(
        app.mpr.as_ref().unwrap().layout,
        kddv_native::mpr_view::MprLayout::Triptych
    );

    // Switching focus restores each panel's own camera, including the fit.
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(11), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(12), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    assert_eq!(app.camera, sag_moved);
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(13), &ctx);
    app.process_early_input(&[release_key(egui::Key::H)], ms(14), &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    assert_eq!(
        app.camera, axial_fit,
        "fitted active camera must survive panel focus change"
    );

    // Repeating Space on an already fitted panel changes nothing and leaves
    // no old camera gesture scheduled.
    app.process_early_input(&space, ms(15), &ctx);
    assert_eq!(app.camera, axial_fit);
    {
        let mpr = app.mpr.as_ref().unwrap();
        assert_eq!(mpr.cameras[MprProjection::Axial.index()], axial_fit);
        assert_eq!(mpr.cameras[MprProjection::Sagittal.index()], sag_moved);
        assert_eq!(mpr.cameras[MprProjection::Coronal.index()], cor_fit);
    }
    assert!(!app.gestures.is_active());
    assert!(app.auto_scroll_step(ms(200)).is_none());
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
    assert_eq!(app.current_info_prefix().unwrap(), info);
}

#[test]
fn n11f_budget_failure_message_and_f5_release_panel_volume() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([5, 4, 4], [0.6, 0.8, 1.25]);
    let reads = Arc::new(AtomicUsize::new(0));
    let read_counter = Arc::clone(&reads);
    let base = synthetic.reader();
    let reader: FrameReader = Arc::new(move |frame, cancel| {
        read_counter.fetch_add(1, Ordering::SeqCst);
        base(frame, cancel)
    });
    let tiny: MemorySource = Arc::new(|| MemorySnapshot {
        available_bytes: Some(kddv_native::memory::MIN_OS_UI_RESERVE_BYTES),
        ..Default::default()
    });
    let loader =
        MprLoader::spawn_with_resources("kddv-test-n11f-ui-budget", || {}, reader, tiny).unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 1, loader);
    press_tab(&mut app, &ctx, 1);
    assert!(!wait_for_mpr(&mut app, &ctx));
    assert!(app.mpr.is_none());
    assert!(matches!(app.state, ViewState::Directory(_)));
    let notice = app.mpr_notice.as_deref().expect("budget notice");
    assert!(notice.contains("MPR недоступна"));
    assert!(notice.contains("планирование"));
    assert!(notice.contains("нужно не менее"));
    assert!(notice.contains("бюджет 0 МиБ"));
    assert_eq!(reads.load(Ordering::SeqCst), 0);

    let memory_calls = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&memory_calls);
    let enough: MemorySource = Arc::new(move || {
        calls.fetch_add(1, Ordering::SeqCst);
        MemorySnapshot {
            available_bytes: Some(2 * kddv_native::memory::FALLBACK_BUDGET_BYTES),
            ..Default::default()
        }
    });
    let loader = MprLoader::spawn_with_resources(
        "kddv-test-n11f-ui-ready",
        || {},
        synthetic.reader(),
        enough,
    )
    .unwrap();
    let mut app = app_with_mpr_loader(&ctx, &synthetic, false, 1, loader);
    enter_mpr(&mut app, &ctx);
    assert_eq!(memory_calls.load(Ordering::SeqCst), 1);
    let weak = Arc::downgrade(&app.mpr.as_ref().unwrap().view.volume);
    assert!(weak.upgrade().is_some());
    // Projection/layout/movement paths never resample the memory source.
    press_tab(&mut app, &ctx, 21);
    assert!(app.mpr.is_some());
    assert!(app.mpr_pending.is_none());
    assert_eq!(memory_calls.load(Ordering::SeqCst), 1);
    app.process_early_input(&[press(egui::Key::F5, Some(egui::Key::F5))], ms(20), &ctx);
    assert!(app.mpr.is_none());
    assert!(matches!(app.state, ViewState::Picker));
    assert!(
        weak.upgrade().is_none(),
        "F5 must drop panel and cache Arcs"
    );
}

#[test]
fn n11i0_masked_mpr_pane_texture_uses_background_and_window_cache() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([12, 8, 6], [0.6, 0.8, 1.25]);
    let mut app = n11a_app(&ctx, "kddv-test-n11i0-mask", &synthetic, 2, true);
    let sagittal = MprProjection::Sagittal;
    let ids = mpr_texture_ids(&app);
    let (projection, index, geometry, texture, columns, rows, spacing) = {
        let mpr = app.mpr.as_ref().expect("mpr");
        let pane = mpr.panes[sagittal.index()].as_ref().expect("pane");
        let image = pane.frame.image();
        (
            pane.projection,
            pane.index,
            pane.geometry,
            pane.texture.clone(),
            image.columns(),
            image.rows(),
            image.pixel_spacing(),
        )
    };
    let invalid = |column: usize, row: usize| (column + row) % 3 == 0;
    let mut hu = Vec::with_capacity(columns * rows);
    let mut valid = Vec::with_capacity(columns * rows);
    for row in 0..rows {
        for column in 0..columns {
            if invalid(column, row) {
                hu.push(f64::NAN);
                valid.push(false);
            } else {
                hu.push(if (column + row) % 2 == 0 {
                    0.0
                } else {
                    -1000.0
                });
                valid.push(true);
            }
        }
    }
    let mask = kddv_native::frame::CoverageMask::from_validity(columns * rows, |idx| valid[idx])
        .expect("mask");
    let image = kddv_native::frame::Image::new(columns, rows, spacing, hu)
        .expect("image")
        .with_coverage(mask)
        .expect("mask");
    let slot = WindowSlot::One;
    let values = WindowValues::new(400, 40).expect("window");
    app.mpr.as_mut().unwrap().panes[sagittal.index()] = Some(MprPane::from_image(
        projection, index, geometry, image, slot, values, texture,
    ));
    n11a_reset_counts(&mut app);
    let updates = capture_mpr_texture_updates(&ctx, &mut app, &ids);
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].0, ids[sagittal.index()]);
    assert_eq!(mpr_texture_ids(&app), ids);
    let pane_image = {
        let pane = app.mpr.as_ref().unwrap().panes[sagittal.index()]
            .as_ref()
            .unwrap();
        assert!(!pane.texture_dirty);
        assert!(pane.frame.image().coverage().is_some());
        gray_image(&pane.frame)
    };
    assert!(updates[0].1.image == egui::ImageData::from(pane_image.clone()));
    let background = [BACKGROUND.r(), BACKGROUND.g(), BACKGROUND.b()];
    let check_background = |image: &egui::ColorImage| {
        let pixels = image.pixels();
        assert_eq!(pixels.len(), columns * rows);
        for row in 0..rows {
            for column in 0..columns {
                let pixel = pixels[row * columns + column];
                if invalid(column, row) {
                    assert_eq!(
                        [pixel.r(), pixel.g(), pixel.b()],
                        background,
                        "uncovered pixel {column}/{row}"
                    );
                } else {
                    assert_eq!(pixel.r(), pixel.g());
                    assert_eq!(pixel.g(), pixel.b());
                }
            }
        }
    };
    check_background(&pane_image);

    let next_values = WindowValues::new(1200, -500).expect("window 2");
    assert!(app.apply_window_to_views(slot, next_values));
    let updates2 = capture_mpr_texture_updates(&ctx, &mut app, &ids);
    let sagittal_update = updates2
        .iter()
        .find(|(id, _)| *id == ids[sagittal.index()])
        .expect("sagittal texture update");
    let pane_image2 = {
        let pane = app.mpr.as_ref().unwrap().panes[sagittal.index()]
            .as_ref()
            .unwrap();
        assert!(!pane.texture_dirty);
        gray_image(&pane.frame)
    };
    assert!(sagittal_update.1.image == egui::ImageData::from(pane_image2.clone()));
    assert_ne!(pane_image, pane_image2);
    check_background(&pane_image2);
    assert_eq!(mpr_texture_ids(&app), ids);
}

fn n11i_sampled_image(z: usize, instance: Option<i64>) -> frame::Image {
    let mut hu = Vec::with_capacity(12);
    for row in 0..3 {
        for column in 0..4 {
            hu.push(1000.0 + z as f64 * 100.0 + row as f64 * 10.0 + column as f64);
        }
    }
    frame::Image::new(4, 3, [1.0, 1.0], hu)
        .expect("image")
        .with_instance_number(instance)
}

#[test]
fn n11i_ui_sampled_shifted_variable_series_tab_m_mask_im_and_restore() {
    let ctx = egui::Context::default();
    let depths = [0.0_f64, 1.0, 3.0, 5.0];
    let shifts_x = [0.0_f64, 0.15, 0.3, 0.45];
    let shifts_y = [0.0_f64, -0.15, -0.3, -0.45];
    let instances = [40_i64, 30, 20, 10];
    let frames: Vec<FrameRef> = (0..4)
        .map(|z| FrameRef {
            path: PathBuf::from(format!("s{z}.dcm")),
            source: FrameSource::File(PathBuf::from(format!("s{z}.dcm"))),
            sop_instance_uid: format!("sop.{z}"),
            instance_number: Some(instances[z]),
            projection_mm: depths[z],
            position: [10.0 + shifts_x[z], 20.0 + shifts_y[z], 30.0 + depths[z]],
            orientation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            pixel_spacing: [1.0, 1.0],
            rows: 3,
            columns: 4,
        })
        .collect();
    let series = Series {
        study_instance_uid: "study".into(),
        series_instance_uid: "series".into(),
        series_number: Some(1),
        frames: frames.clone(),
    };
    let reader: FrameReader = Arc::new(move |frame: &FrameRef, _cancel: &CancelFlag| {
        let z = frame
            .sop_instance_uid
            .trim_start_matches("sop.")
            .parse::<usize>()
            .expect("frame index");
        Ok(n11i_sampled_image(z, frame.instance_number))
    });
    let loader = MprLoader::spawn_with_reader("kddv-test-n11i-ui", || {}, reader).expect("loader");
    let mut app = directory_app_with_series(&[0]);
    app.mpr_loader = Some(loader);
    let catalog = Catalog {
        series: vec![series],
        skipped: 0,
    };
    let mut session = kddv_native::session::Session::new(catalog);
    let req = session.sync().expect("initial request");
    assert!(matches!(
        session.handle_response(
            DecodeResponse {
                generation: 0,
                id: req.id,
                result: Ok(n11i_sampled_image(0, Some(instances[0]))),
            },
            8192,
        ),
        ResponseOutcome::Shown { .. }
    ));
    assert!(session.navigate_slice(1));
    let req = session.sync().expect("next request");
    let shown_image = n11i_sampled_image(1, Some(instances[1]));
    assert!(matches!(
        session.handle_response(
            DecodeResponse {
                generation: 0,
                id: req.id,
                result: Ok(shown_image.clone()),
            },
            8192,
        ),
        ResponseOutcome::Shown { .. }
    ));
    let frame = FrameState::from_image_with_window(
        shown_image,
        WindowSlot::default(),
        default_window_values(WindowSlot::default()),
    );
    let width = frame.image().display_width();
    let height = frame.image().display_height();
    let texture = ctx.load_texture(
        "n11i-shown",
        gray_image(&frame),
        egui::TextureOptions::LINEAR,
    );
    app.state = ViewState::Directory(DirectoryView {
        session,
        shown: Some(LoadedView { frame, texture }),
        skipped: 0,
    });
    app.view_geometry = Some(ViewGeometry {
        area: egui::Rect::from_min_size(egui::pos2(10.0, 40.0), egui::vec2(800.0, 600.0)),
        image_width: width,
        image_height: height,
    });
    app.camera.reset_fit(width, height);
    app.camera_key = Some(CameraKey::Series {
        generation: 0,
        series: 0,
    });

    enter_mpr(&mut app, &ctx);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    let point = app.mpr.as_ref().unwrap().view.point_patient();
    let info = app.current_info_prefix().unwrap();
    assert!(info.contains("интерп."), "{info}");
    assert!(info.contains("Исх. срез 2/4 · Im 30"), "{info}");
    let (sagittal_image, sagittal_spacing, sagittal_point) = {
        let pane = app.mpr.as_ref().unwrap().active_pane().unwrap();
        (
            pane.frame.image().clone(),
            pane.frame.image().pixel_spacing(),
            app.mpr.as_ref().unwrap().view.point_patient(),
        )
    };
    let _ = sagittal_spacing;
    assert!(sagittal_image.coverage().is_some());
    assert_eq!(sagittal_point, point);
    let mut saw_uncovered = false;
    for row in 0..sagittal_image.rows() {
        for column in 0..sagittal_image.columns() {
            if !sagittal_image.is_pixel_covered(column, row) {
                saw_uncovered = true;
                assert!(sagittal_image.hu_at(column, row).is_none());
            }
        }
    }
    assert!(saw_uncovered);

    // Tab cycles through interpolated sections and the exact source frame,
    // keeping the patient point and the Im of the nearest actual source frame.
    for expected in [
        MprProjection::Coronal,
        MprProjection::Axial,
        MprProjection::Sagittal,
    ] {
        press_tab(&mut app, &ctx, 1);
        assert_eq!(app.mpr.as_ref().unwrap().view.active_projection(), expected);
        assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
        let info = app.current_info_prefix().unwrap();
        assert!(info.contains("Исх. срез 2/4 · Im 30"), "{info}");
        if expected == MprProjection::Axial {
            assert!(!info.contains("интерп."), "{info}");
        } else {
            assert!(info.contains("интерп."), "{info}");
        }
    }

    // M opens all three panels; the unshifted source frame has no mask while
    // reconstructed panels carry one.
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(5), &ctx);
    assert!(app.mpr.as_ref().unwrap().layout.is_triptych());
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
    let expected_depth_step = (depths[3] - depths[0]) / (depths.len() - 1) as f64;
    for projection in MprProjection::ALL {
        let pane = app
            .mpr
            .as_ref()
            .unwrap()
            .pane_for(projection)
            .unwrap_or_else(|| panic!("missing {projection:?} pane"));
        let spacing = pane.frame.image().pixel_spacing();
        if projection == MprProjection::Axial {
            assert_eq!(spacing, [1.0, 1.0], "{projection:?}");
            assert!(pane.frame.image().coverage().is_none());
        } else {
            assert!(
                (spacing[0] - expected_depth_step).abs() < 1e-12,
                "{projection:?}: {spacing:?}"
            );
            assert_eq!(spacing[1], 1.0, "{projection:?}");
            assert!(pane.frame.image().coverage().is_some(), "{projection:?}");
        }
    }
    app.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(6), &ctx);
    assert!(!app.mpr.as_ref().unwrap().layout.is_triptych());
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);

    // Crosshair visibility and measurement remain available on sampled panes.
    app.process_early_input(&[press(egui::Key::C, Some(egui::Key::C))], ms(7), &ctx);
    assert!(app.mpr.as_ref().unwrap().crosshair_visible);
    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d], ms(8), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(9), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(10), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(11),
        &ctx,
    );
    let key = app.current_frame_key().unwrap();
    assert!(matches!(key, FrameKey::Mpr { .. }));
    assert_eq!(app.measurements.get(key).len(), 1);

    // Restoring 2D after MPR uses the exact current source frame from the
    // compact store with its original spacing and pixels.
    app.mpr_scroll(1, 1);
    app.flush_mpr_target();
    assert!(app.restore_2d_from_mpr());
    assert_eq!(
        app.mpr.as_ref().unwrap().view.source_frame_index(&frames),
        Some(1)
    );
    let restored = shown_frame(&app).image();
    assert_eq!(restored.pixel_spacing(), [1.0, 1.0]);
    let expected = n11i_sampled_image(1, Some(instances[1]));
    assert_eq!(restored.columns(), expected.columns());
    assert_eq!(restored.rows(), expected.rows());
    for row in 0..restored.rows() {
        for column in 0..restored.columns() {
            assert_eq!(
                restored.hu_at(column, row).unwrap().to_bits(),
                expected.hu_at(column, row).unwrap().to_bits()
            );
        }
    }
}

fn n11k_info_source(info: &str) -> String {
    let position = info
        .find("Исх. срез")
        .unwrap_or_else(|| panic!("info has no source label: {info}"));
    info[position..].to_string()
}

fn n11k_assert_image_bits_equal(actual: &frame::Image, expected: &frame::Image) {
    assert_eq!(actual.columns(), expected.columns());
    assert_eq!(actual.rows(), expected.rows());
    assert_eq!(actual.pixel_spacing(), expected.pixel_spacing());
    assert_eq!(actual.hu().len(), expected.hu().len());
    for (a, b) in actual.hu().iter().zip(expected.hu().iter()) {
        assert_eq!(a.to_bits(), b.to_bits());
    }
}

fn n11k_tilt_deg(app: &KddvApp, projection: MprProjection) -> f64 {
    app.mpr
        .as_ref()
        .expect("mpr")
        .view
        .oblique_plane(projection)
        .expect("plane")
        .tilt_from_base_deg
}

#[test]
fn rotation_budget_counts_both_replacements_before_committing() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([8, 6, 6], [0.6, 0.8, 1.25]);
    let mut app = n11a_app(&ctx, "kddv-test-rotation-budget", &synthetic, 2, true);
    let slot = app.window_slot;
    let values = app.current_window_values();
    let mpr = app.mpr.as_mut().unwrap();
    let before = mpr.plane_keys;
    let resident = mpr.view.volume.bytes_used()
        + mpr
            .panes
            .iter()
            .flatten()
            .map(|p| p.frame.image().bytes_used())
            .sum::<usize>();
    assert!(mpr.view.rotate_active(37.0));
    let rotated = mpr.view.clone();
    let replacements: Vec<_> = MprProjection::ALL
        .into_iter()
        .filter(|&p| p != rotated.active_projection())
        .map(|p| rotated.oblique_plane(p).unwrap().sample_bytes().unwrap())
        .collect();
    let peak = resident + replacements.iter().sum::<usize>();
    mpr.budget_bytes = peak - 1;
    let failure = mpr.sync_frames(slot, values).unwrap_err();
    assert!(failure.preserved && failure.message.contains("обновление плоскостей"));
    assert_eq!(mpr.plane_keys, before);
    assert_eq!(mpr.plane_builds, [0; 3]);
    for p in MprProjection::ALL {
        assert_eq!(
            Some(mpr.view.oblique_plane(p).unwrap().identity()),
            before[p.index()]
        );
    }
    mpr.view = rotated;
    mpr.budget_bytes = peak;
    assert!(mpr.sync_frames(slot, values).is_ok());
    assert_eq!(mpr.plane_builds.iter().sum::<u64>(), 2);
}

#[test]
fn n11k_rotation_keys_repeat_reverse_accel_modal_focus_and_reset() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([8, 6, 6], [0.6, 0.8, 1.25]);
    let mut app = n11a_app(&ctx, "kddv-test-n11k-keys", &synthetic, 2, true);
    let active = app.mpr.as_ref().unwrap().view.active_projection();
    assert_eq!(active, MprProjection::Sagittal);
    let point = app.mpr.as_ref().unwrap().view.point_patient();
    let active_key = app
        .mpr
        .as_ref()
        .unwrap()
        .view
        .oblique_plane(active)
        .unwrap()
        .identity();
    let ids = mpr_texture_ids(&app);
    let cameras = app.mpr.as_ref().unwrap().cameras;
    let active_camera = app.camera;
    let info_before = app.current_info_prefix().unwrap();
    let source_before = n11k_info_source(&info_before);

    n11a_reset_counts(&mut app);
    app.process_early_input(
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(0),
        &ctx,
    );
    assert!(app.mpr.as_ref().unwrap().view.is_oblique());
    assert_eq!(app.mpr.as_ref().unwrap().view.active_projection(), active);
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
    assert_eq!(
        app.mpr
            .as_ref()
            .unwrap()
            .view
            .oblique_plane(active)
            .unwrap()
            .identity(),
        active_key
    );
    assert_eq!(app.mpr.as_ref().unwrap().cameras, cameras);
    assert_eq!(app.camera, active_camera);
    assert_eq!(app.mpr.as_ref().unwrap().plane_builds, [1, 0, 1]);
    app.ensure_mpr_textures(&ctx);
    assert_eq!(mpr_texture_ids(&app)[active.index()], ids[active.index()]);
    assert_eq!(app.mpr.as_ref().unwrap().texture_loads[active.index()], 0);
    assert!(n11k_info_source(&app.current_info_prefix().unwrap()) == source_before);
    let label_axial = app
        .mpr
        .as_ref()
        .unwrap()
        .view
        .projection_label(MprProjection::Axial);
    assert!(label_axial.contains("косая 1.0°"), "{label_axial}");
    assert!(label_axial.contains("интерп."), "{label_axial}");
    assert!(!app
        .mpr
        .as_ref()
        .unwrap()
        .view
        .projection_label(active)
        .contains("косая"));

    // Pressing H while R and L are held reverses immediately and returns to
    // the base basis; plain H must not switch the active MPR panel.
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(1), &ctx);
    assert_eq!(app.mpr.as_ref().unwrap().view.active_projection(), active);
    assert!(!app.mpr.as_ref().unwrap().view.is_oblique());
    assert_eq!(app.gestures.active_key(), Some(ViewerKey::H));
    app.process_early_input(&[release_key(egui::Key::H)], ms(2), &ctx);
    assert_eq!(app.gestures.active_key(), Some(ViewerKey::L));
    app.process_early_input(&[release_key(egui::Key::L)], ms(3), &ctx);
    assert!(!app.gestures.is_active());
    app.process_early_input(&[release_key(egui::Key::R)], ms(4), &ctx);
    assert!(!app.gestures.r_held());
    assert!(app.auto_scroll_step(ms(100)).is_none());

    // Hold repeats, A acceleration in-place and releasing A rebase cleanly.
    n11a_reset_counts(&mut app);
    app.process_early_input(
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(10),
        &ctx,
    );
    assert!((n11k_tilt_deg(&app, MprProjection::Axial) - 1.0).abs() < 1e-6);
    assert_eq!(app.auto_scroll_step(ms(24)), Some(ms(1)));
    assert_eq!(app.auto_scroll_step(ms(25)), Some(ms(15)));
    assert!((n11k_tilt_deg(&app, MprProjection::Axial) - 2.0).abs() < 1e-6);
    app.process_early_input(&[press(egui::Key::A, Some(egui::Key::A))], ms(26), &ctx);
    assert!(app.gestures.accelerated());
    assert_eq!(app.auto_scroll_step(ms(33)), Some(ms(1)));
    assert_eq!(app.auto_scroll_step(ms(34)), Some(ms(8)));
    assert!((n11k_tilt_deg(&app, MprProjection::Axial) - 3.0).abs() < 1e-6);
    app.process_early_input(&[release_key(egui::Key::A)], ms(35), &ctx);
    assert!(!app.gestures.accelerated());
    assert_eq!(app.auto_scroll_step(ms(49)), Some(ms(1)));
    assert_eq!(app.auto_scroll_step(ms(50)), Some(ms(15)));
    assert!((n11k_tilt_deg(&app, MprProjection::Axial) - 4.0).abs() < 1e-6);

    // Focus loss ends the gesture; late releases cannot add another step.
    app.process_early_input(&[egui::Event::WindowFocused(false)], ms(51), &ctx);
    assert!(!app.gestures.is_active());
    assert!(!app.gestures.r_held());
    assert!(app.auto_scroll_step(ms(200)).is_none());
    let tilt_after_focus = n11k_tilt_deg(&app, MprProjection::Axial);
    app.process_early_input(
        &[release_key(egui::Key::L), release_key(egui::Key::R)],
        ms(52),
        &ctx,
    );
    assert!((n11k_tilt_deg(&app, MprProjection::Axial) - tilt_after_focus).abs() < 1e-9);

    // Modals swallow R/H/L; closing and releasing them does not rotate.
    app.process_early_input(&[press(egui::Key::F12, Some(egui::Key::F12))], ms(60), &ctx);
    assert!(app.settings_modal.is_some());
    app.process_early_input(
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(61),
        &ctx,
    );
    assert!(!app.gestures.r_held());
    assert!((n11k_tilt_deg(&app, MprProjection::Axial) - tilt_after_focus).abs() < 1e-9);
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(62),
        &ctx,
    );
    app.process_early_input(
        &[release_key(egui::Key::L), release_key(egui::Key::R)],
        ms(63),
        &ctx,
    );
    assert!((n11k_tilt_deg(&app, MprProjection::Axial) - tilt_after_focus).abs() < 1e-9);

    // Shift+R resets the orientation once and does not leave a hold behind.
    app.process_early_input(
        &[key_event(
            egui::Key::R,
            Some(egui::Key::R),
            true,
            egui::Modifiers::SHIFT,
        )],
        ms(70),
        &ctx,
    );
    assert!(!app.mpr.as_ref().unwrap().view.is_oblique());
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point);
    assert_eq!(app.mpr.as_ref().unwrap().view.active_projection(), active);
    assert!(n11k_tilt_deg(&app, MprProjection::Axial).abs() < 1e-9);
    assert!(!app.gestures.r_held());
    app.process_early_input(&[release_key(egui::Key::R)], ms(71), &ctx);
    assert!(app.auto_scroll_step(ms(300)).is_none());
    assert!(n11k_info_source(&app.current_info_prefix().unwrap()) == source_before);
}

#[test]
fn n11k_triptych_and_single_share_rotated_hu_lines_labels_and_local_moves() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([8, 6, 6], [0.6, 0.8, 1.25]);
    let mut trip = n11a_app(&ctx, "kddv-test-n11k-trip", &synthetic, 2, true);
    let mut single = n11a_app(&ctx, "kddv-test-n11k-single", &synthetic, 2, false);
    let active = MprProjection::Sagittal;
    assert_eq!(trip.mpr.as_ref().unwrap().view.active_projection(), active);
    assert_eq!(
        single.mpr.as_ref().unwrap().view.active_projection(),
        active
    );
    let point = trip.mpr.as_ref().unwrap().view.point_patient();
    assert_eq!(single.mpr.as_ref().unwrap().view.point_patient(), point);
    let source_before = n11k_info_source(&trip.current_info_prefix().unwrap());
    let active_key = trip
        .mpr
        .as_ref()
        .unwrap()
        .view
        .oblique_plane(active)
        .unwrap()
        .identity();
    let cameras_before = trip.mpr.as_ref().unwrap().cameras;
    let single_camera_before = single.camera;

    n11a_reset_counts(&mut trip);
    n11a_reset_counts(&mut single);
    assert!(trip.mpr_rotate(1, 10));
    assert!(single.mpr_rotate(1, 10));
    trip.flush_mpr_target();
    single.flush_mpr_target();
    trip.ensure_mpr_textures(&ctx);
    assert_eq!(trip.mpr.as_ref().unwrap().plane_builds, [1, 0, 1]);
    assert_eq!(single.mpr.as_ref().unwrap().plane_builds, [0, 0, 0]);
    assert_eq!(trip.mpr.as_ref().unwrap().cameras, cameras_before);
    assert_eq!(single.camera, single_camera_before);
    assert_eq!(trip.mpr.as_ref().unwrap().view.point_patient(), point);
    assert_eq!(single.mpr.as_ref().unwrap().view.point_patient(), point);
    assert_eq!(
        trip.mpr
            .as_ref()
            .unwrap()
            .view
            .oblique_plane(active)
            .unwrap()
            .identity(),
        active_key
    );
    assert!(n11k_info_source(&trip.current_info_prefix().unwrap()).contains(&source_before));

    let label_axial = trip
        .mpr
        .as_ref()
        .unwrap()
        .view
        .projection_label(MprProjection::Axial);
    assert!(label_axial.contains("косая 10.0°"), "{label_axial}");
    assert!(label_axial.contains("интерп."), "{label_axial}");
    let label_active = trip.mpr.as_ref().unwrap().view.projection_label(active);
    assert!(!label_active.contains("косая"), "{label_active}");

    let trip_active_image = trip
        .mpr
        .as_ref()
        .unwrap()
        .active_pane()
        .unwrap()
        .frame
        .image()
        .clone();
    let single_active_image = single
        .mpr
        .as_ref()
        .unwrap()
        .active_pane()
        .unwrap()
        .frame
        .image()
        .clone();
    n11k_assert_image_bits_equal(&trip_active_image, &single_active_image);
    for projection in MprProjection::ALL {
        assert_eq!(
            trip.mpr
                .as_ref()
                .unwrap()
                .view
                .intersection_pixel_lines(projection),
            single
                .mpr
                .as_ref()
                .unwrap()
                .view
                .intersection_pixel_lines(projection),
            "{projection:?}"
        );
        if projection != active {
            let expected = trip
                .mpr
                .as_ref()
                .unwrap()
                .view
                .oblique_plane_image(projection, &CancelFlag::new())
                .unwrap();
            let pane = trip.mpr.as_ref().unwrap().pane_for(projection).unwrap();
            n11k_assert_image_bits_equal(pane.frame.image(), &expected);
        }
    }

    // Tab and M change the view without resetting the orientation.
    let keys_before = MprProjection::ALL.map(|projection| {
        trip.mpr
            .as_ref()
            .unwrap()
            .view
            .oblique_plane(projection)
            .unwrap()
            .identity()
    });
    press_tab(&mut trip, &ctx, 10);
    assert_eq!(
        trip.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Coronal
    );
    assert_eq!(
        MprProjection::ALL.map(|projection| {
            trip.mpr
                .as_ref()
                .unwrap()
                .view
                .oblique_plane(projection)
                .unwrap()
                .identity()
        }),
        keys_before
    );
    trip.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(11), &ctx);
    assert!(!trip.mpr.as_ref().unwrap().layout.is_triptych());
    trip.process_early_input(&[press(egui::Key::M, Some(egui::Key::M))], ms(12), &ctx);
    assert!(trip.mpr.as_ref().unwrap().layout.is_triptych());

    // Sequential rotation from a second panel makes a double oblique and
    // only rebuilds the two planes that actually changed.
    trip.mpr_activate_panel(MprProjection::Axial);
    assert_eq!(
        trip.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    let axial_key_before = trip
        .mpr
        .as_ref()
        .unwrap()
        .view
        .oblique_plane(MprProjection::Axial)
        .unwrap()
        .identity();
    let sagittal_key_before = trip
        .mpr
        .as_ref()
        .unwrap()
        .view
        .oblique_plane(MprProjection::Sagittal)
        .unwrap()
        .identity();
    let cameras_before_second = trip.mpr.as_ref().unwrap().cameras;
    n11a_reset_counts(&mut trip);
    assert!(trip.mpr_rotate(1, 20));
    trip.flush_mpr_target();
    trip.ensure_mpr_textures(&ctx);
    assert_eq!(trip.mpr.as_ref().unwrap().plane_builds, [0, 1, 1]);
    assert_eq!(trip.mpr.as_ref().unwrap().cameras, cameras_before_second);
    assert_eq!(
        trip.mpr
            .as_ref()
            .unwrap()
            .view
            .oblique_plane(MprProjection::Axial)
            .unwrap()
            .identity(),
        axial_key_before
    );
    assert_ne!(
        trip.mpr
            .as_ref()
            .unwrap()
            .view
            .oblique_plane(MprProjection::Sagittal)
            .unwrap()
            .identity(),
        sagittal_key_before
    );
    assert!(trip
        .mpr
        .as_ref()
        .unwrap()
        .view
        .projection_label(MprProjection::Axial)
        .contains("косая"));
    assert!(trip
        .mpr
        .as_ref()
        .unwrap()
        .view
        .projection_label(MprProjection::Sagittal)
        .contains("косая"));
    assert_eq!(
        n11k_info_source(&trip.current_info_prefix().unwrap()),
        source_before
    );

    // Zoom, Space, J/K, wheel and LMB drag all work in the panel's local
    // physical basis without changing the orientation.
    let (_, active_geometry, _) = render_triptych(&ctx, &mut trip, egui::vec2(900.0, 720.0));
    trip.view_geometry = Some(active_geometry.expect("active panel geometry"));
    let orientation_before_ops = trip.mpr.as_ref().unwrap().view.orientation().cloned();
    assert!(trip.zoom_camera(1, 2));
    let fit = Camera::fit(
        trip.mpr
            .as_ref()
            .unwrap()
            .active_pane()
            .unwrap()
            .frame
            .image()
            .display_width(),
        trip.mpr
            .as_ref()
            .unwrap()
            .active_pane()
            .unwrap()
            .frame
            .image()
            .display_height(),
    );
    trip.process_early_input(
        &[press(egui::Key::Space, Some(egui::Key::Space))],
        ms(40),
        &ctx,
    );
    assert_eq!(trip.camera, fit);
    let local = trip
        .mpr
        .as_ref()
        .unwrap()
        .view
        .oblique_plane(MprProjection::Axial)
        .unwrap();
    let point_before_wheel = trip.mpr.as_ref().unwrap().view.point_patient();
    trip.process_early_input(&[wheel(-1.0, egui::Modifiers::NONE)], ms(41), &ctx);
    let point_after_wheel = trip.mpr.as_ref().unwrap().view.point_patient();
    let delta_wheel = [
        point_after_wheel[0] - point_before_wheel[0],
        point_after_wheel[1] - point_before_wheel[1],
        point_after_wheel[2] - point_before_wheel[2],
    ];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    assert!(dot(delta_wheel, local.normal) > 1e-9);
    assert!(dot(delta_wheel, local.column_dir).abs() < 1e-9);
    assert!(dot(delta_wheel, local.row_dir).abs() < 1e-9);
    // J returns along the same local normal.
    trip.process_early_input(&[press(egui::Key::J, Some(egui::Key::J))], ms(42), &ctx);
    trip.process_early_input(&[release_key(egui::Key::J)], ms(43), &ctx);
    let point_after_j = trip.mpr.as_ref().unwrap().view.point_patient();
    let delta_j = [
        point_after_j[0] - point_after_wheel[0],
        point_after_j[1] - point_after_wheel[1],
        point_after_j[2] - point_after_wheel[2],
    ];
    assert!(dot(delta_j, local.normal) < -1e-9);
    assert!(dot(delta_j, local.column_dir).abs() < 1e-9);
    assert!(dot(delta_j, local.row_dir).abs() < 1e-9);

    let geometry = trip.view_geometry.expect("geometry");
    let start = geometry.area.center();
    let slice_count = trip
        .mpr
        .as_ref()
        .unwrap()
        .view
        .plane_dimension(MprProjection::Axial);
    let threshold = slice_drag_threshold(f64::from(geometry.area.height()), slice_count) as f32;
    let end = start + egui::vec2(0.0, threshold + 2.0);
    let point_before_drag = trip.mpr.as_ref().unwrap().view.point_patient();
    trip.process_pointer_events(
        &[
            pointer_moved(start),
            pointer_button(start, egui::PointerButton::Primary, true),
            pointer_moved(end),
            pointer_button(end, egui::PointerButton::Primary, false),
        ],
        ms(44),
    );
    trip.flush_mpr_target();
    let point_after_drag = trip.mpr.as_ref().unwrap().view.point_patient();
    let delta_drag = [
        point_after_drag[0] - point_before_drag[0],
        point_after_drag[1] - point_before_drag[1],
        point_after_drag[2] - point_before_drag[2],
    ];
    assert!(dot(delta_drag, local.normal) > 1e-9);
    assert!(dot(delta_drag, local.column_dir).abs() < 1e-9);
    assert!(dot(delta_drag, local.row_dir).abs() < 1e-9);
    assert_eq!(
        trip.mpr.as_ref().unwrap().view.orientation().cloned(),
        orientation_before_ops
    );
}

#[test]
fn n11l_measurements_remain_on_unchanged_active_plane_and_d_tool_keeps_priority() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([8, 6, 6], [0.6, 0.8, 1.25]);
    let mut app = n11a_app(&ctx, "kddv-test-n11k-measure", &synthetic, 2, false);
    let active = app.mpr.as_ref().unwrap().view.active_projection();
    let before_image = app
        .mpr
        .as_ref()
        .unwrap()
        .active_pane()
        .unwrap()
        .frame
        .image()
        .clone();
    let before_source = n11k_info_source(&app.current_info_prefix().unwrap());
    let lines_before = app
        .mpr
        .as_ref()
        .unwrap()
        .view
        .intersection_pixel_lines(active)
        .expect("base lines");
    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d], ms(0), &ctx);
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(1), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(2), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(3),
        &ctx,
    );
    let key = app.current_frame_key().expect("mpr key");
    assert_eq!(app.measurements.get(key).len(), 1);
    assert_eq!(app.prepare_tool_overlay().fixed.len(), 1);

    n11a_reset_counts(&mut app);
    app.process_early_input(
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(10),
        &ctx,
    );
    assert!(app.mpr.as_ref().unwrap().view.is_oblique());
    assert_eq!(app.mpr.as_ref().unwrap().plane_builds, [0, 0, 0]);
    assert_eq!(app.mpr.as_ref().unwrap().view.active_projection(), active);
    let lines_after = app
        .mpr
        .as_ref()
        .unwrap()
        .view
        .intersection_pixel_lines(active)
        .expect("rotated lines");
    assert_ne!(lines_before, lines_after);
    let rotated_image = app
        .mpr
        .as_ref()
        .unwrap()
        .active_pane()
        .unwrap()
        .frame
        .image()
        .clone();
    n11k_assert_image_bits_equal(&rotated_image, &before_image);
    assert_eq!(
        n11k_info_source(&app.current_info_prefix().unwrap()),
        before_source
    );
    // The active plane is bit-identical, so its annotation remains visible
    // and a new tool can start on it; only the other two planes tilted.
    assert_eq!(app.prepare_tool_overlay().fixed.len(), 1);
    app.process_early_input(
        &[key_event(
            egui::Key::D,
            Some(egui::Key::D),
            true,
            egui::Modifiers::SHIFT,
        )],
        ms(11),
        &ctx,
    );
    let tool = app.active_tool.expect("ruler armed on unchanged plane");
    assert_eq!(tool.key, key);
    assert_eq!(tool.kind, ToolKind::Ruler);
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(12),
        &ctx,
    );
    assert!(app.active_tool.is_none());
    assert_eq!(app.measurements.get(key).len(), 1);
    app.process_early_input(
        &[release_key(egui::Key::L), release_key(egui::Key::R)],
        ms(13),
        &ctx,
    );

    // Reset restores the exact base plane and shows the fixed measurement.
    app.process_early_input(
        &[key_event(
            egui::Key::R,
            Some(egui::Key::R),
            true,
            egui::Modifiers::SHIFT,
        )],
        ms(14),
        &ctx,
    );
    assert!(!app.mpr.as_ref().unwrap().view.is_oblique());
    assert_eq!(app.measurements.get(key).len(), 1);
    assert_eq!(app.prepare_tool_overlay().fixed.len(), 1);
    let restored_image = app
        .mpr
        .as_ref()
        .unwrap()
        .active_pane()
        .unwrap()
        .frame
        .image()
        .clone();
    n11k_assert_image_bits_equal(&restored_image, &before_image);
    assert_eq!(
        n11k_info_source(&app.current_info_prefix().unwrap()),
        before_source
    );

    // The D cross ruler keeps H/L and Shift+H/L even while R is held; the
    // rotated MPR orientation never changes from D's scale rotation.
    app.process_early_input(&[press(egui::Key::D, Some(egui::Key::D))], ms(20), &ctx);
    let cross_before = active_cross(&app);
    let point_before = app.mpr.as_ref().unwrap().view.point_patient();
    app.process_early_input(
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            key_event(
                egui::Key::H,
                Some(egui::Key::H),
                true,
                egui::Modifiers::SHIFT,
            ),
        ],
        ms(21),
        &ctx,
    );
    assert!(!app.mpr.as_ref().unwrap().view.is_oblique());
    assert_eq!(app.mpr.as_ref().unwrap().view.point_patient(), point_before);
    assert!(active_cross(&app).angle_deg != cross_before.angle_deg);
    app.process_early_input(&[release_key(egui::Key::H)], ms(22), &ctx);
    app.process_early_input(&[release_key(egui::Key::R)], ms(23), &ctx);
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(24),
        &ctx,
    );
    assert!(app.active_tool.is_none());
    assert_eq!(app.measurements.get(key).len(), 1);
}

fn n11l_analytic_hu(point: [f64; 3], spacing: [f64; 3]) -> f64 {
    1000.5 + point[0] / spacing[0] + 10.0 * point[1] / spacing[1] + 100.0 * point[2] / spacing[2]
}

#[test]
fn n11l_oblique_measurements_physical_geometry_stats_and_mask() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([8, 6, 6], [0.6, 0.8, 1.25]);
    let mut app = n11a_app(&ctx, "kddv-test-n11l-oblique", &synthetic, 2, true);
    let active = app.mpr.as_ref().unwrap().view.active_projection();
    assert_eq!(active, MprProjection::Sagittal);
    app.process_early_input(
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(0),
        &ctx,
    );
    app.process_early_input(
        &[release_key(egui::Key::L), release_key(egui::Key::R)],
        ms(1),
        &ctx,
    );
    app.flush_mpr_target();
    assert!(app.mpr.as_ref().unwrap().view.is_oblique());
    let (_, active_geometry, _) = render_triptych(&ctx, &mut app, egui::vec2(900.0, 720.0));
    app.view_geometry = Some(active_geometry.expect("sagittal geometry"));

    // Sagittal -> Coronal -> Axial; axial is now an oblique sampled plane.
    press_tab(&mut app, &ctx, 2);
    press_tab(&mut app, &ctx, 3);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    let plane = app
        .mpr
        .as_ref()
        .unwrap()
        .view
        .oblique_plane(MprProjection::Axial)
        .expect("oblique axial plane");
    assert!(plane.interpolated);
    assert!(
        plane.tilt_from_base_deg > 0.9,
        "{}",
        plane.tilt_from_base_deg
    );
    assert_eq!(plane.kind, PlaneKind::Axial);
    let image = app
        .mpr
        .as_ref()
        .unwrap()
        .active_pane()
        .unwrap()
        .frame
        .image()
        .clone();
    assert_eq!(
        image.pixel_spacing(),
        [plane.row_spacing_mm, plane.column_spacing_mm]
    );
    assert!(image.coverage().is_some());
    assert!(app.current_frame_key().unwrap().is_interpolated());

    // Ellipse tool starts and shows interpolated density statistics.
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(4), &ctx);
    assert_eq!(app.active_tool.expect("ellipse").kind, ToolKind::Ellipse);
    let draft_overlay = app.prepare_tool_overlay();
    assert!(draft_overlay.interpolated);
    let draft_stats = draft_overlay
        .draft
        .expect("ellipse draft")
        .ellipse_stats
        .expect("draft stats");
    assert!(draft_stats.covered_pixels > 0, "{draft_stats:?}");
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(5),
        &ctx,
    );
    assert!(app.active_tool.is_none());

    // Ruler length is one physical column step of this oblique plane.
    let shift_d = key_event(
        egui::Key::D,
        Some(egui::Key::D),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[shift_d], ms(6), &ctx);
    assert!(matches!(
        app.active_tool.expect("ruler").draft,
        ToolDraft::RulerPending
    ));
    app.process_early_input(&[press(egui::Key::L, Some(egui::Key::L))], ms(7), &ctx);
    app.process_early_input(&[release_key(egui::Key::L)], ms(8), &ctx);
    let draft = active_ruler(&app);
    assert_eq!(draft.line.a[1], draft.line.b[1]);
    assert!((draft.line.b[0] - draft.line.a[0] - 1.0).abs() < 1e-9);
    let expected_length = plane.column_spacing_mm;
    assert!((draft.line.length_mm(image.pixel_spacing()) - expected_length).abs() < 1e-9);
    let pa = plane.pixel_patient_position(draft.line.a[0], draft.line.a[1]);
    let pb = plane.pixel_patient_position(draft.line.b[0], draft.line.b[1]);
    let patient_length =
        ((pb[0] - pa[0]).powi(2) + (pb[1] - pa[1]).powi(2) + (pb[2] - pa[2]).powi(2)).sqrt();
    assert!((patient_length - expected_length).abs() < 1e-9);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(9),
        &ctx,
    );
    let key = app.current_frame_key().expect("oblique key");
    assert_eq!(app.measurements.get(key).len(), 1);
    match app.measurements.get(key)[0] {
        Measurement::Line(line) => {
            assert!((line.length_mm(image.pixel_spacing()) - expected_length).abs() < 1e-9);
        }
        _ => panic!("expected line"),
    }

    // Cross ruler scales ticks in physical millimetres of this plane.
    app.process_early_input(&[press(egui::Key::D, Some(egui::Key::D))], ms(10), &ctx);
    assert_eq!(
        app.active_tool.expect("cross ruler").kind,
        ToolKind::CrossRuler
    );
    let ruler = active_cross(&app);
    let geometry = app.view_geometry.expect("geometry");
    let scale = app
        .camera
        .scale(
            f64::from(geometry.area.width()),
            f64::from(geometry.area.height()),
            geometry.image_width,
            geometry.image_height,
        )
        .expect("plane scale");
    let screen0 = app
        .camera
        .viewport_point_of(
            measure::pixel_to_physical(ruler.center, image.pixel_spacing()),
            f64::from(geometry.area.width()),
            f64::from(geometry.area.height()),
            geometry.image_width,
            geometry.image_height,
        )
        .expect("screen p0");
    let screen1 = app
        .camera
        .viewport_point_of(
            measure::pixel_to_physical(
                [ruler.center[0] + 1.0, ruler.center[1]],
                image.pixel_spacing(),
            ),
            f64::from(geometry.area.width()),
            f64::from(geometry.area.height()),
            geometry.image_width,
            geometry.image_height,
        )
        .expect("screen p1");
    assert!((screen1[0] - screen0[0] - image.pixel_spacing()[1] * scale).abs() < 1e-6);
    let label_step = cross_label_step_mm(1.0 / scale, CROSS_MIN_LABEL_GAP_POINTS);
    assert!(label_step > 0.0 && label_step.is_finite());
    app.process_early_input(
        &[press(egui::Key::Escape, Some(egui::Key::Escape))],
        ms(11),
        &ctx,
    );
    assert!(app.active_tool.is_none());

    // Fully covered symmetric ellipse: mean equals the analytic HU at its
    // center and the geometric area is pi * rx * ry in millimetres.
    let spacing = image.pixel_spacing();
    let radii = [1.25 * spacing[1], 1.25 * spacing[0]];
    let mut full: Option<(EllipseMeasurement, EllipseStats)> = None;
    'full: for row in 1..image.rows().saturating_sub(1) {
        for column in 1..image.columns().saturating_sub(1) {
            let ellipse =
                EllipseMeasurement::new([column as f64, row as f64], radii).expect("ellipse");
            let stats = measure::ellipse_stats(&image, &ellipse);
            if stats.inside_pixels > 0 && stats.covered_pixels == stats.inside_pixels {
                full = Some((ellipse, stats));
                break 'full;
            }
        }
    }
    let (ellipse, stats) = full.expect("fully covered interior ellipse");
    let center_hu = n11l_analytic_hu(
        plane.pixel_patient_position(ellipse.center[0], ellipse.center[1]),
        synthetic.spacing,
    );
    let mean = stats.mean.expect("analytic mean");
    assert!((mean - center_hu).abs() < 1e-8, "{mean} vs {center_hu}");
    assert!((stats.area_mm2 - ellipse.area_mm2()).abs() < 1e-12);
    assert!((stats.area_mm2 - std::f64::consts::PI * radii[0] * radii[1]).abs() < 1e-12);
    assert_eq!(stats.count, stats.inside_pixels);
    assert!(app.measurements.push(key, Measurement::Ellipse(ellipse)));
    let overlay = app.prepare_tool_overlay();
    assert_eq!(overlay.fixed.len(), 2);
    assert!(overlay.interpolated);
    let overlay_stats = overlay
        .fixed
        .iter()
        .find_map(|fixed| match fixed.measurement {
            Measurement::Ellipse(value) if value == ellipse => fixed.ellipse_stats,
            _ => None,
        })
        .expect("oblique ellipse overlay");
    assert_eq!(overlay_stats, stats);
    let label = ellipse_label_parts_for(
        Some(overlay_stats),
        app.viewer_settings.density,
        overlay.interpolated,
    )
    .join(" · ");
    assert!(label.contains(INTERPOLATED_DENSITY_NOTE), "{label}");

    // Partial coverage on the oblique plane keeps the geometric area and
    // reports covered/inside counts without treating uncovered slots as HU.
    let mut partial: Option<(EllipseMeasurement, EllipseStats)> = None;
    'partial: for mult in [1.5_f64, 3.0, 6.0, 12.0] {
        let partial_radii = [mult * spacing[1], mult * spacing[0]];
        for row in 0..image.rows() {
            for column in 0..image.columns() {
                if !image.is_pixel_covered(column, row) {
                    continue;
                }
                let ellipse = EllipseMeasurement::new([column as f64, row as f64], partial_radii)
                    .expect("partial ellipse");
                let stats = measure::ellipse_stats(&image, &ellipse);
                if stats.is_partial_coverage() {
                    partial = Some((ellipse, stats));
                    break 'partial;
                }
            }
        }
    }
    let (partial_ellipse, partial_stats) = partial.expect("partial coverage on oblique plane");
    assert!(partial_stats.covered_pixels > 0);
    assert!(partial_stats.covered_pixels < partial_stats.inside_pixels);
    assert_eq!(
        partial_stats.area_mm2.to_bits(),
        partial_ellipse.area_mm2().to_bits()
    );
    assert!(app
        .measurements
        .push(key, Measurement::Ellipse(partial_ellipse)));
    let overlay = app.prepare_tool_overlay();
    let partial_overlay_stats = overlay
        .fixed
        .iter()
        .find_map(|fixed| match fixed.measurement {
            Measurement::Ellipse(value) if value == partial_ellipse => fixed.ellipse_stats,
            _ => None,
        })
        .expect("partial overlay stats");
    assert_eq!(partial_overlay_stats, partial_stats);
    let partial_label = ellipse_label_parts_for(
        Some(partial_overlay_stats),
        app.viewer_settings.density,
        overlay.interpolated,
    )
    .join(" · ");
    assert!(
        partial_label.contains("частичное покрытие"),
        "{partial_label}"
    );
    assert!(
        partial_label.contains(INTERPOLATED_DENSITY_NOTE),
        "{partial_label}"
    );
}

#[test]
fn n11l_plane_identity_rotation_return_reset_delete_and_cache() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([10, 8, 7], [0.6, 0.8, 1.25]);
    let mut app = n11a_app(&ctx, "kddv-test-n11l-identity", &synthetic, 3, true);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(0), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(1),
        &ctx,
    );
    let sagittal_key = app.current_frame_key().expect("sagittal key");
    assert_eq!(app.measurements.get(sagittal_key).len(), 1);

    press_tab(&mut app, &ctx, 2);
    press_tab(&mut app, &ctx, 3);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    let axial_index = app
        .mpr
        .as_ref()
        .unwrap()
        .view
        .plane_index(MprProjection::Axial);
    let axial_key = app.current_frame_key().expect("axial key");
    assert_ne!(axial_key, sagittal_key);
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(4), &ctx);
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(5),
        &ctx,
    );
    assert_eq!(app.measurements.get(axial_key).len(), 1);
    press_tab(&mut app, &ctx, 6);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    let sagittal_slot = MprProjection::Sagittal.index();
    let axial_slot = MprProjection::Axial.index();
    let coronal_slot = MprProjection::Coronal.index();
    let overlays = app.prepare_mpr_triptych_overlays();
    assert_eq!(overlays[sagittal_slot].fixed.len(), 1);
    assert_eq!(overlays[axial_slot].fixed.len(), 1);
    assert_eq!(overlays[coronal_slot].fixed.len(), 0);

    // Rotation around the active sagittal normal keeps the sagittal plane
    // and its annotation; the neighboring axial plane changes geometry.
    app.process_early_input(
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(7),
        &ctx,
    );
    app.flush_mpr_target();
    assert!(app.mpr.as_ref().unwrap().view.is_oblique());
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    assert_eq!(app.current_frame_key(), Some(sagittal_key));
    assert_eq!(app.prepare_tool_overlay().fixed.len(), 1);
    assert_eq!(
        app.mpr
            .as_ref()
            .unwrap()
            .view
            .plane_index(MprProjection::Axial),
        axial_index
    );
    let rotated_axial_plane = app
        .mpr
        .as_ref()
        .unwrap()
        .view
        .oblique_plane(MprProjection::Axial)
        .expect("rotated axial plane");
    assert!(rotated_axial_plane.interpolated);
    let rotated_axial_key = app
        .mpr
        .as_ref()
        .unwrap()
        .frame_key_for(MprProjection::Axial)
        .expect("rotated axial key");
    assert_ne!(rotated_axial_key, axial_key);
    assert_eq!(app.measurements.get(axial_key).len(), 1);
    let overlays = app.prepare_mpr_triptych_overlays();
    assert_eq!(overlays[sagittal_slot].fixed.len(), 1);
    assert_eq!(overlays[axial_slot].fixed.len(), 0);
    assert_eq!(overlays[coronal_slot].fixed.len(), 0);
    assert!(app.ellipse_cache.len() <= 1, "{}", app.ellipse_cache.len());
    assert!(app
        .ellipse_cache
        .iter()
        .all(|(cache_key, _)| cache_key.frame == sagittal_key));

    // Exact reverse rotation returns the same quantized plane keys and only
    // the corresponding base annotation reappears.
    app.process_early_input(&[press(egui::Key::H, Some(egui::Key::H))], ms(8), &ctx);
    app.flush_mpr_target();
    assert!(!app.mpr.as_ref().unwrap().view.is_oblique());
    assert_eq!(app.current_frame_key(), Some(sagittal_key));
    assert_eq!(
        app.mpr
            .as_ref()
            .unwrap()
            .frame_key_for(MprProjection::Axial),
        Some(axial_key)
    );
    let overlays = app.prepare_mpr_triptych_overlays();
    assert_eq!(overlays[sagittal_slot].fixed.len(), 1);
    assert_eq!(overlays[axial_slot].fixed.len(), 1);
    app.process_early_input(
        &[
            release_key(egui::Key::H),
            release_key(egui::Key::L),
            release_key(egui::Key::R),
        ],
        ms(9),
        &ctx,
    );

    // Additional rotation steps never accumulate per-angle statistics or
    // create annotations under foreign plane keys.
    for step in 0..4u64 {
        let at = 10 + step * 3;
        app.process_early_input(
            &[
                press(egui::Key::R, Some(egui::Key::R)),
                press(egui::Key::L, Some(egui::Key::L)),
            ],
            ms(at),
            &ctx,
        );
        app.flush_mpr_target();
        app.process_early_input(
            &[release_key(egui::Key::L), release_key(egui::Key::R)],
            ms(at + 1),
            &ctx,
        );
        app.flush_mpr_target();
        let overlays = app.prepare_mpr_triptych_overlays();
        assert_eq!(overlays[sagittal_slot].fixed.len(), 1);
        assert_eq!(overlays[axial_slot].fixed.len(), 0);
        assert!(
            app.ellipse_cache.len() <= 1,
            "step {step}: {}",
            app.ellipse_cache.len()
        );
        assert!(app
            .ellipse_cache
            .iter()
            .all(|(cache_key, _)| cache_key.frame == sagittal_key));
        let current_axial_key = app
            .mpr
            .as_ref()
            .unwrap()
            .frame_key_for(MprProjection::Axial)
            .expect("current axial key");
        assert_ne!(current_axial_key, axial_key);
        assert!(app.measurements.get(current_axial_key).is_empty());
    }

    // A new measurement on the oblique axial plane is accepted and Delete
    // removes only that last annotation of the shown plane.
    press_tab(&mut app, &ctx, 30);
    press_tab(&mut app, &ctx, 31);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Axial
    );
    let (_, active_geometry, _) = render_triptych(&ctx, &mut app, egui::vec2(900.0, 720.0));
    app.view_geometry = Some(active_geometry.expect("oblique axial geometry"));
    let oblique_axial_key = app.current_frame_key().expect("oblique axial key");
    assert_ne!(oblique_axial_key, axial_key);
    assert!(oblique_axial_key.is_interpolated());
    app.process_early_input(&[press(egui::Key::E, Some(egui::Key::E))], ms(32), &ctx);
    assert_eq!(
        app.active_tool.expect("oblique ellipse").kind,
        ToolKind::Ellipse
    );
    app.process_early_input(
        &[press(egui::Key::Enter, Some(egui::Key::Enter))],
        ms(33),
        &ctx,
    );
    assert_eq!(app.measurements.get(oblique_axial_key).len(), 1);
    assert_eq!(app.measurements.get(axial_key).len(), 1);
    app.process_early_input(
        &[press(egui::Key::Delete, Some(egui::Key::Delete))],
        ms(34),
        &ctx,
    );
    assert!(app.measurements.get(oblique_axial_key).is_empty());
    assert_eq!(app.measurements.get(axial_key).len(), 1);

    // Shift+R reset restores the exact base basis and base annotations only.
    press_tab(&mut app, &ctx, 35);
    assert_eq!(
        app.mpr.as_ref().unwrap().view.active_projection(),
        MprProjection::Sagittal
    );
    let reset_r = key_event(
        egui::Key::R,
        Some(egui::Key::R),
        true,
        egui::Modifiers::SHIFT,
    );
    app.process_early_input(&[reset_r], ms(36), &ctx);
    app.flush_mpr_target();
    assert!(!app.mpr.as_ref().unwrap().view.is_oblique());
    assert_eq!(app.current_frame_key(), Some(sagittal_key));
    assert_eq!(
        app.mpr
            .as_ref()
            .unwrap()
            .frame_key_for(MprProjection::Axial),
        Some(axial_key)
    );
    let overlays = app.prepare_mpr_triptych_overlays();
    assert_eq!(overlays[sagittal_slot].fixed.len(), 1);
    assert_eq!(overlays[axial_slot].fixed.len(), 1);
    assert_eq!(app.measurements.get(axial_key).len(), 1);
    assert!(app.measurements.get(oblique_axial_key).is_empty());
    assert_eq!(app.ellipse_cache.len(), 2);

    // Leaving MPR clears all stored annotations and cached statistics.
    app.process_early_input(&[press(egui::Key::F5, Some(egui::Key::F5))], ms(37), &ctx);
    assert!(app.mpr.is_none());
    assert!(app.measurements.is_empty());
    assert!(app.ellipse_cache.is_empty());
}

#[test]
#[ignore]
fn n11k_large_rotation_hold_timing() {
    let ctx = egui::Context::default();
    let synthetic = Synthetic::standard([512, 512, 341], [0.6, 0.8, 1.25]);
    let mut app = n11a_app(&ctx, "kddv-test-n11k-large-hold", &synthetic, 170, true);
    let active = app.mpr.as_ref().unwrap().view.active_projection();
    let active_texture = mpr_texture_ids(&app)[active.index()];
    app.process_early_input(
        &[
            press(egui::Key::R, Some(egui::Key::R)),
            press(egui::Key::L, Some(egui::Key::L)),
        ],
        ms(0),
        &ctx,
    );
    app.flush_mpr_target();
    app.ensure_mpr_textures(&ctx);
    let mut samples = Vec::new();
    for sample in 1..=16u64 {
        n11a_reset_counts(&mut app);
        let now = ms(15 * sample);
        let started = std::time::Instant::now();
        let due = app.auto_scroll_step(now);
        assert!(due.is_some(), "rotation hold stopped at sample {sample}");
        app.flush_mpr_target();
        app.ensure_mpr_textures(&ctx);
        samples.push(started.elapsed().as_micros());
        let mpr = app.mpr.as_ref().unwrap();
        assert_eq!(
            mpr.plane_builds[active.index()],
            0,
            "active pane must stay cached at sample {sample}"
        );
        assert!(MprProjection::ALL
            .iter()
            .any(|projection| *projection != active && mpr.plane_builds[projection.index()] > 0));
        assert_eq!(mpr_texture_ids(&app)[active.index()], active_texture);
    }
    app.process_early_input(
        &[release_key(egui::Key::L), release_key(egui::Key::R)],
        ms(400),
        &ctx,
    );
    let mut sorted = samples.clone();
    sorted.sort_unstable();
    let median = sorted[sorted.len() / 2];
    let p95 = sorted[(sorted.len() - 1) * 95 / 100];
    println!(
        "N11K_LARGE samples_us={samples:?} sorted_us={sorted:?} median_us={median} p95_us={p95} active={active:?}"
    );
}

#[test]
fn n11k_crosshair_line_segments_keep_rotated_direction_clip_and_gap() {
    let clip = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 80.0));
    let center = egui::pos2(50.0, 40.0);
    let segments = crosshair_line_segments(clip, center, egui::vec2(1.0, 1.0), 6.0)
        .expect("diagonal segments");
    assert_eq!(segments.len(), 2);
    for [a, b] in &segments {
        assert!(clip.contains(*a) && clip.contains(*b));
        let delta = *b - *a;
        assert!(delta.x.abs() > 1.0 && delta.y.abs() > 1.0);
        assert!((delta.x.abs() - delta.y.abs()).abs() < 1e-3);
        // Gap around the center keeps both segments away from it.
        assert!(a.distance(center) >= 5.99 || b.distance(center) >= 5.99);
    }
    assert!(!segments
        .iter()
        .any(|[a, b]| a.x.floor() == 50.0 && b.x.floor() == 50.0));
    // An axis-aligned direction clips to the left/right arms.
    let horizontal =
        crosshair_line_segments(clip, center, egui::vec2(1.0, 0.0), 6.0).expect("horizontal");
    assert_eq!(horizontal.len(), 2);
    assert!(horizontal.iter().any(|[a, b]| {
        (a.x - 0.0).abs() < 1e-3 && (b.x - 44.0).abs() < 1e-3 && (a.y - 40.0).abs() < 1e-3
    }));
    assert!(horizontal.iter().any(|[a, b]| {
        (a.x - 56.0).abs() < 1e-3 && (b.x - 100.0).abs() < 1e-3 && (b.y - 40.0).abs() < 1e-3
    }));
    assert!(
        crosshair_line_segments(clip, egui::pos2(-5.0, 40.0), egui::vec2(1.0, 0.0), 6.0).is_none()
    );
    assert!(crosshair_line_segments(clip, center, egui::vec2(0.0, 0.0), 6.0).is_none());
    assert!(crosshair_line_segments(clip, center, egui::vec2(f32::NAN, 1.0), 6.0).is_none());
}
