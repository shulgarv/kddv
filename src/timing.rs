//! Shared only by the library and binary test targets.
const WARMUP: usize = 5;
pub const RUNS: usize = WARMUP + 100;

fn statistics(values: &[u128]) -> (f64, u128) {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let n = sorted.len();
    let median = (sorted[(n - 1) / 2] as f64 + sorted[n / 2] as f64) / 2.0;
    (median, sorted[n - 1 - n / 20])
}

pub fn summary(times: &[u128]) -> String {
    assert_eq!(times.len(), RUNS);
    let measured = &times[WARMUP..];
    let (median, p95) = statistics(measured);
    format!(
        "warmup={WARMUP} samples={} median_us={median} p95_us={p95}",
        measured.len()
    )
}

#[test]
fn median_and_nearest_rank_exclude_warmup() {
    assert_eq!(statistics(&[3, 1, 2]), (2.0, 3));
    let mut samples = vec![1000; WARMUP];
    samples.extend((1..=100).rev());
    assert_eq!(
        summary(&samples),
        "warmup=5 samples=100 median_us=50.5 p95_us=95"
    );
}
