//! N16f temporary active-date correction triptych tests on the N16a analytic
//! reference pair. No display window or user input is used.

use super::pair_reference::{reference_pair, Landmark, ReferencePair, LANDMARKS};
use super::*;
use kddv_native::mpr::{MprVolume, PlaneKind};
use kddv_native::mpr_load::{MprLoader, MprSeriesKey, PairMprSeries};
use kddv_native::mpr_orientation::{MprOrientation, PlaneAxes};
use kddv_native::mpr_pair::{PairMpr, PairPlaceInput};
use kddv_native::mpr_view::MprProjection;
use kddv_native::slice_geometry::SliceStack;
use kddv_native::workspace::PlaceId;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

const HUGE_BUDGET: usize = 1 << 40;
const CLOSE: f64 = 1e-7;

fn load_reference_volumes(pair: &ReferencePair) -> (Arc<MprVolume>, Arc<MprVolume>) {
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n16f-pair", || {}, pair.reader()).expect("loader");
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

fn controller_at(
    pair: &ReferencePair,
    dates: [PairViewDate; 2],
    active_place: PlaceId,
    projection: MprProjection,
    budget: usize,
) -> PairMprController {
    let model = model_at(pair, "anchor", projection);
    PairMprController::new(model, dates, active_place, false, budget).expect("controller")
}

fn other_place(place: PlaceId) -> PlaceId {
    match place {
        PlaceId::ONE => PlaceId::TWO,
        _ => PlaceId::ONE,
    }
}

fn close(actual: f64, expected: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= CLOSE,
        "{what}: expected {expected}, got {actual}"
    );
}

fn close3(actual: [f64; 3], expected: [f64; 3], what: &str) {
    for axis in 0..3 {
        close(actual[axis], expected[axis], &format!("{what}[{axis}]"));
    }
}

fn close_frame(actual: PlaneAxes, expected: PlaneAxes, what: &str) {
    close3(actual.column, expected.column, &format!("{what} column"));
    close3(actual.row, expected.row, &format!("{what} row"));
    close3(actual.normal, expected.normal, &format!("{what} normal"));
}

fn frames_of(volume: &MprVolume) -> [PlaneAxes; 3] {
    let orientation = MprOrientation::from_volume(volume).expect("volume orientation");
    [
        orientation.frame(PlaneKind::Axial),
        orientation.frame(PlaneKind::Sagittal),
        orientation.frame(PlaneKind::Coronal),
    ]
}

fn key_owner(key: FrameKey) -> (u64, usize) {
    match key {
        FrameKey::Mpr {
            generation, series, ..
        } => (generation, series),
        _ => panic!("expected an MPR frame key"),
    }
}

fn point(controller: &PairMprController, place: PlaceId) -> [f64; 3] {
    controller
        .model()
        .point_patient(place)
        .expect("model point")
}

fn assert_neighbor_unchanged(
    controller: &PairMprController,
    neighbor: PlaceId,
    expected_point: [f64; 3],
    expected_local: [f64; 3],
    expected_frames: [PlaneAxes; 3],
    expected_key: Option<FrameKey>,
) {
    close3(
        point(controller, neighbor),
        expected_point,
        "neighbour patient point",
    );
    close3(
        controller
            .model()
            .point_local(neighbor)
            .expect("neighbour local point"),
        expected_local,
        "neighbour local point",
    );
    for (index, expected) in expected_frames.into_iter().enumerate() {
        close_frame(
            controller
                .model()
                .frames(neighbor)
                .expect("neighbour frames")[index],
            expected,
            "neighbour frame",
        );
    }
    assert_eq!(
        controller.ui.view.shown_plane_key(neighbor),
        expected_key,
        "neighbour pane key"
    );
}

#[test]
fn n16f_both_sides_correction_point_and_rotation_stay_on_active_date() {
    let pair = reference_pair();
    let (older, newer) = load_reference_volumes(&pair);
    for (active, projection) in [
        (PlaceId::ONE, MprProjection::Axial),
        (PlaceId::TWO, MprProjection::Coronal),
    ] {
        let dates = pair_dates(&pair, older.clone(), newer.clone());
        let mut controller = controller_at(&pair, dates, active, projection, HUGE_BUDGET);
        let neighbor = other_place(active);
        let neighbor_point = point(&controller, neighbor);
        let neighbor_local = controller.model().point_local(neighbor).unwrap();
        let neighbor_frames = controller.model().frames(neighbor).unwrap();
        let neighbor_key = controller.ui.view.shown_plane_key(neighbor);
        let neighbor_builds = controller.ui.view.sample_builds;
        let model_before = controller.model().clone();
        let active_point = point(&controller, active);
        let active_frames = controller.model().frames(active).unwrap();
        let pair_keys_before = controller.ui.view.shown_plane_keys();

        assert!(controller.open_correction().expect("open correction"));
        assert!(controller.correction_active());
        assert_eq!(
            controller.correction_comparison_projection(),
            Some(projection)
        );
        assert_eq!(controller.correction_active_projection(), Some(projection));
        let correction = controller.correction.as_ref().expect("correction");
        assert_eq!(correction.active_place, active);
        close3(
            correction.point_patient(),
            active_point,
            "initial correction point",
        );
        let initial_frames = correction.frames().expect("correction frames");
        for (index, expected) in active_frames.into_iter().enumerate() {
            close_frame(initial_frames[index], expected, "initial frame");
        }
        let keys = controller.correction_plane_keys().expect("correction keys");
        for (index, key) in keys.into_iter().enumerate() {
            let key = key.expect("correction plane key");
            assert_eq!(
                key_owner(key),
                (1, if active == PlaceId::ONE { 0 } else { 1 }),
                "correction key belongs to the active date only"
            );
            for other in keys.iter().skip(index + 1).flatten() {
                assert_ne!(key, *other);
            }
        }
        assert_eq!(
            controller.ui.view.sample_builds, neighbor_builds,
            "opening correction does not resample the pair panes"
        );
        assert_eq!(
            controller.ui.view.shown_plane_keys(),
            pair_keys_before,
            "pair panes stay untouched while correction is open"
        );
        assert_neighbor_unchanged(
            &controller,
            neighbor,
            neighbor_point,
            neighbor_local,
            neighbor_frames,
            neighbor_key,
        );

        // Pure rotation around the active panel normal: the active plane key
        // stays exact, the other two change, points and the neighbour do not.
        let active_index = projection.index();
        let builds_before = controller.correction.as_ref().unwrap().ui.plane_builds;
        let key_before = controller
            .correction_plane_key(projection)
            .expect("active correction key");
        assert!(controller.rotate_correction(1, 10).expect("pure rotation"));
        assert!(controller.correction.as_ref().unwrap().ui.view.is_oblique());
        let builds_after = controller.correction.as_ref().unwrap().ui.plane_builds;
        for slot in 0..3 {
            if slot == active_index {
                assert_eq!(builds_after[slot], builds_before[slot]);
            } else {
                assert!(builds_after[slot] > builds_before[slot]);
            }
        }
        assert_eq!(
            controller.correction_plane_key(projection),
            Some(key_before),
            "active correction plane stays bit-exact on pure rotation"
        );
        close3(
            controller.correction_point_patient().unwrap(),
            active_point,
            "pure rotation keeps point",
        );
        assert_eq!(controller.model(), &model_before);
        assert_neighbor_unchanged(
            &controller,
            neighbor,
            neighbor_point,
            neighbor_local,
            neighbor_frames,
            neighbor_key,
        );

        // Panel switch inside the triptych follows ordinary MPR order with
        // boundaries instead of wrapping, and does not touch the pair.
        let start = controller.correction_active_projection().unwrap();
        assert!(controller
            .activate_correction_panel(MprProjection::Sagittal)
            .expect("activate sagittal"));
        assert_eq!(
            controller.correction_active_projection(),
            Some(MprProjection::Sagittal)
        );
        let next = controller.cycle_projection().expect("Tab cycles panel");
        assert_eq!(next, MprProjection::Coronal);
        assert_eq!(
            controller.correction_active_projection(),
            Some(MprProjection::Coronal)
        );
        assert_eq!(
            controller.projection(),
            projection,
            "Tab inside the triptych does not change the pair projection"
        );
        controller
            .activate_correction_panel(start)
            .expect("return to comparison panel");
        assert_eq!(controller.correction_active_projection(), Some(projection));
        assert_eq!(controller.model(), &model_before);

        // Repeated M accepts the tilt; the neighbour keeps its exact point,
        // frames and measurement key, while the active pair key becomes the
        // correction comparison key.
        let correction_frames = controller.correction.as_ref().unwrap().frames().unwrap();
        let correction_key = controller
            .correction_plane_key(projection)
            .expect("comparison key");
        assert!(controller.toggle_correction().expect("commit correction"));
        assert!(!controller.correction_active());
        assert_eq!(controller.projection(), projection);
        close3(
            point(&controller, active),
            active_point,
            "accepted active point",
        );
        for (index, expected) in correction_frames.into_iter().enumerate() {
            close_frame(
                controller.model().frames(active).unwrap()[index],
                expected,
                "accepted frame",
            );
        }
        assert_eq!(
            controller.ui.view.shown_plane_key(active),
            Some(correction_key),
            "pair active pane key matches the correction comparison plane"
        );
        assert_neighbor_unchanged(
            &controller,
            neighbor,
            neighbor_point,
            neighbor_local,
            neighbor_frames,
            neighbor_key,
        );
    }
}

#[test]
fn n16f_panel_change_translation_and_corrected_axes_after_commit() {
    let pair = reference_pair();
    let (older, newer) = load_reference_volumes(&pair);
    for active in [PlaceId::ONE, PlaceId::TWO] {
        let dates = pair_dates(&pair, older.clone(), newer.clone());
        let mut controller = controller_at(&pair, dates, active, MprProjection::Axial, HUGE_BUDGET);
        let neighbor = other_place(active);
        let neighbor_point = point(&controller, neighbor);
        let neighbor_local = controller.model().point_local(neighbor).unwrap();
        let neighbor_frames = controller.model().frames(neighbor).unwrap();
        let neighbor_key = controller.ui.view.shown_plane_key(neighbor);
        let neighbor_builds = controller.ui.view.sample_builds;
        let base_point = point(&controller, active);
        let active_volume = if active == PlaceId::ONE {
            Arc::clone(&older)
        } else {
            Arc::clone(&newer)
        };

        assert!(controller.open_correction().expect("open"));
        // H/L boundary on the first panel stops, then Sagittal is selected.
        assert!(!controller
            .select_correction_panel(-1)
            .expect("left boundary"));
        assert!(controller.select_correction_panel(1).expect("H/L right"));
        assert_eq!(
            controller.correction_active_projection(),
            Some(MprProjection::Sagittal)
        );
        let sagittal_key = controller
            .correction_plane_key(MprProjection::Sagittal)
            .expect("sagittal key");
        let axial_key = controller
            .correction_plane_key(MprProjection::Axial)
            .expect("axial key");
        assert!(controller
            .rotate_correction(1, 15)
            .expect("rotate sagittal"));
        let sagittal_after = controller
            .correction_plane_key(MprProjection::Sagittal)
            .expect("sagittal after");
        assert_eq!(sagittal_key, sagittal_after);
        assert_ne!(
            controller
                .correction_plane_key(MprProjection::Axial)
                .expect("axial after"),
            axial_key
        );
        assert_eq!(controller.model(), controller.committed_model());
        assert_neighbor_unchanged(
            &controller,
            neighbor,
            neighbor_point,
            neighbor_local,
            neighbor_frames,
            neighbor_key,
        );

        // Scroll the correction along the now tilted axial panel normal:
        // only the active date point moves, exactly along that normal.
        assert!(controller
            .activate_correction_panel(MprProjection::Axial)
            .expect("back to axial"));
        let tilted_frames = controller.correction.as_ref().unwrap().frames().unwrap();
        let tilted_normal = tilted_frames[MprProjection::Axial.index()].normal;
        assert!(
            (tilted_normal[1].abs() + tilted_normal[2].abs()) > 0.1,
            "tilted normal differs from the series axial normal"
        );
        let before_scroll = controller.correction_point_patient().unwrap();
        let step =
            MprOrientation::physical_step(&active_volume, tilted_normal).expect("physical step");
        assert!(controller.scroll(1, 1));
        assert!(controller.flush().expect("correction scroll"));
        let moved_point = controller.correction_point_patient().unwrap();
        let expected_move = [
            before_scroll[0] + tilted_normal[0] * step,
            before_scroll[1] + tilted_normal[1] * step,
            before_scroll[2] + tilted_normal[2] * step,
        ];
        close3(
            moved_point,
            expected_move,
            "correction scroll along tilted normal",
        );
        close3(
            point(&controller, neighbor),
            neighbor_point,
            "neighbour stays during correction scroll",
        );
        close3(
            point(&controller, active),
            base_point,
            "pair active stays uncommitted during correction",
        );

        // Crosshair movement by pixels also changes only the active correction
        // date and is accepted together with the tilt on repeated M.
        assert!(controller
            .move_correction_point(1, 0, 2)
            .expect("crosshair move"));
        let translated = controller.correction_point_patient().unwrap();
        assert_ne!(translated, moved_point);
        assert_eq!(
            controller.model().point_patient(active),
            Some(base_point),
            "pair target is not changed before repeated M"
        );
        assert_neighbor_unchanged(
            &controller,
            neighbor,
            neighbor_point,
            neighbor_local,
            neighbor_frames,
            neighbor_key,
        );

        let accepted_frames = controller.correction.as_ref().unwrap().frames().unwrap();
        let comparison_key = controller
            .correction_plane_key(MprProjection::Axial)
            .expect("comparison key");
        assert!(controller.commit_correction().expect("commit"));
        assert!(!controller.correction_active());
        assert_eq!(controller.projection(), MprProjection::Axial);
        close3(
            point(&controller, active),
            translated,
            "accepted translated point",
        );
        for (index, expected) in accepted_frames.into_iter().enumerate() {
            close_frame(
                controller.model().frames(active).unwrap()[index],
                expected,
                "accepted rotation with translation",
            );
        }
        assert_eq!(
            controller.ui.view.shown_plane_key(active),
            Some(comparison_key)
        );
        assert_eq!(
            controller.ui.view.sample_builds[neighbor.index()],
            neighbor_builds[neighbor.index()]
        );
        assert_neighbor_unchanged(
            &controller,
            neighbor,
            neighbor_point,
            neighbor_local,
            neighbor_frames,
            neighbor_key,
        );

        // Next shared step goes along the corrected local axes: the active
        // date moves along its tilted axial normal, the neighbour follows in
        // its own basis with the same local normal component, not copied
        // patient coordinates.
        let corrected_normal = controller.model().basis(active).unwrap().normal;
        let neighbor_normal = controller.model().basis(neighbor).unwrap().normal;
        let step_mm = MprOrientation::physical_step(&active_volume, corrected_normal)
            .expect("corrected step");
        let before_active = point(&controller, active);
        let before_neighbor = point(&controller, neighbor);
        assert!(controller.scroll(1, 1));
        assert!(controller.flush().expect("paired step after correction"));
        close3(
            point(&controller, active),
            [
                before_active[0] + corrected_normal[0] * step_mm,
                before_active[1] + corrected_normal[1] * step_mm,
                before_active[2] + corrected_normal[2] * step_mm,
            ],
            "active follows corrected local normal",
        );
        close3(
            point(&controller, neighbor),
            [
                before_neighbor[0] + neighbor_normal[0] * step_mm,
                before_neighbor[1] + neighbor_normal[1] * step_mm,
                before_neighbor[2] + neighbor_normal[2] * step_mm,
            ],
            "neighbour follows its own basis with shared local step",
        );

        // Repeated entry starts from the accepted tilted point and frames and
        // does not resample the pair until another change is committed.
        let keys_after_step = controller.ui.view.shown_plane_keys();
        let builds_before_reopen = controller.ui.view.sample_builds;
        let point_after_step = point(&controller, active);
        assert!(controller.open_correction().expect("repeat entry"));
        assert_eq!(
            controller.correction_active_projection(),
            Some(MprProjection::Axial)
        );
        close3(
            controller.correction_point_patient().unwrap(),
            point_after_step,
            "repeat entry point",
        );
        let reopened_frames = controller.correction.as_ref().unwrap().frames().unwrap();
        for (index, expected) in reopened_frames.into_iter().enumerate() {
            close_frame(
                expected,
                controller.model().frames(active).unwrap()[index],
                "repeat entry frame",
            );
        }
        assert_eq!(
            controller.correction_plane_key(MprProjection::Axial),
            controller.ui.view.shown_plane_key(active)
        );
        assert_eq!(controller.ui.view.sample_builds, builds_before_reopen);
        assert!(controller.toggle_correction().expect("close unchanged"));
        assert!(!controller.correction_active());
        assert_eq!(controller.ui.view.shown_plane_keys(), keys_after_step);
        assert_eq!(controller.ui.view.sample_builds, builds_before_reopen);
    }
}

#[test]
fn n16f_reset_crosshair_and_measurement_keys() {
    let pair = reference_pair();
    let (older, newer) = load_reference_volumes(&pair);
    let dates = pair_dates(&pair, older.clone(), newer);
    let mut controller = controller_at(
        &pair,
        dates,
        PlaceId::ONE,
        MprProjection::Axial,
        HUGE_BUDGET,
    );
    let neighbor = PlaceId::TWO;
    let neighbor_point = point(&controller, neighbor);
    let neighbor_local = controller.model().point_local(neighbor).unwrap();
    let neighbor_frames = controller.model().frames(neighbor).unwrap();
    let neighbor_key = controller.ui.view.shown_plane_key(neighbor);
    let anchor_patient = landmark("anchor").patient_mm;

    assert!(controller.open_correction().expect("open correction"));
    let comparison_key = controller
        .correction_plane_key(MprProjection::Axial)
        .expect("comparison key");
    assert!(controller.set_crosshair_visible(true));
    for projection in MprProjection::ALL {
        let overlay = controller
            .correction_crosshair_overlay(projection)
            .expect("correction crosshair available");
        let correction = controller.correction.as_ref().unwrap();
        let point = correction.point_patient();
        let expected = correction
            .ui
            .view
            .oblique_plane(projection)
            .expect("correction plane")
            .patient_to_pixel(point);
        close(overlay.center[0], expected[0], "crosshair column");
        close(overlay.center[1], expected[1], "crosshair row");
    }
    let keys_before_c = controller.correction_plane_keys();
    assert!(controller.set_crosshair_visible(false));
    assert!(controller
        .correction_crosshair_overlay(MprProjection::Axial)
        .is_none());
    assert_eq!(controller.correction_plane_keys(), keys_before_c);
    close3(
        controller.model().point_patient(PlaceId::ONE).unwrap(),
        anchor_patient,
        "crosshair toggle keeps target",
    );
    for (index, expected) in frames_of(&older).into_iter().enumerate() {
        close_frame(
            controller.model().frames(PlaceId::ONE).unwrap()[index],
            expected,
            "crosshair toggle keeps model frames",
        );
    }
    assert!(controller.set_crosshair_visible(true));

    // W/C updates both pair and correction frames without changing keys.
    let slot = WindowSlot::Two;
    let values = WindowValues::new(450, 45).expect("window");
    let keys_before_window = controller.correction_plane_keys();
    assert_eq!(controller.apply_window(slot, values), [true, true]);
    assert_eq!(controller.correction_plane_keys(), keys_before_window);
    assert_eq!(controller.window_slot(), slot);
    let correction = controller.correction.as_ref().unwrap();
    let pane = correction
        .ui
        .pane_for(MprProjection::Axial)
        .expect("windowed correction pane");
    assert_eq!(pane.frame.slot(), slot);
    assert_eq!(pane.frame.values(), values);

    // Rotate and move, then reset only the active date basis/point.
    assert!(controller.rotate_correction(1, 12).expect("rotate"));
    assert!(controller
        .move_correction_point(1, 1, 3)
        .expect("move correction point"));
    assert!(controller.correction.as_ref().unwrap().ui.view.is_oblique());
    let rotated_frame = controller.correction.as_ref().unwrap().frames().unwrap()[0];
    assert!(
        (rotated_frame.normal[1].abs() + rotated_frame.normal[2].abs()) > 0.01,
        "rotation tilted the axial frame"
    );
    let neighbor_builds = controller.ui.view.sample_builds;
    let model_before_reset = controller.model().clone();
    assert!(controller
        .reset_correction_orientation()
        .expect("reset correction orientation"));
    assert!(!controller.correction.as_ref().unwrap().ui.view.is_oblique());
    let reset_frames = controller.correction.as_ref().unwrap().frames().unwrap();
    for (index, expected) in frames_of(&older).into_iter().enumerate() {
        close_frame(reset_frames[index], expected, "reset frame");
    }
    // Reset snaps along the active base normal to the nearest base plane
    // while the pair model stays unchanged until repeated M.
    assert_eq!(controller.model(), &model_before_reset);
    close3(
        controller.model().point_patient(PlaceId::ONE).unwrap(),
        anchor_patient,
        "reset is not committed before repeated M",
    );
    assert_eq!(controller.ui.view.sample_builds, neighbor_builds);
    assert_neighbor_unchanged(
        &controller,
        neighbor,
        neighbor_point,
        neighbor_local,
        neighbor_frames,
        neighbor_key,
    );
    // Reset is idempotent and does not move the already exact base view.
    assert!(!controller
        .reset_correction_orientation()
        .expect("second reset"));

    let reset_point = controller.correction_point_patient().unwrap();
    let reset_key = controller
        .correction_plane_key(MprProjection::Axial)
        .expect("reset comparison key");
    assert!(controller.commit_correction().expect("commit reset"));
    close3(
        point(&controller, PlaceId::ONE),
        reset_point,
        "reset committed point",
    );
    assert_eq!(
        controller.ui.view.shown_plane_key(PlaceId::ONE),
        Some(reset_key)
    );
    // Reset returns to the same source axial plane (the in-plane point is
    // not part of the plane geometry key), so its measurement key is stable.
    assert_eq!(comparison_key, reset_key);
    assert_neighbor_unchanged(
        &controller,
        neighbor,
        neighbor_point,
        neighbor_local,
        neighbor_frames,
        neighbor_key,
    );

    // Measurement keys: the active pair key is the correction comparison key
    // after commit, foreign/stale geometry keys are rejected by the existing
    // membership check, and the neighbour key still addresses its own plane.
    let active_pane = controller
        .ui
        .view
        .pane(PlaceId::ONE)
        .and_then(PairPaneState::ready)
        .expect("active pane");
    assert!(measure_ui::build_shown_plane_overlay(
        Some(reset_key),
        Some(active_pane.image()),
        reset_key,
        &[],
        None,
        &mut HashMap::new(),
        settings::DensityMetrics::default(),
        settings::MeasurementColors::default(),
    )
    .is_some());
    assert!(measure_ui::build_shown_plane_overlay(
        Some(reset_key),
        Some(active_pane.image()),
        neighbor_key.expect("neighbor key"),
        &[],
        None,
        &mut HashMap::new(),
        settings::DensityMetrics::default(),
        settings::MeasurementColors::default(),
    )
    .is_none());
}

#[test]
fn n16f_memory_boundary_and_refusal_keep_last_agreed_view_with_retry() {
    let pair = reference_pair();
    let (older, newer) = load_reference_volumes(&pair);
    let dates = pair_dates(&pair, older, newer);

    // Probe exact controlled peaks with a huge budget.
    let mut probe = controller_at(
        &pair,
        dates.clone(),
        PlaceId::ONE,
        MprProjection::Axial,
        HUGE_BUDGET,
    );
    let pair_peak = probe.ui.view.current_peak_bytes().expect("pair peak bytes");
    assert!(probe.open_correction().expect("probe open"));
    let mut correction_peak = 0usize;
    for projection in MprProjection::ALL {
        let bytes = probe
            .correction
            .as_ref()
            .unwrap()
            .ui
            .view
            .oblique_plane(projection)
            .expect("probe correction plane")
            .sample_bytes()
            .expect("probe sample bytes");
        correction_peak = correction_peak.checked_add(bytes).expect("sample sum");
    }
    let open_peak = pair_peak.checked_add(correction_peak).expect("open peak");
    assert!(open_peak > pair_peak);
    let mut pair_planned_peak = 0usize;
    for date in &dates {
        pair_planned_peak = pair_planned_peak
            .checked_add(date.volume.bytes_used())
            .expect("pair volume sum");
    }
    for index in 0..2 {
        let Some(PairPaneState::Ready(pane)) = probe.ui.view.pane_at(index) else {
            panic!("probe pair pane {index} is ready");
        };
        pair_planned_peak = pair_planned_peak
            .checked_add(pane.plane.sample_bytes().expect("pair sample bytes"))
            .expect("pair planned sum");
    }
    assert!(open_peak > pair_planned_peak);
    let open_keys = probe.correction_plane_keys();
    let open_point = probe.correction_point_patient();
    let open_frames = probe.correction.as_ref().unwrap().frames();

    // Tight budget fits the pair and opening the triptych, but not a scroll
    // replacement of all three planes while the old panes are still alive.
    let mut tight = controller_at(
        &pair,
        dates.clone(),
        PlaceId::ONE,
        MprProjection::Axial,
        open_peak,
    );
    assert!(tight.open_correction().expect("open within exact budget"));
    let keys_before = tight.correction_plane_keys();
    let builds_before = tight.correction.as_ref().unwrap().ui.plane_builds;
    let model_before = tight.model().clone();
    let pair_keys_before = tight.ui.view.shown_plane_keys();
    assert!(tight.scroll(1, 1));
    let error = tight
        .flush()
        .expect_err("scroll replacement over memory budget");
    assert!(
        error.message().contains("Бюджет MPR"),
        "{}",
        error.message()
    );
    assert!(
        error.message().contains("поправка места 1"),
        "{}",
        error.message()
    );
    assert!(matches!(
        error,
        PairViewError::Correction {
            preserved: true,
            ..
        }
    ));
    assert!(tight.correction_active());
    assert_eq!(tight.correction_plane_keys(), keys_before);
    assert_eq!(tight.correction_plane_keys(), open_keys);
    assert_eq!(tight.correction_point_patient(), open_point);
    assert_eq!(tight.correction.as_ref().unwrap().frames(), open_frames);
    assert_eq!(
        tight.correction.as_ref().unwrap().ui.plane_builds,
        builds_before
    );
    assert_eq!(tight.model(), &model_before);
    assert_eq!(tight.ui.view.shown_plane_keys(), pair_keys_before);

    // Tight budget cannot even open the triptych if only the pair plan fits.
    let mut no_room = controller_at(
        &pair,
        dates.clone(),
        PlaceId::ONE,
        MprProjection::Axial,
        pair_planned_peak,
    );
    let error = no_room
        .open_correction()
        .expect_err("opening over memory budget");
    assert!(matches!(
        error,
        PairViewError::Correction {
            preserved: true,
            ..
        }
    ));
    assert!(!no_room.correction_active());
    assert_eq!(no_room.ui.view.shown_plane_keys(), pair_keys_before);
    assert_eq!(no_room.model(), &model_before);

    // Sampling refusal inside correction rolls back view, keys and frames;
    // clearing the refusal lets the same action be retried.
    let mut retry = controller_at(
        &pair,
        dates,
        PlaceId::ONE,
        MprProjection::Axial,
        HUGE_BUDGET,
    );
    assert!(retry.open_correction().expect("open for retry"));
    let keys_before_failure = retry.correction_plane_keys();
    let point_before_failure = retry.correction_point_patient();
    retry.correction.as_mut().unwrap().ui.fail_sample_projection = Some(MprProjection::Sagittal);
    let error = retry
        .rotate_correction(1, 10)
        .expect_err("injected correction sample refusal");
    assert!(
        error.message().contains("тестовый отказ"),
        "{}",
        error.message()
    );
    assert!(matches!(
        error,
        PairViewError::Correction {
            preserved: true,
            ..
        }
    ));
    assert!(!retry.correction.as_ref().unwrap().ui.view.is_oblique());
    assert_eq!(retry.correction_plane_keys(), keys_before_failure);
    assert_eq!(retry.correction_point_patient(), point_before_failure);
    assert!(retry.correction_active());
    retry.correction.as_mut().unwrap().ui.fail_sample_projection = None;
    assert!(retry.rotate_correction(1, 10).expect("retry rotation"));
    assert!(retry.correction.as_ref().unwrap().ui.view.is_oblique());
    assert_ne!(
        retry.correction_plane_key(MprProjection::Sagittal),
        keys_before_failure.unwrap()[1]
    );
    // Rotate around another panel so the comparison axial pane also changes
    // and repeated M must sample a replacement pair pane.
    assert!(retry
        .activate_correction_panel(MprProjection::Sagittal)
        .expect("sagittal panel"));
    assert!(retry.rotate_correction(1, 10).expect("second rotation"));
    assert_ne!(
        retry.correction_plane_key(MprProjection::Axial),
        keys_before_failure.unwrap()[0]
    );

    // Refused repeated M keeps the committed pair and the open correction;
    // clearing the refusal and repeating M succeeds.
    let committed_before = retry.committed_model().clone();
    let pair_keys = retry.ui.view.shown_plane_keys();
    retry.ui.view.set_fail_sample_place(Some(PlaceId::ONE));
    let error = retry
        .toggle_correction()
        .expect_err("injected pair commit refusal");
    assert!(error.message().contains("место 1"), "{}", error.message());
    assert!(retry.correction_active());
    assert_eq!(retry.model(), &committed_before);
    assert_eq!(retry.committed_model(), &committed_before);
    assert_eq!(retry.ui.view.shown_plane_keys(), pair_keys);
    retry.ui.view.set_fail_sample_place(None);
    assert!(retry.toggle_correction().expect("retry commit"));
    assert!(!retry.correction_active());
    assert_ne!(retry.model(), &committed_before);
}

#[test]
fn n17f_correction_triptych_texture_limit_refuses_whole_update_and_retries() {
    let pair = reference_pair();
    let (older, newer) = load_reference_volumes(&pair);
    let dates = pair_dates(&pair, older, newer);
    let ctx = egui::Context::default();
    let mut controller = controller_at(
        &pair,
        dates,
        PlaceId::ONE,
        MprProjection::Axial,
        HUGE_BUDGET,
    );
    controller.ui.set_texture_limit(8192);
    controller
        .ui
        .ensure_textures(&ctx, 8192)
        .expect("pair textures");
    controller.commit_textures();
    let model_before = controller.model().clone();
    let pair_keys = controller.ui.view.shown_plane_keys();

    // Texture limit refuses opening the whole triptych; the pair stays unchanged.
    controller.set_texture_limit(0);
    let error = controller
        .open_correction()
        .expect_err("triptych texture limit refusal");
    assert!(error.message().contains("лимит GPU"), "{}", error.message());
    assert!(!controller.correction_active());
    assert_eq!(controller.model(), &model_before);
    assert_eq!(controller.ui.view.shown_plane_keys(), pair_keys);

    // Restoring the limit opens the triptych and uploads all three panels.
    controller.set_texture_limit(8192);
    assert!(controller.open_correction().expect("retry open"));
    controller
        .correction
        .as_mut()
        .unwrap()
        .ui
        .ensure_textures(&ctx, 8192)
        .expect("triptych textures");
    controller.commit_textures();
    let keys_before = controller.correction_plane_keys();
    let point_before = controller.correction_point_patient();
    let frames_before = controller.correction.as_ref().unwrap().frames();
    let cameras_before = controller.correction.as_ref().unwrap().ui.cameras;
    let pair_keys_before = controller.ui.view.shown_plane_keys();

    controller.set_texture_limit(0);
    let error = controller
        .rotate_correction(1, 10)
        .expect_err("rotation texture limit refusal");
    assert!(error.message().contains("лимит GPU"), "{}", error.message());
    assert!(matches!(
        error,
        PairViewError::Correction {
            preserved: true,
            ..
        }
    ));
    let correction = controller.correction.as_ref().expect("correction kept");
    assert!(!correction.ui.view.is_oblique());
    assert_eq!(controller.correction_plane_keys(), keys_before);
    assert_eq!(controller.correction_point_patient(), point_before);
    assert_eq!(correction.frames(), frames_before);
    assert_eq!(correction.ui.cameras, cameras_before);
    assert_eq!(controller.ui.view.shown_plane_keys(), pair_keys_before);
    assert_eq!(controller.model(), &model_before);

    // Retry after restoring the limit succeeds and retries are idempotent.
    controller.set_texture_limit(8192);
    assert!(controller.rotate_correction(1, 10).expect("retry rotation"));
    controller
        .correction
        .as_mut()
        .unwrap()
        .ui
        .ensure_textures(&ctx, 8192)
        .expect("rotated textures");
    controller.commit_textures();
    assert!(controller.correction.as_ref().unwrap().ui.view.is_oblique());
    let rotated_keys = controller.correction_plane_keys();
    let rotated_frames = controller.correction.as_ref().unwrap().frames();
    assert_ne!(rotated_keys, keys_before);

    // A later refusal at texture publication rolls back to the previous
    // correction plane and keeps the pair behind it untouched.
    assert!(controller
        .rotate_correction(1, 10)
        .expect("second rotation prepared"));
    let error = controller
        .correction
        .as_mut()
        .unwrap()
        .ui
        .ensure_textures(&ctx, 0)
        .expect_err("second rotation texture refusal");
    assert_eq!(error, "Размер плоскости MPR превышает лимит GPU");
    let correction = controller.correction.as_ref().expect("correction kept");
    assert!(correction.ui.view.is_oblique());
    assert_eq!(controller.correction_plane_keys(), rotated_keys);
    assert_eq!(correction.frames(), rotated_frames);
    assert_eq!(controller.ui.view.shown_plane_keys(), pair_keys_before);
    controller
        .correction
        .as_mut()
        .unwrap()
        .ui
        .ensure_textures(&ctx, 8192)
        .expect("previous correction textures stay valid");
    controller.commit_textures();
}
