//! Shared setup for display, navigation, correction and slab tests.
//! Expected values are defined independently in pair_reference.
use super::pair_reference::{Landmark, ReferencePair, LANDMARKS};
use super::*;
use kddv_native::mpr_load::{MprSeriesKey, PairMprSeries};
use kddv_native::mpr_pair::{PairMpr, PairPlaceInput};
use kddv_native::slice_geometry::SliceStack;
use kddv_native::workspace::PlaceId;
use std::time::Instant;

pub(super) fn load_reference_volumes(pair: &ReferencePair) -> (Arc<MprVolume>, Arc<MprVolume>) {
    load_with_reader(pair, pair.reader())
}

pub(super) fn load_with_reader(
    pair: &ReferencePair,
    reader: FrameReader,
) -> (Arc<MprVolume>, Arc<MprVolume>) {
    let loader =
        MprLoader::spawn_with_reader("kddv-test-reference-pair", || {}, reader).expect("loader");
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

pub(super) fn pair_dates(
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

pub(super) fn landmark(name: &str) -> Landmark {
    *LANDMARKS
        .iter()
        .find(|landmark| landmark.name == name)
        .expect("reference landmark")
}

pub(super) fn model_at(pair: &ReferencePair, name: &str, projection: MprProjection) -> PairMpr {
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
