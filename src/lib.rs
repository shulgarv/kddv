//! Display transforms and DICOM decoding independent of the window toolkit.

pub mod camera;
pub mod cancel;
pub mod decode;
pub mod dicom;
pub mod frame;
pub mod gesture;
pub mod help;
pub mod hu_store;
pub mod jpeg_lossless;
pub mod jpeg_ls;
pub mod label;
pub mod loader;
pub mod measure;
pub mod memory;
pub mod mpr;
pub mod mpr_budget;
pub mod mpr_load;
pub mod mpr_orientation;
pub mod mpr_pair;
pub mod mpr_slab;
pub mod mpr_view;
pub mod open;
pub mod picker;
pub mod pool;
pub mod scroll;
pub mod series;
pub mod series_list;
pub mod session;
pub mod settings;
pub mod slice_geometry;
pub mod source;
pub mod sync;
pub mod sync_route;
pub mod sync_setup;
pub mod sync_view;
pub mod thumbnail;
#[cfg(test)]
mod timing;
pub mod view_grid;
pub mod view_route;
pub mod workspace;
pub mod zip;

/// DICOM PS3.3 C.11.2.1.2 LINEAR window for MONOCHROME2, 8-bit output.
/// Input is a finite modality value (for CT, HU after rescale), not a stored pixel.
#[derive(Clone, Copy, Debug)]
pub struct LinearWindow {
    midpoint: f64,
    span: f64,
}

impl LinearWindow {
    /// Reject invalid metadata instead of silently selecting a different window.
    pub fn new(width: f64, center: f64) -> Option<Self> {
        if !width.is_finite() || width < 1.0 || !center.is_finite() {
            return None;
        }
        Some(Self {
            midpoint: center - 0.5,
            span: width - 1.0,
        })
    }

    pub fn gray(self, value: f64) -> u8 {
        if self.span == 0.0 {
            return if value <= self.midpoint { 0 } else { 255 };
        }
        let normalized = (value - self.midpoint) / self.span + 0.5;
        (normalized.clamp(0.0, 1.0) * 255.0).round() as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_unsigned_byte_range_is_identity() {
        let window = LinearWindow::new(256.0, 128.0).unwrap();
        for pixel in 0..=255u8 {
            assert_eq!(window.gray(f64::from(pixel)), pixel);
        }
    }

    #[test]
    fn ct_window_clips_and_rounds() {
        let window = LinearWindow::new(400.0, 40.0).unwrap();
        assert_eq!(
            [-1024.0, -160.0, 39.0, 39.5, 40.0, 239.0, 3071.0].map(|x| window.gray(x)),
            [0, 0, 127, 128, 128, 255, 255]
        );
    }

    #[test]
    fn width_one_is_a_threshold() {
        let window = LinearWindow::new(1.0, -2.0).unwrap();
        assert_eq!(window.gray(-2.5), 0);
        assert_eq!(window.gray(-2.49), 255);
    }

    #[test]
    fn rejects_invalid_windows() {
        for width in [-1.0, 0.0, 0.99, f64::INFINITY, f64::NAN] {
            assert!(LinearWindow::new(width, 0.0).is_none());
        }
        assert!(LinearWindow::new(1.0, f64::NEG_INFINITY).is_none());
        assert!(LinearWindow::new(1.0, f64::NAN).is_none());
    }
}
