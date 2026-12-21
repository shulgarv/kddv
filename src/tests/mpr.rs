//! MPR projection, navigation, cancellation and measurement tests for the
//! binary UI; pure geometry/loading has its own library tests.

mod crosshair;
mod fixtures;
mod grid;
mod measurements;
mod navigation;
mod pair_budget;
mod pair_correction;
mod pair_fixture;
mod pair_model;
mod pair_nav;
mod pair_reference;
mod pair_slab;

pub(super) fn pair_input_fixture(compatible: bool) -> (Catalog, FrameReader) {
    let mut pair = pair_reference::reference_pair();
    if compatible {
        // Original in-plane rotation exceeds the N15 limit. Keep the shear,
        // and narrow the second field so it leaves sagittal coverage first.
        pair.newer.orientation = pair.older.orientation;
        pair.newer.columns = 8;
        pair.newer.description = "Synthetic pair newer shifted";
    }
    let catalog = Catalog {
        series: vec![pair.older.series(), pair.newer.series()],
        skipped: 0,
        sources_total: 1,
        sources_failed: 0,
    };
    (catalog, pair.reader())
}
mod pair_view;
mod performance;
mod recovery;
mod rendering;
mod rotation;
mod scrolling;
mod slab;
mod slab_from_2d;
mod slab_scroll;
mod slab_ui;

use super::common::*;
use crate::*;
use fixtures::{sampled_image, Synthetic};
use kddv_native::cancel::CancelFlag;
use kddv_native::memory::{MemorySnapshot, MemorySource};
use kddv_native::mpr::{MprVolume, PlaneKind};
use kddv_native::mpr_load::{FrameReader, MprLoader};
use kddv_native::mpr_view::MprProjection;
use kddv_native::series::{Catalog, FrameRef, Series};
use kddv_native::source::FrameSource;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

fn expected_slab_image(app: &KddvApp) -> frame::Image {
    let mpr = app.mpr.as_ref().expect("mpr");
    let projection = mpr.active_projection();
    let plane = mpr.view.oblique_plane(projection).expect("plane");
    let slab = mpr.view.slab_spec().expect("slab spec");
    let cancel = CancelFlag::new();
    mpr.view
        .volume
        .sample_slab_plane_spec(&plane.spec(), slab, usize::MAX, &cancel)
        .expect("slab plane")
        .into_image()
        .expect("image")
}

fn assert_same_hu(actual: &frame::Image, expected: &frame::Image) {
    assert_eq!(actual.columns(), expected.columns());
    assert_eq!(actual.rows(), expected.rows());
    assert_eq!(actual.hu().len(), expected.hu().len());
    for (left, right) in actual.hu().iter().zip(expected.hu().iter()) {
        assert_eq!(left.to_bits(), right.to_bits());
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
        sources_total: 1,
        sources_failed: 0,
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
        workspace: Workspace::from_session(session),
        shown: Some(LoadedView { frame, texture }),
        other_views: [None, None, None],
        skipped: 0,
        sources_total: 1,
        sources_failed: 0,
    });
    app.view_geometry = Some(ViewGeometry {
        area: egui::Rect::from_min_size(egui::pos2(10.0, 40.0), egui::vec2(800.0, 600.0)),
        image_width: width,
        image_height: height,
    });
    app.camera_mut().reset_fit(width, height);
    app.set_camera_key(Some(CameraKey::Series {
        generation: 0,
        series: 0,
    }));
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

fn mpr_app(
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
    reset_mpr_counts(&mut app);
    app
}

fn reset_mpr_counts(app: &mut KddvApp) {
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

fn source_info(info: &str) -> String {
    let position = info
        .find("Исх. срез")
        .unwrap_or_else(|| panic!("info has no source label: {info}"));
    info[position..].to_string()
}

fn assert_image_bits_equal(actual: &frame::Image, expected: &frame::Image) {
    assert_eq!(actual.columns(), expected.columns());
    assert_eq!(actual.rows(), expected.rows());
    assert_eq!(actual.pixel_spacing(), expected.pixel_spacing());
    assert_eq!(actual.hu().len(), expected.hu().len());
    for (a, b) in actual.hu().iter().zip(expected.hu().iter()) {
        assert_eq!(a.to_bits(), b.to_bits());
    }
}

fn tilt_deg(app: &KddvApp, projection: MprProjection) -> f64 {
    app.mpr
        .as_ref()
        .expect("mpr")
        .view
        .oblique_plane(projection)
        .expect("plane")
        .tilt_from_base_deg
}
