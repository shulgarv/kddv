//! N16e pair navigation controller tests on the N16a analytic reference pair.
//! No user input, loader wiring or display window is used.

mod timing;

use super::pair_reference::{reference_pair, Landmark, ReferencePair, LANDMARKS};
use super::*;
use kddv_native::frame::{WindowSlot, WindowValues};
use kddv_native::mpr::MprVolume;
use kddv_native::mpr_load::{MprLoader, MprSeriesKey, PairMprSeries};
use kddv_native::mpr_pair::{PairMpr, PairPlaceInput};
use kddv_native::mpr_view::MprProjection;
use kddv_native::slice_geometry::SliceStack;
use kddv_native::sync_view::SyncView;
use kddv_native::workspace::PlaceId;
use std::sync::Arc;
use std::time::{Duration, Instant};

const HUGE_BUDGET: usize = 1 << 40;

fn load_reference_volumes(pair: &ReferencePair) -> (Arc<MprVolume>, Arc<MprVolume>) {
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n16e-pair", || {}, pair.reader()).expect("loader");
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

fn controller_at(pair: &ReferencePair, dates: [PairViewDate; 2], name: &str) -> PairMprController {
    let model = model_at(pair, name, MprProjection::Axial);
    PairMprController::new(model, dates, PlaceId::ONE, false, HUGE_BUDGET).expect("controller")
}

fn close(actual: f64, expected: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= 1e-7,
        "{what}: expected {expected}, got {actual}"
    );
}

fn close2(actual: [f64; 2], expected: [f64; 2], what: &str) {
    close(actual[0], expected[0], &format!("{what}[0]"));
    close(actual[1], expected[1], &format!("{what}[1]"));
}

fn close3(actual: [f64; 3], expected: [f64; 3], what: &str) {
    close(actual[0], expected[0], &format!("{what}[0]"));
    close(actual[1], expected[1], &format!("{what}[1]"));
    close(actual[2], expected[2], &format!("{what}[2]"));
}

fn points(controller: &PairMprController) -> [[f64; 3]; 2] {
    [
        controller.model().point_patient(PlaceId::ONE).expect("one"),
        controller.model().point_patient(PlaceId::TWO).expect("two"),
    ]
}

#[test]
fn n16e_projection_cycle_preserves_points_and_rolls_back_refusal() {
    let pair = reference_pair();
    let (older, newer) = load_reference_volumes(&pair);
    let dates = pair_dates(&pair, older, newer);
    let mut controller = controller_at(&pair, dates, "anchor");
    let initial = points(&controller);
    assert_eq!(controller.projection(), MprProjection::Axial);
    assert!(controller
        .ui
        .labels()
        .iter()
        .all(|label| label.projection == MprProjection::Axial));

    for expected in [
        MprProjection::Sagittal,
        MprProjection::Coronal,
        MprProjection::Axial,
    ] {
        let next = controller.cycle_projection().expect("projection cycle");
        assert_eq!(next, expected);
        assert_eq!(controller.projection(), expected);
        let labels = controller.ui.labels();
        assert!(labels.iter().all(|label| label.projection == expected));
        for (index, place) in [PlaceId::ONE, PlaceId::TWO].iter().enumerate() {
            close3(
                controller.model().point_patient(*place).unwrap(),
                initial[index],
                "point after projection cycle",
            );
            assert!(
                controller.ui.view.shown_plane_key(*place).is_some(),
                "covered date {place:?} keeps a shown plane"
            );
        }
    }

    let model_before = controller.model().clone();
    let keys_before = controller.ui.view.shown_plane_keys();
    let labels_before = controller.ui.labels();
    let cameras_before = controller.ui.cameras;
    controller.ui.view.set_fail_sample_place(Some(PlaceId::TWO));
    let error = controller
        .cycle_projection()
        .expect_err("second date refusal");
    assert!(error.message().contains("место 2"), "{}", error.message());
    assert_eq!(controller.projection(), MprProjection::Axial);
    assert_eq!(controller.model(), &model_before);
    assert_eq!(controller.ui.view.shown_plane_keys(), keys_before);
    assert_eq!(controller.ui.labels(), labels_before);
    assert_eq!(controller.ui.cameras, cameras_before);
    controller.ui.view.set_fail_sample_place(None);
    assert_eq!(
        controller.cycle_projection().expect("cycle after refusal"),
        MprProjection::Sagittal
    );
}

#[test]
fn n16e_common_navigation_uses_active_covering_or_neighbour_and_restores_short_date() {
    let pair = reference_pair();
    let (older, newer) = load_reference_volumes(&pair);
    let dates = pair_dates(&pair, older, newer);
    let mut controller = controller_at(&pair, dates.clone(), "anchor");
    let one_start = controller.model().point_local(PlaceId::ONE).unwrap();
    let two_start = controller.model().point_local(PlaceId::TWO).unwrap();

    let builds_before = controller.ui.view.sample_builds;
    assert!(controller.scroll(1, 1));
    assert_eq!(controller.pending_steps(), 1);
    assert_eq!(controller.ui.view.sample_builds, builds_before);
    assert!(controller.flush().expect("flush step"));
    assert!(controller.ui.view.sample_builds[0] > builds_before[0]);
    assert!(controller.ui.view.sample_builds[1] > builds_before[1]);
    close(
        controller.model().point_local(PlaceId::ONE).unwrap()[2],
        one_start[2] + 1.25,
        "older active covering step",
    );
    close(
        controller.model().point_local(PlaceId::TWO).unwrap()[2],
        two_start[2] + 1.25,
        "newer follows shared older step",
    );

    // Reverse retraces exactly and the old pane keys return.
    controller.scroll(-1, 1);
    controller.flush().expect("reverse step");
    close3(
        controller.model().point_local(PlaceId::ONE).unwrap(),
        one_start,
        "older reverse",
    );
    close3(
        controller.model().point_local(PlaceId::TWO).unwrap(),
        two_start,
        "newer reverse",
    );

    // Leader switch preserves targets, cameras and shown keys, then uses the
    // new active date's own physical step.
    let cameras_before = controller.ui.cameras;
    let keys_before = controller.ui.view.shown_plane_keys();
    assert!(controller.set_active_place(PlaceId::TWO).expect("leader"));
    assert_eq!(controller.active_place(), PlaceId::TWO);
    assert_eq!(controller.model().leader(), PlaceId::TWO);
    assert!(controller.ui.labels()[1].active);
    assert!(!controller.ui.labels()[0].active);
    assert_eq!(controller.ui.cameras, cameras_before);
    assert_eq!(controller.ui.view.shown_plane_keys(), keys_before);
    close3(
        controller.model().point_local(PlaceId::ONE).unwrap(),
        one_start,
        "leader switch keeps older",
    );
    close3(
        controller.model().point_local(PlaceId::TWO).unwrap(),
        two_start,
        "leader switch keeps newer",
    );

    controller.scroll(1, 1);
    controller.flush().expect("newer step");
    close(
        controller.model().point_local(PlaceId::ONE).unwrap()[2],
        one_start[2] + 2.0,
        "older follows newer 2 mm step",
    );
    close(
        controller.model().point_local(PlaceId::TWO).unwrap()[2],
        two_start[2] + 2.0,
        "newer own 2 mm step",
    );
    controller.scroll(-1, 1);
    controller.flush().expect("newer reverse");
    close3(
        controller.model().point_local(PlaceId::ONE).unwrap(),
        one_start,
        "older after newer reverse",
    );
    close3(
        controller.model().point_local(PlaceId::TWO).unwrap(),
        two_start,
        "newer after newer reverse",
    );

    // out_low: the active short (newer) date is outside coverage. The older
    // covering neighbour leads and one step restores the short date.
    let mut out = controller_at(&pair, dates, "out_low");
    out.set_active_place(PlaceId::TWO).expect("active short");
    assert!(out
        .ui
        .view
        .pane(PlaceId::TWO)
        .is_some_and(PairPaneState::out_of_coverage));
    assert!(!out.place_in_coverage(PlaceId::TWO));
    assert!(out.place_in_coverage(PlaceId::ONE));
    assert!(out.scroll(1, 1));
    assert!(out.flush().expect("neighbour-led step"));
    close(
        out.model().point_local(PlaceId::ONE).unwrap()[2],
        landmark("out_low").older.local_mm[2] + 1.25,
        "neighbour older leads with its own step",
    );
    close(
        out.model().point_local(PlaceId::TWO).unwrap()[2],
        landmark("out_low").newer.local_mm[2] + 1.25,
        "short date follows neighbour step, not its 2 mm step",
    );
    assert!(out.place_in_coverage(PlaceId::TWO));
    assert!(out.ui.view.shown_plane_key(PlaceId::TWO).is_some());
    assert!(!out.ui.view.pane(PlaceId::TWO).unwrap().out_of_coverage());
    // After restoration the active short date covers the target again, so
    // the reverse step now uses its own 2 mm step rather than the neighbour's.
    out.scroll(-1, 1);
    out.flush().expect("reverse with restored active date");
    close(
        out.model().point_local(PlaceId::ONE).unwrap()[2],
        landmark("out_low").older.local_mm[2] + 1.25 - 2.0,
        "older after restored active reverse",
    );
    close(
        out.model().point_local(PlaceId::TWO).unwrap()[2],
        landmark("out_low").newer.local_mm[2] + 1.25 - 2.0,
        "newer after restored active reverse",
    );
    assert!(out.ui.view.pane(PlaceId::TWO).unwrap().out_of_coverage());
}

#[test]
fn n16e_pair_centers_images_without_separating_landmarks() {
    let pair = reference_pair();
    let (older, newer) = load_reference_volumes(&pair);
    let dates = pair_dates(&pair, older, newer);
    let mut controller = controller_at(&pair, dates, "anchor");
    let original = points(&controller);
    for _ in 0..2 {
        controller.cycle_projection().unwrap();
        let mut offsets = [[0.0; 2]; 2];
        let mut residual = [0.0; 2];
        for (i, place) in controller.model().places().into_iter().enumerate() {
            let pane = controller.ui.view.pane(place).unwrap().ready().unwrap();
            let pixel = pane.plane.patient_to_pixel(original[i]);
            let image = pane.image();
            let point = kddv_native::measure::pixel_to_physical(pixel, image.pixel_spacing());
            let center = controller.ui.cameras[i].center();
            offsets[i] = [point[0] - center[0], point[1] - center[1]];
            residual[0] += center[0] - image.display_width() * 0.5;
            residual[1] += center[1] - image.display_height() * 0.5;
        }
        close2(offsets[0], offsets[1], "aligned landmarks");
        close2(residual, [0.0; 2], "balanced image centers");
        assert_eq!(points(&controller), original);
    }
}

#[test]
fn n16e_shared_scale_pan_windows_crosshair_and_point_selection() {
    let pair = reference_pair();
    let (older, newer) = load_reference_volumes(&pair);
    let dates = pair_dates(&pair, older, newer);
    let mut controller = controller_at(&pair, dates, "anchor");
    let scale = SyncView::new(4.0).expect("common scale");
    assert!(controller.set_view_scale(scale));
    for index in 0..2 {
        assert_eq!(
            controller.ui.cameras[index].physical_scale(),
            Some(scale.points_per_mm())
        );
    }
    let points_before = points(&controller);
    let centers_before = [
        controller.ui.cameras[0].center(),
        controller.ui.cameras[1].center(),
    ];
    assert!(controller.pan_by_points(2.0, -2.0).expect("common pan"));
    close2(controller.pan_mm(), [-0.5, 0.5], "common pan mm");
    for index in 0..2 {
        let expected = [
            centers_before[index][0] - 0.5,
            centers_before[index][1] + 0.5,
        ];
        close2(
            controller.ui.cameras[index].center(),
            expected,
            "common local screen pan",
        );
    }
    close3(
        points(&controller)[0],
        points_before[0],
        "pan keeps target one",
    );
    close3(
        points(&controller)[1],
        points_before[1],
        "pan keeps target two",
    );
    assert!(controller.pan_by_points(-2.0, 2.0).expect("pan reverse"));
    for index in 0..2 {
        close2(
            controller.ui.cameras[index].center(),
            centers_before[index],
            "pan reverse restores",
        );
    }

    assert!(controller.set_crosshair_visible(true));
    for (index, place) in [PlaceId::ONE, PlaceId::TWO].iter().enumerate() {
        let overlay = controller
            .ui
            .crosshair_overlay(index)
            .expect("visible crosshair");
        let pane = controller
            .ui
            .view
            .pane(*place)
            .and_then(PairPaneState::ready)
            .expect("ready pane");
        let target = controller.model().point_patient(*place).unwrap();
        let expected = pane.plane.patient_to_pixel(target);
        close2(overlay.center, expected, "crosshair at physical target");
    }
    let model_before_hide = controller.model().clone();
    let cameras_before_hide = controller.ui.cameras;
    let keys_before_hide = controller.ui.view.shown_plane_keys();
    assert!(controller.set_crosshair_visible(false));
    assert!(controller.ui.crosshair_overlay(0).is_none());
    assert!(controller.ui.crosshair_overlay(1).is_none());
    assert_eq!(controller.model(), &model_before_hide);
    assert_eq!(controller.ui.cameras, cameras_before_hide);
    assert_eq!(controller.ui.view.shown_plane_keys(), keys_before_hide);
    assert!(controller.set_crosshair_visible(true));

    // Selecting a point in one date leads both dates analytically.
    let side = landmark("side_pos");
    assert!(controller
        .select_point(PlaceId::ONE, side.patient_mm)
        .expect("select point"));
    close3(
        controller.model().point_local(PlaceId::ONE).unwrap(),
        side.older.local_mm,
        "selected point older",
    );
    // Manual correspondence applies the selected date's local components in
    // each date's own basis; it does not copy patient coordinates between
    // rotated grids.
    let selected_delta = [
        side.older.local_mm[0] - landmark("anchor").older.local_mm[0],
        side.older.local_mm[1] - landmark("anchor").older.local_mm[1],
        side.older.local_mm[2] - landmark("anchor").older.local_mm[2],
    ];
    let expected_newer = [
        landmark("anchor").newer.local_mm[0] + selected_delta[0],
        landmark("anchor").newer.local_mm[1] + selected_delta[1],
        landmark("anchor").newer.local_mm[2] + selected_delta[2],
    ];
    close3(
        controller.model().point_local(PlaceId::TWO).unwrap(),
        expected_newer,
        "selected point newer",
    );
    for (index, place) in [PlaceId::ONE, PlaceId::TWO].iter().enumerate() {
        let overlay = controller.ui.crosshair_overlay(index).unwrap();
        let pane = controller
            .ui
            .view
            .pane(*place)
            .and_then(PairPaneState::ready)
            .unwrap();
        let expected = pane
            .plane
            .patient_to_pixel(controller.model().point_patient(*place).unwrap());
        close2(overlay.center, expected, "crosshair follows selection");
    }
    let selected_points = points(&controller);

    // Projection cycle keeps the selected points, common scale and pan.
    assert_eq!(
        controller.cycle_projection().expect("cycle"),
        MprProjection::Sagittal
    );
    assert_eq!(controller.view_scale(), scale);
    close2(controller.pan_mm(), [0.0, 0.0], "pan unchanged after cycle");
    close3(
        points(&controller)[0],
        selected_points[0],
        "older point after cycle",
    );
    close3(
        points(&controller)[1],
        selected_points[1],
        "newer point after cycle",
    );

    // Reset fits the active date in the viewport with one common scale.
    let active_place = controller.active_place();
    let pane = controller
        .ui
        .view
        .pane(active_place)
        .and_then(PairPaneState::ready)
        .expect("active pane");
    let expected_fit = SyncView::fit(
        400.0,
        300.0,
        pane.image().display_width(),
        pane.image().display_height(),
    )
    .expect("fit");
    assert!(controller.reset_view(400.0, 300.0));
    assert_eq!(controller.view_scale(), expected_fit);
    close2(controller.pan_mm(), [0.0, 0.0], "reset pan");
    for index in 0..2 {
        assert_eq!(
            controller.ui.cameras[index].physical_scale(),
            Some(expected_fit.points_per_mm())
        );
    }
    let base_scale = controller.view_scale().points_per_mm();
    assert!(controller.zoom_by_factor(1.5).expect("zoom"));
    close(
        controller.view_scale().points_per_mm(),
        base_scale * 1.5,
        "common zoom scale",
    );
    for index in 0..2 {
        assert_eq!(
            controller.ui.cameras[index].physical_scale(),
            Some(controller.view_scale().points_per_mm())
        );
    }
    assert!(controller.zoom_by_factor(1.0 / 1.5).expect("zoom back"));
    close(
        controller.view_scale().points_per_mm(),
        base_scale,
        "zoom back",
    );

    // One common W/C for both dates without touching targets or keys.
    let keys_before_window = controller.ui.view.shown_plane_keys();
    let slot = WindowSlot::Two;
    let values = WindowValues::new(400, 40).expect("window");
    assert_eq!(controller.apply_window(slot, values), [true, true]);
    assert_eq!(controller.window_slot(), slot);
    assert_eq!(controller.window_values(), values);
    assert_eq!(controller.ui.view.shown_plane_keys(), keys_before_window);
    close3(
        points(&controller)[0],
        selected_points[0],
        "window keeps one",
    );
    close3(
        points(&controller)[1],
        selected_points[1],
        "window keeps two",
    );
    assert_eq!(controller.apply_window(slot, values), [false, false]);
}

#[test]
fn n16e_corrections_change_only_active_and_next_step_does_not_replay_path() {
    let pair = reference_pair();
    let (older, newer) = load_reference_volumes(&pair);
    let dates = pair_dates(&pair, older, newer);
    let mut controller = controller_at(&pair, dates, "anchor");
    controller.scroll(1, 1);
    controller.flush().expect("initial step");
    close3(
        controller.model().point_local(PlaceId::ONE).unwrap(),
        [3.0, 4.0, 6.25],
        "older after forward",
    );
    close3(
        controller.model().point_local(PlaceId::TWO).unwrap(),
        [4.4, 4.2, 4.25],
        "newer after forward",
    );
    let newer_point = controller.model().point_patient(PlaceId::TWO).unwrap();
    let newer_camera = controller.ui.cameras[1];

    assert!(controller.correct_depth(PlaceId::ONE, 1).expect("depth"));
    close3(
        controller.model().point_local(PlaceId::ONE).unwrap(),
        [3.0, 4.0, 7.5],
        "corrected older depth",
    );
    close3(
        controller.model().point_local(PlaceId::TWO).unwrap(),
        [4.4, 4.2, 4.25],
        "neighbour stays after depth correction",
    );
    close3(
        controller.model().movement_mm(),
        [0.0; 3],
        "correction rebases movement",
    );
    close3(
        controller.model().point_patient(PlaceId::TWO).unwrap(),
        newer_point,
        "neighbour patient after depth correction",
    );
    assert_eq!(
        controller.ui.cameras[1], newer_camera,
        "neighbour camera has no jump"
    );

    assert!(controller
        .correct_shift_mm(PlaceId::ONE, 0.5, -0.25)
        .expect("shift"));
    close3(
        controller.model().point_local(PlaceId::ONE).unwrap(),
        [3.5, 3.75, 7.5],
        "corrected older shift",
    );
    close3(
        controller.model().point_local(PlaceId::TWO).unwrap(),
        [4.4, 4.2, 4.25],
        "neighbour stays after shift correction",
    );

    // The next shared step uses the corrected support and only the new path.
    controller.scroll(-1, 1);
    controller.flush().expect("step after correction");
    close3(
        controller.model().point_local(PlaceId::ONE).unwrap(),
        [3.5, 3.75, 6.25],
        "older after reverse from correction",
    );
    close3(
        controller.model().point_local(PlaceId::TWO).unwrap(),
        [4.4, 4.2, 3.0],
        "newer after reverse from correction",
    );
    controller.scroll(1, 1);
    controller.flush().expect("reverse of post-correction step");
    close3(
        controller.model().point_local(PlaceId::ONE).unwrap(),
        [3.5, 3.75, 7.5],
        "older returns to corrected point",
    );
    close3(
        controller.model().point_local(PlaceId::TWO).unwrap(),
        [4.4, 4.2, 4.25],
        "newer returns to post-correction point",
    );

    // Correcting the other date moves only that date and uses its basis.
    let older_point = controller.model().point_patient(PlaceId::ONE).unwrap();
    assert!(controller
        .correct_depth(PlaceId::TWO, 1)
        .expect("two depth"));
    close3(
        controller.model().point_local(PlaceId::TWO).unwrap(),
        [4.4, 4.2, 6.25],
        "corrected newer depth by its 2 mm step",
    );
    close3(
        controller.model().point_patient(PlaceId::ONE).unwrap(),
        older_point,
        "older stays after newer correction",
    );
    assert!(controller.set_view_scale(SyncView::new(4.0).unwrap()));
    let newer_before_shift = controller.model().point_local(PlaceId::TWO).unwrap();
    assert!(controller
        .correct_shift_by_points(PlaceId::TWO, 2.0, 0.0)
        .expect("two shift by points"));
    let newer_after_shift = controller.model().point_local(PlaceId::TWO).unwrap();
    close(
        newer_after_shift[0],
        newer_before_shift[0] - 0.5,
        "newer column correction from screen points",
    );
    close(
        newer_after_shift[1],
        newer_before_shift[1],
        "newer row unchanged",
    );
    close(
        newer_after_shift[2],
        newer_before_shift[2],
        "newer depth unchanged by shift",
    );
    close3(
        controller.model().point_patient(PlaceId::ONE).unwrap(),
        older_point,
        "older stays after newer shift",
    );
}

#[test]
fn n16e_batched_input_prepares_once_and_matches_single_transition() {
    let pair = reference_pair();
    let (older, newer) = load_reference_volumes(&pair);
    let dates = pair_dates(&pair, older, newer);
    let mut batched = controller_at(&pair, dates.clone(), "anchor");
    let mut sequential = controller_at(&pair, dates.clone(), "anchor");
    let builds_before = batched.ui.view.sample_builds;
    for _ in 0..3 {
        assert!(batched.scroll(1, 1));
    }
    assert_eq!(batched.pending_steps(), 3);
    assert_eq!(batched.ui.view.sample_builds, builds_before);
    assert!(batched.flush().expect("batched flush"));
    assert_eq!(batched.pending_steps(), 0);
    assert_eq!(
        batched.ui.view.sample_builds,
        [builds_before[0] + 1, builds_before[1] + 1],
        "fast input prepares both panes once"
    );
    for _ in 0..3 {
        assert!(sequential.scroll(1, 1));
        assert!(sequential.flush().expect("sequential flush"));
    }
    assert_eq!(batched.model(), sequential.model());
    assert_eq!(
        batched.ui.view.shown_plane_keys(),
        sequential.ui.view.shown_plane_keys()
    );
    for index in 0..2 {
        close2(
            batched.ui.cameras[index].center(),
            sequential.ui.cameras[index].center(),
            "final batched camera center",
        );
        assert_eq!(
            batched.ui.cameras[index].physical_scale(),
            sequential.ui.cameras[index].physical_scale()
        );
    }
    assert!(sequential.ui.view.sample_builds[0] > batched.ui.view.sample_builds[0]);

    // A reversed fast sequence cancels before any plane preparation.
    let model_before = batched.model().clone();
    let builds_before = batched.ui.view.sample_builds;
    assert!(batched.scroll(1, 1));
    assert!(batched.scroll(-1, 1));
    assert_eq!(batched.pending_steps(), 0);
    assert!(!batched.flush().expect("empty flush"));
    assert_eq!(batched.model(), &model_before);
    assert_eq!(batched.ui.view.sample_builds, builds_before);

    // Net +3-2 equals one single transition.
    let mut net = controller_at(&pair, dates.clone(), "anchor");
    for _ in 0..3 {
        net.scroll(1, 1);
    }
    net.scroll(-1, 1);
    net.scroll(-1, 1);
    assert_eq!(net.pending_steps(), 1);
    assert!(net.flush().expect("net flush"));
    let mut single = controller_at(&pair, dates.clone(), "anchor");
    single.scroll(1, 1);
    single.flush().expect("single flush");
    assert_eq!(net.model(), single.model());
    assert_eq!(
        net.ui.view.shown_plane_keys(),
        single.ui.view.shown_plane_keys()
    );

    // A batched sequence crossing a leader switch (short date out of coverage,
    // then covered again) matches individual flushed steps.
    let mut batched = controller_at(&pair, dates.clone(), "out_low");
    batched
        .set_active_place(PlaceId::TWO)
        .expect("active short");
    let mut sequential = controller_at(&pair, dates, "out_low");
    sequential
        .set_active_place(PlaceId::TWO)
        .expect("active short");
    assert!(batched
        .ui
        .view
        .pane(PlaceId::TWO)
        .unwrap()
        .out_of_coverage());
    assert!(batched.scroll(1, 1));
    assert!(batched.scroll(1, 1));
    assert!(batched.flush().expect("crossing leader switch"));
    for _ in 0..2 {
        sequential.scroll(1, 1);
        sequential.flush().expect("sequential leader switch");
    }
    close3(
        batched.model().point_local(PlaceId::ONE).unwrap(),
        [3.0, 4.0, 4.25],
        "older after neighbour then active lead",
    );
    close3(
        batched.model().point_local(PlaceId::TWO).unwrap(),
        [4.4, 4.2, 2.25],
        "newer after neighbour then active lead",
    );
    assert_eq!(batched.model(), sequential.model());
    assert_eq!(
        batched.ui.view.shown_plane_keys(),
        sequential.ui.view.shown_plane_keys()
    );
}

#[test]
fn n16e_both_out_of_coverage_keeps_path_through_last_covered_position() {
    let pair = reference_pair();
    let (older, newer) = load_reference_volumes(&pair);
    let dates = pair_dates(&pair, older, newer);
    let mut controller = controller_at(&pair, dates.clone(), "anchor");
    controller.scroll(1, 100);
    assert!(controller.flush().expect("stop at high edge"));
    let last_covered = points(&controller);
    let last = controller.last_covered_place().unwrap();
    assert!(controller.place_in_coverage(last));
    controller.scroll(1, 100);
    assert!(!controller.flush().expect("no overshoot"));
    assert_eq!(points(&controller), last_covered);
    // An explicit point displacement can still leave both dates outside.
    // Move both by one axial step of the last covered reference stack.
    let mut outside = controller.model().point_patient(last).unwrap();
    outside[2] += if last == PlaceId::ONE { 1.25 } else { 2.0 };
    controller.select_point(last, outside).unwrap();
    assert!(!controller.place_in_coverage(PlaceId::ONE));
    assert!(!controller.place_in_coverage(PlaceId::TWO));
    assert!(controller
        .ui
        .view
        .pane(PlaceId::ONE)
        .unwrap()
        .out_of_coverage());
    assert!(controller
        .ui
        .view
        .pane(PlaceId::TWO)
        .unwrap()
        .out_of_coverage());
    let last_place = controller.last_covered_place().expect("last covered place");
    assert!(matches!(last_place, PlaceId::ONE | PlaceId::TWO));

    controller.scroll(-1, 1);
    controller.flush().expect("reverse from both out");
    close3(
        points(&controller)[0],
        last_covered[0],
        "older back via last covered",
    );
    close3(
        points(&controller)[1],
        last_covered[1],
        "newer back via last covered",
    );
    assert!(
        controller.place_in_coverage(PlaceId::ONE) || controller.place_in_coverage(PlaceId::TWO),
        "at least one date is covered again"
    );

    // Reach both outside coverage again and use the first-edge jump as a
    // path back through the last covered position.
    controller.select_point(last, outside).unwrap();
    assert!(!controller.place_in_coverage(PlaceId::ONE));
    assert!(!controller.place_in_coverage(PlaceId::TWO));
    assert!(controller.jump_boundary(false).expect("first edge jump"));
    assert!(controller.place_in_coverage(PlaceId::ONE));
    assert!(controller.place_in_coverage(PlaceId::TWO));
    assert!(controller.ui.view.shown_plane_key(PlaceId::ONE).is_some());
    assert!(controller.ui.view.shown_plane_key(PlaceId::TWO).is_some());

    // Low-side both out: the last-edge jump returns through coverage.
    let mut low = controller_at(&pair, dates, "anchor");
    low.scroll(-1, 100);
    assert!(low.flush().expect("stop at low edge"));
    let first = low.last_covered_place().unwrap();
    assert!(low.place_in_coverage(first));
    low.scroll(-1, 1);
    assert!(!low.flush().expect("stay at low edge"));
    let mut outside = low.model().point_patient(first).unwrap();
    outside[2] -= if first == PlaceId::ONE { 1.25 } else { 2.0 };
    low.select_point(first, outside).unwrap();
    assert!(!low.place_in_coverage(PlaceId::ONE));
    assert!(!low.place_in_coverage(PlaceId::TWO));
    assert!(low.jump_boundary(true).expect("last edge jump"));
    assert!(low.place_in_coverage(PlaceId::ONE));
    assert!(low.place_in_coverage(PlaceId::TWO));
    assert!(low.ui.view.shown_plane_key(PlaceId::ONE).is_some());
    assert!(low.ui.view.shown_plane_key(PlaceId::TWO).is_some());
}

#[test]
fn n16e_refused_flush_rolls_back_model_and_keeps_shown_view() {
    let pair = reference_pair();
    let (older, newer) = load_reference_volumes(&pair);
    let dates = pair_dates(&pair, older, newer);
    let mut controller = controller_at(&pair, dates, "anchor");
    let model_before = controller.model().clone();
    let keys_before = controller.ui.view.shown_plane_keys();
    let labels_before = controller.ui.labels();
    let cameras_before = controller.ui.cameras;
    controller.ui.view.set_fail_sample_place(Some(PlaceId::TWO));
    assert!(controller.scroll(1, 1));
    let error = controller.flush().expect_err("second date refusal");
    assert!(error.message().contains("место 2"), "{}", error.message());
    assert_eq!(controller.pending_steps(), 0);
    assert_eq!(controller.model(), &model_before);
    assert_eq!(controller.committed_model(), &model_before);
    assert_eq!(controller.ui.view.shown_plane_keys(), keys_before);
    assert_eq!(controller.ui.labels(), labels_before);
    assert_eq!(controller.ui.cameras, cameras_before);

    controller.ui.view.set_fail_sample_place(None);
    assert!(controller.scroll(1, 1));
    assert!(controller.flush().expect("flush after refusal"));
    close(
        controller.model().point_local(PlaceId::ONE).unwrap()[2],
        6.25,
        "older after accepted retry",
    );
}
