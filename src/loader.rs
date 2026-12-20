//! Loading mark geometry and animation independent of the window toolkit.
//!
//! Coordinates follow the 200x100 SVG reference drawn by `localLoadingMark()`
//! in the Electron KDDV (`app-config.js`). The UI scales these logical
//! coordinates to the requested size and paints them with `egui::Painter`.

/// Key count of the reference keyboard: 3 * 11 + (4 + space + 4).
pub const KEY_COUNT: usize = 42;
pub const VIEWBOX_WIDTH: f32 = 200.0;
pub const VIEWBOX_HEIGHT: f32 = 100.0;
/// The CSS mark is 10rem x 5rem at the default 16px root font size.
pub const LOGICAL_WIDTH: f32 = 160.0;
pub const LOGICAL_HEIGHT: f32 = 80.0;

pub const FRAME_STROKE_WIDTH: f32 = 5.0;
pub const FRAME_STROKE_OPACITY: f32 = 0.4;
pub const KEY_BASE_OPACITY: f32 = 0.16;
pub const KEY_RADIUS: f32 = 2.0;

/// Wave timing from `.kddv-loader-key` in `kddv-theme.css`.
pub const WAVE_PERIOD_SECONDS: f64 = 1.7;
pub const WAVE_DELAY_SECONDS: f64 = 0.026;
/// `transition: fill-opacity 0.2s ease`.
pub const PROGRESS_FADE_SECONDS: f64 = 0.2;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub radius: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KeyRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

pub const FRAME: FrameRect = FrameRect {
    x: 14.0,
    y: 24.0,
    width: 172.0,
    height: 54.0,
    radius: 14.0,
};

const KEY_HEIGHT: f32 = 6.0;
const KEY_WIDTH: f32 = 8.0;

const fn build_keys() -> [KeyRect; KEY_COUNT] {
    let mut keys = [KeyRect {
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
    }; KEY_COUNT];
    let mut index = 0usize;
    let mut row = 0usize;
    while row < 3 {
        let y = 33.0 + row as f32 * 10.0;
        let mut column = 0usize;
        while column < 11 {
            keys[index] = KeyRect {
                x: 36.0 + column as f32 * 12.0,
                y,
                width: KEY_WIDTH,
                height: KEY_HEIGHT,
            };
            index += 1;
            column += 1;
        }
        row += 1;
    }

    let left = [36.0f32, 48.0, 60.0, 72.0];
    let mut left_index = 0usize;
    while left_index < left.len() {
        keys[index] = KeyRect {
            x: left[left_index],
            y: 63.0,
            width: KEY_WIDTH,
            height: KEY_HEIGHT,
        };
        index += 1;
        left_index += 1;
    }
    keys[index] = KeyRect {
        x: 84.0,
        y: 63.0,
        width: 32.0,
        height: KEY_HEIGHT,
    };
    index += 1;
    let right = [120.0f32, 132.0, 144.0, 156.0];
    let mut right_index = 0usize;
    while right_index < right.len() {
        keys[index] = KeyRect {
            x: right[right_index],
            y: 63.0,
            width: KEY_WIDTH,
            height: KEY_HEIGHT,
        };
        index += 1;
        right_index += 1;
    }
    keys
}

/// Keys in reading order: three rows of 11, then 4 + space + 4.
pub const KEYS: [KeyRect; KEY_COUNT] = build_keys();

/// How many keys are filled for a known total. `None` means the file count is
/// not known yet (or is zero), so the wave is shown instead.
pub fn lit_count(total: Option<usize>, done: usize) -> Option<usize> {
    let total = total?;
    if total == 0 {
        return None;
    }
    let done = done.min(total) as u128;
    let total = total as u128;
    let numerator = KEY_COUNT as u128 * done;
    // Math.round(KEY_COUNT * done / total) for non-negative values.
    let count = (2 * numerator + total) / (2 * total);
    Some((count as usize).min(KEY_COUNT))
}

/// CSS cubic-bezier(x1, y1, x2, 1): elapsed time is the x coordinate,
/// not the curve parameter. Bisect x to sub-alpha precision.
fn css_ease(time: f32, x1: f32, y1: f32, x2: f32) -> f32 {
    if time <= 0.0 || time >= 1.0 {
        return time.clamp(0.0, 1.0);
    }
    let bezier = |t: f32, a: f32, b: f32| {
        let u = 1.0 - t;
        3.0 * t * u * (u * a + t * b) + t * t * t
    };
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..12 {
        let t = (lo + hi) * 0.5;
        if bezier(t, x1, x2) < time {
            lo = t;
        } else {
            hi = t;
        }
    }
    bezier((lo + hi) * 0.5, y1, 1.0)
}

fn wave_opacity(elapsed: f64, index: usize) -> f32 {
    if !elapsed.is_finite() {
        return KEY_BASE_OPACITY;
    }
    let start = index as f64 * WAVE_DELAY_SECONDS;
    if elapsed < start {
        return KEY_BASE_OPACITY;
    }
    let phase = ((elapsed - start) / WAVE_PERIOD_SECONDS).fract();
    // ease-in-out is symmetric and applies to each half of the wave.
    let half = 2.0 * phase.min(1.0 - phase);
    let wave = css_ease(half as f32, 0.42, 0.0, 0.58);
    KEY_BASE_OPACITY + (1.0 - KEY_BASE_OPACITY) * wave
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Wave,
    Progress,
}

#[derive(Clone, Copy, Debug)]
struct KeyFade {
    from: f32,
    to: f32,
    start: f64,
}

impl KeyFade {
    fn settled(value: f32) -> Self {
        Self {
            from: value,
            to: value,
            start: 0.0,
        }
    }

    fn value(&self, now: f64) -> f32 {
        if (self.to - self.from).abs() <= f32::EPSILON {
            return self.to;
        }
        let t = ((now - self.start) / PROGRESS_FADE_SECONDS) as f32;
        let eased = css_ease(t, 0.25, 0.1, 0.25);
        self.from + (self.to - self.from) * eased
    }

    fn is_animating(&self, now: f64) -> bool {
        (self.to - self.from).abs() > 0.001 && now < self.start + PROGRESS_FADE_SECONDS
    }
}

/// Per-key opacity for the loading mark. The wave phase is continuous while
/// the total is unknown; once the index reports a total, keys fill with a
/// short fade when the rounded fill target changes.
#[derive(Clone, Debug)]
pub struct LoadingVisual {
    mode: Mode,
    wave_origin: f64,
    progress_lit: Option<usize>,
    fades: [KeyFade; KEY_COUNT],
}

impl LoadingVisual {
    pub fn new(now: f64) -> Self {
        Self {
            mode: Mode::Wave,
            wave_origin: now,
            progress_lit: None,
            fades: [KeyFade::settled(KEY_BASE_OPACITY); KEY_COUNT],
        }
    }

    pub fn update(&mut self, total: Option<usize>, done: usize, now: f64) {
        let Some(lit) = lit_count(total, done) else {
            if self.mode != Mode::Wave {
                self.mode = Mode::Wave;
                self.wave_origin = now;
            }
            self.progress_lit = None;
            return;
        };

        // The last header starts sorting. Show the complete keyboard even
        // if the previous fade is unfinished or this is the first UI pass.
        if total == Some(done) {
            self.mode = Mode::Progress;
            self.progress_lit = Some(KEY_COUNT);
            self.fades.fill(KeyFade::settled(1.0));
            return;
        }

        match self.mode {
            Mode::Wave => {
                let elapsed = now - self.wave_origin;
                for (index, fade) in self.fades.iter_mut().enumerate() {
                    let from = wave_opacity(elapsed, index);
                    let to = if index < lit { 1.0 } else { KEY_BASE_OPACITY };
                    *fade = KeyFade {
                        from,
                        to,
                        start: now,
                    };
                }
                self.mode = Mode::Progress;
                self.progress_lit = Some(lit);
            }
            Mode::Progress => {
                if self.progress_lit != Some(lit) {
                    for (index, fade) in self.fades.iter_mut().enumerate() {
                        let to = if index < lit { 1.0 } else { KEY_BASE_OPACITY };
                        if (fade.to - to).abs() > f32::EPSILON {
                            let current = fade.value(now);
                            *fade = KeyFade {
                                from: current,
                                to,
                                start: now,
                            };
                        }
                    }
                    self.progress_lit = Some(lit);
                }
            }
        }
    }

    pub fn opacity(&self, index: usize, now: f64) -> f32 {
        match self.mode {
            Mode::Wave => wave_opacity(now - self.wave_origin, index),
            Mode::Progress => self
                .fades
                .get(index)
                .map_or(KEY_BASE_OPACITY, |fade| fade.value(now)),
        }
    }

    /// True while the wave runs or a progress fade still needs frames.
    pub fn is_animating(&self, now: f64) -> bool {
        match self.mode {
            Mode::Wave => true,
            Mode::Progress => self.fades.iter().any(|fade| fade.is_animating(now)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_has_42_keys_in_reference_order() {
        assert_eq!(KEYS.len(), KEY_COUNT);
        assert_eq!(KEY_COUNT, 42);
        assert_eq!(
            FRAME,
            FrameRect {
                x: 14.0,
                y: 24.0,
                width: 172.0,
                height: 54.0,
                radius: 14.0,
            }
        );
        for y in [33.0, 43.0, 53.0] {
            let row: Vec<&KeyRect> = KEYS.iter().filter(|key| key.y == y).collect();
            assert_eq!(row.len(), 11);
            for (column, key) in row.iter().enumerate() {
                assert_eq!(key.x, 36.0 + column as f32 * 12.0);
                assert_eq!(key.width, 8.0);
                assert_eq!(key.height, 6.0);
            }
        }
        let bottom: Vec<&KeyRect> = KEYS.iter().filter(|key| key.y == 63.0).collect();
        assert_eq!(bottom.len(), 9);
        assert_eq!(
            bottom.iter().map(|key| key.x).collect::<Vec<_>>(),
            vec![36.0, 48.0, 60.0, 72.0, 84.0, 120.0, 132.0, 144.0, 156.0]
        );
        assert_eq!(bottom[4].width, 32.0);
        assert!(bottom
            .iter()
            .enumerate()
            .all(|(index, key)| index == 4 || key.width == 8.0));
        assert!(KEYS.iter().all(|key| {
            key.x >= FRAME.x
                && key.x + key.width <= FRAME.x + FRAME.width
                && key.y >= FRAME.y
                && key.y + key.height <= FRAME.y + FRAME.height
        }));
    }

    #[test]
    fn progress_0_50_100_lights_0_21_42_keys_and_skips_unknown_or_empty() {
        assert_eq!(lit_count(None, 0), None);
        assert_eq!(lit_count(Some(0), 0), None);
        assert_eq!(lit_count(Some(100), 0), Some(0));
        assert_eq!(lit_count(Some(100), 50), Some(21));
        assert_eq!(lit_count(Some(100), 100), Some(42));
        assert_eq!(lit_count(Some(3), 1), Some(14));
        assert_eq!(lit_count(Some(10), 99), Some(42));
    }

    #[test]
    fn wave_delays_keys_left_to_right_and_loops() {
        let visual = LoadingVisual::new(0.0);
        assert!(visual.is_animating(0.0));
        assert!((visual.opacity(0, 0.0) - KEY_BASE_OPACITY).abs() < 1e-6);
        assert!((visual.opacity(20, 0.01) - KEY_BASE_OPACITY).abs() < 1e-6);

        // CSS ease-in-out reaches 12.916% a quarter of the way to peak.
        let quarter = 5.0 * WAVE_DELAY_SECONDS + WAVE_PERIOD_SECONDS * 0.125;
        let expected = KEY_BASE_OPACITY + 0.12916 * (1.0 - KEY_BASE_OPACITY);
        assert!((visual.opacity(5, quarter) - expected).abs() < 0.001);
        let peak = 5.0 * WAVE_DELAY_SECONDS + WAVE_PERIOD_SECONDS * 0.5;
        assert!((visual.opacity(5, peak) - 1.0).abs() < 1e-5);
        let next_cycle = peak + WAVE_PERIOD_SECONDS;
        assert!((visual.opacity(5, next_cycle) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn progress_fades_to_target_in_about_200ms() {
        let mut visual = LoadingVisual::new(0.0);
        visual.update(Some(100), 0, 0.0);
        assert!(!visual.is_animating(0.0));
        assert!((visual.opacity(0, 0.0) - KEY_BASE_OPACITY).abs() < 1e-6);

        visual.update(Some(100), 50, 1.0);
        assert!(visual.is_animating(1.05));
        let mid = visual.opacity(0, 1.1);
        // CSS ease reaches 80.24% of the transition halfway through.
        assert!((mid - (KEY_BASE_OPACITY + 0.8024 * (1.0 - KEY_BASE_OPACITY))).abs() < 0.001);
        assert!((visual.opacity(20, 1.1) - mid).abs() < 1e-6);
        assert!((visual.opacity(21, 1.1) - KEY_BASE_OPACITY).abs() < 1e-6);
        assert!(!visual.is_animating(1.2 + 1e-6));
        assert!((visual.opacity(0, 1.2 + 1e-6) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn final_header_settles_all_keys_without_waiting_for_a_fade() {
        for previous in [None, Some(50), Some(99)] {
            let mut visual = LoadingVisual::new(0.0);
            if let Some(done) = previous {
                visual.update(Some(100), done, 1.0);
                assert!(visual.is_animating(1.01));
            }
            visual.update(Some(100), 100, 1.01);
            assert!(!visual.is_animating(1.01));
            assert!((0..KEY_COUNT).all(|i| visual.opacity(i, 1.01) == 1.0));
        }
    }

    #[test]
    fn zero_total_stays_in_wave_without_dividing() {
        let mut visual = LoadingVisual::new(0.0);
        visual.update(Some(0), 0, 0.0);
        assert!(visual.is_animating(0.0));
        assert!((visual.opacity(0, 0.0) - KEY_BASE_OPACITY).abs() < 1e-6);
    }
}
