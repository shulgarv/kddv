//! N17k coordinated thick-slab mode of the linked pair MPR on the N16a
//! analytic reference pair: different steps, partial slab, out-of-coverage,
//! leader/correction, async thickness reversal, late answers and refusals.

use super::pair_reference::{reference_pair, Landmark, ReferencePair, LANDMARKS};
use super::*;
use kddv_native::cancel::CancelFlag;
use kddv_native::frame::Image;
use kddv_native::mpr::MprVolume;
use kddv_native::mpr_load::{MprLoader, MprSeriesKey, PairMprSeries};
use kddv_native::mpr_pair::{PairMpr, PairPlaceInput};
use kddv_native::mpr_slab::{SlabProjection, SlabSpec};
use kddv_native::mpr_view::{MprProjection, MprSlabMode};
use kddv_native::slice_geometry::SliceStack;
use kddv_native::workspace::PlaceId;
use std::sync::Arc;
use std::time::{Duration, Instant};

const HUGE_BUDGET: usize = 1 << 40;

fn load_reference_volumes(pair: &ReferencePair) -> (Arc<MprVolume>, Arc<MprVolume>) {
    load_with_reader(pair, pair.reader())
}

fn load_with_reader(
    pair: &ReferencePair,
    reader: kddv_native::mpr_load::FrameReader,
) -> (Arc<MprVolume>, Arc<MprVolume>) {
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n17k-pair", || {}, reader).expect("loader");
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
    name: &str,
    projection: MprProjection,
) -> PairMprController {
    let model = model_at(pair, name, projection);
    PairMprController::new(model, dates, PlaceId::ONE, false, HUGE_BUDGET).expect("controller")
}

fn wait_controller_slab(controller: &mut PairMprController) -> Result<(), PairViewError> {
    for _ in 0..800 {
        if let Some(result) = controller.poll_slab() {
            result?;
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("pair slab request did not finish");
}

fn expected_slab_image(controller: &PairMprController, place: PlaceId) -> Image {
    let view = controller.ui.view.view_for(place).expect("pair view");
    let projection = controller.projection();
    let plane = view.oblique_plane(projection).expect("central plane");
    let slab = controller
        .ui
        .view
        .pane(place)
        .and_then(PairPaneState::ready)
        .and_then(|pane| pane.slab)
        .expect("shown slab");
    let cancel = CancelFlag::new();
    view.volume
        .sample_slab_plane_spec(&plane.spec(), slab, usize::MAX, &cancel)
        .expect("slab plane")
        .into_image()
        .expect("image")
}

fn assert_same_hu(actual: &Image, expected: &Image) {
    assert_eq!(actual.columns(), expected.columns());
    assert_eq!(actual.rows(), expected.rows());
    assert_eq!(actual.hu().len(), expected.hu().len());
    for (left, right) in actual.hu().iter().zip(expected.hu().iter()) {
        assert_eq!(left.to_bits(), right.to_bits());
    }
}

fn points(controller: &PairMprController) -> [[f64; 3]; 2] {
    [
        controller.model().point_patient(PlaceId::ONE).expect("one"),
        controller.model().point_patient(PlaceId::TWO).expect("two"),
    ]
}

fn assert_slab_pair(
    controller: &mut PairMprController,
    projection: SlabProjection,
    thickness_mm: f64,
) {
    let spec = SlabSpec {
        projection,
        thickness_mm,
    };
    for place in [PlaceId::ONE, PlaceId::TWO] {
        let pane = controller
            .ui
            .view
            .pane(place)
            .and_then(PairPaneState::ready)
            .expect("ready slab pane");
        assert_eq!(pane.slab, Some(spec));
        assert!(pane.frame_key.is_slab());
        assert_same_hu(pane.image(), &expected_slab_image(controller, place));
    }
    for label in controller.ui.labels() {
        assert_eq!(label.slab, Some(spec));
    }
    let text = controller.ui.labels().map(|label| pair_label_text(&label));
    let suffix = if projection == SlabProjection::Average {
        "Среднее"
    } else {
        "MIP"
    };
    assert!(text[0].contains(suffix), "{}", text[0]);
    assert!(text[1].contains(suffix), "{}", text[1]);
}

// Single bright sample at depth h: the linear reconstruction above -900
// is a triangle of height 1200, supported on [0,2h]. Its primitive is
// independent of the production ray traversal and clipping code.
fn triangle(center: f64, h: f64, last: f64, mm: f64, mode: MprSlabMode) -> f64 {
    let a = (center - mm / 2.0).max(0.0);
    let b = (center + mm / 2.0).min(last);
    let area = |z: f64| {
        if z <= h {
            z * z / (2.0 * h)
        } else {
            h - (2.0 * h - z).max(0.0).powi(2) / (2.0 * h)
        }
    };
    let weight = if mode == MprSlabMode::Mip {
        (1.0 - (h - h.clamp(a, b)).abs() / h).max(0.0)
    } else {
        (area(b) - area(a)) / (b - a)
    };
    -900.0 + 1200.0 * weight
}

#[test]
fn n17l_pair_thin_sheet_at_edge_and_shifted_date() {
    let pair = reference_pair();
    let (a, b) = load_with_reader(
        &pair,
        Arc::new(|frame, _| {
            let value = if frame.instance_number == Some(2) {
                300.0
            } else {
                -900.0
            };
            Ok(Image::new(
                frame.columns,
                frame.rows,
                frame.pixel_spacing,
                vec![value; frame.columns * frame.rows],
            )
            .unwrap())
        }),
    );
    let dates = pair_dates(&pair, a, b);
    for name in ["anchor", "out_low"] {
        let mut c = controller_at(&pair, dates.clone(), name, MprProjection::Axial);
        let point = landmark(name);
        for mode in [MprSlabMode::Average, MprSlabMode::Mip] {
            for mm in [0.5, 3.75, 100.0] {
                assert!(c.set_slab_choice(mode, mm).unwrap());
                wait_controller_slab(&mut c).unwrap();
                for (place, target, h, last) in [
                    (PlaceId::ONE, point.older, 1.25, 8.75),
                    (PlaceId::TWO, point.newer, 2.0, 8.0),
                ] {
                    let pane = c.ui.view.pane(place).unwrap();
                    if !target.covered {
                        assert!(pane.out_of_coverage());
                        continue;
                    }
                    // The central ray stays within the common in-plane footprint
                    // even on the laterally shifted stack.
                    let image = pane.ready().unwrap().image();
                    let actual = image.hu_at(image.columns() / 2, image.rows() / 2).unwrap();
                    let expected = triangle(target.local_mm[2], h, last, mm, mode);
                    assert!(
                        (actual - expected).abs() < 1e-6,
                        "{name} {place:?} {mode:?} {mm}"
                    );
                }
            }
        }
    }
}

#[test]
fn n17k_pair_slab_different_steps_partial_and_short_date_return() {
    let pair = reference_pair();
    let (older, newer) = load_reference_volumes(&pair);
    let dates = pair_dates(&pair, older, newer);
    let mut controller = controller_at(&pair, dates.clone(), "anchor", MprProjection::Axial);
    let ordinary_keys = controller.ui.view.shown_plane_keys();
    let ordinary_labels = controller.ui.labels();
    let cameras = controller.ui.cameras;

    assert!(controller.set_slab_mode(MprSlabMode::Average).unwrap());
    assert!(controller.slab_pending());
    assert_eq!(controller.ui.view.shown_plane_keys(), ordinary_keys);
    assert_eq!(controller.ui.labels(), ordinary_labels);
    assert_eq!(controller.ui.cameras, cameras);
    wait_controller_slab(&mut controller).unwrap();
    assert_eq!(controller.slab_mode(), MprSlabMode::Average);
    assert_eq!(controller.slab_thickness_mm(), 10.0);
    assert_slab_pair(&mut controller, SlabProjection::Average, 10.0);
    let slab_keys = controller.ui.view.shown_plane_keys();
    assert_ne!(slab_keys, ordinary_keys);
    assert!(slab_keys.iter().all(Option::is_some));
    // Different frame steps (1.25 vs 2.0 mm) do not equalize frame counts:
    // both dates use their own physical thickness and own central plane.
    assert_eq!(controller.slab_thickness_mm(), 10.0);

    // Shared thickness change keeps both panes pending until the coherent pair
    // is ready.
    assert!(controller.set_slab_choice(MprSlabMode::Mip, 100.0).unwrap());
    assert!(controller.slab_pending());
    assert_eq!(controller.ui.view.shown_plane_keys(), slab_keys);
    wait_controller_slab(&mut controller).unwrap();
    assert_slab_pair(&mut controller, SlabProjection::Mip, 100.0);

    // Leader change preserves targets, cameras and both shown slab keys.
    let points_before = points(&controller);
    let jobs_before = controller.ui.view.slab_jobs_submitted;
    assert!(controller.set_active_place(PlaceId::TWO).unwrap());
    assert_eq!(controller.active_place(), PlaceId::TWO);
    assert!(!controller.slab_pending());
    assert_eq!(controller.ui.view.slab_jobs_submitted, jobs_before);
    assert_eq!(points(&controller), points_before);
    assert_eq!(controller.ui.cameras, cameras);
    assert_slab_pair(&mut controller, SlabProjection::Mip, 100.0);

    // out_low: the short (newer) date is outside center coverage. A thick
    // slab whose ray edge reaches the volume must not create an image there.
    let mut out = controller_at(&pair, dates, "out_low", MprProjection::Axial);
    assert!(out.set_slab_mode(MprSlabMode::Average).unwrap());
    wait_controller_slab(&mut out).unwrap();
    assert!(out
        .ui
        .view
        .pane(PlaceId::TWO)
        .is_some_and(PairPaneState::out_of_coverage));
    assert!(out
        .ui
        .view
        .pane(PlaceId::TWO)
        .and_then(PairPaneState::ready)
        .is_none());
    assert!(out
        .ui
        .view
        .pane(PlaceId::ONE)
        .and_then(PairPaneState::ready)
        .is_some_and(|pane| pane.slab.is_some()));
    let out_label = pair_label_text(&out.ui.labels()[1]);
    assert!(out_label.contains("вне покрытия"), "{out_label}");
    // The covered date takes its own partial layer at the edge.
    let older_pane = out
        .ui
        .view
        .pane(PlaceId::ONE)
        .and_then(PairPaneState::ready)
        .expect("covered older slab");
    assert_same_hu(older_pane.image(), &expected_slab_image(&out, PlaceId::ONE));

    // One older-led step restores the short date and publishes both slabs.
    assert!(out.scroll(1, 1));
    assert!(out.flush().unwrap());
    assert!(out.slab_pending());
    wait_controller_slab(&mut out).unwrap();
    assert_slab_pair(&mut out, SlabProjection::Average, 10.0);

    // With the restored active short date, the reverse step uses its own
    // 2 mm step and leaves its center out of coverage again.
    assert!(out.set_active_place(PlaceId::TWO).unwrap());
    assert!(out.scroll(-1, 1));
    assert!(out.flush().unwrap());
    assert!(out.slab_pending());
    wait_controller_slab(&mut out).unwrap();
    assert!(out
        .ui
        .view
        .pane(PlaceId::TWO)
        .is_some_and(PairPaneState::out_of_coverage));
}

#[test]
fn n17k_pair_slab_correction_recomputes_both_dates_coherently() {
    let pair = reference_pair();
    let (older, newer) = load_reference_volumes(&pair);
    let dates = pair_dates(&pair, older, newer);
    let mut controller = controller_at(&pair, dates, "anchor", MprProjection::Axial);
    assert!(controller.set_slab_choice(MprSlabMode::Mip, 20.0).unwrap());
    wait_controller_slab(&mut controller).unwrap();
    assert_slab_pair(&mut controller, SlabProjection::Mip, 20.0);
    let before = points(&controller);

    assert!(controller.toggle_correction().unwrap());
    assert!(controller.correction_active());
    assert!(controller.rotate_correction(1, 1).unwrap());
    assert!(controller.move_correction_point(1, 1, 1).unwrap());
    let active_point = controller
        .correction
        .as_ref()
        .expect("correction")
        .point_patient();
    assert_ne!(active_point, before[0]);

    assert!(controller.toggle_correction().unwrap());
    if controller.slab_pending() {
        assert!(controller.correction_active());
        wait_controller_slab(&mut controller).unwrap();
    }
    assert!(!controller.correction_active());
    assert!(!controller.slab_pending());
    let after = points(&controller);
    assert_ne!(after[0], before[0]);
    assert_eq!(after[1], before[1]);
    assert_slab_pair(&mut controller, SlabProjection::Mip, 20.0);
}

#[test]
fn n17k_pair_slab_thickness_reverse_and_late_response() {
    let pair = reference_pair();
    let (older, newer) = load_reference_volumes(&pair);
    let dates = pair_dates(&pair, older, newer);
    let mut controller = controller_at(&pair, dates, "anchor", MprProjection::Axial);
    assert!(controller.set_slab_choice(MprSlabMode::Mip, 10.0).unwrap());
    wait_controller_slab(&mut controller).unwrap();
    let initial = points(&controller);
    let jobs_before = controller.ui.view.slab_jobs_submitted;

    // A delayed earlier request is superseded by a newer thickness, a forward
    // step and its reverse before either worker can publish.
    controller.ui.view.slab_delay_ms = 80;
    assert!(controller.step_slab_thickness_preset(1).unwrap());
    assert_eq!(controller.slab_thickness_mm(), 20.0);
    controller.ui.view.slab_delay_ms = 0;
    assert!(controller.step_slab_thickness_preset(1).unwrap());
    assert_eq!(controller.slab_thickness_mm(), 30.0);
    assert!(controller.scroll(1, 1));
    assert!(controller.flush().unwrap());
    assert!(controller.scroll(-1, 1));
    assert!(controller.flush().unwrap());
    wait_controller_slab(&mut controller).unwrap();
    assert_eq!(points(&controller), initial);
    assert_slab_pair(&mut controller, SlabProjection::Mip, 30.0);
    let shown_keys = controller.ui.view.shown_plane_keys();
    let shown_labels = controller.ui.labels();

    // A late answer from the delayed worker cannot replace the newest result.
    std::thread::sleep(Duration::from_millis(120));
    assert!(controller.poll_slab().is_none());
    assert_eq!(controller.ui.view.shown_plane_keys(), shown_keys);
    assert_eq!(controller.ui.labels(), shown_labels);
    assert_eq!(controller.slab_thickness_mm(), 30.0);
    assert_eq!(points(&controller), initial);
    assert!(
        controller
            .ui
            .view
            .slab_jobs_submitted
            .saturating_sub(jobs_before)
            >= 3
    );
}

#[test]
fn n17k_pair_slab_refusals_keep_previous_pair_and_recover() {
    let pair = reference_pair();
    let (older, newer) = load_reference_volumes(&pair);
    let dates = pair_dates(&pair, older, newer);
    let mut controller = controller_at(&pair, dates.clone(), "anchor", MprProjection::Axial);
    assert!(controller
        .set_slab_choice(MprSlabMode::Average, 10.0)
        .unwrap());
    wait_controller_slab(&mut controller).unwrap();
    let keys_before = controller.ui.view.shown_plane_keys();
    let labels_before = controller.ui.labels();
    let cameras_before = controller.ui.cameras;
    let points_before = points(&controller);

    // Calculation failure of the second pane keeps the whole previous pair.
    controller.ui.view.slab_fail_place = Some(PlaceId::TWO);
    assert!(controller.step_slab_thickness_preset(1).unwrap());
    assert!(controller.slab_pending());
    let error = wait_controller_slab(&mut controller).expect_err("second pane failure");
    assert!(error.message().contains("место 2"), "{}", error.message());
    assert!(
        error.message().contains("толстый слой"),
        "{}",
        error.message()
    );
    assert_eq!(controller.ui.view.shown_plane_keys(), keys_before);
    assert_eq!(controller.ui.labels(), labels_before);
    assert_eq!(controller.ui.cameras, cameras_before);
    assert_eq!(points(&controller), points_before);
    assert_eq!(controller.slab_mode(), MprSlabMode::Average);
    assert_eq!(controller.slab_thickness_mm(), 10.0);
    assert!(!controller.slab_pending());
    controller.ui.view.slab_fail_place = None;

    // Texture limit refusal of the second pane (12 mm > 10) is distinguished
    // from out-of-coverage and also preserves the previous pair.
    controller.set_texture_limit(10);
    let error = controller
        .step_slab_thickness_preset(1)
        .expect_err("second pane texture limit");
    assert!(error.message().contains("лимит GPU"), "{}", error.message());
    assert_eq!(controller.ui.view.shown_plane_keys(), keys_before);
    assert_eq!(controller.ui.labels(), labels_before);
    assert_eq!(controller.slab_mode(), MprSlabMode::Average);
    assert_eq!(controller.slab_thickness_mm(), 10.0);
    controller.set_texture_limit(usize::MAX);

    // A retry after clearing the refusal recovers the new thickness.
    assert!(controller.step_slab_thickness_preset(1).unwrap());
    wait_controller_slab(&mut controller).unwrap();
    assert_slab_pair(&mut controller, SlabProjection::Average, 20.0);

    // Budget includes both volumes, old shown panes and the new sample.
    let probe = PairMprView::new(
        &model_at(&pair, "anchor", MprProjection::Axial),
        dates.clone(),
        PlaceId::ONE,
        false,
        HUGE_BUDGET,
    )
    .expect("probe view");
    let volumes = dates
        .iter()
        .map(|date| date.volume.bytes_used())
        .sum::<usize>();
    let samples = (0..2)
        .map(|index| {
            probe
                .pane_at(index)
                .and_then(PairPaneState::ready)
                .and_then(|pane| pane.plane.sample_bytes())
                .expect("probe sample")
        })
        .sum::<usize>();
    let transition_peak = volumes + samples;
    let mut tight = PairMprController::new_with_limit(
        model_at(&pair, "anchor", MprProjection::Axial),
        dates,
        PlaceId::ONE,
        false,
        transition_peak,
        usize::MAX,
    )
    .expect("tight controller");
    let ordinary_keys = tight.ui.view.shown_plane_keys();
    let ordinary_labels = tight.ui.labels();
    let error = tight
        .set_slab_mode(MprSlabMode::Average)
        .expect_err("slab budget refusal");
    assert!(
        error.message().contains("Бюджет MPR"),
        "{}",
        error.message()
    );
    assert_eq!(tight.ui.view.shown_plane_keys(), ordinary_keys);
    assert_eq!(tight.ui.labels(), ordinary_labels);
    assert_eq!(tight.slab_mode(), MprSlabMode::Normal);
}
