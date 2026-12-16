//! Pure measurement geometry and per-frame storage, independent of egui.
//!
//! Coordinates are image pixel-centre coordinates: pixel `(x, y)` has its
//! centre at `[x, y]`, while the camera works in physical millimetres where
//! the same centre is `[(x + 0.5) * column_spacing, (y + 0.5) * row_spacing]`.
//! `PixelSpacing` is `[row_spacing, column_spacing]` as in DICOM.

use std::collections::HashMap;

use crate::frame::Image;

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

/// Axis-aligned ellipse with the center in pixel-centre coordinates and
/// semi-axes in physical millimetres. The physical axes are independent of
/// the pixel spacing, so a circle stays round on non-square pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EllipseMeasurement {
    pub center: PixelPoint,
    pub radii_mm: [f64; 2],
}

/// Smallest positive semi-axis after interactive resizing.
pub const ELLIPSE_MIN_RADIUS_MM: f64 = 0.05;
/// Proportional `+`/`-` scale step for both semi-axes.
pub const ELLIPSE_SCALE_STEP: f64 = 1.1;
/// One-pixel style `Shift+H/J/K/L` semi-axis step in millimetres.
pub const ELLIPSE_SIZE_STEP_MM: f64 = 1.0;

impl EllipseMeasurement {
    pub fn new(center: PixelPoint, radii_mm: [f64; 2]) -> Option<Self> {
        if center.iter().all(|value| value.is_finite())
            && radii_mm[0].is_finite()
            && radii_mm[0] > 0.0
            && radii_mm[1].is_finite()
            && radii_mm[1] > 0.0
        {
            Some(Self { center, radii_mm })
        } else {
            None
        }
    }

    /// Start a physical circle of diameter 10 mm or less, clamped so it fits
    /// entirely inside the image around the requested visible center.
    pub fn centered(
        center: PixelPoint,
        spacing: [f64; 2],
        columns: usize,
        rows: usize,
    ) -> Option<Self> {
        if columns == 0
            || rows == 0
            || !spacing[0].is_finite()
            || !spacing[1].is_finite()
            || !center.iter().all(|value| value.is_finite())
        {
            return None;
        }
        let half_width = columns as f64 * spacing[1] * 0.5;
        let half_height = rows as f64 * spacing[0] * 0.5;
        let radius_mm = 5.0_f64.min(half_width).min(half_height);
        if !(radius_mm > 0.0) {
            return None;
        }
        let rx_px = radius_mm / spacing[1];
        let ry_px = radius_mm / spacing[0];
        let min_x = -0.5 + rx_px;
        let max_x = columns as f64 - 0.5 - rx_px;
        let min_y = -0.5 + ry_px;
        let max_y = rows as f64 - 0.5 - ry_px;
        let (cx, cy) = if min_x <= max_x && min_y <= max_y {
            (center[0].clamp(min_x, max_x), center[1].clamp(min_y, max_y))
        } else {
            (columns as f64 * 0.5 - 0.5, rows as f64 * 0.5 - 0.5)
        };
        Self::new([cx, cy], [radius_mm, radius_mm])
    }

    pub fn area_mm2(&self) -> f64 {
        std::f64::consts::PI * self.radii_mm[0] * self.radii_mm[1]
    }

    /// Pixel-center point lies inside or on the physical ellipse boundary.
    pub fn contains_pixel(&self, point: PixelPoint, spacing: [f64; 2]) -> bool {
        let dx = (point[0] - self.center[0]) * spacing[1] / self.radii_mm[0];
        let dy = (point[1] - self.center[1]) * spacing[0] / self.radii_mm[1];
        dx.is_finite()
            && dy.is_finite()
            && self.radii_mm[0] > 0.0
            && self.radii_mm[1] > 0.0
            && dx * dx + dy * dy <= 1.0
    }

    fn max_radius_pixels(center: PixelPoint, columns: usize, rows: usize) -> [f64; 2] {
        let max_x = (center[0] + 0.5)
            .min(columns as f64 - 0.5 - center[0])
            .max(0.0);
        let max_y = (center[1] + 0.5)
            .min(rows as f64 - 0.5 - center[1])
            .max(0.0);
        [max_x, max_y]
    }

    fn center_bounds(
        radii_mm: [f64; 2],
        spacing: [f64; 2],
        columns: usize,
        rows: usize,
    ) -> (f64, f64, f64, f64) {
        let rx_px = radii_mm[0] / spacing[1];
        let ry_px = radii_mm[1] / spacing[0];
        (
            -0.5 + rx_px,
            columns as f64 - 0.5 - rx_px,
            -0.5 + ry_px,
            rows as f64 - 0.5 - ry_px,
        )
    }

    pub fn move_center(
        &mut self,
        dx_pixels: f64,
        dy_pixels: f64,
        spacing: [f64; 2],
        columns: usize,
        rows: usize,
    ) -> bool {
        if !dx_pixels.is_finite()
            || !dy_pixels.is_finite()
            || columns == 0
            || rows == 0
            || !(self.radii_mm[0] > 0.0)
            || !(self.radii_mm[1] > 0.0)
        {
            return false;
        }
        let (min_x, max_x, min_y, max_y) =
            Self::center_bounds(self.radii_mm, spacing, columns, rows);
        if min_x > max_x || min_y > max_y {
            return false;
        }
        let before = self.center;
        self.center = [
            (before[0] + dx_pixels).clamp(min_x, max_x),
            (before[1] + dy_pixels).clamp(min_y, max_y),
        ];
        self.center != before
    }

    fn clamp_width(
        &mut self,
        requested_mm: f64,
        spacing: [f64; 2],
        columns: usize,
        rows: usize,
    ) -> bool {
        let max_radius_px = Self::max_radius_pixels(self.center, columns, rows)[0];
        let max_mm = max_radius_px * spacing[1];
        if !(max_mm > 0.0) {
            return false;
        }
        let min_mm = ELLIPSE_MIN_RADIUS_MM.min(max_mm);
        let new_radius = requested_mm.clamp(min_mm, max_mm);
        if (new_radius - self.radii_mm[0]).abs() <= f64::EPSILON {
            return false;
        }
        self.radii_mm[0] = new_radius;
        true
    }

    fn clamp_height(
        &mut self,
        requested_mm: f64,
        spacing: [f64; 2],
        columns: usize,
        rows: usize,
    ) -> bool {
        let max_radius_px = Self::max_radius_pixels(self.center, columns, rows)[1];
        let max_mm = max_radius_px * spacing[0];
        if !(max_mm > 0.0) {
            return false;
        }
        let min_mm = ELLIPSE_MIN_RADIUS_MM.min(max_mm);
        let new_radius = requested_mm.clamp(min_mm, max_mm);
        if (new_radius - self.radii_mm[1]).abs() <= f64::EPSILON {
            return false;
        }
        self.radii_mm[1] = new_radius;
        true
    }

    pub fn resize_width_mm(
        &mut self,
        delta_mm: f64,
        spacing: [f64; 2],
        columns: usize,
        rows: usize,
    ) -> bool {
        if !delta_mm.is_finite() {
            return false;
        }
        self.clamp_width(self.radii_mm[0] + delta_mm, spacing, columns, rows)
    }

    pub fn resize_height_mm(
        &mut self,
        delta_mm: f64,
        spacing: [f64; 2],
        columns: usize,
        rows: usize,
    ) -> bool {
        if !delta_mm.is_finite() {
            return false;
        }
        self.clamp_height(self.radii_mm[1] + delta_mm, spacing, columns, rows)
    }

    pub fn set_width_mm(
        &mut self,
        radius_mm: f64,
        spacing: [f64; 2],
        columns: usize,
        rows: usize,
    ) -> bool {
        if !radius_mm.is_finite() {
            return false;
        }
        self.clamp_width(radius_mm, spacing, columns, rows)
    }

    pub fn set_height_mm(
        &mut self,
        radius_mm: f64,
        spacing: [f64; 2],
        columns: usize,
        rows: usize,
    ) -> bool {
        if !radius_mm.is_finite() {
            return false;
        }
        self.clamp_height(radius_mm, spacing, columns, rows)
    }

    /// Multiply both semi-axes by `factor`, keeping their ratio and the
    /// ellipse inside the image around its unchanged center.
    pub fn scale_radii(
        &mut self,
        factor: f64,
        spacing: [f64; 2],
        columns: usize,
        rows: usize,
    ) -> bool {
        if !factor.is_finite() || factor <= 0.0 || (factor - 1.0).abs() <= f64::EPSILON {
            return false;
        }
        let max_pixels = Self::max_radius_pixels(self.center, columns, rows);
        let max_rx = max_pixels[0] * spacing[1];
        let max_ry = max_pixels[1] * spacing[0];
        if !(max_rx > 0.0) || !(max_ry > 0.0) {
            return false;
        }
        let rx = self.radii_mm[0];
        let ry = self.radii_mm[1];
        let factor = if factor > 1.0 {
            let max_factor = (max_rx / rx).min(max_ry / ry);
            if max_factor <= 1.0 + f64::EPSILON {
                return false;
            }
            factor.min(max_factor)
        } else {
            let min_factor = (ELLIPSE_MIN_RADIUS_MM / rx).max(ELLIPSE_MIN_RADIUS_MM / ry);
            if min_factor >= 1.0 - f64::EPSILON {
                return false;
            }
            factor.max(min_factor)
        };
        let new_rx = rx * factor;
        let new_ry = ry * factor;
        if !(new_rx > 0.0) || !(new_ry > 0.0) {
            return false;
        }
        let changed = (new_rx - rx).abs() > f64::EPSILON || (new_ry - ry).abs() > f64::EPSILON;
        if changed {
            self.radii_mm = [new_rx, new_ry];
        }
        changed
    }

    pub fn is_valid(&self) -> bool {
        self.center.iter().all(|value| value.is_finite())
            && self.radii_mm[0].is_finite()
            && self.radii_mm[0] > 0.0
            && self.radii_mm[1].is_finite()
            && self.radii_mm[1] > 0.0
    }
}

/// Pixel-center statistics of one ellipse on one image.
/// Population standard deviation divides by `count`; area is geometric
/// `pi * rx_mm * ry_mm`, not the number of selected centers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EllipseStats {
    pub count: usize,
    pub mean: Option<f64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub sd: Option<f64>,
    pub area_mm2: f64,
}

impl EllipseStats {
    pub const EMPTY: Self = Self {
        count: 0,
        mean: None,
        min: None,
        max: None,
        sd: None,
        area_mm2: 0.0,
    };

    fn empty_with_area(ellipse: &EllipseMeasurement) -> Self {
        Self {
            area_mm2: ellipse.area_mm2(),
            ..Self::EMPTY
        }
    }
}

/// Iterate only the bounding rectangle and test pixel centers in physical
/// millimetre coordinates. Uses cached HU from `Image`; W/C is never read.
pub fn ellipse_stats(image: &Image, ellipse: &EllipseMeasurement) -> EllipseStats {
    if !ellipse.is_valid() {
        return EllipseStats::EMPTY;
    }
    let empty = EllipseStats::empty_with_area(ellipse);
    let spacing = image.pixel_spacing();
    let columns = image.columns();
    let rows = image.rows();
    if columns == 0 || rows == 0 {
        return empty;
    }
    let rx_px = ellipse.radii_mm[0] / spacing[1];
    let ry_px = ellipse.radii_mm[1] / spacing[0];
    if !rx_px.is_finite() || !ry_px.is_finite() || rx_px <= 0.0 || ry_px <= 0.0 {
        return empty;
    }
    let x_low = ellipse.center[0] - rx_px;
    let x_high = ellipse.center[0] + rx_px;
    let y_low = ellipse.center[1] - ry_px;
    let y_high = ellipse.center[1] + ry_px;
    if x_high < 0.0 || y_high < 0.0 || x_low > (columns - 1) as f64 || y_low > (rows - 1) as f64 {
        return empty;
    }
    let min_x = x_low.ceil().max(0.0) as usize;
    let max_x = (x_high.floor().min((columns - 1) as f64)).max(0.0) as usize;
    let min_y = y_low.ceil().max(0.0) as usize;
    let max_y = (y_high.floor().min((rows - 1) as f64)).max(0.0) as usize;
    if min_x > max_x || min_y > max_y {
        return empty;
    }
    let hu = image.hu();
    let mut count = 0usize;
    let mut mean = 0.0_f64;
    let mut m2 = 0.0_f64;
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let point = [x as f64, y as f64];
            if ellipse.contains_pixel(point, spacing) {
                let index = y * columns + x;
                if let Some(&value) = hu.get(index) {
                    if value.is_finite() {
                        count += 1;
                        let delta = value - mean;
                        mean += delta / count as f64;
                        let delta_after = value - mean;
                        m2 += delta * delta_after;
                        min = min.min(value);
                        max = max.max(value);
                    }
                }
            }
        }
    }
    if count == 0 {
        empty
    } else {
        let variance = (m2 / count as f64).max(0.0);
        EllipseStats {
            count,
            mean: Some(mean),
            min: Some(min),
            max: Some(max),
            sd: Some(variance.sqrt()),
            area_mm2: ellipse.area_mm2(),
        }
    }
}

/// Measurement fixed on a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Measurement {
    Line(LineMeasurement),
    Ellipse(EllipseMeasurement),
}

impl Measurement {
    pub fn is_non_degenerate(&self) -> bool {
        match self {
            Self::Line(line) => line.is_non_degenerate(),
            Self::Ellipse(ellipse) => ellipse.is_valid(),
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

    #[test]
    fn ellipse_stats_known_values_center_and_five_pixels() {
        let image = Image::new(3, 3, [1.0, 1.0], (0..9).map(f64::from).collect()).unwrap();
        let ellipse = EllipseMeasurement::new([1.0, 1.0], [1.0, 1.0]).unwrap();
        let stats = ellipse_stats(&image, &ellipse);
        assert_eq!(stats.count, 5);
        assert!((stats.mean.unwrap() - 4.0).abs() < 1e-12);
        assert_eq!(stats.min, Some(1.0));
        assert_eq!(stats.max, Some(7.0));
        assert_eq!(stats.sd, Some(2.0));
        assert!((stats.area_mm2 - std::f64::consts::PI).abs() < 1e-12);
    }

    #[test]
    fn ellipse_stats_population_sd_min_max_area_and_empty_area() {
        let values = vec![1.0, 3.0, 4.0, 5.0, 7.0];
        let image = Image::new(5, 1, [1.0, 1.0], values).unwrap();
        let ellipse = EllipseMeasurement::new([2.0, 0.0], [2.0, 3.0]).unwrap();
        let stats = ellipse_stats(&image, &ellipse);
        assert_eq!(stats.count, 5);
        assert_eq!(stats.mean, Some(4.0));
        assert_eq!(stats.min, Some(1.0));
        assert_eq!(stats.max, Some(7.0));
        assert_eq!(stats.sd, Some(2.0));
        assert!((stats.area_mm2 - 6.0 * std::f64::consts::PI).abs() < 1e-12);
        let single = ellipse_stats(
            &Image::new(1, 1, [1.0, 1.0], vec![-9.0]).unwrap(),
            &EllipseMeasurement::new([0.0, 0.0], [1.0, 1.0]).unwrap(),
        );
        assert_eq!(single.mean, Some(-9.0));
        assert_eq!(single.sd, Some(0.0));
        let empty = ellipse_stats(
            &Image::new(3, 3, [1.0, 1.0], vec![0.0; 9]).unwrap(),
            &EllipseMeasurement::new([1.5, 1.5], [0.1, 0.1]).unwrap(),
        );
        assert_eq!(empty.count, 0);
        assert_eq!(empty.mean, None);
        assert_eq!(empty.min, None);
        assert_eq!(empty.max, None);
        assert_eq!(empty.sd, None);
        assert!((empty.area_mm2 - std::f64::consts::PI * 0.01).abs() < 1e-12);
    }

    #[test]
    fn ellipse_stats_offset_nonuniform_fractional_negative_and_single_pixel() {
        let values = [
            -5.5, -4.0, 0.25, 9.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0,
        ];
        let image = Image::new(4, 4, [1.0, 0.5], values.to_vec()).unwrap();
        // Physical radius 1 mm: two pixels horizontally, one vertically.
        let ellipse = EllipseMeasurement::new([1.0, 1.0], [1.0, 1.0]).unwrap();
        let stats = ellipse_stats(&image, &ellipse);
        assert_eq!(stats.count, 6);
        let expected = (values[1 * 4]
            + values[1 * 4 + 1]
            + values[1 * 4 + 2]
            + values[1 * 4 + 3]
            + values[0 * 4 + 1]
            + values[2 * 4 + 1]) as f64
            / 6.0;
        assert!((stats.mean.unwrap() - expected).abs() < 1e-12);

        let only = EllipseMeasurement::new([2.0, 2.0], [0.2, 0.2]).unwrap();
        let single = ellipse_stats(&image, &only);
        assert_eq!(single.count, 1);
        assert_eq!(single.mean, Some(values[2 * 4 + 2]));
    }

    #[test]
    fn ellipse_stats_edge_empty_and_wc_independent() {
        let image = Image::new(3, 3, [1.0, 1.0], vec![1.0; 9]).unwrap();
        let at_edge = EllipseMeasurement::new([0.0, 1.0], [0.5, 0.5]).unwrap();
        assert_eq!(ellipse_stats(&image, &at_edge).count, 1);
        let empty = EllipseMeasurement::new([1.5, 1.5], [0.1, 0.1]).unwrap();
        let stats = ellipse_stats(&image, &empty);
        assert_eq!(stats.count, 0);
        assert_eq!(stats.mean, None);
        let first = ellipse_stats(&image, &at_edge);
        assert_eq!(first, ellipse_stats(&image, &at_edge));
    }

    #[test]
    fn ellipse_stats_do_not_depend_on_window_or_rendered_pixels() {
        use crate::frame::{FrameState, WindowSlot, WindowValues};
        let image = Image::new(
            3,
            3,
            [1.0, 1.0],
            vec![-20.0, 0.0, 40.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
        )
        .unwrap();
        let ellipse = EllipseMeasurement::new([1.0, 1.0], [1.0, 1.0]).unwrap();
        let baseline = ellipse_stats(&image, &ellipse);
        let mut frame = FrameState::from_image(image.clone());
        for values in [
            WindowValues::new(400, 40).unwrap(),
            WindowValues::new(1, -1000).unwrap(),
            WindowValues::new(32000, 32000).unwrap(),
        ] {
            let _ = frame.set_preset(WindowSlot::Two, values);
            assert_eq!(ellipse_stats(frame.image(), &ellipse), baseline);
        }
    }

    #[test]
    fn ellipse_geometry_keeps_circle_physical_and_bounds_center_and_sizes() {
        let mut ellipse = EllipseMeasurement::centered([10.0, 10.0], [1.0, 0.5], 40, 40).unwrap();
        assert_eq!(ellipse.radii_mm, [5.0, 5.0]);
        // Move to far edge: full ellipse remains inside the image.
        for _ in 0..100 {
            ellipse.move_center(10.0, 10.0, [1.0, 0.5], 40, 40);
        }
        assert!(ellipse.center[0] + ellipse.radii_mm[0] / 0.5 <= 40.0);
        assert!(ellipse.center[1] + ellipse.radii_mm[1] / 1.0 <= 40.0);
        let mut scaled = EllipseMeasurement::new([20.0, 20.0], [2.0, 3.0]).unwrap();
        assert!(scaled.scale_radii(1.1, [1.0, 1.0], 64, 64));
        assert!((scaled.radii_mm[0] - 2.2).abs() < 1e-9);
        assert!((scaled.radii_mm[1] - 3.3).abs() < 1e-9);
        assert!(scaled.resize_width_mm(-1.0, [1.0, 1.0], 64, 64));
        assert!((scaled.radii_mm[0] - 1.2).abs() < 1e-9);
        assert!((scaled.radii_mm[1] - 3.3).abs() < 1e-9);
        assert!(scaled.resize_height_mm(1.0, [1.0, 1.0], 64, 64));
        assert!((scaled.radii_mm[1] - 4.3).abs() < 1e-9);
        // At the boundary growing stops instead of leaving the image.
        let mut edge = EllipseMeasurement::new([0.5, 4.5], [1.0, 0.5]).unwrap();
        assert!(!edge.resize_width_mm(10.0, [1.0, 1.0], 10, 10));
        assert!(edge.radii_mm[0] > 0.0 && edge.radii_mm[0] <= 1.0 + 1e-12);
    }
}
