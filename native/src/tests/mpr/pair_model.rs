//! N16b pair model tests on the N16a analytic reference pair.
//! No loader, volume, display or user input is used.

use super::pair_reference::{reference_pair, LANDMARKS};
use kddv_native::mpr_orientation::PlaneAxes;
use kddv_native::mpr_pair::{PairError, PairMpr, PairPlaceInput};
use kddv_native::mpr_view::MprProjection;
use kddv_native::slice_geometry::SliceStack;
use kddv_native::sync::{SyncController, SyncMember};
use kddv_native::workspace::PlaceId;

const TOL: f64 = 1e-9;

fn close(actual: f64, expected: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= TOL,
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

fn axes(column: [f64; 3], row: [f64; 3], normal: [f64; 3]) -> PlaneAxes {
    PlaneAxes {
        column,
        row,
        normal,
    }
}

fn older_frames() -> [PlaneAxes; 3] {
    [
        axes([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
        axes([0.0, 1.0, 0.0], [0.0, 0.0, -1.0], [-1.0, 0.0, 0.0]),
        axes([1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]),
    ]
}

fn newer_frames() -> [PlaneAxes; 3] {
    [
        axes([0.8, 0.6, 0.0], [-0.6, 0.8, 0.0], [0.0, 0.0, 1.0]),
        axes([-0.6, 0.8, 0.0], [0.0, 0.0, -1.0], [-0.8, -0.6, 0.0]),
        axes([0.8, 0.6, 0.0], [0.0, 0.0, -1.0], [-0.6, 0.8, 0.0]),
    ]
}

fn local_to_patient(stack: &SliceStack, local: [f64; 3]) -> [f64; 3] {
    let mut point = stack.origin;
    for axis in 0..3 {
        point[axis] += stack.axis_column[axis] * local[0]
            + stack.axis_row[axis] * local[1]
            + stack.normal[axis] * local[2];
    }
    point
}

fn reference_model(projection: MprProjection) -> PairMpr {
    let pair = reference_pair();
    let older_stack = SliceStack::from_series(&pair.older.series()).expect("older stack");
    let newer_stack = SliceStack::from_series(&pair.newer.series()).expect("newer stack");
    let anchor = LANDMARKS
        .iter()
        .find(|landmark| landmark.name == "anchor")
        .expect("anchor landmark");
    PairMpr::new(
        PlaceId::ONE,
        [
            PairPlaceInput::new(PlaceId::ONE, older_stack, anchor.older.local_mm),
            PairPlaceInput::new(PlaceId::TWO, newer_stack, anchor.newer.local_mm),
        ],
        projection,
    )
    .expect("pair model")
}

fn anchor() -> super::pair_reference::Landmark {
    *LANDMARKS
        .iter()
        .find(|landmark| landmark.name == "anchor")
        .expect("anchor landmark")
}

#[test]
fn n16b_initial_targets_are_exact_n15_points_not_rounded_frames() {
    let model = reference_model(MprProjection::Axial);
    let anchor = anchor();
    assert_eq!(model.places(), [PlaceId::ONE, PlaceId::TWO]);
    assert_eq!(model.leader(), PlaceId::ONE);
    assert_eq!(model.projection(), MprProjection::Axial);
    close3(
        model.point_local(PlaceId::ONE).unwrap(),
        anchor.older.local_mm,
        "older local target",
    );
    close3(
        model.point_local(PlaceId::TWO).unwrap(),
        anchor.newer.local_mm,
        "newer local target",
    );
    assert_ne!(anchor.newer.local_mm[0].fract(), 0.0);
    close3(
        model.point_patient(PlaceId::ONE).unwrap(),
        anchor.patient_mm,
        "older patient target",
    );
    close3(
        model.point_patient(PlaceId::TWO).unwrap(),
        anchor.patient_mm,
        "newer patient target",
    );
    close3(model.movement_mm(), [0.0; 3], "initial movement");
    close_frame(
        model.basis(PlaceId::ONE).unwrap(),
        older_frames()[0],
        "older axial basis",
    );
    close_frame(
        model.basis(PlaceId::TWO).unwrap(),
        newer_frames()[0],
        "newer axial basis",
    );
}

#[test]
fn n16b_forward_and_backward_steps_return_without_drift() {
    let mut model = reference_model(MprProjection::Axial);
    let anchor = anchor();
    let older_start_local = anchor.older.local_mm;
    let newer_start_local = anchor.newer.local_mm;
    let older_start_patient = model.point_patient(PlaceId::ONE).unwrap();
    let newer_start_patient = model.point_patient(PlaceId::TWO).unwrap();

    // One older slice step (1.25 mm) is a shared physical displacement, not
    // one slice in the newer series (its step is 2.0 mm).
    model
        .step_from(PlaceId::ONE, [0.0, 0.0, 1.25])
        .expect("forward step");
    close3(
        model.point_local(PlaceId::ONE).unwrap(),
        [3.0, 4.0, 6.25],
        "older after forward",
    );
    close3(
        model.point_local(PlaceId::TWO).unwrap(),
        [4.4, 4.2, 4.25],
        "newer after same forward step",
    );

    model
        .step_from(PlaceId::ONE, [0.0, 0.0, -1.25])
        .expect("reverse step");
    close3(
        model.point_local(PlaceId::ONE).unwrap(),
        older_start_local,
        "older after reverse",
    );
    close3(
        model.point_local(PlaceId::TWO).unwrap(),
        newer_start_local,
        "newer after reverse",
    );
    close3(
        model.point_patient(PlaceId::ONE).unwrap(),
        older_start_patient,
        "older patient after reverse",
    );
    close3(
        model.point_patient(PlaceId::TWO).unwrap(),
        newer_start_patient,
        "newer patient after reverse",
    );

    for _ in 0..12 {
        model
            .step_from(PlaceId::ONE, [0.0, 0.0, 1.25])
            .expect("forward cycle");
        model
            .step_from(PlaceId::ONE, [0.0, 0.0, -1.25])
            .expect("reverse cycle");
    }
    close3(
        model.point_local(PlaceId::ONE).unwrap(),
        older_start_local,
        "older after cycles",
    );
    close3(
        model.point_local(PlaceId::TWO).unwrap(),
        newer_start_local,
        "newer after cycles",
    );
    close(
        model.movement_mm()[2],
        0.0,
        "movement after forward/reverse cycles",
    );
}

#[test]
fn n16b_mismatched_steps_use_source_mm_in_each_basis() {
    let mut model = reference_model(MprProjection::Axial);
    let anchor = anchor();

    // A step from the newer place is converted in its basis and applied to both.
    model
        .step_from(PlaceId::TWO, [0.0, 0.0, 2.0])
        .expect("newer step");
    close3(
        model.point_local(PlaceId::ONE).unwrap(),
        [3.0, 4.0, 7.0],
        "older follows newer 2.0 mm",
    );
    close3(
        model.point_local(PlaceId::TWO).unwrap(),
        [4.4, 4.2, 5.0],
        "newer own 2.0 mm",
    );
    close(
        model.point_local(PlaceId::ONE).unwrap()[2],
        7.0,
        "older must not move by its 1.25 mm step",
    );
    close(
        model.point_local(PlaceId::TWO).unwrap()[2],
        5.0,
        "newer keeps its exact 2.0 mm slice step",
    );

    model
        .step_from(PlaceId::TWO, [0.0, 0.0, -2.0])
        .expect("newer reverse");
    close3(
        model.point_local(PlaceId::ONE).unwrap(),
        anchor.older.local_mm,
        "older returns",
    );
    close3(
        model.point_local(PlaceId::TWO).unwrap(),
        anchor.newer.local_mm,
        "newer returns",
    );
}

#[test]
fn n16b_projection_cycles_keep_exact_target_and_direction() {
    let mut model = reference_model(MprProjection::Axial);
    let anchor = anchor();
    model
        .step_from(PlaceId::ONE, [0.0, 0.0, 1.25])
        .expect("prepare moved point");
    let older_point = model.point_patient(PlaceId::ONE).unwrap();
    let newer_point = model.point_patient(PlaceId::TWO).unwrap();
    let older_local = model.point_local(PlaceId::ONE).unwrap();
    let newer_local = model.point_local(PlaceId::TWO).unwrap();
    let order = [
        MprProjection::Axial,
        MprProjection::Sagittal,
        MprProjection::Coronal,
    ];
    let older_expected = older_frames();
    let newer_expected = newer_frames();
    let mut current = MprProjection::Axial;
    for cycle in 0..4 {
        for step in 0..3 {
            let next = model.cycle_projection();
            current = order[(current.index() + 1) % order.len()];
            assert_eq!(next, current, "cycle {cycle} step {step}");
            close3(
                model.point_patient(PlaceId::ONE).unwrap(),
                older_point,
                "older point after projection switch",
            );
            close3(
                model.point_patient(PlaceId::TWO).unwrap(),
                newer_point,
                "newer point after projection switch",
            );
            close3(
                model.point_local(PlaceId::ONE).unwrap(),
                older_local,
                "older local after projection switch",
            );
            close3(
                model.point_local(PlaceId::TWO).unwrap(),
                newer_local,
                "newer local after projection switch",
            );
            close3(
                model.movement_mm(),
                [0.0; 3],
                "movement resets on projection change",
            );
            close_frame(
                model.basis(PlaceId::ONE).unwrap(),
                older_expected[current.index()],
                "older projection basis",
            );
            close_frame(
                model.basis(PlaceId::TWO).unwrap(),
                newer_expected[current.index()],
                "newer projection basis",
            );
        }
    }
    assert_eq!(current, MprProjection::Axial);
    assert!(!model.set_projection(MprProjection::Axial));
    close3(
        model.point_local(PlaceId::ONE).unwrap(),
        [3.0, 4.0, 6.25],
        "older after all cycles",
    );
    close3(
        model.point_local(PlaceId::TWO).unwrap(),
        [4.4, 4.2, 4.25],
        "newer after all cycles",
    );
    assert_ne!(anchor.older.local_mm, older_local);

    let older_before_leader = model.point_patient(PlaceId::ONE).unwrap();
    let newer_before_leader = model.point_patient(PlaceId::TWO).unwrap();
    assert_eq!(model.set_leader(PlaceId::TWO), Ok(true));
    assert_eq!(model.leader(), PlaceId::TWO);
    close3(
        model.point_patient(PlaceId::ONE).unwrap(),
        older_before_leader,
        "older point after leader change",
    );
    close3(
        model.point_patient(PlaceId::TWO).unwrap(),
        newer_before_leader,
        "newer point after leader change",
    );
    assert_eq!(model.set_leader(PlaceId::TWO), Ok(false));
    assert_eq!(model.set_leader(PlaceId::ONE), Ok(true));
    assert_eq!(model.leader(), PlaceId::ONE);
    close3(
        model.point_patient(PlaceId::ONE).unwrap(),
        older_before_leader,
        "older point after leader return",
    );
    close3(
        model.point_patient(PlaceId::TWO).unwrap(),
        newer_before_leader,
        "newer point after leader return",
    );
    assert_eq!(
        model.set_leader(PlaceId::FOUR),
        Err(PairError::UnknownPlace)
    );
}

#[test]
fn n16b_different_tilts_apply_shared_local_components_in_each_basis() {
    let mut model = reference_model(MprProjection::Coronal);
    close_frame(
        model.basis(PlaceId::ONE).unwrap(),
        older_frames()[2],
        "older coronal basis",
    );
    close_frame(
        model.basis(PlaceId::TWO).unwrap(),
        newer_frames()[2],
        "newer coronal basis",
    );

    // The step is given along the older coronal normal (+patient y); its local
    // components [0, 0, 1.5] are applied along the newer coronal normal.
    model
        .step_from(PlaceId::ONE, [0.0, 1.5, 0.0])
        .expect("coronal normal step");
    close3(
        model.point_patient(PlaceId::ONE).unwrap(),
        [13.0, -2.5, 1.0],
        "older patient after coronal normal step",
    );
    close3(
        model.point_patient(PlaceId::TWO).unwrap(),
        [12.1, -2.8, 1.0],
        "newer patient follows own tilted normal",
    );
    close3(
        model.point_local(PlaceId::ONE).unwrap(),
        [3.0, 5.5, 5.0],
        "older local after coronal normal step",
    );
    close3(
        model.point_local(PlaceId::TWO).unwrap(),
        [4.4, 5.7, 3.0],
        "newer local after coronal normal step",
    );

    // A column step along older coronal column (+patient x) uses the newer
    // rotated column direction (0.8, 0.6, 0), not patient x directly.
    model
        .step_from(PlaceId::ONE, [1.0, 0.0, 0.0])
        .expect("coronal column step");
    close3(
        model.point_patient(PlaceId::TWO).unwrap(),
        [12.9, -2.2, 1.0],
        "newer patient follows rotated column",
    );
    close3(
        model.point_local(PlaceId::TWO).unwrap(),
        [5.4, 5.7, 3.0],
        "newer local follows rotated column",
    );

    model
        .step_from(PlaceId::ONE, [-1.0, 0.0, 0.0])
        .expect("coronal column reverse");
    model
        .step_from(PlaceId::ONE, [0.0, -1.5, 0.0])
        .expect("coronal normal reverse");
    let anchor = anchor();
    close3(
        model.point_local(PlaceId::ONE).unwrap(),
        anchor.older.local_mm,
        "older returns after tilted steps",
    );
    close3(
        model.point_local(PlaceId::TWO).unwrap(),
        anchor.newer.local_mm,
        "newer returns after tilted steps",
    );
}

#[test]
fn n16b_out_of_coverage_and_return_keep_exact_points() {
    let pair = reference_pair();
    let older_stack = SliceStack::from_series(&pair.older.series()).expect("older stack");
    let newer_stack = SliceStack::from_series(&pair.newer.series()).expect("newer stack");
    let older_last_depth = older_stack.frames.last().unwrap().depth_mm;
    let newer_last_depth = newer_stack.frames.last().unwrap().depth_mm;
    let mut model = reference_model(MprProjection::Axial);
    let anchor = anchor();

    model
        .step_from(PlaceId::ONE, [0.0, 0.0, 6.0])
        .expect("leave coverage high");
    let older_out = model.point_local(PlaceId::ONE).unwrap();
    let newer_out = model.point_local(PlaceId::TWO).unwrap();
    assert!(older_out[2] > older_last_depth);
    assert!(newer_out[2] > newer_last_depth);
    close3(
        model.point_patient(PlaceId::ONE).unwrap(),
        [13.0, -4.0, 7.0],
        "older stays exact outside depth range",
    );
    close3(
        model.point_local(PlaceId::TWO).unwrap(),
        [4.4, 4.2, 9.0],
        "newer stays exact outside depth range",
    );

    model
        .step_from(PlaceId::ONE, [0.0, 0.0, -6.0])
        .expect("return from high");
    close3(
        model.point_local(PlaceId::ONE).unwrap(),
        anchor.older.local_mm,
        "older returns from high",
    );
    close3(
        model.point_local(PlaceId::TWO).unwrap(),
        anchor.newer.local_mm,
        "newer returns from high",
    );

    model
        .step_from(PlaceId::ONE, [0.0, 0.0, -6.0])
        .expect("leave coverage low");
    assert!(model.point_local(PlaceId::ONE).unwrap()[2] < 0.0);
    assert!(model.point_local(PlaceId::TWO).unwrap()[2] < 0.0);
    model
        .step_from(PlaceId::ONE, [0.0, 0.0, 6.0])
        .expect("return from low");
    close3(
        model.point_local(PlaceId::ONE).unwrap(),
        anchor.older.local_mm,
        "older returns from low",
    );
    close3(
        model.point_local(PlaceId::TWO).unwrap(),
        anchor.newer.local_mm,
        "newer returns from low",
    );
}

#[test]
fn n16b_correction_rebases_without_replaying_path() {
    let mut model = reference_model(MprProjection::Axial);
    let anchor = anchor();
    model
        .step_from(PlaceId::ONE, [0.0, 0.0, 1.25])
        .expect("initial forward path");
    let newer_before_correction = model.point_patient(PlaceId::TWO).unwrap();

    model
        .correct_local(PlaceId::ONE, [0.5, -0.25, 1.0])
        .expect("local correction");
    close3(
        model.point_patient(PlaceId::ONE).unwrap(),
        [13.5, -4.25, 3.25],
        "corrected older point",
    );
    close3(
        model.point_patient(PlaceId::TWO).unwrap(),
        newer_before_correction,
        "neighbour stays in place after correction",
    );
    close3(
        model.point_local(PlaceId::ONE).unwrap(),
        [3.5, 3.75, 7.25],
        "corrected older local point",
    );
    close3(
        model.point_local(PlaceId::TWO).unwrap(),
        [4.4, 4.2, 4.25],
        "neighbour local point after correction",
    );
    close3(model.movement_mm(), [0.0; 3], "movement after correction");
    close3(
        model.support_local(PlaceId::ONE).unwrap(),
        [3.5, 3.75, 7.25],
        "older support redefined at corrected point",
    );
    close3(
        model.support_local(PlaceId::TWO).unwrap(),
        [4.4, 4.2, 4.25],
        "newer support materialised at current point",
    );

    // Only the new step after the correction is applied; the old 1.25 mm path
    // is not replayed.
    model
        .step_from(PlaceId::ONE, [0.0, 0.0, 0.75])
        .expect("step after correction");
    close3(
        model.point_local(PlaceId::ONE).unwrap(),
        [3.5, 3.75, 8.0],
        "corrected older plus new step",
    );
    close3(
        model.point_local(PlaceId::TWO).unwrap(),
        [4.4, 4.2, 5.0],
        "neighbour plus only new step",
    );
    close3(
        model.movement_mm(),
        [0.0, 0.0, 0.75],
        "movement after correction and new step",
    );

    model
        .step_from(PlaceId::ONE, [0.0, 0.0, -0.75])
        .expect("reverse after correction");
    close3(
        model.point_local(PlaceId::ONE).unwrap(),
        [3.5, 3.75, 7.25],
        "older returns to corrected point",
    );
    close3(
        model.point_local(PlaceId::TWO).unwrap(),
        [4.4, 4.2, 4.25],
        "newer returns to post-correction point",
    );
    assert_ne!(
        anchor.older.local_mm,
        model.point_local(PlaceId::ONE).unwrap()
    );
}

#[test]
fn n16b_frame_correction_rebases_and_uses_new_basis_for_next_step() {
    let mut model = reference_model(MprProjection::Axial);
    model
        .step_from(PlaceId::ONE, [0.0, 0.0, 1.25])
        .expect("path before tilt correction");
    let older_before = model.point_patient(PlaceId::ONE).unwrap();
    let newer_before = model.point_patient(PlaceId::TWO).unwrap();

    let (sin, cos) = 10.0_f64.to_radians().sin_cos();
    let tilted = [
        axes([1.0, 0.0, 0.0], [0.0, cos, sin], [0.0, -sin, cos]),
        axes([0.0, cos, sin], [0.0, sin, -cos], [-1.0, 0.0, 0.0]),
        axes([1.0, 0.0, 0.0], [0.0, sin, -cos], [0.0, cos, sin]),
    ];
    model
        .set_frames(PlaceId::ONE, tilted)
        .expect("accept tilted frames");
    close3(
        model.point_patient(PlaceId::ONE).unwrap(),
        older_before,
        "tilt correction does not move point",
    );
    close3(
        model.point_patient(PlaceId::TWO).unwrap(),
        newer_before,
        "tilt correction does not move neighbour",
    );
    close3(model.movement_mm(), [0.0; 3], "movement after tilt");
    close3(
        model.point_local(PlaceId::ONE).unwrap(),
        [3.0, 4.0, 6.25],
        "older local after tilt",
    );

    // The same physical step taken along the corrected older normal has
    // local components [0, 0, 0.5] and is re-applied in the newer axial basis.
    model
        .step_from(PlaceId::ONE, [0.0, -0.5 * sin, 0.5 * cos])
        .expect("step along tilted normal");
    close3(
        model.point_patient(PlaceId::ONE).unwrap(),
        [13.0, -4.0 - 0.5 * sin, 2.25 + 0.5 * cos],
        "older follows corrected normal",
    );
    close3(
        model.point_patient(PlaceId::TWO).unwrap(),
        [13.0, -4.0, 2.75],
        "newer keeps its uncorrected axial normal",
    );

    // Invalid frames are rejected without changing the model.
    let invalid = [tilted[0], tilted[1], tilted[0]];
    assert_eq!(
        model.set_frames(PlaceId::ONE, invalid),
        Err(PairError::InvalidBasis)
    );
    close3(
        model.point_patient(PlaceId::ONE).unwrap(),
        [13.0, -4.0 - 0.5 * sin, 2.25 + 0.5 * cos],
        "invalid basis keeps current point",
    );
}

#[test]
fn n16b_from_sync_uses_exact_n15_targets_with_corrections() {
    let pair = reference_pair();
    let series = pair.older.series();
    let one =
        SyncMember::from_series(PlaceId::ONE, &series, 4, [3.75, 4.0]).expect("sync member one");
    let two =
        SyncMember::from_series(PlaceId::TWO, &series, 2, [1.25, 2.5]).expect("sync member two");
    let mut sync = SyncController::new(PlaceId::TWO, vec![one, two]).expect("sync group");
    sync.set_common_offset([0.2, -0.3, 1.1])
        .expect("common offset");
    sync.set_correction(PlaceId::TWO, [0.4, 0.5, -0.25])
        .expect("correction");
    let plan = sync.plan().expect("sync plan");
    let model = PairMpr::from_sync(&sync, MprProjection::Coronal).expect("pair from sync");
    assert_eq!(model.leader(), PlaceId::TWO);
    assert_eq!(model.projection(), MprProjection::Coronal);
    for place in [PlaceId::ONE, PlaceId::TWO] {
        let expected_local = plan.target(place).expect("plan target").target_mm;
        let member = sync.member(place).expect("sync member");
        let expected_patient = local_to_patient(member.stack(), expected_local);
        close3(
            model.point_local(place).unwrap(),
            expected_local,
            "pair local target from N15 plan",
        );
        close3(
            model.point_patient(place).unwrap(),
            expected_patient,
            "pair patient target from N15 plan",
        );
        close3(
            model.support_local(place).unwrap(),
            expected_local,
            "initial support is exact target",
        );
    }
    let first_member = sync.member(PlaceId::ONE).unwrap();
    assert_ne!(
        plan.target(PlaceId::ONE).unwrap().target_mm,
        [0.0, 0.0, 0.0]
    );
    assert!(first_member.anchor().local_mm[2] > 0.0);

    let one_again = SyncMember::from_series(PlaceId::ONE, &series, 4, [3.75, 4.0])
        .expect("sync member one again");
    let two_again = SyncMember::from_series(PlaceId::TWO, &series, 2, [1.25, 2.5])
        .expect("sync member two again");
    let three =
        SyncMember::from_series(PlaceId::THREE, &series, 0, [1.0, 1.0]).expect("sync member three");
    let three_sync =
        SyncController::new(PlaceId::ONE, vec![one_again, two_again, three]).expect("three group");
    assert!(matches!(
        PairMpr::from_sync(&three_sync, MprProjection::Axial),
        Err(PairError::GroupSize)
    ));
}
