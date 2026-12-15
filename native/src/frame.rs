//! Synthetic and decoded image frames, CT window presets and geometry,
//! independent of any GUI.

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

/// Decoded image in row-major order: one value per pixel, already in HU.
/// Pixel spacing is `[row_spacing, column_spacing]` as in DICOM PixelSpacing.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    columns: usize,
    rows: usize,
    pixel_spacing: [f64; 2],
    hu: Vec<f64>,
}

impl Image {
    /// Build an image from validated dimensions, geometry and HU values.
    /// Returns `None` for zero sizes, invalid spacing or a length mismatch.
    pub fn new(columns: usize, rows: usize, pixel_spacing: [f64; 2], hu: Vec<f64>) -> Option<Self> {
        if columns == 0 || rows == 0 {
            return None;
        }
        if !pixel_spacing[0].is_finite()
            || pixel_spacing[0] <= 0.0
            || !pixel_spacing[1].is_finite()
            || pixel_spacing[1] <= 0.0
        {
            return None;
        }
        let pixels = columns.checked_mul(rows)?;
        if hu.len() != pixels {
            return None;
        }
        Some(Self {
            columns,
            rows,
            pixel_spacing,
            hu,
        })
    }

    pub fn columns(&self) -> usize {
        self.columns
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    /// `[row_spacing, column_spacing]` from DICOM PixelSpacing.
    pub fn pixel_spacing(&self) -> [f64; 2] {
        self.pixel_spacing
    }

    pub fn hu(&self) -> &[f64] {
        &self.hu
    }

    /// Physical width on screen: `Columns * PixelSpacing[1]`.
    pub fn display_width(&self) -> f64 {
        self.columns as f64 * self.pixel_spacing[1]
    }

    /// Physical height on screen: `Rows * PixelSpacing[0]`.
    pub fn display_height(&self) -> f64 {
        self.rows as f64 * self.pixel_spacing[0]
    }

    /// Width divided by height in physical units, for aspect-preserving layout.
    pub fn display_aspect_ratio(&self) -> f64 {
        self.display_width() / self.display_height()
    }

    /// Convert cached HU values to 8-bit gray through the given window.
    /// This is the single rendering path for synthetic and decoded images.
    pub fn render(&self, window: LinearWindow) -> Vec<u8> {
        let mut pixels = Vec::with_capacity(self.hu.len());
        pixels.extend(self.hu.iter().map(|&value| window.gray(value)));
        pixels
    }
}

/// Synthetic 512x512 frame: value in column `x` equals `4*x - 1024` HU.
pub fn synthetic_image() -> Image {
    let mut hu = Vec::with_capacity(FRAME_PIXELS);
    for _ in 0..FRAME_SIDE {
        for x in 0..FRAME_SIDE {
            hu.push(column_hu(x));
        }
    }
    Image::new(FRAME_SIDE, FRAME_SIDE, [1.0, 1.0], hu).expect("synthetic image is valid")
}

/// Render the synthetic frame through the given window. No second normalization.
pub fn render_frame(window: LinearWindow) -> Vec<u8> {
    synthetic_image().render(window)
}

/// Current preset and its cached grayscale pixels for one image.
#[derive(Clone, Debug)]
pub struct FrameState {
    preset: WindowPreset,
    image: Image,
    pixels: Vec<u8>,
}

impl Default for FrameState {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameState {
    /// Synthetic frame with the default preset.
    pub fn new() -> Self {
        Self::from_image(synthetic_image())
    }

    /// Decoded image with the default preset.
    pub fn from_image(image: Image) -> Self {
        Self::from_image_with_preset(image, WindowPreset::default())
    }

    /// Decoded image rendered through the currently selected preset. Used when
    /// a new slice arrives while the user already changed W/C.
    pub fn from_image_with_preset(image: Image, preset: WindowPreset) -> Self {
        let pixels = image.render(preset.window());
        Self {
            preset,
            image,
            pixels,
        }
    }

    pub fn preset(&self) -> WindowPreset {
        self.preset
    }

    pub fn image(&self) -> &Image {
        &self.image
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
        self.pixels = self.image.render(preset.window());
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
        assert_eq!(frame.image().columns(), 512);
        assert_eq!(frame.image().rows(), 512);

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

    #[test]
    fn geometry_uses_pixel_spacing_without_transpose() {
        let image = Image::new(4, 2, [2.0, 0.5], vec![0.0; 8]).expect("valid image");
        assert_eq!(image.columns(), 4);
        assert_eq!(image.rows(), 2);
        assert_eq!(image.pixel_spacing(), [2.0, 0.5]);
        assert_eq!(image.display_width(), 2.0);
        assert_eq!(image.display_height(), 4.0);
        assert_eq!(image.display_aspect_ratio(), 0.5);
    }

    #[test]
    fn render_keeps_row_major_order() {
        let image = Image::new(
            3,
            2,
            [1.0, 1.0],
            vec![0.0, 100.0, 200.0, 50.0, 150.0, 250.0],
        )
        .expect("valid image");
        let window = LinearWindow::new(256.0, 128.0).expect("valid window");
        assert_eq!(image.render(window), vec![0, 100, 200, 50, 150, 250]);
    }

    #[test]
    fn image_rejects_invalid_geometry_and_length() {
        assert!(Image::new(0, 1, [1.0, 1.0], vec![0.0]).is_none());
        assert!(Image::new(1, 0, [1.0, 1.0], vec![0.0]).is_none());
        assert!(Image::new(1, 1, [0.0, 1.0], vec![0.0]).is_none());
        assert!(Image::new(1, 1, [1.0, -1.0], vec![0.0]).is_none());
        assert!(Image::new(1, 1, [f64::NAN, 1.0], vec![0.0]).is_none());
        assert!(Image::new(1, 1, [1.0, f64::INFINITY], vec![0.0]).is_none());
        assert!(Image::new(2, 2, [1.0, 1.0], vec![0.0; 3]).is_none());
    }

    #[test]
    fn arriving_image_keeps_preset_selected_during_decode() {
        let image = Image::new(3, 1, [1.0, 1.0], vec![-1000.0, 40.0, 500.0]).expect("valid image");
        let frame = FrameState::from_image_with_preset(image, WindowPreset::Wide);
        assert_eq!(frame.preset(), WindowPreset::Wide);
        assert_eq!(frame.pixels(), &[0, 94, 153]);

        let mut old =
            FrameState::from_image(Image::new(1, 1, [1.0, 1.0], vec![40.0]).expect("valid image"));
        assert!(old.set_preset(WindowPreset::Wide));
        assert_eq!(old.preset(), WindowPreset::Wide);
    }

    #[test]
    fn decoded_image_presets_and_return() {
        // Same values as the synthetic fixture: -1000, 40, 500 HU.
        let image = Image::new(3, 1, [1.0, 1.0], vec![-1000.0, 40.0, 500.0]).expect("valid image");
        let mut frame = FrameState::from_image(image);
        assert_eq!(frame.pixels(), &[0, 128, 255]);

        assert!(frame.set_preset(WindowPreset::Wide));
        assert_eq!(frame.pixels(), &[0, 94, 153]);
        assert!(!frame.set_preset(WindowPreset::Wide));

        assert!(frame.set_preset(WindowPreset::SoftTissue));
        assert_eq!(frame.pixels(), &[0, 128, 255]);
    }
}
