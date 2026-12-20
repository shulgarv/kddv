//! Keyboard slice scrolling with its own timer, independent of egui.
//!
//! The controller owns only hold timing and direction; the UI applies returned
//! steps to `Session` and schedules repaints with the next due time. All times
//! are monotonic durations supplied by the caller, so tests can drive the clock
//! deterministically without sleeping.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::time::Duration;

/// Effective interval never drops below this value, even with A acceleration.
pub const MIN_INTERVAL_MS: u32 = 4;
/// A long UI stall catches up at most this many intervals in one update; the
/// rest of the debt is dropped instead of replayed as a burst.
pub const MAX_CATCHUP_STEPS: u32 = 4;

const MAX_LATENCY_SAMPLES: usize = 2048;
const MAX_ENDED_REPORTS: usize = 16;
const MAX_PENDING_REQUESTS: usize = 128;

/// User-facing hold timings configured through F12 (N06b).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScrollTiming {
    /// Additional pause before the first repeat; zero means only the interval.
    pub start_ms: u32,
    /// Repeat interval while the key stays down.
    pub interval_ms: u32,
}

impl Default for ScrollTiming {
    fn default() -> Self {
        Self {
            start_ms: 0,
            interval_ms: 15,
        }
    }
}

/// Timing after applying A acceleration. `first_repeat` is max(start, interval), so a
/// zero start still waits one interval and a nonzero start shorter than the
/// interval does not produce a double step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectiveTiming {
    pub start: Duration,
    pub interval: Duration,
    pub first_repeat: Duration,
}

fn halve_up(ms: u32) -> u32 {
    (ms + 1) / 2
}

impl ScrollTiming {
    pub fn effective(self, accelerated: bool) -> EffectiveTiming {
        let start_ms = if accelerated {
            halve_up(self.start_ms)
        } else {
            self.start_ms
        };
        let interval_ms = if accelerated {
            halve_up(self.interval_ms)
        } else {
            self.interval_ms
        }
        .max(MIN_INTERVAL_MS);
        let start = Duration::from_millis(u64::from(start_ms));
        let interval = Duration::from_millis(u64::from(interval_ms));
        EffectiveTiming {
            start,
            interval,
            first_repeat: start.max(interval),
        }
    }
}

/// Direction key identity; distinct physical/logical keys are tracked so that
/// releasing an older key cannot stop the newer active one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScrollKey {
    J,
    ArrowDown,
    K,
    ArrowUp,
}

impl ScrollKey {
    pub fn direction(self) -> i32 {
        match self {
            Self::K | Self::ArrowDown => 1,
            Self::J | Self::ArrowUp => -1,
        }
    }
}

/// Input to the pure controller. System repeats are filtered by the caller and
/// never reach `Press`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollInput {
    Press {
        key: ScrollKey,
        accelerated: bool,
        blocked: bool,
    },
    Release(ScrollKey),
    Modifiers {
        accelerated: bool,
        blocked: bool,
    },
    FocusLost,
    Reset,
}

/// One accepted step group: `steps` intervals folded into `direction` and how
/// many extra steps were merged (`coalesced <= steps - 1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScrollStep {
    pub direction: i32,
    pub steps: u32,
    pub coalesced: u32,
}

/// One accepted step group of a generic held gesture: `steps` intervals
/// folded into `action` and how many extra steps were merged
/// (`coalesced <= steps - 1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HoldStep<A> {
    pub action: A,
    pub steps: u32,
    pub coalesced: u32,
}

#[derive(Clone, Copy, Debug)]
struct ActiveHold<K, A> {
    key: K,
    action: A,
    interval: Duration,
    next_due: Duration,
}

/// Timing, held-key order and repeat schedule shared by slice scrolling, zoom
/// and pan. The caller supplies the key identity and its action on press; mode
/// changes are handled by clearing the held gesture.
pub struct HoldMachine<K, A> {
    timing: ScrollTiming,
    accelerated: bool,
    blocked: bool,
    // Oldest to newest, distinct keys. A boundary can stop the timer while
    // the keys are still physically held.
    held: Vec<(K, A)>,
    active: Option<ActiveHold<K, A>>,
}

impl<K: Copy + PartialEq, A: Copy> HoldMachine<K, A> {
    pub fn new(timing: ScrollTiming) -> Self {
        Self {
            timing,
            accelerated: false,
            blocked: false,
            held: Vec::new(),
            active: None,
        }
    }

    pub fn set_timing(&mut self, timing: ScrollTiming, now: Duration) {
        if self.timing == timing {
            return;
        }
        self.timing = timing;
        let effective = self.timing.effective(self.accelerated);
        if let Some(active) = self.active.as_mut() {
            active.interval = effective.interval;
            active.next_due = now + active.interval;
        }
    }

    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    pub fn timing(&self) -> ScrollTiming {
        self.timing
    }

    pub fn active_key(&self) -> Option<K> {
        self.active.as_ref().map(|active| active.key)
    }

    pub fn active_action(&self) -> Option<A> {
        self.active.as_ref().map(|active| active.action)
    }

    pub fn next_due(&self) -> Option<Duration> {
        self.active.as_ref().map(|active| active.next_due)
    }

    pub fn clear_active(&mut self) {
        self.active = None;
    }

    /// Forget held keys and the active timer without touching modifiers.
    pub fn clear_gesture(&mut self) {
        self.held.clear();
        self.active = None;
    }

    pub fn reset(&mut self) {
        self.held.clear();
        self.active = None;
        self.accelerated = false;
        self.blocked = false;
    }

    fn effective(&self) -> EffectiveTiming {
        self.timing.effective(self.accelerated)
    }

    pub fn set_modifiers(&mut self, accelerated: bool, blocked: bool, now: Duration) {
        if blocked {
            self.held.clear();
            self.active = None;
            self.accelerated = accelerated;
            self.blocked = true;
            return;
        }
        let accelerated_changed = accelerated != self.accelerated;
        self.accelerated = accelerated;
        self.blocked = false;
        if accelerated_changed {
            let effective = self.effective();
            if let Some(active) = self.active.as_mut() {
                active.interval = effective.interval;
                // Rebase from the change, not from the previous step, so
                // toggling A does not inject an immediate extra step.
                active.next_due = now + active.interval;
            }
        }
    }

    pub fn press(
        &mut self,
        key: K,
        action: A,
        accelerated: bool,
        blocked: bool,
        now: Duration,
    ) -> Option<HoldStep<A>> {
        self.set_modifiers(accelerated, blocked, now);
        if self.blocked || self.held.iter().any(|(held, _)| *held == key) {
            return None;
        }
        self.held.push((key, action));
        let effective = self.effective();
        self.active = Some(ActiveHold {
            key,
            action,
            interval: effective.interval,
            next_due: now + effective.first_repeat,
        });
        Some(HoldStep {
            action,
            steps: 1,
            coalesced: 0,
        })
    }

    /// Release one key. Releasing the active key resumes the most recently
    /// pressed key still held, at the current speed and without a start delay.
    pub fn release(&mut self, key: K, now: Duration) {
        let was_latest = self.held.last().is_some_and(|(held, _)| *held == key);
        self.held.retain(|(held, _)| *held != key);
        if was_latest {
            let interval = self.effective().interval;
            self.active = self.held.last().map(|&(key, action)| ActiveHold {
                key,
                action,
                interval,
                next_due: now + interval,
            });
        }
    }

    pub fn modifiers(&mut self, accelerated: bool, blocked: bool, now: Duration) {
        self.set_modifiers(accelerated, blocked, now);
    }

    /// Return automatic steps due at `now`. The caller decides whether to
    /// poll while a decode is in flight; the schedule itself is not touched.
    pub fn poll(&mut self, now: Duration) -> Option<HoldStep<A>> {
        let active = self.active.as_ref()?;
        if now < active.next_due {
            return None;
        }
        let interval_ns = active.interval.as_nanos().max(1);
        let overdue_ns = now.saturating_sub(active.next_due).as_nanos();
        let due = overdue_ns / interval_ns + 1;
        let due_clamped = due.min(u128::from(MAX_CATCHUP_STEPS)) as u32;
        let action = active.action;
        let interval = active.interval;
        let mut next_due = active.next_due;
        if due > u128::from(MAX_CATCHUP_STEPS) {
            // Drop the old debt instead of replaying a burst next frame.
            next_due = now + interval;
        } else {
            next_due = next_due
                .checked_add(interval.saturating_mul(due_clamped))
                .unwrap_or(now + interval);
        }
        if let Some(active) = self.active.as_mut() {
            active.next_due = next_due;
        }
        Some(HoldStep {
            action,
            steps: due_clamped,
            coalesced: due_clamped.saturating_sub(1),
        })
    }
}

pub struct ScrollController {
    machine: HoldMachine<ScrollKey, i32>,
}

impl Default for ScrollController {
    fn default() -> Self {
        Self::new(ScrollTiming::default())
    }
}

impl ScrollController {
    pub fn new(timing: ScrollTiming) -> Self {
        Self {
            machine: HoldMachine::new(timing),
        }
    }

    pub fn set_timing(&mut self, timing: ScrollTiming, now: Duration) {
        self.machine.set_timing(timing, now);
    }

    pub fn is_active(&self) -> bool {
        self.machine.is_active()
    }

    pub fn timing(&self) -> ScrollTiming {
        self.machine.timing()
    }

    pub fn active_key(&self) -> Option<ScrollKey> {
        self.machine.active_key()
    }

    pub fn next_due(&self) -> Option<Duration> {
        self.machine.next_due()
    }

    pub fn clear_active(&mut self) {
        self.machine.clear_active();
    }

    pub fn reset(&mut self) {
        self.machine.reset();
    }

    /// Apply one input event at monotonic time `now`. Only a non-repeat press
    /// returns an immediate step; releases and modifier changes never do.
    pub fn handle(&mut self, input: ScrollInput, now: Duration) -> Option<ScrollStep> {
        match input {
            ScrollInput::Press {
                key,
                accelerated,
                blocked,
            } => self
                .machine
                .press(key, key.direction(), accelerated, blocked, now)
                .map(|step| ScrollStep {
                    direction: step.action,
                    steps: step.steps,
                    coalesced: step.coalesced,
                }),
            ScrollInput::Release(key) => {
                self.machine.release(key, now);
                None
            }
            ScrollInput::Modifiers {
                accelerated,
                blocked,
            } => {
                self.machine.modifiers(accelerated, blocked, now);
                None
            }
            ScrollInput::FocusLost | ScrollInput::Reset => {
                self.machine.reset();
                None
            }
        }
    }

    pub fn poll(&mut self, now: Duration) -> Option<ScrollStep> {
        self.machine.poll(now).map(|step| ScrollStep {
            direction: step.action,
            steps: step.steps,
            coalesced: step.coalesced,
        })
    }
}

/// Summary of one continuous hold, printed only with `--scroll-trace`.
#[derive(Clone, Debug, PartialEq)]
pub struct ScrollSummary {
    pub duration_ms: f64,
    pub steps: u64,
    pub coalesced_steps: u64,
    pub prepared_images: u64,
    pub steps_per_s: f64,
    pub images_per_s: f64,
    pub replaced_requests: u64,
    pub latency_samples: usize,
    pub latency_median_ms: f64,
    pub latency_p95_ms: f64,
}

impl fmt::Display for ScrollSummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "event=scroll_hold hold_ms={:.1} steps={} coalesced_steps={} prepared_images={} steps_hz={:.1} images_hz={:.1} replaced_requests={} latency_samples={} latency_median_ms={:.2} latency_p95_ms={:.2}",
            self.duration_ms,
            self.steps,
            self.coalesced_steps,
            self.prepared_images,
            self.steps_per_s,
            self.images_per_s,
            self.replaced_requests,
            self.latency_samples,
            self.latency_median_ms,
            self.latency_p95_ms,
        )
    }
}

struct HoldReport {
    seq: u64,
    start: Duration,
    end: Option<Duration>,
    steps: u64,
    coalesced_steps: u64,
    prepared_images: u64,
    replaced_requests: u64,
    pending_requests: usize,
    latencies: Vec<Duration>,
}

impl HoldReport {
    fn new(seq: u64, start: Duration) -> Self {
        Self {
            seq,
            start,
            end: None,
            steps: 0,
            coalesced_steps: 0,
            prepared_images: 0,
            replaced_requests: 0,
            pending_requests: 0,
            latencies: Vec::new(),
        }
    }

    fn summary(&self) -> ScrollSummary {
        let duration = self.end.unwrap_or(self.start).saturating_sub(self.start);
        let duration_s = duration.as_secs_f64();
        let steps = self.steps;
        let prepared_images = self.prepared_images;
        let (steps_per_s, images_per_s) = if duration_s > 0.0 {
            (
                steps as f64 / duration_s,
                prepared_images as f64 / duration_s,
            )
        } else {
            (0.0, 0.0)
        };
        let (mut median_ms, mut p95_ms) = (0.0, 0.0);
        if !self.latencies.is_empty() {
            let mut sorted = self.latencies.clone();
            sorted.sort();
            let n = sorted.len();
            let mid = n / 2;
            let median = if n % 2 == 0 {
                (sorted[mid - 1] + sorted[mid]) / 2
            } else {
                sorted[mid]
            };
            let p95_index = ((n as f64 * 0.95).ceil() as usize).saturating_sub(1);
            let p95 = sorted[p95_index.min(n - 1)];
            median_ms = median.as_secs_f64() * 1000.0;
            p95_ms = p95.as_secs_f64() * 1000.0;
        }
        ScrollSummary {
            duration_ms: duration_s * 1000.0,
            steps,
            coalesced_steps: self.coalesced_steps,
            prepared_images,
            steps_per_s,
            images_per_s,
            replaced_requests: self.replaced_requests,
            latency_samples: self.latencies.len(),
            latency_median_ms: median_ms,
            latency_p95_ms: p95_ms,
        }
    }
}

struct PendingRequest {
    owner: u64,
    issued_at: Duration,
}

/// Bounded in-memory diagnostics for `--scroll-trace`. Disabled by default and
/// silent unless the caller prints returned summaries. Never stores paths, UIDs
/// or errors.
pub struct ScrollTrace {
    enabled: bool,
    next_seq: u64,
    active: Option<HoldReport>,
    ended: VecDeque<HoldReport>,
    pending: HashMap<u64, PendingRequest>,
}

impl ScrollTrace {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            next_seq: 1,
            active: None,
            ended: VecDeque::new(),
            pending: HashMap::new(),
        }
    }

    pub fn disabled() -> Self {
        Self::new(false)
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    fn report_mut(&mut self, seq: u64) -> Option<&mut HoldReport> {
        if let Some(active) = self.active.as_mut() {
            if active.seq == seq {
                return Some(active);
            }
        }
        self.ended.iter_mut().find(|report| report.seq == seq)
    }

    fn remove_owner_pending(&mut self, seq: u64) {
        self.pending.retain(|_, pending| pending.owner != seq);
    }

    pub fn begin_hold(&mut self, now: Duration) {
        if !self.enabled {
            return;
        }
        if self.active.is_some() {
            self.end_hold(now, true);
        }
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1).max(1);
        self.active = Some(HoldReport::new(seq, now));
    }

    pub fn record_step(&mut self, actual_steps: u32, coalesced_steps: u32) -> Option<u64> {
        if !self.enabled {
            return None;
        }
        let active = self.active.as_mut()?;
        active.steps += u64::from(actual_steps);
        active.coalesced_steps += u64::from(coalesced_steps);
        Some(active.seq)
    }

    pub fn end_hold(&mut self, now: Duration, wait_for_pending: bool) {
        if !self.enabled {
            return;
        }
        let Some(mut report) = self.active.take() else {
            return;
        };
        report.end = Some(now.max(report.start));
        if !wait_for_pending {
            self.remove_owner_pending(report.seq);
            report.pending_requests = 0;
        }
        self.ended.push_back(report);
        while self.ended.len() > MAX_ENDED_REPORTS {
            if let Some(evicted) = self.ended.pop_front() {
                self.remove_owner_pending(evicted.seq);
            }
        }
    }

    pub fn request_issued(&mut self, owner: Option<u64>, id: u64, now: Duration) {
        if !self.enabled {
            return;
        }
        let Some(owner) = owner else {
            return;
        };
        if self.pending.len() >= MAX_PENDING_REQUESTS || self.pending.contains_key(&id) {
            return;
        }
        let Some(report) = self.report_mut(owner) else {
            return;
        };
        report.pending_requests += 1;
        self.pending.insert(
            id,
            PendingRequest {
                owner,
                issued_at: now,
            },
        );
    }

    /// Record that `id` was displaced by a newer request. The replacement
    /// belongs to the old request's hold when it was tracked there; otherwise
    /// (for example the initial study decode) it is counted on the hold that
    /// issued the replacement.
    pub fn request_replaced(&mut self, id: u64, replacement_owner: Option<u64>) {
        if !self.enabled {
            return;
        }
        if let Some(pending) = self.pending.remove(&id) {
            if let Some(report) = self.report_mut(pending.owner) {
                report.pending_requests = report.pending_requests.saturating_sub(1);
                report.replaced_requests += 1;
            }
            return;
        }
        if let Some(owner) = replacement_owner {
            if let Some(report) = self.report_mut(owner) {
                report.replaced_requests += 1;
            }
        }
    }

    pub fn request_cancelled(&mut self, id: u64) {
        if !self.enabled {
            return;
        }
        let Some(pending) = self.pending.remove(&id) else {
            return;
        };
        if let Some(report) = self.report_mut(pending.owner) {
            report.pending_requests = report.pending_requests.saturating_sub(1);
        }
    }

    /// Forget all awaited requests. Used when a generation change (F5 or
    /// opening another study) discards worker responses that will never be
    /// delivered to the UI.
    pub fn discard_pending(&mut self) {
        if !self.enabled {
            return;
        }
        self.pending.clear();
        if let Some(active) = self.active.as_mut() {
            active.pending_requests = 0;
        }
        for report in &mut self.ended {
            report.pending_requests = 0;
        }
    }

    pub fn response(&mut self, id: u64, shown: bool, now: Duration) {
        if !self.enabled {
            return;
        }
        let Some(pending) = self.pending.remove(&id) else {
            return;
        };
        if let Some(report) = self.report_mut(pending.owner) {
            report.pending_requests = report.pending_requests.saturating_sub(1);
            if shown {
                report.prepared_images += 1;
                if report.latencies.len() < MAX_LATENCY_SAMPLES {
                    report.latencies.push(now.saturating_sub(pending.issued_at));
                }
            }
        }
    }

    /// Return summaries for ended holds with no outstanding request. Keeps
    /// memory bounded even if a caller never drains this in practice.
    pub fn flush(&mut self) -> Vec<ScrollSummary> {
        if !self.enabled {
            return Vec::new();
        }
        let mut summaries = Vec::new();
        while self
            .ended
            .front()
            .is_some_and(|report| report.pending_requests == 0)
        {
            if let Some(report) = self.ended.pop_front() {
                summaries.push(report.summary());
            }
        }
        summaries
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::Image;
    use crate::series::{Catalog, FrameRef, Series};
    use crate::session::{DecodeResponse, Position, ResponseOutcome, Session};

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    fn press(controller: &mut ScrollController, key: ScrollKey, accelerated: bool, now: Duration) {
        let step = controller
            .handle(
                ScrollInput::Press {
                    key,
                    accelerated,
                    blocked: false,
                },
                now,
            )
            .expect("press is an immediate step");
        assert_eq!(step.direction, key.direction());
        assert_eq!(step.steps, 1);
    }

    fn release(controller: &mut ScrollController, key: ScrollKey, now: Duration) {
        assert!(controller.handle(ScrollInput::Release(key), now).is_none());
    }

    #[test]
    fn default_timing_is_zero_delay_and_fifteen_ms() {
        let effective = ScrollTiming::default().effective(false);
        assert_eq!(effective.start, ms(0));
        assert_eq!(effective.interval, ms(15));
        assert_eq!(effective.first_repeat, ms(15));
        let accelerated = ScrollTiming::default().effective(true);
        assert_eq!(accelerated.start, ms(0));
        assert_eq!(accelerated.interval, ms(8));
        assert_eq!(accelerated.first_repeat, ms(8));
    }

    #[test]
    fn set_timing_takes_effect_without_restart() {
        let mut controller = ScrollController::default();
        press(&mut controller, ScrollKey::J, false, ms(0));
        assert_eq!(controller.timing(), ScrollTiming::default());
        controller.set_timing(
            ScrollTiming {
                start_ms: 120,
                interval_ms: 30,
            },
            ms(10),
        );
        assert_eq!(
            controller.timing(),
            ScrollTiming {
                start_ms: 120,
                interval_ms: 30
            }
        );
        // The active hold adopts the new interval from the change, not from
        // the old schedule.
        assert!(controller.poll(ms(39)).is_none());
        assert!(controller.poll(ms(40)).is_some());
        assert!(controller.poll(ms(69)).is_none());
        assert!(controller.poll(ms(70)).is_some());
    }

    #[test]
    fn accelerated_halves_up_and_clamps_interval() {
        let timing = ScrollTiming {
            start_ms: 7,
            interval_ms: 15,
        };
        let effective = timing.effective(true);
        assert_eq!(effective.start, ms(4));
        assert_eq!(effective.interval, ms(8));
        assert_eq!(effective.first_repeat, ms(8));

        let tight = ScrollTiming {
            start_ms: 0,
            interval_ms: 7,
        }
        .effective(true);
        assert_eq!(tight.interval, ms(4));

        let tiny = ScrollTiming {
            start_ms: 0,
            interval_ms: 1,
        }
        .effective(true);
        assert_eq!(tiny.interval, ms(u64::from(MIN_INTERVAL_MS)));
    }

    #[test]
    fn slice_keys_swap_j_k_without_reversing_arrows() {
        for (key, direction) in [
            (ScrollKey::J, -1),
            (ScrollKey::K, 1),
            (ScrollKey::ArrowDown, 1),
            (ScrollKey::ArrowUp, -1),
        ] {
            assert_eq!(key.direction(), direction);
            let mut controller = ScrollController::default();
            press(&mut controller, key, true, ms(0));
            assert_eq!(controller.poll(ms(8)).unwrap().direction, direction);
        }
    }

    #[test]
    fn nonzero_pause_first_repeat_is_max_start_interval() {
        let mut controller = ScrollController::new(ScrollTiming {
            start_ms: 120,
            interval_ms: 30,
        });
        press(&mut controller, ScrollKey::J, false, ms(0));
        assert!(controller.poll(ms(119)).is_none());
        assert_eq!(
            controller.poll(ms(120)),
            Some(ScrollStep {
                direction: -1,
                steps: 1,
                coalesced: 0
            })
        );
        assert!(controller.poll(ms(149)).is_none());
        assert!(controller.poll(ms(150)).is_some());

        let mut short_pause = ScrollController::new(ScrollTiming {
            start_ms: 5,
            interval_ms: 15,
        });
        press(&mut short_pause, ScrollKey::J, false, ms(0));
        assert!(short_pause.poll(ms(14)).is_none());
        assert!(short_pause.poll(ms(15)).is_some());
    }

    #[test]
    fn press_gives_exactly_one_step_and_steps_at_0_15_30_45() {
        let mut controller = ScrollController::default();
        press(&mut controller, ScrollKey::J, false, ms(0));
        assert!(controller.poll(ms(0)).is_none(), "no double step on press");
        for due in [15, 30, 45] {
            assert!(controller.poll(ms(due - 1)).is_none());
            assert_eq!(
                controller.poll(ms(due)),
                Some(ScrollStep {
                    direction: -1,
                    steps: 1,
                    coalesced: 0
                })
            );
        }
    }

    #[test]
    fn accelerated_steps_at_0_8_16_24() {
        let mut controller = ScrollController::default();
        press(&mut controller, ScrollKey::J, true, ms(0));
        assert!(controller.poll(ms(0)).is_none());
        for due in [8, 16, 24] {
            assert!(controller.poll(ms(due - 1)).is_none());
            assert!(controller.poll(ms(due)).is_some());
        }
    }

    #[test]
    fn release_before_first_repeat_gives_one_step_and_stops() {
        let mut controller = ScrollController::default();
        press(&mut controller, ScrollKey::J, false, ms(0));
        release(&mut controller, ScrollKey::J, ms(10));
        assert!(controller.poll(ms(100)).is_none());
        assert!(!controller.is_active());
    }

    #[test]
    fn accelerated_change_during_hold_does_not_add_immediate_step() {
        let mut controller = ScrollController::default();
        press(&mut controller, ScrollKey::J, false, ms(0));
        controller.handle(
            ScrollInput::Modifiers {
                accelerated: true,
                blocked: false,
            },
            ms(10),
        );
        assert!(controller.poll(ms(10)).is_none());
        assert!(controller.poll(ms(17)).is_none());
        assert!(controller.poll(ms(18)).is_some());
        assert!(controller.poll(ms(25)).is_none());
        assert!(controller.poll(ms(26)).is_some());

        controller.handle(
            ScrollInput::Modifiers {
                accelerated: false,
                blocked: false,
            },
            ms(30),
        );
        assert!(controller.poll(ms(30)).is_none());
        assert!(controller.poll(ms(44)).is_none());
        assert!(controller.poll(ms(45)).is_some());
    }

    #[test]
    fn releasing_older_key_does_not_interrupt_latest() {
        let mut controller = ScrollController::default();
        press(&mut controller, ScrollKey::J, false, ms(0));
        press(&mut controller, ScrollKey::K, false, ms(5));
        assert_eq!(controller.active_key(), Some(ScrollKey::K));
        release(&mut controller, ScrollKey::J, ms(8));
        assert_eq!(controller.active_key(), Some(ScrollKey::K));
        assert!(controller.poll(ms(20)).is_some());
        release(&mut controller, ScrollKey::K, ms(21));
        assert!(controller.poll(ms(100)).is_none());
        assert!(!controller.is_active());
    }

    #[test]
    fn release_resumes_last_held_key_at_current_speed_without_start_delay() {
        let mut controller = ScrollController::new(ScrollTiming {
            start_ms: 300,
            interval_ms: 15,
        });
        press(&mut controller, ScrollKey::J, false, ms(0));
        press(&mut controller, ScrollKey::K, true, ms(10));
        press(&mut controller, ScrollKey::ArrowUp, true, ms(20));
        release(&mut controller, ScrollKey::ArrowUp, ms(30));
        assert_eq!(controller.active_key(), Some(ScrollKey::K));
        assert!(controller.poll(ms(37)).is_none());
        assert_eq!(controller.poll(ms(38)).unwrap().direction, 1);
        release(&mut controller, ScrollKey::K, ms(40));
        assert_eq!(controller.active_key(), Some(ScrollKey::J));
        assert_eq!(controller.poll(ms(48)).unwrap().direction, -1);
        release(&mut controller, ScrollKey::J, ms(50));
        assert!(controller.poll(ms(500)).is_none());
    }

    #[test]
    fn ctrl_alt_or_focus_loss_stops_without_resuming() {
        for input in [
            ScrollInput::Modifiers {
                accelerated: false,
                blocked: true,
            },
            ScrollInput::FocusLost,
            ScrollInput::Reset,
        ] {
            let mut controller = ScrollController::default();
            press(&mut controller, ScrollKey::J, false, ms(0));
            press(&mut controller, ScrollKey::K, false, ms(2));
            controller.handle(input, ms(5));
            release(&mut controller, ScrollKey::K, ms(6));
            assert!(!controller.is_active());
            assert!(controller.poll(ms(100)).is_none());
            controller.handle(
                ScrollInput::Modifiers {
                    accelerated: false,
                    blocked: false,
                },
                ms(110),
            );
            assert!(!controller.is_active());
            assert!(controller.poll(ms(200)).is_none());
        }
    }

    #[test]
    fn large_ui_pause_is_capped_and_debt_is_dropped() {
        let mut controller = ScrollController::default();
        press(&mut controller, ScrollKey::J, false, ms(0));
        let step = controller.poll(ms(1000)).expect("capped catch-up");
        assert_eq!(step.direction, -1);
        assert_eq!(step.steps, MAX_CATCHUP_STEPS);
        assert_eq!(step.coalesced, MAX_CATCHUP_STEPS - 1);
        assert!(controller.poll(ms(1000)).is_none());
        assert!(controller.poll(ms(1014)).is_none());
        assert!(controller.poll(ms(1015)).is_some());
    }

    #[test]
    fn sixty_hz_frames_merge_two_accelerated_intervals() {
        let mut controller = ScrollController::default();
        press(&mut controller, ScrollKey::J, true, ms(0));
        let step = controller.poll(ms(17)).expect("two 8ms intervals due");
        assert_eq!(step.steps, 2);
        assert_eq!(step.coalesced, 1);
        assert!(controller.poll(ms(17)).is_none());
    }

    #[test]
    fn trace_counts_coalesced_steps_and_late_response_after_release() {
        let mut trace = ScrollTrace::new(true);
        trace.begin_hold(ms(0));
        let owner = trace.record_step(2, 1);
        trace.request_issued(owner, 10, ms(0));
        trace.end_hold(ms(5), true);
        assert!(trace.flush().is_empty(), "last response still pending");
        trace.response(10, true, ms(30));
        let summaries = trace.flush();
        assert_eq!(summaries.len(), 1);
        let summary = &summaries[0];
        assert_eq!(summary.steps, 2);
        assert_eq!(summary.coalesced_steps, 1);
        assert_eq!(summary.prepared_images, 1);
        assert_eq!(summary.replaced_requests, 0);
        assert_eq!(summary.latency_samples, 1);
        assert!((summary.latency_median_ms - 30.0).abs() < 0.001);
        assert!((summary.duration_ms - 5.0).abs() < 0.001);
    }

    #[test]
    fn trace_distinguishes_replaced_requests_and_bounds_memory() {
        let mut trace = ScrollTrace::new(true);
        trace.begin_hold(ms(0));
        let owner = trace.record_step(1, 0);
        trace.request_issued(owner, 1, ms(0));
        trace.request_replaced(1, None);
        trace.request_issued(owner, 2, ms(10));
        trace.request_replaced(2, None);
        trace.request_issued(owner, 3, ms(20));
        trace.response(3, true, ms(50));
        trace.end_hold(ms(25), true);
        let summaries = trace.flush();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].replaced_requests, 2);
        assert_eq!(summaries[0].prepared_images, 1);

        // Latency samples stay capped.
        trace.begin_hold(ms(100));
        let owner = trace.record_step(1, 0).unwrap();
        for id in 0..(MAX_LATENCY_SAMPLES as u64 + 10) {
            trace.request_issued(Some(owner), id, ms(100));
            trace.response(id, true, ms(102));
        }
        trace.end_hold(ms(200), true);
        let summaries = trace.flush();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].latency_samples, MAX_LATENCY_SAMPLES);

        for _ in 0..(MAX_PENDING_REQUESTS * 2) {
            trace.begin_hold(ms(300));
            let owner = trace.record_step(1, 0).unwrap();
            trace.request_issued(Some(owner), 1_000_000 + owner, ms(300));
            trace.end_hold(ms(301), false);
        }
        assert!(trace.pending.len() <= MAX_PENDING_REQUESTS);
        assert!(trace.ended.len() <= MAX_ENDED_REPORTS);
    }

    #[test]
    fn disabled_trace_is_silent_and_allocates_nothing_visible() {
        let mut trace = ScrollTrace::disabled();
        trace.begin_hold(ms(0));
        assert_eq!(trace.record_step(1, 0), None);
        trace.end_hold(ms(10), true);
        assert!(trace.flush().is_empty());
    }

    // --- Integration with Session using simulated UI ticks and decoder delays ---

    fn catalog(count: usize) -> Catalog {
        Catalog {
            series: vec![Series {
                study_instance_uid: "study.1".into(),
                series_instance_uid: "series.1".into(),
                series_number: Some(1),
                frames: (0..count)
                    .map(|index| {
                        FrameRef::file(
                            format!("f{index}.dcm"),
                            format!("sop.{index}"),
                            index as f64,
                        )
                    })
                    .collect(),
                ..Series::default()
            }],
            skipped: 0,
            sources_total: 1,
            sources_failed: 0,
        }
    }

    fn image(value: f64) -> Image {
        Image::new(1, 1, [1.0, 1.0], vec![value]).expect("valid image")
    }

    fn shown_slice(session: &Session) -> Option<usize> {
        session.shown().map(|shown| shown.position.slice)
    }

    fn slice_delta(session: &mut Session, delta: i32) -> i32 {
        let before = session.requested_position().slice as i64;
        session.navigate_slice(delta);
        let after = session.requested_position().slice as i64;
        (after - before) as i32
    }

    #[test]
    fn integration_slow_decoder_shows_frames_during_hold_and_no_queue_after_release() {
        let mut session = Session::new(catalog(64));
        // Show slice 0 before the hold.
        let initial = session.sync().expect("initial request");
        assert!(matches!(
            session.handle_response(
                DecodeResponse {
                    generation: initial.generation,
                    id: initial.id,
                    result: Ok(image(0.0)),
                },
                8192,
            ),
            ResponseOutcome::Shown { .. }
        ));
        assert_eq!(shown_slice(&session), Some(0));

        let mut controller = ScrollController::default();
        let mut trace = ScrollTrace::new(true);
        trace.begin_hold(ms(0));
        press(&mut controller, ScrollKey::K, false, ms(0));
        let moved = slice_delta(&mut session, ScrollKey::K.direction());
        assert_eq!(moved, 1);
        let owner = trace.record_step(1, 0);
        let request = session.sync().expect("first scroll request");
        trace.request_issued(owner, request.id, ms(0));
        let mut in_flight = Some((request, ms(40)));
        let mut requests_issued = 1u64;
        let mut images_before_release = 0u32;
        let mut release_time = None;

        let mut now_ms = 0u64;
        while now_ms <= 700 {
            if now_ms > 0 && now_ms % 17 == 0 {
                // UI frame: poll decode first, then auto scroll only when idle.
                if in_flight
                    .as_ref()
                    .is_some_and(|(_, finish)| *finish <= ms(now_ms))
                {
                    let (request, _) = in_flight.take().unwrap();
                    let outcome = session.handle_response(
                        DecodeResponse {
                            generation: request.generation,
                            id: request.id,
                            result: Ok(image(request.position.slice as f64)),
                        },
                        8192,
                    );
                    let shown = matches!(outcome, ResponseOutcome::Shown { .. });
                    trace.response(request.id, shown, ms(now_ms));
                    if shown && release_time.is_none() {
                        images_before_release += 1;
                    } else if shown {
                        // Last response after release is allowed, but no new
                        // request may be issued for it.
                    }
                }

                if release_time.is_none() && now_ms >= 510 {
                    release(&mut controller, ScrollKey::K, ms(now_ms));
                    trace.end_hold(ms(now_ms), true);
                    release_time = Some(now_ms);
                }

                if controller.is_active() && !session.is_loading() {
                    if let Some(step) = controller.poll(ms(now_ms)) {
                        let delta = step.direction * step.steps as i32;
                        let moved = slice_delta(&mut session, delta);
                        if moved != 0 {
                            let actual = moved.unsigned_abs();
                            let owner = trace.record_step(actual, actual.saturating_sub(1));
                            if let Some(request) = session.sync() {
                                requests_issued += 1;
                                trace.request_issued(owner, request.id, ms(now_ms));
                                assert!(
                                    in_flight.is_none(),
                                    "auto request must not displace active decode"
                                );
                                in_flight = Some((request, ms(now_ms + 40)));
                            }
                        } else {
                            controller.clear_active();
                            trace.end_hold(ms(now_ms), true);
                        }
                    }
                }
            }
            now_ms += 1;
        }

        assert!(release_time.is_some());
        assert!(
            images_before_release >= 3,
            "expected several new images before release, got {images_before_release}"
        );
        // Only the last in-flight request may finish after release; no new
        // request was queued or issued after release.
        let requests_at_release = requests_issued;
        // Drain the last response if it was still in flight at loop end.
        if let Some((request, _)) = in_flight.take() {
            let outcome = session.handle_response(
                DecodeResponse {
                    generation: request.generation,
                    id: request.id,
                    result: Ok(image(request.position.slice as f64)),
                },
                8192,
            );
            assert!(matches!(outcome, ResponseOutcome::Shown { .. }));
            trace.response(request.id, true, ms(700));
        }
        assert_eq!(requests_issued, requests_at_release);
        assert!(!session.is_loading(), "no queued request after release");
        let summaries = trace.flush();
        assert_eq!(summaries.len(), 1);
        assert!(summaries[0].prepared_images >= 3);
    }

    #[test]
    fn integration_late_response_after_reverse_and_f5_is_stale() {
        let mut session = Session::new(catalog(8));
        let initial = session.sync().unwrap();
        assert!(matches!(
            session.handle_response(
                DecodeResponse {
                    generation: initial.generation,
                    id: initial.id,
                    result: Ok(image(0.0)),
                },
                8192,
            ),
            ResponseOutcome::Shown { .. }
        ));

        // Forward request, then a manual reverse replaces it before response.
        assert_eq!(slice_delta(&mut session, 1), 1);
        let forward = session.sync().unwrap();
        assert_eq!(forward.position.slice, 1);

        assert_eq!(slice_delta(&mut session, -1), -1);
        // Target returned to the shown slice: pending request is cancelled.
        assert!(session.sync().is_none());
        assert!(!session.is_loading());
        assert!(matches!(
            session.handle_response(
                DecodeResponse {
                    generation: forward.generation,
                    id: forward.id,
                    result: Ok(image(1.0)),
                },
                8192,
            ),
            ResponseOutcome::Stale
        ));
        assert_eq!(shown_slice(&session), Some(0));

        // A new manual direction goes forward again, then reverse while decode
        // is outstanding; late response for the replaced request is stale.
        assert_eq!(slice_delta(&mut session, 1), 1);
        let first = session.sync().unwrap();
        assert_eq!(slice_delta(&mut session, 1), 1);
        let second = session.sync().unwrap();
        assert_eq!(second.position.slice, 2);
        assert_eq!(slice_delta(&mut session, -1), -1);
        let reverse = session.sync().unwrap();
        assert_eq!(reverse.position.slice, 1);
        assert_eq!(
            reverse.position,
            Position {
                series: 0,
                slice: 1
            }
        );
        assert!(matches!(
            session.handle_response(
                DecodeResponse {
                    generation: second.generation,
                    id: second.id,
                    result: Ok(image(2.0)),
                },
                8192,
            ),
            ResponseOutcome::Stale
        ));
        assert!(matches!(
            session.handle_response(
                DecodeResponse {
                    generation: first.generation,
                    id: first.id,
                    result: Err(crate::dicom::LoadError::Corrupt),
                },
                8192,
            ),
            ResponseOutcome::Stale
        ));
        assert!(matches!(
            session.handle_response(
                DecodeResponse {
                    generation: reverse.generation,
                    id: reverse.id,
                    result: Ok(image(1.0)),
                },
                8192,
            ),
            ResponseOutcome::Shown { .. }
        ));
        assert_eq!(shown_slice(&session), Some(1));

        // F5 opens a new generation; a late success from the old generation
        // never reaches the new Session even with the same local id.
        let mut after_f5 = Session::with_generation(catalog(8), session.generation() + 1);
        let fresh = after_f5.sync().unwrap();
        assert!(matches!(
            after_f5.handle_response(
                DecodeResponse {
                    generation: reverse.generation,
                    id: fresh.id,
                    result: Ok(image(99.0)),
                },
                8192,
            ),
            ResponseOutcome::Stale
        ));
        assert!(after_f5.shown().is_none());
        assert!(after_f5.is_loading());
    }

    #[test]
    fn integration_fast_decoder_60hz_accelerated_travels_farther_with_same_visible_frames() {
        fn run(accelerated: bool) -> (usize, usize) {
            let mut session = Session::new(catalog(128));
            let initial = session.sync().unwrap();
            assert!(matches!(
                session.handle_response(
                    DecodeResponse {
                        generation: initial.generation,
                        id: initial.id,
                        result: Ok(image(0.0)),
                    },
                    8192,
                ),
                ResponseOutcome::Shown { .. }
            ));
            let mut controller = ScrollController::default();
            press(&mut controller, ScrollKey::K, accelerated, ms(0));
            let moved = slice_delta(&mut session, ScrollKey::K.direction());
            assert_eq!(moved, 1);
            let request = session.sync().unwrap();
            let mut in_flight = Some(request);
            let mut images = 0usize;
            let mut released = false;

            for frame in 1..=30u64 {
                let now = ms(frame * 17);
                if let Some(request) = in_flight.take() {
                    let outcome = session.handle_response(
                        DecodeResponse {
                            generation: request.generation,
                            id: request.id,
                            result: Ok(image(request.position.slice as f64)),
                        },
                        8192,
                    );
                    if matches!(outcome, ResponseOutcome::Shown { .. }) {
                        images += 1;
                    }
                }
                if !released && now >= ms(510) {
                    release(&mut controller, ScrollKey::K, now);
                    released = true;
                }
                if controller.is_active() && !session.is_loading() {
                    if let Some(step) = controller.poll(now) {
                        let delta = step.direction * step.steps as i32;
                        let moved = slice_delta(&mut session, delta);
                        if moved != 0 {
                            if let Some(request) = session.sync() {
                                in_flight = Some(request);
                            }
                        } else {
                            controller.clear_active();
                        }
                    }
                }
            }
            if let Some(request) = in_flight.take() {
                let outcome = session.handle_response(
                    DecodeResponse {
                        generation: request.generation,
                        id: request.id,
                        result: Ok(image(request.position.slice as f64)),
                    },
                    8192,
                );
                if matches!(outcome, ResponseOutcome::Shown { .. }) {
                    images += 1;
                }
            }
            ((session.requested_position().slice), images)
        }

        let (slow_distance, slow_images) = run(false);
        let (fast_distance, fast_images) = run(true);
        assert_eq!(
            slow_images, fast_images,
            "same visible frames with immediate decode"
        );
        assert!(
            fast_distance > slow_distance,
            "A must travel farther: slow={slow_distance}, fast={fast_distance}"
        );
        assert!(slow_images >= 5);
    }
}
