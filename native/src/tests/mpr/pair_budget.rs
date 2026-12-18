//! N16c pair budget, single pair request and session validation tests on the
//! N16a analytic reference pair. No display, input or user files are used.

use super::pair_reference::reference_pair;
use kddv_native::mpr::MprError;
use kddv_native::mpr_load::{
    FrameReader, MprLoadError, MprLoader, MprSeriesKey, PairMprError, PairMprOutcome, PairMprSeries,
};
use kddv_native::mpr_pair::PairMpr;
use kddv_native::mpr_view::MprProjection;
use kddv_native::series::Catalog;
use kddv_native::session::{
    PairMprAcceptance, PairMprAddress, PairMprPhase, PairMprPlace, PairMprSession,
};
use kddv_native::sync::{SyncController, SyncMember};
use kddv_native::workspace::{Layout, PlaceId, Workspace};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const PAIR_BUDGET: usize = 128 * 1024 * 1024;

fn wait_pair(loader: &MprLoader) -> PairMprOutcome {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(outcome) = loader.take_pair_result() {
            return outcome;
        }
        assert!(
            Instant::now() < deadline,
            "no reference pair outcome in time: {:?}",
            loader.progress()
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn counting_reader(reader: FrameReader) -> (FrameReader, Arc<AtomicUsize>) {
    let reads = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&reads);
    let wrapped: FrameReader = Arc::new(move |frame, cancel| {
        counter.fetch_add(1, Ordering::SeqCst);
        reader(frame, cancel)
    });
    (wrapped, reads)
}

fn pair_inputs(pair: &super::pair_reference::ReferencePair) -> [PairMprSeries; 2] {
    [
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
    ]
}

#[test]
fn n16c_reference_pair_publishes_both_dates_and_reuses_cache() {
    let pair = reference_pair();
    let (reader, reads) = counting_reader(pair.reader());
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n16c-reference", || {}, reader).expect("loader");
    let inputs = pair_inputs(&pair);
    let first_key = inputs[0].key;
    let second_key = inputs[1].key;
    let address = loader
        .submit_pair_with_budget(inputs, PAIR_BUDGET)
        .expect("pair address");
    assert_eq!(address.places[0].place, PlaceId::ONE);
    assert_eq!(address.places[0].generation, 1);
    assert_eq!(address.places[0].series, 0);
    assert_eq!(address.places[1].place, PlaceId::TWO);
    assert_eq!(address.places[1].generation, 1);
    assert_eq!(address.places[1].series, 1);
    assert_eq!(reads.load(Ordering::SeqCst), 0);

    let outcome = wait_pair(&loader);
    assert_eq!(outcome.address, address);
    assert_eq!(outcome.budget_bytes, PAIR_BUDGET);
    let [older, newer] = outcome.result.expect("both reference volumes");
    assert_eq!(older.geometry.dimensions, [10, 8, 8]);
    assert_eq!(newer.geometry.dimensions, [12, 10, 5]);
    assert!(!older.is_sampled());
    assert!(newer.is_sampled());
    assert_eq!(
        older.bytes_used(),
        older.data_bytes() + older.metadata_bytes()
    );
    assert_eq!(
        newer.bytes_used(),
        newer.data_bytes() + newer.metadata_bytes()
    );
    assert_eq!(reads.load(Ordering::SeqCst), 8 + 5);
    assert!(loader.has_cached_volume(first_key));
    assert!(loader.has_cached_volume(second_key));
    let progress = loader.progress();
    assert_eq!(progress.phase, kddv_native::mpr_load::MprLoadPhase::Ready);
    assert_eq!(progress.request_id, address.request_id);
    assert_eq!(progress.total, 13);
    assert_eq!(progress.done, 13);
    let older_weak = Arc::downgrade(&older);
    let newer_weak = Arc::downgrade(&newer);
    drop(older);
    drop(newer);
    // The cache owns both finished volumes until replaced or cleared.
    assert!(older_weak.upgrade().is_some());
    assert!(newer_weak.upgrade().is_some());

    let repeated_address = loader
        .submit_pair_with_budget(pair_inputs(&pair), PAIR_BUDGET)
        .expect("repeated pair address");
    let repeated = wait_pair(&loader);
    assert_eq!(repeated.address, repeated_address);
    assert_ne!(repeated_address.request_id, address.request_id);
    let [older_again, newer_again] = repeated.result.expect("cached pair");
    assert_eq!(
        reads.load(Ordering::SeqCst),
        8 + 5,
        "cache reuse reads nothing"
    );
    assert_eq!(older_again.geometry.dimensions, [10, 8, 8]);
    assert_eq!(newer_again.geometry.dimensions, [12, 10, 5]);
    let older_fingerprint = older_weak.upgrade().map(|volume| Arc::as_ptr(&volume));
    let newer_fingerprint = newer_weak.upgrade().map(|volume| Arc::as_ptr(&volume));
    assert_eq!(older_fingerprint, Some(Arc::as_ptr(&older_again)));
    assert_eq!(newer_fingerprint, Some(Arc::as_ptr(&newer_again)));
    loader.clear_cache();
    drop(older_again);
    drop(newer_again);
    assert!(older_weak.upgrade().is_none());
    assert!(newer_weak.upgrade().is_none());
}

#[test]
fn n16c_reference_pair_second_geometry_refusal_reads_nothing() {
    let pair = reference_pair();
    let mut broken = pair.newer.series();
    let date = pair.newer;
    let normal = date.normal();
    let column = date.column_dir();
    let row = date.row_dir();
    let lateral = [
        4.0 * date.lateral_shift_per_slice_mm[0],
        4.0 * date.lateral_shift_per_slice_mm[1],
    ];
    let last = broken.frames.last_mut().expect("last newer frame");
    for axis in 0..3 {
        last.position[axis] = date.origin[axis]
            + normal[axis] * 20.0
            + column[axis] * lateral[0]
            + row[axis] * lateral[1];
    }
    let (reader, reads) = counting_reader(pair.reader());
    let loader = MprLoader::spawn_with_reader("kddv-test-n16c-gap", || {}, reader).expect("loader");
    let mut inputs = pair_inputs(&pair);
    inputs[1].series = broken;
    let address = loader
        .submit_pair_with_budget(inputs, PAIR_BUDGET)
        .expect("pair address");
    let outcome = wait_pair(&loader);
    assert_eq!(outcome.address, address);
    let error = outcome.result.expect_err("second date geometry must fail");
    assert_eq!(
        error,
        PairMprError {
            place: PlaceId::TWO,
            error: MprLoadError::Geometry(MprError::GapTooLarge),
        }
    );
    assert!(error.message().contains("Пара MPR, место 2"));
    assert_eq!(reads.load(Ordering::SeqCst), 0);
    assert!(!loader.has_cached_volume(pair_inputs(&pair)[0].key));
    assert!(!loader.has_cached_volume(pair_inputs(&pair)[1].key));
}

fn workspace_with_linked_pair(pair: &super::pair_reference::ReferencePair) -> Workspace {
    let older = pair.older.series();
    let mut second = older.clone();
    second.series_instance_uid = "series.pair.second-readable".to_string();
    let catalog = Catalog {
        series: vec![older.clone(), second.clone()],
        skipped: 0,
        sources_total: 1,
        sources_failed: 0,
    };
    let mut workspace = Workspace::new(1, catalog);
    assert!(workspace.set_layout(Layout::Pair));
    assert!(workspace.assign_series(PlaceId::ONE, 0));
    assert!(workspace.assign_series(PlaceId::TWO, 1));
    let one =
        SyncMember::from_series(PlaceId::ONE, &older, 4, [3.75, 4.0]).expect("linked member one");
    let two =
        SyncMember::from_series(PlaceId::TWO, &second, 4, [3.75, 4.0]).expect("linked member two");
    let controller = SyncController::new(PlaceId::ONE, vec![one, two]).expect("sync controller");
    workspace.install_sync(controller).expect("install sync");
    assert!(workspace.has_sync());
    workspace
}

fn live_places(workspace: &Workspace) -> [PairMprPlace; 2] {
    [
        workspace
            .place(PlaceId::ONE)
            .session()
            .pair_mpr_place(PlaceId::ONE)
            .expect("live place one"),
        workspace
            .place(PlaceId::TWO)
            .session()
            .pair_mpr_place(PlaceId::TWO)
            .expect("live place two"),
    ]
}

#[test]
fn n16c_pair_load_failure_and_success_keep_original_sync_link_unchanged() {
    let pair = reference_pair();
    let mut workspace = workspace_with_linked_pair(&pair);
    let before = PairMpr::from_sync(
        workspace.sync_controller().expect("sync controller"),
        MprProjection::Coronal,
    )
    .expect("pair from sync before");
    let before_plan = workspace
        .sync_controller()
        .expect("sync")
        .plan()
        .expect("sync plan before");

    let (reader, _reads) = counting_reader(pair.reader());
    let loader =
        MprLoader::spawn_with_reader("kddv-test-n16c-link", || {}, reader).expect("loader");
    let live = live_places(&workspace);
    let older_series = pair.older.series();
    let mut second_series = older_series.clone();
    second_series.series_instance_uid = "series.pair.second-readable".to_string();
    let keys = [
        MprSeriesKey {
            generation: 1,
            series: 0,
        },
        MprSeriesKey {
            generation: 1,
            series: 1,
        },
    ];

    let mut session = PairMprSession::new();
    // Planning refusal: no frame is read and the original linked group stays.
    let failed_address = loader
        .submit_pair_with_budget(
            [
                PairMprSeries {
                    place: PlaceId::ONE,
                    key: keys[0],
                    series: older_series.clone(),
                },
                PairMprSeries {
                    place: PlaceId::TWO,
                    key: keys[1],
                    series: second_series.clone(),
                },
            ],
            0,
        )
        .expect("pair address");
    session.begin(failed_address);
    let outcome = wait_pair(&loader);
    let outcome_address = outcome.address;
    assert_eq!(outcome_address, failed_address);
    let error = outcome.result.expect_err("zero budget must refuse both");
    assert_eq!(error.place, PlaceId::ONE);
    assert!(matches!(error.error, MprLoadError::BudgetExceeded { .. }));
    assert_eq!(
        session.accept(
            &outcome_address,
            live_places(&workspace),
            Err((error.place, error.message()))
        ),
        PairMprAcceptance::Applied
    );
    assert_eq!(session.phase(), PairMprPhase::Failed);
    assert_eq!(session.failed_place(), Some(PlaceId::ONE));
    assert!(workspace.has_sync());
    assert_eq!(workspace.layout(), Layout::Pair);
    assert_eq!(
        workspace.place(PlaceId::ONE).session().assigned_series(),
        Some(0)
    );
    assert_eq!(
        workspace.place(PlaceId::TWO).session().assigned_series(),
        Some(1)
    );
    assert_eq!(
        PairMpr::from_sync(
            workspace.sync_controller().expect("sync after failure"),
            MprProjection::Coronal,
        )
        .expect("pair from sync after failure"),
        before
    );
    assert_eq!(
        workspace
            .sync_controller()
            .expect("sync after failure")
            .plan()
            .expect("plan after failure"),
        before_plan
    );

    // A successful pair load also leaves the existing link, layout and
    // assignments completely untouched (no display half is involved).
    let ok_address = loader
        .submit_pair_with_budget(
            [
                PairMprSeries {
                    place: PlaceId::ONE,
                    key: keys[0],
                    series: older_series,
                },
                PairMprSeries {
                    place: PlaceId::TWO,
                    key: keys[1],
                    series: second_series,
                },
            ],
            PAIR_BUDGET,
        )
        .expect("pair address ok");
    session.begin(ok_address);
    assert!(session.is_live(&ok_address, live));
    let outcome = wait_pair(&loader);
    assert_eq!(outcome.address, ok_address);
    assert!(outcome.result.is_ok());
    // Convert the loader address into the session address form for the
    // acceptance check: both are canonical sorted places.
    let session_address = PairMprAddress::new(ok_address.request_id, [live[1], live[0]])
        .expect("canonical session address");
    assert_eq!(session_address, ok_address);
    assert_eq!(
        session.accept(&ok_address, live_places(&workspace), Ok(())),
        PairMprAcceptance::Applied
    );
    assert_eq!(session.phase(), PairMprPhase::Ready);
    assert!(workspace.has_sync());
    assert_eq!(workspace.layout(), Layout::Pair);
    assert_eq!(
        PairMpr::from_sync(
            workspace.sync_controller().expect("sync after success"),
            MprProjection::Coronal,
        )
        .expect("pair from sync after success"),
        before
    );
    assert_eq!(
        workspace
            .sync_controller()
            .expect("sync after success")
            .plan()
            .expect("plan after success"),
        before_plan
    );
}
