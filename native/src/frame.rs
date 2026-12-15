//! Synthetic 512x512 frame and CT window presets, independent of any GUI.

use crate::LinearWindow;

/// Side length of the synthetic square frame, in pixels.
pub const FRAME_SIDE: usize = 512;
/// Number of pixels in the synthetic frame.
pub const FRAME_PIXELS: usize = FRAME_SIDE * FRAME_SIDE;

/// Window presets bound to the physical number keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowPreset {
    /// Key `1`: width 400, center 40.
    SoftTissue,
    /// Key `2`: width 2000, center 300.
    Wide,
}

impl Default for WindowPreset {
    fn default() -> Self {
        Self::SoftTissue
    }
}

impl WindowPreset {
    /// Map a physical digit key to its preset.
    pub const fn for_key_number(number: u8) -> Option<Self> {
        match number {
            1 => Some(Self::SoftTissue),
            2 => Some(Self::Wide),
            _ => None,
        }
    }

    pub const fn width_center(self) -> (f64, f64) {
        match self {
            Self::SoftTissue => (400.0, 40.0),
            Self::Wide => (2000.0, 300.0),
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::SoftTissue => "400/40",
            Self::Wide => "2000/300",
        }
    }

    pub fn window(self) -> LinearWindow {
        let (width, center) = self.width_center();
        LinearWindow::new(width, center).expect("synthetic window presets are valid")
    }
}

/// Modality value (HU) of column `x`: `4*x - 1024`, evaluated as signed.
fn column_hu(x: usize) -> f64 {
    debug_assert!(x < FRAME_SIDE);
    f64::from(4 * x as i32 - 1024)
}

/// Render the synthetic frame through the given window. No second normalization.
pub fn render_frame(window: LinearWindow) -> Vec<u8> {
    let mut row = Vec::with_capacity(FRAME_SIDE);
    for x in 0..FRAME_SIDE {
        row.push(window.gray(column_hu(x)));
    }

    let mut pixels = Vec::with_capacity(FRAME_PIXELS);
    for _ in 0..FRAME_SIDE {
        pixels.extend_from_slice(&row);
    }
    debug_assert_eq!(pixels.len(), FRAME_PIXELS);
    pixels
}

/// Current preset and its cached grayscale pixels.
#[derive(Clone, Debug)]
pub struct FrameState {
    preset: WindowPreset,
    pixels: Vec<u8>,
}

impl Default for FrameState {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameState {
    pub fn new() -> Self {
        let preset = WindowPreset::default();
        let pixels = render_frame(preset.window());
        Self { preset, pixels }
    }

    pub fn preset(&self) -> WindowPreset {
        self.preset
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// Switch presets. Returns `true` only when the window actually changed.
    #[must_use]
    pub fn set_preset(&mut self, preset: WindowPreset) -> bool {
        if self.preset == preset {
            return false;
        }
        self.preset = preset;
        self.pixels = render_frame(preset.window());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(pixels: &[u8], x: usize, y: usize) -> u8 {
        pixels[y * FRAME_SIDE + x]
    }

    #[test]
    fn frame_is_512_square_with_identical_rows() {
        let frame = FrameState::new();
        let pixels = frame.pixels();
        assert_eq!(FRAME_SIDE, 512);
        assert_eq!(pixels.len(), 262_144);

        let first_row = &pixels[..FRAME_SIDE];
        for row in pixels.chunks_exact(FRAME_SIDE).skip(1) {
            assert_eq!(row, first_row);
        }
    }

    #[test]
    fn default_window_columns_match_expected_gray() {
        let frame = FrameState::new();
        assert_eq!(frame.preset(), WindowPreset::SoftTissue);
        let pixels = frame.pixels();
        assert_eq!(pixel(pixels, 0, 0), 0);
        assert_eq!(pixel(pixels, 266, 0), 128);
        assert_eq!(pixel(pixels, 511, 0), 255);
    }

    #[test]
    fn key_two_changes_column_266_and_key_one_restores_it() {
        let mut frame = FrameState::new();
        let initial = pixel(frame.pixels(), 266, 0);
        assert_eq!(initial, 128);

        let key_two = WindowPreset::for_key_number(2).expect("preset for key 2");
        assert!(frame.set_preset(key_two));
        let changed = pixel(frame.pixels(), 266, 0);
        assert_ne!(changed, initial);
        assert_eq!(changed, key_two.window().gray(column_hu(266)));
        assert!(!frame.set_preset(key_two));

        let key_one = WindowPreset::for_key_number(1).expect("preset for key 1");
        assert!(frame.set_preset(key_one));
        assert_eq!(pixel(frame.pixels(), 266, 0), initial);
    }
}
