//! Pure measurement geometry and per-frame storage, independent of egui.
//!
//! Coordinates are image pixel-centre coordinates: pixel `(x, y)` has its
//! centre at `[x, y]`, while the camera works in physical millimetres where
//! the same centre is `[(x + 0.5) * column_spacing, (y + 0.5) * row_spacing]`.
//! `PixelSpacing` is `[row_spacing, column_spacing]` as in DICOM.

use std::collections::HashMap;

/// Continuous position in image pixel-centre coordinates.
pub type PixelPoint = [f64; 2];

/// Identity of the frame a measurement belongs to. Bound to the open study
/// generation, series and frame position, never to a file name or `Im`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FrameKey {
    Synthetic,
    File(u64),
    Series {
        generation: u64,
        series: usize,
        slice: usize,
    },
}

/// One length measurement between two pixel-centre points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineMeasurement {
    pub a: PixelPoint,
    pub b: PixelPoint,
}

impl LineMeasurement {
    pub fn new(a: PixelPoint, b: PixelPoint) -> Option<Self> {
        if a.iter().chain(b.iter()).all(|value| value.is_finite()) {
            Some(Self { a, b })
        } else {
            None
        }
    }

    /// `hypot(dx * column_spacing, dy * row_spacing)` in millimetres.
    pub fn length_mm(&self, spacing: [f64; 2]) -> f64 {
        let dx = (self.b[0] - self.a[0]) * spacing[1];
        let dy = (self.b[1] - self.a[1]) * spacing[0];
        dx.hypot(dy)
    }

    pub fn midpoint(&self) -> PixelPoint {
        [(self.a[0] + self.b[0]) * 0.5, (self.a[1] + self.b[1]) * 0.5]
    }

    pub fn is_non_degenerate(&self) -> bool {
        self.a != self.b
    }
}

/// Measurement fixed on a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Measurement {
    Line(LineMeasurement),
}

impl Measurement {
    pub fn is_non_degenerate(&self) -> bool {
        match self {
            Self::Line(line) => line.is_non_degenerate(),
        }
    }
}

/// Active temporary line: one draft with a selected endpoint.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineDraft {
    pub line: LineMeasurement,
    /// 0 = first endpoint, 1 = second endpoint.
    pub active_end: usize,
}

impl LineDraft {
    /// Small horizontal segment centred on `center` and clamped to the image.
    pub fn centered(
        center: PixelPoint,
        spacing: [f64; 2],
        columns: usize,
        rows: usize,
    ) -> Option<Self> {
        if columns == 0 || rows == 0 || !spacing[0].is_finite() || !spacing[1].is_finite() {
            return None;
        }
        let center = clamp_pixel(center, columns, rows);
        let half_mm = 5.0;
        let half_px = (half_mm / spacing[1]).max(1.0);
        let mut x1 = (center[0] - half_px).clamp(0.0, (columns - 1) as f64);
        let mut x2 = (center[0] + half_px).clamp(0.0, (columns - 1) as f64);
        if (x2 - x1).abs() < 0.5 && columns > 1 {
            if x1 <= 0.0 {
                x2 = 1.0_f64.min((columns - 1) as f64);
            } else {
                x1 = (x1 - 1.0).clamp(0.0, (columns - 1) as f64);
            }
        }
        let y = center[1].clamp(0.0, (rows - 1) as f64);
        Some(Self {
            line: LineMeasurement {
                a: [x1, y],
                b: [x2, y],
            },
            active_end: 1,
        })
    }

    pub fn active_point(&self) -> PixelPoint {
        if self.active_end == 0 {
            self.line.a
        } else {
            self.line.b
        }
    }

    pub fn switch_end(&mut self) {
        self.active_end = if self.active_end == 0 { 1 } else { 0 };
    }

    pub fn move_active(
        &mut self,
        dx_pixels: f64,
        dy_pixels: f64,
        columns: usize,
        rows: usize,
    ) -> bool {
        if !dx_pixels.is_finite() || !dy_pixels.is_finite() {
            return false;
        }
        let before = self.active_point();
        let moved = clamp_pixel(
            [before[0] + dx_pixels, before[1] + dy_pixels],
            columns,
            rows,
        );
        if moved == before {
            return false;
        }
        if self.active_end == 0 {
            self.line.a = moved;
        } else {
            self.line.b = moved;
        }
        true
    }

    pub fn set_active_point(&mut self, point: PixelPoint, columns: usize, rows: usize) -> bool {
        if !point.iter().all(|value| value.is_finite()) {
            return false;
        }
        let point = clamp_pixel(point, columns, rows);
        let target = if self.active_end == 0 {
            &mut self.line.a
        } else {
            &mut self.line.b
        };
        if *target == point {
            return false;
        }
        *target = point;
        true
    }

    pub fn commit(&self) -> Option<Measurement> {
        self.line
            .is_non_degenerate()
            .then_some(Measurement::Line(self.line))
    }
}

/// Clamp a pixel-centre point to the image pixels `0..columns-1`, `0..rows-1`.
pub fn clamp_pixel(point: PixelPoint, columns: usize, rows: usize) -> PixelPoint {
    let x = if point[0].is_finite() {
        point[0].clamp(0.0, columns.saturating_sub(1) as f64)
    } else {
        0.0
    };
    let y = if point[1].is_finite() {
        point[1].clamp(0.0, rows.saturating_sub(1) as f64)
    } else {
        0.0
    };
    [x, y]
}

/// Pixel-centre coordinates to physical millimetres used by the camera.
pub fn pixel_to_physical(point: PixelPoint, spacing: [f64; 2]) -> [f64; 2] {
    [(point[0] + 0.5) * spacing[1], (point[1] + 0.5) * spacing[0]]
}

/// Physical millimetres used by the camera to pixel-centre coordinates.
pub fn physical_to_pixel(point: [f64; 2], spacing: [f64; 2]) -> PixelPoint {
    [point[0] / spacing[1] - 0.5, point[1] / spacing[0] - 0.5]
}

/// Measurements kept in memory for the open study, grouped by frame identity.
#[derive(Clone, Debug, Default)]
pub struct MeasurementStore {
    frames: HashMap<FrameKey, Vec<Measurement>>,
}

impl MeasurementStore {
    pub fn get(&self, key: FrameKey) -> &[Measurement] {
        self.frames.get(&key).map_or(&[], Vec::as_slice)
    }

    pub fn push(&mut self, key: FrameKey, measurement: Measurement) -> bool {
        if !measurement.is_non_degenerate() {
            return false;
        }
        self.frames.entry(key).or_default().push(measurement);
        true
    }

    pub fn pop(&mut self, key: FrameKey) -> Option<Measurement> {
        let frame = self.frames.get_mut(&key)?;
        let removed = frame.pop();
        if frame.is_empty() {
            self.frames.remove(&key);
        }
        removed
    }

    pub fn clear(&mut self) {
        self.frames.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() <= 1e-9
    }

    #[test]
    fn line_length_handles_horizontal_vertical_diagonal_and_coincident() {
        let spacing = [1.0, 0.5];
        let horizontal = LineMeasurement::new([2.0, 3.0], [10.0, 3.0]).unwrap();
        assert!(close(horizontal.length_mm(spacing), 4.0));
        let vertical = LineMeasurement::new([2.0, 3.0], [2.0, 7.0]).unwrap();
        assert!(close(vertical.length_mm(spacing), 4.0));
        let coincident = LineMeasurement::new([2.0, 3.0], [2.0, 3.0]).unwrap();
        assert!(close(coincident.length_mm(spacing), 0.0));
        assert!(!coincident.is_non_degenerate());
        // dx=6, dy=4, spacing [row=1, column=0.5] -> hypot(3, 4) = 5.0.
        let diagonal = LineMeasurement::new([1.0, 2.0], [7.0, 6.0]).unwrap();
        assert!(close(diagonal.length_mm(spacing), 5.0));
    }

    #[test]
    fn pixel_and_physical_conversions_roundtrip_with_non_square_spacing() {
        let spacing = [0.8, 0.6];
        for point in [[0.0, 0.0], [3.25, 7.5], [63.0, 63.0]] {
            let physical = pixel_to_physical(point, spacing);
            let back = physical_to_pixel(physical, spacing);
            assert!(close(back[0], point[0]));
            assert!(close(back[1], point[1]));
        }
        let physical = pixel_to_physical([2.0, 4.0], spacing);
        assert!(close(physical[0], 1.5));
        assert!(close(physical[1], 3.6));
    }

    #[test]
    fn draft_starts_horizontal_at_visible_centre_and_moves_selected_end() {
        let mut draft = LineDraft::centered([32.0, 31.0], [1.0, 0.5], 64, 64).unwrap();
        assert_eq!(draft.active_end, 1);
        assert!(draft.line.a[1] == draft.line.b[1]);
        assert!(draft.line.is_non_degenerate());
        let before_a = draft.line.a;
        let before_b = draft.line.b;
        assert!(draft.move_active(-1.0, 0.0, 64, 64));
        assert_eq!(draft.line.a, before_a);
        assert_eq!(draft.line.b, [before_b[0] - 1.0, before_b[1]]);
        draft.switch_end();
        assert!(draft.move_active(0.0, 2.0, 64, 64));
        assert_eq!(draft.line.a, [before_a[0], before_a[1] + 2.0]);
    }

    #[test]
    fn draft_clamps_to_image_and_rejects_zero_length_commit() {
        let mut draft = LineDraft::centered([0.0, 0.0], [1.0, 1.0], 4, 4).unwrap();
        assert!(draft.line.a[0] >= 0.0 && draft.line.b[0] <= 3.0);
        draft.switch_end();
        for _ in 0..20 {
            draft.move_active(10.0, 10.0, 4, 4);
        }
        assert_eq!(draft.line.a, [3.0, 3.0]);
        let zero = LineDraft {
            line: LineMeasurement {
                a: [1.0, 1.0],
                b: [1.0, 1.0],
            },
            active_end: 1,
        };
        assert!(zero.commit().is_none());
        assert_eq!(zero.line.a, [1.0, 1.0]);
    }

    #[test]
    fn store_keeps_multiple_measurements_per_frame_and_ignores_degenerate() {
        let mut store = MeasurementStore::default();
        let key = FrameKey::Series {
            generation: 3,
            series: 0,
            slice: 5,
        };
        let other = FrameKey::Series {
            generation: 3,
            series: 0,
            slice: 6,
        };
        let first = Measurement::Line(LineMeasurement {
            a: [1.0, 1.0],
            b: [4.0, 5.0],
        });
        let second = Measurement::Line(LineMeasurement {
            a: [2.0, 2.0],
            b: [2.0, 6.0],
        });
        let degenerate = Measurement::Line(LineMeasurement {
            a: [1.0, 1.0],
            b: [1.0, 1.0],
        });
        assert!(!store.push(key, degenerate));
        assert!(store.push(key, first));
        assert!(store.push(key, second));
        assert_eq!(store.get(key).len(), 2);
        assert!(store.get(other).is_empty());
        assert_eq!(store.pop(key), Some(second));
        assert_eq!(store.pop(key), Some(first));
        assert!(store.pop(key).is_none());
        assert!(store.is_empty());
    }
}
