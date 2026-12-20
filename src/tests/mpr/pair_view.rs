//! N16d pair display, transactional publication, budget, textures and
//! measurement-plane membership tests on the N16a analytic reference pair.
//! No display window or user input is used; the egui context is headless.

use super::pair_reference::{linear_hu, reference_pair, Landmark, ReferencePair, LANDMARKS};
use super::*;
use kddv_native::cancel::CancelFlag;
use kddv_native::frame::{WindowSlot, WindowValues};
use kddv_native::measure::{FrameKey, LineMeasurement, Measurement, MeasurementStore};
use kddv_native::mpr::{MprVolume, PlaneKind};
use kddv_native::mpr_load::{MprSeriesKey, PairMprSeries};
use kddv_native::mpr_orientation::PlaneAxes;
use kddv_native::mpr_pair::{PairMpr, PairPlaceInput};
use kddv_native::mpr_view::MprProjection;
use kddv_native::slice_geometry::SliceStack;
use kddv_native::workspace::PlaceId;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

const HUGE_BUDGET: usize = 1 << 40;

fn load_reference_volumes(pair: &ReferencePair) -> (Arc<MprVolume>, Arc<MprVolume>) {
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n16d-pair", || {}, pair.reader()).expect("loader");
    let inputs = [
        PairMprSeries {
            place: PlaceId::ONE,
            key: MprSeriesKey {
                generation: 1,
                series: 0,
            },
            series: pair.older.series(),
        },
        PairMprSeries {
            place: PlaceId::TWO,
            key: MprSeriesKey {
                generation: 1,
                series: 1,
            },
            series: pair.newer.series(),
        },
    ];
    loader
        .submit_pair_with_budget(inputs, 128 * 1024 * 1024)
        .expect("pair request");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(outcome) = loader.take_pair_result() {
            let [older, newer] = outcome.result.expect("reference pair volumes");
            return (older, newer);
        }
        assert!(
            Instant::now() < deadline,
            "reference pair outcome in time: {:?}",
            loader.progress()
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn pair_dates(
    pair: &ReferencePair,
    older: Arc<MprVolume>,
    newer: Arc<MprVolume>,
) -> [PairViewDate; 2] {
    [
        PairViewDate {
            place: PlaceId::ONE,
            key: MprSeriesKey {
                generation: 1,
                series: 0,
            },
            volume: older,
            date: pair.older.study_date.to_string(),
            series: pair.older.description.to_string(),
        },
        PairViewDate {
            place: PlaceId::TWO,
            key: MprSeriesKey {
                generation: 1,
                series: 1,
            },
            volume: newer,
            date: pair.newer.study_date.to_string(),
            series: pair.newer.description.to_string(),
        },
    ]
}

fn landmark(name: &str) -> Landmark {
    *LANDMARKS
        .iter()
        .find(|landmark| landmark.name == name)
        .expect("reference landmark")
}

fn model_at(pair: &ReferencePair, name: &str, projection: MprProjection) -> PairMpr {
    let expected = landmark(name);
    let older_stack = SliceStack::from_series(&pair.older.series()).expect("older stack");
    let newer_stack = SliceStack::from_series(&pair.newer.series()).expect("newer stack");
    PairMpr::new(
        PlaceId::ONE,
        [
            PairPlaceInput::new(PlaceId::ONE, older_stack, expected.older.local_mm),
            PairPlaceInput::new(PlaceId::TWO, newer_stack, expected.newer.local_mm),
        ],
        projection,
    )
    .expect("pair model")
}

fn close3(actual: [f64; 3], expected: [f64; 3], what: &str) {
    for axis in 0..3 {
        assert!(
            (actual[axis] - expected[axis]).abs() <= 1e-9,
            "{what}[{axis}]: expected {}, got {}",
            expected[axis],
            actual[axis]
        );
    }
}

fn close(actual: f64, expected: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= 1e-6,
        "{what}: expected {expected}, got {actual}"
    );
}

fn pane_dims(view: &PairMprView) -> [(usize, usize); 2] {
    [0, 1].map(|index| {
        view.pane_at(index)
            .and_then(PairPaneState::ready)
            .map(|pane| (pane.image().columns(), pane.image().rows()))
            .unwrap_or((0, 0))
    })
}

fn transition_peak(dates: &[PairViewDate; 2], model: &PairMpr) -> usize {
    let view = PairMprView::new(model, (*dates).clone(), model.leader(), false, HUGE_BUDGET)
        .expect("probe pair view");
    let volumes = dates
        .iter()
        .map(|date| date.volume.bytes_used())
        .sum::<usize>();
    let samples = (0..2)
        .map(|index| {
            view.pane_at(index)
                .and_then(PairPaneState::ready)
                .and_then(|pane| pane.plane.sample_bytes())
                .expect("probe sample bytes")
        })
        .sum::<usize>();
    volumes + samples
}

fn default_overlay_params() -> (settings::DensityMetrics, settings::MeasurementColors) {
    (
        settings::DensityMetrics::default(),
        settings::MeasurementColors::default(),
    )
}

#[test]
fn n16d_pair_view_mutual_orientation_hu_masks_and_labels() {
    let pair = reference_pair();
    let (older, newer) = load_reference_volumes(&pair);
    let dates = pair_dates(&pair, older, newer);
    let model = model_at(&pair, "anchor", MprProjection::Coronal);
    let view = PairMprView::new(&model, dates, PlaceId::ONE, true, HUGE_BUDGET).expect("pair view");
    assert_eq!(view.places(), [PlaceId::ONE, PlaceId::TWO]);
    assert_eq!(view.active_place(), PlaceId::ONE);
    assert!(view.approximate_link());

    let labels = view.labels();
    assert_ne!(labels[0].date, labels[1].date);
    assert_ne!(labels[0].series, labels[1].series);
    assert_ne!(labels[0].series_number, labels[1].series_number);
    for label in &labels {
        assert_eq!(label.projection, MprProjection::Coronal);
        assert!(label.approximate_link);
    }
    assert!(labels[0].active);
    assert!(!labels[1].active);
    assert!(!labels[0].interpolated);
    assert!(labels[1].interpolated);
    assert!(!labels[0].out_of_coverage);
    assert!(!labels[1].out_of_coverage);
    let older_text = pair_label_text(&labels[0]);
    let newer_text = pair_label_text(&labels[1]);
    assert!(older_text.contains(&labels[0].date), "{older_text}");
    assert!(newer_text.contains(&labels[1].date), "{newer_text}");
    assert!(older_text.contains("≈"), "{older_text}");
    assert!(newer_text.contains("интерп."), "{newer_text}");

    let older_pane = view
        .pane(PlaceId::ONE)
        .expect("older pane")
        .ready()
        .expect("older ready");
    let newer_pane = view
        .pane(PlaceId::TWO)
        .expect("newer pane")
        .ready()
        .expect("newer ready");

    // Mutual orientation: both dates share the coronal projection kind but
    // keep their own series bases from N16a.
    close3(
        older_pane.plane.column_dir,
        [1.0, 0.0, 0.0],
        "older coronal column",
    );
    close3(
        older_pane.plane.row_dir,
        [0.0, 0.0, -1.0],
        "older coronal row",
    );
    close3(
        older_pane.plane.normal,
        [0.0, 1.0, 0.0],
        "older coronal normal",
    );
    close3(
        newer_pane.plane.column_dir,
        [0.8, 0.6, 0.0],
        "newer coronal column",
    );
    close3(
        newer_pane.plane.row_dir,
        [0.0, 0.0, -1.0],
        "newer coronal row",
    );
    close3(
        newer_pane.plane.normal,
        [-0.6, 0.8, 0.0],
        "newer coronal normal",
    );
    assert_ne!(older_pane.plane.normal, newer_pane.plane.normal);

    // Original grid stays direct without a mask; sampled rotated/shifted
    // reconstruction keeps its explicit coverage mask and interpolation mark.
    assert!(older_pane.image().coverage().is_none());
    assert!(newer_pane.image().coverage().is_some());
    assert!(!older_pane.geometry_key.is_interpolated());
    assert!(newer_pane.geometry_key.is_interpolated());
    assert_eq!(older_pane.geometry_key.kind(), PlaneKind::Coronal);
    assert_eq!(newer_pane.geometry_key.kind(), PlaneKind::Coronal);
    assert_eq!(
        older_pane.frame_key,
        FrameKey::Mpr {
            generation: 1,
            series: 0,
            geometry: older_pane.geometry_key,
        }
    );
    assert_eq!(
        newer_pane.frame_key,
        FrameKey::Mpr {
            generation: 1,
            series: 1,
            geometry: newer_pane.geometry_key,
        }
    );

    let cancel = CancelFlag::new();
    for (place, pane) in [(PlaceId::ONE, older_pane), (PlaceId::TWO, newer_pane)] {
        let view_ref = view.view_for(place).expect("side view");
        let standard = view_ref
            .oblique_plane_image(MprProjection::Coronal, &cancel)
            .expect("standard sampled plane");
        assert_eq!(pane.image().columns(), standard.columns());
        assert_eq!(pane.image().rows(), standard.rows());
        let mut covered = 0usize;
        let mut uncovered = 0usize;
        for row in 0..pane.image().rows() {
            for column in 0..pane.image().columns() {
                assert_eq!(
                    pane.image().is_pixel_covered(column, row),
                    standard.is_pixel_covered(column, row),
                    "mask mismatch at {column}/{row}"
                );
                let point = pane.plane.pixel_patient_position(column as f64, row as f64);
                match pane.image().hu_at(column, row) {
                    Some(actual) => {
                        close(
                            actual,
                            linear_hu(point),
                            &format!("piecewise linear HU {place:?} {column}/{row}"),
                        );
                        assert_eq!(
                            actual.to_bits(),
                            standard.hu_at(column, row).expect("standard HU").to_bits()
                        );
                        covered += 1;
                    }
                    None => {
                        assert!(standard.hu_at(column, row).is_none());
                        uncovered += 1;
                    }
                }
            }
        }
        assert!(covered > 0, "{place:?} has covered samples");
        if pane.image().coverage().is_some() {
            assert!(
                uncovered > 0,
                "{place:?} sampled mask exposes uncovered pixels"
            );
        }
    }

    // Activity and the approximate-link marker remain distinguishable.
    let mut view = view;
    assert!(view.set_active_place(PlaceId::TWO));
    assert!(view.set_approximate_link(false));
    let labels = view.labels();
    assert!(!labels[0].active);
    assert!(labels[1].active);
    assert!(!labels[0].approximate_link);
    assert!(!pair_label_text(&labels[1]).contains("≈"));
    assert!(pair_label_text(&labels[1]).contains("активна"));
}

#[test]
fn n16d_out_of_coverage_is_explicit_and_returns_with_measurements() {
    let pair = reference_pair();
    let (older, newer) = load_reference_volumes(&pair);
    let dates = pair_dates(&pair, older, newer);
    let anchor = model_at(&pair, "anchor", MprProjection::Axial);
    let mut view =
        PairMprView::new(&anchor, dates, PlaceId::ONE, false, HUGE_BUDGET).expect("pair view");
    let older_key = view.shown_plane_key(PlaceId::ONE).expect("older key");
    let newer_key = view.shown_plane_key(PlaceId::TWO).expect("newer key");
    let mut measurements = MeasurementStore::default();
    let older_line =
        Measurement::Line(LineMeasurement::new([3.0, 3.0], [5.0, 3.0]).expect("older line"));
    let newer_line =
        Measurement::Line(LineMeasurement::new([6.0, 4.0], [8.0, 4.0]).expect("newer line"));
    assert!(measurements.push(older_key, older_line));
    assert!(measurements.push(newer_key, newer_line));
    let (density, colors) = default_overlay_params();
    let mut cache = HashMap::new();
    let initial =
        KddvApp::prepare_pair_overlays(&view, &measurements, None, &mut cache, density, colors);
    assert_eq!(initial[0].fixed.len(), 1);
    assert_eq!(initial[0].fixed[0].measurement, older_line);
    assert_eq!(initial[1].fixed.len(), 1);
    assert_eq!(initial[1].fixed[0].measurement, newer_line);

    // out_high: older target is outside its depth coverage, newer is covered.
    let out_high = model_at(&pair, "out_high", MprProjection::Axial);
    view.apply_model(&out_high)
        .expect("explicit out-of-coverage is not an error");
    let older_state = view.pane(PlaceId::ONE).expect("older state");
    assert!(older_state.out_of_coverage());
    assert!(older_state.image().is_none());
    assert!(older_state.frame_key().is_none());
    assert!(view.shown_plane_key(PlaceId::ONE).is_none());
    let older_label = view.label(PlaceId::ONE).expect("older label");
    assert!(older_label.out_of_coverage);
    assert!(
        older_label.projection_label.contains("вне покрытия"),
        "{}",
        older_label.projection_label
    );
    assert!(
        !older_label.projection_label.contains("8/8"),
        "out-of-coverage must not clamp to the extreme slice: {}",
        older_label.projection_label
    );
    assert!(view
        .pane(PlaceId::TWO)
        .is_some_and(|state| !state.out_of_coverage()));
    let during =
        KddvApp::prepare_pair_overlays(&view, &measurements, None, &mut cache, density, colors);
    assert!(during[0].fixed.is_empty());
    assert!(during[0].draft.is_none());

    // out_low: now the newer target is outside its coverage, older covered.
    let out_low = model_at(&pair, "out_low", MprProjection::Axial);
    view.apply_model(&out_low)
        .expect("other date out-of-coverage");
    assert!(view
        .pane(PlaceId::ONE)
        .is_some_and(|state| !state.out_of_coverage()));
    assert!(view
        .pane(PlaceId::TWO)
        .is_some_and(PairPaneState::out_of_coverage));
    assert!(view.shown_plane_key(PlaceId::TWO).is_none());

    // Exact return to the previous planes restores both keys and marks.
    view.apply_model(&anchor).expect("return to anchor");
    assert_eq!(view.shown_plane_key(PlaceId::ONE), Some(older_key));
    assert_eq!(view.shown_plane_key(PlaceId::TWO), Some(newer_key));
    let returned =
        KddvApp::prepare_pair_overlays(&view, &measurements, None, &mut cache, density, colors);
    assert_eq!(returned[0].fixed.len(), 1);
    assert_eq!(returned[0].fixed[0].measurement, older_line);
    assert_eq!(returned[1].fixed.len(), 1);
    assert_eq!(returned[1].fixed[0].measurement, newer_line);
}

#[test]
fn n16d_transactional_refusal_keeps_first_labels_cameras_focus_and_keys() {
    let pair = reference_pair();
    let (older, newer) = load_reference_volumes(&pair);
    let dates = pair_dates(&pair, older, newer);
    let anchor = model_at(&pair, "anchor", MprProjection::Axial);
    let mut pair_ui =
        PairMprUi::new(&anchor, dates, PlaceId::ONE, false, HUGE_BUDGET).expect("pair ui");
    let ctx = egui::Context::default();
    pair_ui
        .ensure_textures(&ctx, 8192)
        .expect("initial textures");
    let older_camera = Camera::fit(123.0, 456.0);
    let newer_camera = Camera::fit(321.0, 654.0);
    pair_ui.cameras = [older_camera, newer_camera];
    let sentinel_geometry = ViewGeometry {
        area: egui::Rect::from_min_size(egui::pos2(1.0, 2.0), egui::vec2(10.0, 20.0)),
        image_width: 11.0,
        image_height: 22.0,
    };
    pair_ui.panel_geometries = [Some(sentinel_geometry), None];
    assert!(pair_ui.view.set_active_place(PlaceId::TWO));
    let labels_before = pair_ui.labels();
    let keys_before = pair_ui.view.shown_plane_keys();
    let texture_ids_before = [pair_ui.texture_id(0), pair_ui.texture_id(1)];
    let texture_loads_before = pair_ui.texture_loads;
    let older_builds_before = pair_ui.view.sample_builds[0];
    let newer_builds_before = pair_ui.view.sample_builds[1];

    // Refuse the second date after the first has already been sampled into a
    // temporary replacement: neither replacement may be published.
    pair_ui.view.set_fail_sample_place(Some(PlaceId::TWO));
    let coronal = model_at(&pair, "anchor", MprProjection::Coronal);
    let error = pair_ui
        .apply_model(&coronal)
        .expect_err("second date refusal");
    assert!(error.message().contains("место 2"), "{}", error.message());
    assert_eq!(pair_ui.view.sample_builds[0], older_builds_before + 1);
    assert_eq!(pair_ui.view.sample_builds[1], newer_builds_before);
    assert_eq!(pair_ui.labels(), labels_before);
    assert_eq!(pair_ui.view.shown_plane_keys(), keys_before);
    assert_eq!(pair_ui.cameras, [older_camera, newer_camera]);
    assert_eq!(pair_ui.panel_geometries, [Some(sentinel_geometry), None]);
    assert_eq!(pair_ui.view.active_place(), PlaceId::TWO);
    assert_eq!(
        [pair_ui.texture_id(0), pair_ui.texture_id(1)],
        texture_ids_before
    );
    pair_ui
        .ensure_textures(&ctx, 8192)
        .expect("textures stay prepared");
    assert_eq!(pair_ui.texture_loads, texture_loads_before);
    assert_eq!(pair_ui.labels(), labels_before);
}

#[test]
fn n16d_budget_checks_projection_tilt_and_size_changes() {
    let pair = reference_pair();
    let (older, newer) = load_reference_volumes(&pair);
    let dates = pair_dates(&pair, older, newer);
    let anchor = model_at(&pair, "anchor", MprProjection::Axial);
    let initial_peak = transition_peak(&dates, &anchor);
    let mut pair_ui = PairMprUi::new(&anchor, dates.clone(), PlaceId::ONE, false, initial_peak)
        .expect("initial view fits its exact transition peak");
    assert_eq!(pair_ui.view.budget_bytes(), initial_peak);
    assert!(
        pair_ui
            .view
            .current_peak_bytes()
            .is_some_and(|peak| peak <= initial_peak),
        "shown panes fit the transition peak"
    );
    let keys_before = pair_ui.view.shown_plane_keys();
    let labels_before = pair_ui.labels();

    // Projection change: new sample bytes are added while old panes remain.
    let coronal = model_at(&pair, "anchor", MprProjection::Coronal);
    let error = pair_ui
        .apply_model(&coronal)
        .expect_err("projection budget refusal");
    match error {
        PairViewError::Budget {
            required_bytes,
            budget_bytes,
        } => {
            assert_eq!(budget_bytes, initial_peak);
            assert!(required_bytes > budget_bytes);
        }
        other => panic!("expected budget error, got {other:?}"),
    }
    assert_eq!(pair_ui.view.shown_plane_keys(), keys_before);
    assert_eq!(pair_ui.labels(), labels_before);

    // Slant change: a tilted frame triad needs another sampled plane grid.
    let mut tilted = anchor.clone();
    let (sin, cos) = 10.0_f64.to_radians().sin_cos();
    let tilted_frames = [
        PlaneAxes {
            column: [1.0, 0.0, 0.0],
            row: [0.0, cos, sin],
            normal: [0.0, -sin, cos],
        },
        PlaneAxes {
            column: [0.0, cos, sin],
            row: [0.0, sin, -cos],
            normal: [-1.0, 0.0, 0.0],
        },
        PlaneAxes {
            column: [1.0, 0.0, 0.0],
            row: [0.0, sin, -cos],
            normal: [0.0, cos, sin],
        },
    ];
    tilted
        .set_frames(PlaceId::ONE, tilted_frames)
        .expect("tilted pair basis");
    let error = pair_ui
        .apply_model(&tilted)
        .expect_err("tilt budget refusal");
    assert!(matches!(error, PairViewError::Budget { .. }), "{error:?}");
    assert_eq!(pair_ui.view.shown_plane_keys(), keys_before);
    assert_eq!(pair_ui.labels(), labels_before);

    // With enough budget the same changes succeed and the plane size change
    // is visible in the prepared panes (sagittal differs from axial).
    let mut big_ui = PairMprUi::new(&anchor, dates.clone(), PlaceId::ONE, false, HUGE_BUDGET)
        .expect("large-budget view");
    let axial_dims = pane_dims(&big_ui.view);
    let sagittal = model_at(&pair, "anchor", MprProjection::Sagittal);
    let update = big_ui.apply_model(&sagittal).expect("sagittal change");
    assert_eq!(update.sampled, [true, true]);
    let sagittal_dims = pane_dims(&big_ui.view);
    assert_ne!(axial_dims, sagittal_dims);
    let mut tilt_ui =
        PairMprUi::new(&anchor, dates, PlaceId::ONE, false, HUGE_BUDGET).expect("tilt-budget view");
    let update = tilt_ui
        .apply_model(&tilted)
        .expect("tilted change under large budget");
    assert_eq!(update.sampled, [true, false]);
    assert_eq!(update.changed, [true, false]);
    assert_eq!(
        tilt_ui.view.shown_plane_key(PlaceId::TWO),
        keys_before[1],
        "unchanged date pane keeps its key"
    );
    assert_ne!(
        tilt_ui.view.shown_plane_key(PlaceId::ONE),
        keys_before[0],
        "tilted date pane gets a new geometry key"
    );
}

#[test]
fn n16d_textures_reuse_for_same_projection_and_rebuild_on_change() {
    let pair = reference_pair();
    let (older, newer) = load_reference_volumes(&pair);
    let dates = pair_dates(&pair, older, newer);
    let anchor = model_at(&pair, "anchor", MprProjection::Axial);
    let mut pair_ui =
        PairMprUi::new(&anchor, dates, PlaceId::ONE, false, HUGE_BUDGET).expect("pair ui");
    let ctx = egui::Context::default();
    pair_ui
        .ensure_textures(&ctx, 8192)
        .expect("initial textures");
    assert_eq!(pair_ui.texture_loads, [1, 1]);
    let initial_ids = [pair_ui.texture_id(0), pair_ui.texture_id(1)];
    assert!(initial_ids[0].is_some() && initial_ids[1].is_some());

    // Shared axial step changes both geometry keys but keeps projection and
    // image dimensions: the same texture handles are updated in place.
    let mut stepped = anchor.clone();
    stepped
        .step_from(PlaceId::ONE, [0.0, 0.0, 1.25])
        .expect("axial step");
    let update = pair_ui.apply_model(&stepped).expect("stepped view");
    assert_eq!(update.sampled, [true, true]);
    pair_ui
        .ensure_textures(&ctx, 8192)
        .expect("stepped textures");
    assert_eq!(pair_ui.texture_loads, [2, 2]);
    assert_eq!(pair_ui.texture_reuses, [1, 1]);
    assert_eq!([pair_ui.texture_id(0), pair_ui.texture_id(1)], initial_ids);

    // A local correction changes only the older date: the newer pane is
    // reused without a sample or texture upload.
    let mut corrected = stepped.clone();
    corrected
        .correct_local(PlaceId::ONE, [0.0, 0.0, 1.25])
        .expect("older correction");
    let update = pair_ui.apply_model(&corrected).expect("corrected view");
    assert_eq!(update.changed, [true, false]);
    assert_eq!(update.sampled, [true, false]);
    pair_ui
        .ensure_textures(&ctx, 8192)
        .expect("corrected textures");
    assert_eq!(pair_ui.texture_loads, [3, 2]);

    // Changing the projection never reuses a texture handle of another plane
    // kind, even if dimensions happened to coincide.
    let coronal = model_at(&pair, "anchor", MprProjection::Coronal);
    let update = pair_ui.apply_model(&coronal).expect("coronal view");
    assert_eq!(update.sampled, [true, true]);
    pair_ui
        .ensure_textures(&ctx, 8192)
        .expect("coronal textures");
    assert_eq!(pair_ui.texture_loads, [4, 3]);
    assert_ne!(pair_ui.texture_id(0), initial_ids[0]);
    assert_ne!(pair_ui.texture_id(1), initial_ids[1]);

    // Shared W/C updates all shown frames without changing plane keys.
    let keys_before = pair_ui.view.shown_plane_keys();
    let changed =
        pair_ui.apply_window(WindowSlot::Two, WindowValues::new(500, 50).expect("window"));
    assert_eq!(changed, [true, true]);
    assert_eq!(pair_ui.view.shown_plane_keys(), keys_before);
    pair_ui
        .ensure_textures(&ctx, 8192)
        .expect("window textures");
    assert_eq!(pair_ui.texture_loads, [5, 4]);
    assert_eq!(pair_ui.texture_reuses, [2, 1]);
}

#[test]
fn n16d_overlays_membership_foreign_marks_stale_drafts_and_return() {
    let pair = reference_pair();
    let (older, newer) = load_reference_volumes(&pair);
    let dates = pair_dates(&pair, older, newer);
    let anchor = model_at(&pair, "anchor", MprProjection::Axial);
    let mut view =
        PairMprView::new(&anchor, dates, PlaceId::ONE, false, HUGE_BUDGET).expect("pair view");
    let older_key = view.shown_plane_key(PlaceId::ONE).expect("older key");
    let newer_key = view.shown_plane_key(PlaceId::TWO).expect("newer key");
    let older_line =
        Measurement::Line(LineMeasurement::new([3.0, 3.0], [5.0, 3.0]).expect("older line"));
    let newer_line =
        Measurement::Line(LineMeasurement::new([6.0, 4.0], [8.0, 4.0]).expect("newer line"));
    let mut measurements = MeasurementStore::default();
    assert!(measurements.push(older_key, older_line));
    assert!(measurements.push(newer_key, newer_line));
    let stale_geometry = match newer_key {
        FrameKey::Mpr { geometry, .. } => geometry,
        _ => panic!("MPR key"),
    };
    let stale_key = FrameKey::Mpr {
        generation: 1,
        series: 42,
        geometry: stale_geometry,
    };
    let stale_line =
        Measurement::Line(LineMeasurement::new([1.0, 1.0], [2.0, 1.0]).expect("stale line"));
    assert!(measurements.push(stale_key, stale_line));
    let (density, colors) = default_overlay_params();
    let mut cache = HashMap::new();
    let overlays =
        KddvApp::prepare_pair_overlays(&view, &measurements, None, &mut cache, density, colors);
    assert_eq!(overlays[0].fixed.len(), 1);
    assert_eq!(overlays[0].fixed[0].measurement, older_line);
    assert_eq!(overlays[1].fixed.len(), 1);
    assert_eq!(overlays[1].fixed[0].measurement, newer_line);

    // Direct membership refusal of a mismatched/stale requested key.
    let older_pane = view
        .pane(PlaceId::ONE)
        .and_then(PairPaneState::ready)
        .expect("older pane");
    assert!(measure_ui::build_shown_plane_overlay(
        Some(older_key),
        Some(older_pane.image()),
        newer_key,
        &[newer_line],
        None,
        &mut cache,
        density,
        colors,
    )
    .is_none());
    assert!(measure_ui::build_shown_plane_overlay(
        None,
        Some(older_pane.image()),
        older_key,
        &[older_line],
        None,
        &mut cache,
        density,
        colors,
    )
    .is_none());

    // A draft exists only on the active date and only on its shown plane.
    let old_draft = ActiveTool {
        key: older_key,
        kind: ToolKind::Ruler,
        draft: ToolDraft::RulerPending,
    };
    let overlays = KddvApp::prepare_pair_overlays(
        &view,
        &measurements,
        Some(&old_draft),
        &mut cache,
        density,
        colors,
    );
    assert!(overlays[0].draft.is_some());
    assert!(overlays[1].draft.is_none());
    let new_draft = ActiveTool {
        key: newer_key,
        kind: ToolKind::Ruler,
        draft: ToolDraft::RulerPending,
    };
    let overlays = KddvApp::prepare_pair_overlays(
        &view,
        &measurements,
        Some(&new_draft),
        &mut cache,
        density,
        colors,
    );
    assert!(overlays[0].draft.is_none());
    assert!(overlays[1].draft.is_none());
    assert!(view.set_active_place(PlaceId::TWO));
    let overlays = KddvApp::prepare_pair_overlays(
        &view,
        &measurements,
        Some(&new_draft),
        &mut cache,
        density,
        colors,
    );
    assert!(overlays[0].draft.is_none());
    assert!(overlays[1].draft.is_some());

    // Refused replacement keeps old shown keys and old overlays.
    view.set_fail_sample_place(Some(PlaceId::TWO));
    let coronal = model_at(&pair, "anchor", MprProjection::Coronal);
    assert!(view.apply_model(&coronal).is_err());
    assert_eq!(view.shown_plane_keys(), [Some(older_key), Some(newer_key)]);
    let overlays = KddvApp::prepare_pair_overlays(
        &view,
        &measurements,
        Some(&new_draft),
        &mut cache,
        density,
        colors,
    );
    assert_eq!(overlays[0].fixed.len(), 1);
    assert_eq!(overlays[1].fixed.len(), 1);
    assert!(overlays[1].draft.is_some());
    view.set_fail_sample_place(None);

    // A stale draft does not appear after a successful change to a plane
    // with another key; returning to the old plane restores marks and draft.
    assert!(view.set_active_place(PlaceId::ONE));
    let out_high = model_at(&pair, "out_high", MprProjection::Axial);
    view.apply_model(&out_high).expect("out-of-coverage change");
    let overlays = KddvApp::prepare_pair_overlays(
        &view,
        &measurements,
        Some(&old_draft),
        &mut cache,
        density,
        colors,
    );
    assert!(overlays[0].fixed.is_empty());
    assert!(overlays[0].draft.is_none());
    assert!(overlays[1].fixed.is_empty());
    assert!(overlays[1].draft.is_none());
    view.apply_model(&anchor).expect("return to anchor");
    let overlays = KddvApp::prepare_pair_overlays(
        &view,
        &measurements,
        Some(&old_draft),
        &mut cache,
        density,
        colors,
    );
    assert_eq!(overlays[0].fixed.len(), 1);
    assert_eq!(overlays[1].fixed.len(), 1);
    assert!(overlays[0].draft.is_some());
    assert!(overlays[1].draft.is_none());
}

#[test]
fn n16d_equal_areas_and_out_of_coverage_draw_without_pixels() {
    let area = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(900.0, 500.0));
    let rects = equal_pair_rects(area);
    assert!((rects[0].width() - rects[1].width()).abs() <= 1e-6);
    assert_eq!(rects[0].height(), rects[1].height());
    assert_eq!(rects[0].min, area.min);
    assert_eq!(rects[1].max, area.max);
    assert_eq!(rects[0].max.x, rects[1].min.x);
    assert_eq!(rects[0].width(), 450.0);
    assert_eq!(rects[1].width(), 450.0);

    let pair = reference_pair();
    let (older, newer) = load_reference_volumes(&pair);
    let dates = pair_dates(&pair, older, newer);
    let out_high = model_at(&pair, "out_high", MprProjection::Axial);
    let mut pair_ui = PairMprUi::new(&out_high, dates.clone(), PlaceId::ONE, false, HUGE_BUDGET)
        .expect("pair ui");
    let ctx = egui::Context::default();
    pair_ui.ensure_textures(&ctx, 8192).expect("textures");
    assert_eq!(
        pair_ui.texture_loads,
        [0, 1],
        "empty place has no texture; covered date uploads one"
    );
    assert!(pair_ui.texture_id(0).is_none());
    assert!(pair_ui.texture_id(1).is_some());
    let overlays = [ToolOverlay::default(), ToolOverlay::default()];
    let input = egui::RawInput {
        screen_rect: Some(area),
        ..Default::default()
    };
    let mut showed = false;
    let mut geometries = [None; 2];
    let mut output = ctx.run_ui(input, |ui| {
        let drawn = pair_ui.draw(ui, &overlays, false);
        showed = drawn.0;
        geometries = drawn.1;
    });
    output.textures_delta.clear();
    assert!(showed);
    assert!(
        geometries[0].is_none(),
        "out-of-coverage place draws no pixels or geometry"
    );
    assert!(geometries[1].is_some());
    assert_eq!(geometries[1].expect("newer geometry").area, rects[1]);

    // Both covered dates draw two equal areas in fixed place order.
    let anchor = model_at(&pair, "anchor", MprProjection::Axial);
    let mut ready_ui =
        PairMprUi::new(&anchor, dates, PlaceId::ONE, true, HUGE_BUDGET).expect("ready pair ui");
    ready_ui
        .ensure_textures(&ctx, 8192)
        .expect("ready textures");
    let input = egui::RawInput {
        screen_rect: Some(area),
        ..Default::default()
    };
    let mut ready_showed = false;
    let mut ready_geometries = [None; 2];
    let mut output = ctx.run_ui(input, |ui| {
        let drawn = ready_ui.draw(ui, &overlays, false);
        ready_showed = drawn.0;
        ready_geometries = drawn.1;
    });
    output.textures_delta.clear();
    assert!(ready_showed);
    let left = ready_geometries[0].expect("older geometry");
    let right = ready_geometries[1].expect("newer geometry");
    assert!((left.area.width() - right.area.width()).abs() <= 1e-6);
    assert_eq!(left.area.height(), right.area.height());
    assert_eq!(left.area.max.x, right.area.min.x);
    assert_eq!(left.area, rects[0]);
    assert_eq!(right.area, rects[1]);
}

#[test]
fn n17f_pair_texture_limit_refuses_second_pane_and_keeps_previous_pair() {
    let pair = reference_pair();
    let (older, newer) = load_reference_volumes(&pair);
    let dates = pair_dates(&pair, older, newer);
    let anchor = model_at(&pair, "anchor", MprProjection::Axial);
    let ctx = egui::Context::default();

    // Find a target projection whose second (newer) pane is larger than the
    // first, so limiting max_texture_side can refuse only the second pane.
    let mut selected = None;
    for projection in [MprProjection::Coronal, MprProjection::Sagittal] {
        let target = model_at(&pair, "anchor", projection);
        let probe = PairMprView::new(&target, dates.clone(), PlaceId::ONE, false, HUGE_BUDGET)
            .expect("probe target");
        let dims = pane_dims(&probe);
        let first_max = dims[0].0.max(dims[0].1);
        let second_max = dims[1].0.max(dims[1].1);
        if first_max > 0 && second_max > first_max {
            selected = Some((projection, first_max));
            break;
        }
    }
    let (target_projection, limit) = selected.expect("a larger second pair pane");
    let target = model_at(&pair, "anchor", target_projection);
    let mut pair_ui =
        PairMprUi::new(&anchor, dates, PlaceId::ONE, false, HUGE_BUDGET).expect("pair ui");
    pair_ui
        .ensure_textures(&ctx, 8192)
        .expect("initial textures");
    let labels_before = pair_ui.labels();
    let keys_before = pair_ui.view.shown_plane_keys();
    let cameras_before = pair_ui.cameras;
    let sentinel_geometry = ViewGeometry {
        area: egui::Rect::from_min_size(egui::pos2(1.0, 2.0), egui::vec2(10.0, 20.0)),
        image_width: 11.0,
        image_height: 22.0,
    };
    pair_ui.panel_geometries = [Some(sentinel_geometry), None];
    let ids_before = [pair_ui.texture_id(0), pair_ui.texture_id(1)];
    let loads_before = pair_ui.texture_loads;

    pair_ui.set_texture_limit(limit);
    let error = pair_ui
        .apply_model(&target)
        .expect_err("second pane exceeds texture limit");
    assert!(error.message().contains("лимит GPU"), "{}", error.message());
    assert_eq!(pair_ui.labels(), labels_before);
    assert_eq!(pair_ui.view.shown_plane_keys(), keys_before);
    assert_eq!(pair_ui.cameras, cameras_before);
    assert_eq!(pair_ui.panel_geometries, [Some(sentinel_geometry), None]);
    assert_eq!([pair_ui.texture_id(0), pair_ui.texture_id(1)], ids_before);
    pair_ui
        .ensure_textures(&ctx, 8192)
        .expect("previous textures stay valid");
    assert_eq!(pair_ui.texture_loads, loads_before);

    // Reapplying a prepared target must not overwrite the rollback snapshot.
    pair_ui.set_texture_limit(8192);
    pair_ui.apply_model(&target).expect("prepare target");
    let repeated = pair_ui.apply_model(&target).expect("repeat target");
    assert_eq!(repeated.sampled, [false, false]);
    assert!(pair_ui.rollback_display());
    assert_eq!(pair_ui.view.shown_plane_keys(), keys_before);
    assert_eq!(pair_ui.labels(), labels_before);

    // Retry after restoring the texture limit succeeds for both dates.
    let update = pair_ui.apply_model(&target).expect("target fits again");
    assert_eq!(update.sampled, [true, true]);
    pair_ui
        .ensure_textures(&ctx, 8192)
        .expect("target textures");
    assert_eq!(pair_ui.view.shown_plane_keys().len(), 2);
    assert!(pair_ui
        .labels()
        .iter()
        .all(|label| label.projection == target_projection));
}
