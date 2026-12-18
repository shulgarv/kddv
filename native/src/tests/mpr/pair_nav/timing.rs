use super::*;
use crate::timing::{summary, RUNS};

#[test]
#[ignore = "release pair preparation and navigation probe"]
fn n16h_large_pair_timing() {
    let mut pair = reference_pair();
    for date in [&mut pair.older, &mut pair.newer] {
        date.columns = 128;
        date.rows = 128;
        date.slices = 64;
    }
    let started = Instant::now();
    let (older, newer) = load_reference_volumes(&pair);
    let cold = started.elapsed().as_micros();
    let volumes = older.bytes_used() + newer.bytes_used();
    let dates = pair_dates(&pair, older, newer);
    let inputs = [pair.older, pair.newer].map(|date| {
        let stack = SliceStack::from_series(&date.series()).unwrap();
        let place = if date.prefix == pair.older.prefix {
            PlaceId::ONE
        } else {
            PlaceId::TWO
        };
        PairPlaceInput::new(place, stack, [45.0, 45.0, 40.0])
    });
    let model = PairMpr::new(PlaceId::ONE, inputs, MprProjection::Coronal).unwrap();
    let mut controller =
        PairMprController::new(model, dates, PlaceId::ONE, false, HUGE_BUDGET).unwrap();
    println!(
        "N16H_COLD dims=2x128x128x64 cold_us={cold} volume_bytes={volumes} initial_peak_bytes={}",
        controller.ui.view.transition_peak_bytes
    );
    for operation in ["projection", "step"] {
        let mut times = Vec::with_capacity(RUNS);
        let mut peak = 0;
        let before = controller.ui.view.sample_builds;
        for i in 0..RUNS {
            let start = Instant::now();
            if operation == "projection" {
                controller.cycle_projection().unwrap();
            } else {
                assert!(controller.scroll(if i % 2 == 0 { 1 } else { -1 }, 1));
                assert!(controller.flush().unwrap());
            }
            times.push(start.elapsed().as_micros());
            peak = peak.max(controller.ui.view.transition_peak_bytes);
        }
        let [a, b] = controller.ui.view.sample_builds;
        let builds = [a - before[0], b - before[1]];
        assert_eq!(builds, [RUNS as u64; 2]);
        assert!(peak > volumes);
        println!(
            "N16H_PAIR op={operation} {} builds={builds:?} peak_bytes={peak}",
            summary(&times)
        );
    }
}
