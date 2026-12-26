//! Pure measurement geometry and per-frame storage, independent of egui.
//!
//! Coordinates are image pixel-centre coordinates: pixel `(x, y)` has its
//! centre at `[x, y]`, while the camera works in physical millimetres where
//! the same centre is `[(x + 0.5) * column_spacing, (y + 0.5) * row_spacing]`.
//! `PixelSpacing` is `[row_spacing, column_spacing]` as in DICOM.

use std::collections::BTreeMap;

use crate::frame::Image;
use crate::mpr_orientation::{PlaneAxes, PlaneGeometryKey};
use crate::mpr_slab::SlabProjection;

/// Continuous position in image pixel-centre coordinates.
pub type PixelPoint = [f64; 2];

/// Identity of the frame a measurement belongs to. Bound to the open study
/// generation, series and frame position, never to a file name or `Im`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FrameKey {
    Synthetic,
    File(u64),
    Series {
        generation: u64,
        series: usize,
        slice: usize,
    },
    /// Measurement bound to one actual MPR plane. Identity includes the
    /// study generation, series and quantized physical plane geometry
    /// (`PlaneGeometryKey`): an equal index after rotation is another image,
    /// while an unchanged active plane or exact return keeps the same key.
    Mpr {
        generation: u64,
        series: usize,
        geometry: PlaneGeometryKey,
    },
    /// Thick-slab projection result. Its identity includes the physical plane,
    /// projection kind and thickness so a slab never aliases the original
    /// plane's measurements or another slab thickness.
    MprSlab {
        generation: u64,
        series: usize,
        geometry: PlaneGeometryKey,
        projection: SlabProjection,
        thickness_bits: u64,
    },
}

impl FrameKey {
    /// True when the shown plane stores values sampled onto an interpolated
    /// grid (oblique MPR or sampled reconstruction), not an original frame.
    pub fn is_interpolated(self) -> bool {
        match self {
            Self::Mpr { geometry, .. } | Self::MprSlab { geometry, .. } => {
                geometry.is_interpolated()
            }
            Self::Synthetic | Self::File(_) | Self::Series { .. } => false,
        }
    }

    /// True for a thick-slab Average/MIP result rather than an original or
    /// resliced plane. Measurements are hidden and refused on such frames.
    pub fn is_slab(self) -> bool {
        matches!(self, Self::MprSlab { .. })
    }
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

/// Two independent straight lines on one image plane, used for the Cobb
/// angle. Each line keeps its two endpoint pixel-centre points; the order of
/// the lines and of their endpoints does not affect the angle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CobbAngleMeasurement {
    pub lines: [LineMeasurement; 2],
}

impl CobbAngleMeasurement {
    /// Build from two lines whose endpoints are all finite. Zero-length lines
    /// are kept so callers can represent an incomplete draft; `angle_deg`
    /// returns `None` for them.
    pub fn new(lines: [LineMeasurement; 2]) -> Option<Self> {
        let measurement = Self { lines };
        measurement.is_valid().then_some(measurement)
    }

    /// Build from four pixel-centre points: the first pair is one line and
    /// the second pair is the other line.
    pub fn from_points(a: PixelPoint, b: PixelPoint, c: PixelPoint, d: PixelPoint) -> Option<Self> {
        Self::new([LineMeasurement { a, b }, LineMeasurement { a: c, b: d }])
    }

    pub fn is_valid(&self) -> bool {
        self.lines.iter().all(|line| {
            line.a
                .iter()
                .chain(line.b.iter())
                .all(|value| value.is_finite())
        })
    }

    pub fn is_non_degenerate(&self) -> bool {
        self.is_valid() && self.lines.iter().all(LineMeasurement::is_non_degenerate)
    }

    /// Smaller angle between the two lines in degrees, `0..=90`. Directions
    /// are measured in physical millimetres using both `PixelSpacing` steps
    /// (`[row_spacing, column_spacing]`), so the same geometry works for
    /// oblique MPR planes. Returns `None` for invalid points or spacing and
    /// for a zero-length line.
    pub fn angle_deg(&self, spacing: [f64; 2]) -> Option<f64> {
        if !self.is_valid() || !spacing.iter().all(|step| step.is_finite() && *step > 0.0) {
            return None;
        }
        let u = physical_unit_direction_mm(&self.lines[0], spacing)?;
        let v = physical_unit_direction_mm(&self.lines[1], spacing)?;
        let det = u[0] * v[1] - u[1] * v[0];
        let dot = u[0] * v[0] + u[1] * v[1];
        if !det.is_finite() || !dot.is_finite() {
            return None;
        }
        let angle = det.abs().atan2(dot.abs()).to_degrees();
        angle.is_finite().then_some(angle)
    }
}

fn physical_unit_direction_mm(line: &LineMeasurement, spacing: [f64; 2]) -> Option<[f64; 2]> {
    let dx = (line.b[0] - line.a[0]) * spacing[1];
    let dy = (line.b[1] - line.a[1]) * spacing[0];
    if !dx.is_finite() || !dy.is_finite() {
        return None;
    }
    let length = dx.hypot(dy);
    if !length.is_finite() || !(length > 0.0) {
        return None;
    }
    Some([dx / length, dy / length])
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

/// Multiplicative factor for proportional `+`/`-` ellipse scaling:
/// `(1 + percent/100)^steps` in and its reciprocal out. Returns `None`
/// for non-finite or non-positive percentages and no steps.
pub fn ellipse_scale_factor(direction: i32, steps: u32, percent: f64) -> Option<f64> {
    if direction == 0 || steps == 0 || !percent.is_finite() || percent <= 0.0 {
        return None;
    }
    let base = 1.0 + percent / 100.0;
    if !base.is_finite() || base <= 0.0 {
        return None;
    }
    let factor = if direction > 0 {
        base.powf(f64::from(steps))
    } else {
        (1.0 / base).powf(f64::from(steps))
    };
    (factor.is_finite() && factor > 0.0).then_some(factor)
}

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
/// `pi * rx_mm * ry_mm`, not the number of selected centers nor the area of
/// valid pixels. Invalid coverage samples are excluded from every numeric
/// statistic; `inside_pixels` and `covered_pixels` describe coverage separately.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EllipseStats {
    pub count: usize,
    pub mean: Option<f64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub sd: Option<f64>,
    pub area_mm2: f64,
    /// Pixel centers of the image inside the ellipse, covered or not.
    pub inside_pixels: usize,
    /// Inside pixel centers whose coverage bit is valid (non-finite stored
    /// samples still belong to covered data, not to the mask).
    pub covered_pixels: usize,
}

impl EllipseStats {
    pub const EMPTY: Self = Self {
        count: 0,
        mean: None,
        min: None,
        max: None,
        sd: None,
        area_mm2: 0.0,
        inside_pixels: 0,
        covered_pixels: 0,
    };

    /// Some, but not all, pixel centers inside the ellipse have data.
    pub fn is_partial_coverage(&self) -> bool {
        self.covered_pixels > 0 && self.covered_pixels < self.inside_pixels
    }

    /// No covered pixel center lies inside the ellipse (no density).
    pub fn has_no_coverage(&self) -> bool {
        self.covered_pixels == 0
    }

    fn empty_with_area(ellipse: &EllipseMeasurement) -> Self {
        Self {
            area_mm2: ellipse.area_mm2(),
            ..Self::EMPTY
        }
    }
}

/// Iterate only the bounding rectangle and test pixel centers in physical
/// millimetre coordinates. Uses cached covered HU from `Image::hu_at`; W/C is
/// never read and uncovered slots are never interpreted as HU.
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
    let mut inside_pixels = 0usize;
    let mut covered_pixels = 0usize;
    let mut count = 0usize;
    let mut mean = 0.0_f64;
    let mut m2 = 0.0_f64;
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let point = [x as f64, y as f64];
            if ellipse.contains_pixel(point, spacing) {
                inside_pixels += 1;
                if let Some(value) = image.hu_at(x, y) {
                    covered_pixels += 1;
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
        EllipseStats {
            area_mm2: ellipse.area_mm2(),
            inside_pixels,
            covered_pixels,
            ..EllipseStats::EMPTY
        }
    } else {
        let variance = (m2 / count as f64).max(0.0);
        EllipseStats {
            count,
            mean: Some(mean),
            min: Some(min),
            max: Some(max),
            sd: Some(variance.sqrt()),
            area_mm2: ellipse.area_mm2(),
            inside_pixels,
            covered_pixels,
        }
    }
}

/// Two perpendicular graduated scales in physical millimetres with a common
/// zero at `center`. `angle_deg` is clockwise in physical/screen coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CrossRulerMeasurement {
    pub center: PixelPoint,
    pub angle_deg: f64,
    /// Signed offsets along the two local axes. Integer tenths keep zero exact.
    pub frame_tenths: [i32; 2],
}

/// Label steps from the 1/2/5 series, as in the KDDV measure mode.
pub const CROSS_LABEL_STEPS_MM: [f64; 10] =
    [0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0];
/// Logical points; final label placement also checks actual text bounds.
pub const CROSS_MIN_TICK_GAP_POINTS: f64 = 3.0;
pub const CROSS_MIN_LABEL_GAP_POINTS: f64 = 26.0;

pub fn normalize_angle_deg(angle: f64) -> f64 {
    if !angle.is_finite() {
        return 0.0;
    }
    let mut wrapped = angle.rem_euclid(360.0);
    if wrapped >= 180.0 {
        wrapped -= 360.0;
    }
    if wrapped == 0.0 {
        0.0
    } else {
        wrapped
    }
}

/// Unit physical direction of axis 0 (main) or 1 (perpendicular).
pub fn cross_axis_direction(angle_deg: f64, axis: usize) -> [f64; 2] {
    let angle = if angle_deg.is_finite() {
        angle_deg.to_radians()
    } else {
        0.0
    };
    let (sin, cos) = angle.sin_cos();
    if axis == 0 {
        [cos, sin]
    } else {
        [-sin, cos]
    }
}

impl CrossRulerMeasurement {
    pub fn new(center: PixelPoint, angle_deg: f64) -> Option<Self> {
        if center.iter().all(|value| value.is_finite()) && angle_deg.is_finite() {
            Some(Self {
                center,
                angle_deg: normalize_angle_deg(angle_deg),
                frame_tenths: [0; 2],
            })
        } else {
            None
        }
    }

    pub fn centered(center: PixelPoint, columns: usize, rows: usize) -> Option<Self> {
        if columns == 0 || rows == 0 {
            return None;
        }
        Self::new(clamp_pixel(center, columns, rows), 0.0)
    }

    pub fn is_valid(&self) -> bool {
        self.center.iter().all(|value| value.is_finite()) && self.angle_deg.is_finite()
    }

    pub fn move_center(
        &mut self,
        dx_pixels: f64,
        dy_pixels: f64,
        columns: usize,
        rows: usize,
    ) -> bool {
        if !dx_pixels.is_finite() || !dy_pixels.is_finite() || columns == 0 || rows == 0 {
            return false;
        }
        let before = self.center;
        self.center = clamp_pixel(
            [before[0] + dx_pixels, before[1] + dy_pixels],
            columns,
            rows,
        );
        self.center != before
    }

    pub fn rotate(&mut self, delta_deg: f64, steps: u32) -> bool {
        if !delta_deg.is_finite() || steps == 0 {
            return false;
        }
        let before = self.angle_deg;
        let next = normalize_angle_deg(before + delta_deg * f64::from(steps));
        if next == before {
            return false;
        }
        self.angle_deg = next;
        true
    }

    /// Translate the entire frame without clipping a measured side at an
    /// image edge. A rotation about the origin must not shift that origin.
    pub fn move_frame(
        &mut self,
        delta: PixelPoint,
        spacing: [f64; 2],
        columns: usize,
        rows: usize,
    ) -> bool {
        let before = self.center;
        let mut candidate = *self;
        candidate.move_center(delta[0], delta[1], columns, rows);
        if self.frame_tenths != [0; 2] {
            let end = [0, 1]
                .map(|i| self.point_at_mm(spacing, i, f64::from(self.frame_tenths[i]) / 10.0));
            for (i, count) in [columns, rows].into_iter().enumerate() {
                let [a, b] = end.map(|p| p[i] - before[i]);
                let low = (-0.5 - a.min(0.0) - b.min(0.0)).max(0.0);
                let high = (count as f64 - 0.5 - a.max(0.0) - b.max(0.0)).min(count as f64 - 1.0);
                if low > high {
                    return false;
                }
                candidate.center[i] = candidate.center[i].clamp(low, high);
            }
        }
        self.center = candidate.center;
        self.center != before
    }

    pub fn rotate_frame(
        &mut self,
        direction: f64,
        steps: u32,
        spacing: [f64; 2],
        columns: usize,
        rows: usize,
    ) -> bool {
        let mut candidate = *self;
        if !candidate.rotate(direction, steps) {
            return false;
        }
        for axis in 0..2 {
            if candidate.adjust_frame(axis, 0, spacing, columns, rows) {
                return false;
            }
        }
        *self = candidate;
        true
    }

    /// Keep both endpoints of the moving guide within the image. Work in
    /// physical units so rotation also works for anisotropic pixels.
    pub fn adjust_frame(
        &mut self,
        axis: usize,
        delta: i32,
        spacing: [f64; 2],
        columns: usize,
        rows: usize,
    ) -> bool {
        if axis > 1
            || columns == 0
            || rows == 0
            || !spacing.iter().all(|s| s.is_finite() && *s > 0.0)
        {
            return false;
        }
        let other = self.point_at_mm(
            spacing,
            1 - axis,
            f64::from(self.frame_tenths[1 - axis]) / 10.0,
        );
        let direction = cross_axis_direction(self.angle_deg, axis);
        let mut next = self.frame_tenths[axis].saturating_add(delta);
        for start in [self.center, other] {
            for (i, count) in [columns, rows].into_iter().enumerate() {
                let d = direction[i] * f64::from(next.signum());
                if d.abs() < 1e-10 {
                    continue;
                }
                let pixels = if d > 0.0 {
                    count as f64 - 0.5 - start[i]
                } else {
                    start[i] + 0.5
                };
                let limit = (pixels * spacing[1 - i] * 10.0 / d.abs() + 1e-8)
                    .floor()
                    .max(0.0) as i32;
                next = next.clamp(-limit, limit);
            }
        }
        let changed = next != self.frame_tenths[axis];
        self.frame_tenths[axis] = next;
        changed
    }

    /// Pixel-centre point reached by travelling `distance_mm` along `axis`
    /// from the common zero, measured in physical millimetres.
    pub fn point_at_mm(&self, spacing: [f64; 2], axis: usize, distance_mm: f64) -> PixelPoint {
        let direction = cross_axis_direction(self.angle_deg, axis);
        [
            self.center[0] + direction[0] * distance_mm / spacing[1],
            self.center[1] + direction[1] * distance_mm / spacing[0],
        ]
    }

    /// Physical millimetre point `distance_mm` from the common zero.
    pub fn physical_point_at_mm(
        &self,
        spacing: [f64; 2],
        axis: usize,
        distance_mm: f64,
    ) -> [f64; 2] {
        let pixel = self.point_at_mm(spacing, axis, distance_mm);
        pixel_to_physical(pixel, spacing)
    }
}

/// Smallest label step from the 1/2/5 series whose on-screen spacing still
/// fits `min_gap_points`; falls back to the largest step.
pub fn cross_label_step_mm(mm_per_point: f64, min_gap_points: f64) -> f64 {
    if !mm_per_point.is_finite() || mm_per_point <= 0.0 {
        return CROSS_LABEL_STEPS_MM[0];
    }
    CROSS_LABEL_STEPS_MM
        .into_iter()
        .find(|step| step / mm_per_point >= min_gap_points)
        .unwrap_or(*CROSS_LABEL_STEPS_MM.last().unwrap_or(&500.0))
}

pub fn cross_subdivisions(label_step_mm: f64) -> f64 {
    match label_step_mm {
        0.5 => 5.0,
        1.0 => 5.0,
        2.0 => 4.0,
        5.0 => 5.0,
        10.0 => 5.0,
        20.0 => 4.0,
        50.0 => 5.0,
        100.0 => 5.0,
        200.0 => 4.0,
        500.0 => 5.0,
        _ => 5.0,
    }
}

/// Minor tick step; if even the subdivided step is too tight on screen, only
/// the labelled ticks are drawn.
pub fn cross_tick_step_mm(label_step_mm: f64, mm_per_point: f64, min_tick_gap_points: f64) -> f64 {
    if !mm_per_point.is_finite() || mm_per_point <= 0.0 {
        return label_step_mm;
    }
    let sub = cross_subdivisions(label_step_mm);
    let step = if sub > 0.0 {
        label_step_mm / sub
    } else {
        label_step_mm
    };
    if step / mm_per_point < min_tick_gap_points {
        label_step_mm
    } else {
        step
    }
}

/// Measurement fixed on a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Measurement {
    Line(LineMeasurement),
    Ellipse(EllipseMeasurement),
    CrossRuler(CrossRulerMeasurement),
    CobbAngle(CobbAngleMeasurement),
}

impl Measurement {
    pub fn is_non_degenerate(&self) -> bool {
        match self {
            Self::Line(line) => line.is_non_degenerate(),
            Self::Ellipse(ellipse) => ellipse.is_valid(),
            Self::CrossRuler(ruler) => ruler.is_valid(),
            Self::CobbAngle(cobb) => cobb.is_non_degenerate(),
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
    frames: BTreeMap<FrameKey, Vec<Measurement>>,
    /// Exact unquantized MPR frames and plane reference position for saved
    /// measurements. The quantized key identifies the plane; restoring the
    /// exact geometry keeps returning to the same plane identity.
    mpr_plane_frames: BTreeMap<FrameKey, ([PlaneAxes; 3], [f64; 3])>,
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

    pub fn remember_mpr_plane(
        &mut self,
        key: FrameKey,
        frames: [PlaneAxes; 3],
        plane_position: [f64; 3],
    ) {
        if matches!(key, FrameKey::Mpr { .. }) {
            self.mpr_plane_frames.insert(key, (frames, plane_position));
        }
    }

    pub fn mpr_plane_frames(&self, key: FrameKey) -> Option<([PlaneAxes; 3], [f64; 3])> {
        self.mpr_plane_frames.get(&key).copied()
    }

    pub fn pop(&mut self, key: FrameKey) -> Option<Measurement> {
        let frame = self.frames.get_mut(&key)?;
        let removed = frame.pop();
        if frame.is_empty() {
            self.frames.remove(&key);
            self.mpr_plane_frames.remove(&key);
        }
        removed
    }

    pub fn clear(&mut self) {
        self.frames.clear();
        self.mpr_plane_frames.clear();
    }

    /// Ordered snapshot of saved frames and their measurements. `FrameKey`
    /// order groups by series/frame and keeps panel and navigation stable.
    pub fn frames(&self) -> impl Iterator<Item = (FrameKey, &[Measurement])> + '_ {
        self.frames
            .iter()
            .map(|(key, measurements)| (*key, measurements.as_slice()))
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

    fn cobb_line(origin: PixelPoint, angle_deg: f64, length: f64) -> LineMeasurement {
        let (sin, cos) = angle_deg.to_radians().sin_cos();
        LineMeasurement {
            a: origin,
            b: [origin[0] + cos * length, origin[1] + sin * length],
        }
    }

    #[test]
    fn cobb_angle_reference_angles_use_smaller_angle_only() {
        let spacing = [1.0, 1.0];
        let origin = [3.0, 7.0];
        let horizontal = cobb_line(origin, 0.0, 10.0);
        for (degrees, expected) in [(0.0, 0.0), (30.0, 30.0), (90.0, 90.0), (110.0, 70.0)] {
            let measurement =
                CobbAngleMeasurement::new([horizontal, cobb_line(origin, degrees, 10.0)])
                    .expect("cobb angle");
            let angle = measurement.angle_deg(spacing).expect("angle");
            assert!(close(angle, expected), "{degrees}: got {angle}");
            assert!((0.0..=90.0).contains(&angle));
        }
        let opposite = CobbAngleMeasurement::new([horizontal, cobb_line(origin, 180.0, 10.0)])
            .expect("cobb angle");
        assert!(close(opposite.angle_deg(spacing).unwrap(), 0.0));
    }

    #[test]
    fn cobb_angle_ignores_line_and_endpoint_order() {
        let spacing = [0.8, 0.6];
        let first = cobb_line([4.0, 9.0], 23.0, 17.0);
        let second = cobb_line([-2.0, 5.0], 141.0, 11.0);
        let base = CobbAngleMeasurement::new([first, second])
            .expect("cobb angle")
            .angle_deg(spacing)
            .expect("angle");
        let reversed_first = LineMeasurement {
            a: first.b,
            b: first.a,
        };
        let reversed_second = LineMeasurement {
            a: second.b,
            b: second.a,
        };
        for lines in [
            [second, first],
            [reversed_first, second],
            [first, reversed_second],
            [reversed_second, reversed_first],
            [reversed_first, reversed_second],
        ] {
            let measurement = CobbAngleMeasurement::new(lines).expect("cobb angle");
            let angle = measurement.angle_deg(spacing).expect("angle");
            assert!(close(angle, base), "got {angle}, expected {base}");
        }
    }

    #[test]
    fn cobb_angle_uses_both_physical_spacing_steps_not_pixel_slopes() {
        // row spacing 2 mm, column spacing 0.5 mm.
        let spacing = [2.0, 0.5];
        let horizontal = LineMeasurement {
            a: [0.0, 0.0],
            b: [10.0, 0.0],
        };
        let pixel_diagonal = LineMeasurement {
            a: [0.0, 0.0],
            b: [10.0, 10.0],
        };
        let angle = CobbAngleMeasurement::new([horizontal, pixel_diagonal])
            .unwrap()
            .angle_deg(spacing)
            .expect("angle");
        // Physical direction is (5, 20) mm, not the 45 degree pixel slope.
        assert!(close(angle, 20.0_f64.atan2(5.0).to_degrees()));
        assert!((angle - 45.0).abs() > 20.0);

        // Build a physical 30 degree line and convert its endpoint to pixels.
        let (sin, cos) = 30.0_f64.to_radians().sin_cos();
        let physical_30 = [10.0 * cos, 10.0 * sin];
        let line_30 = LineMeasurement {
            a: [0.0, 0.0],
            b: [physical_30[0] / spacing[1], physical_30[1] / spacing[0]],
        };
        let angle_30 = CobbAngleMeasurement::new([horizontal, line_30])
            .unwrap()
            .angle_deg(spacing)
            .expect("angle");
        assert!(close(angle_30, 30.0));
    }

    #[test]
    fn cobb_angle_on_oblique_mpr_plane_matches_physical_directions() {
        use crate::mpr::PlaneKind;
        use crate::mpr_orientation::{ObliquePlane, PlanePath};

        let half = 0.5_f64.sqrt();
        let plane = ObliquePlane {
            kind: PlaneKind::Sagittal,
            columns: 256,
            rows: 256,
            column_spacing_mm: 0.6,
            row_spacing_mm: 0.8,
            position: [10.0, -20.0, 30.0],
            column_dir: [half, half, 0.0],
            row_dir: [0.0, 0.0, 1.0],
            normal: [half, -half, 0.0],
            point_pixel: [128.0, 128.0],
            tilt_from_base_deg: 30.0,
            interpolated: true,
            path: PlanePath::Sampled,
        };
        let measurement = CobbAngleMeasurement::new([
            LineMeasurement {
                a: [10.0, 20.0],
                b: [90.0, 35.0],
            },
            LineMeasurement {
                a: [15.0, 60.0],
                b: [120.0, 55.0],
            },
        ])
        .expect("cobb angle");
        let spacing = [plane.row_spacing_mm, plane.column_spacing_mm];
        let angle = measurement.angle_deg(spacing).expect("angle");

        let point = |pixel: PixelPoint| plane.pixel_patient_position(pixel[0], pixel[1]);
        let direction = |line: &LineMeasurement| {
            let a = point(line.a);
            let b = point(line.b);
            [b[0] - a[0], b[1] - a[1], b[2] - a[2]]
        };
        let u = direction(&measurement.lines[0]);
        let v = direction(&measurement.lines[1]);
        let dot = u[0] * v[0] + u[1] * v[1] + u[2] * v[2];
        let cross = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        let cross_length = cross[0].hypot(cross[1]).hypot(cross[2]);
        let expected = cross_length.atan2(dot.abs()).to_degrees();
        assert!(close(angle, expected), "got {angle}, expected {expected}");
        let pixel_angle = measurement.angle_deg([1.0, 1.0]).expect("pixel angle");
        assert!((angle - pixel_angle).abs() > 1.0);
    }

    #[test]
    fn cobb_angle_survives_zoom_and_pan_screen_roundtrip() {
        use crate::camera::Camera;

        let spacing = [0.7, 0.9];
        let columns = 200usize;
        let rows = 180usize;
        let image_width = columns as f64 * spacing[1];
        let image_height = rows as f64 * spacing[0];
        let viewport = (800.0, 600.0);
        let measurement = CobbAngleMeasurement::new([
            LineMeasurement {
                a: [20.0, 30.0],
                b: [100.0, 60.0],
            },
            LineMeasurement {
                a: [40.0, 150.0],
                b: [170.0, 120.0],
            },
        ])
        .expect("cobb angle");
        let expected = measurement.angle_deg(spacing).expect("angle");
        let roundtrip = |camera: &Camera| {
            let mut transformed = measurement;
            for line in &mut transformed.lines {
                let mapped = [line.a, line.b].map(|point| {
                    let physical = pixel_to_physical(point, spacing);
                    let screen = camera
                        .viewport_point_of(
                            physical,
                            viewport.0,
                            viewport.1,
                            image_width,
                            image_height,
                        )
                        .expect("screen point");
                    let back = camera
                        .image_point_at(screen, viewport.0, viewport.1, image_width, image_height)
                        .expect("image point");
                    physical_to_pixel(back, spacing)
                });
                line.a = mapped[0];
                line.b = mapped[1];
            }
            transformed
        };
        let mut cameras = [
            Camera::fit(image_width, image_height),
            Camera::physical(
                [image_width * 0.5, image_height * 0.5],
                4.0,
                image_width,
                image_height,
            )
            .expect("physical camera"),
        ];
        for camera in &mut cameras {
            for _ in 0..2 {
                let transformed = roundtrip(camera);
                let angle = transformed.angle_deg(spacing).expect("angle");
                assert!(close(angle, expected), "got {angle}, expected {expected}");
                assert!(camera.zoom_by_factor(
                    2.0,
                    image_width,
                    image_height,
                    viewport.0,
                    viewport.1,
                    [170.0, 120.0],
                ));
                assert!(camera.pan_by_points(
                    -35.0,
                    25.0,
                    image_width,
                    image_height,
                    viewport.0,
                    viewport.1,
                ));
            }
        }
    }

    #[test]
    fn cobb_angle_rejects_zero_length_non_finite_and_unknown_scale() {
        let valid =
            CobbAngleMeasurement::from_points([0.0, 0.0], [10.0, 0.0], [0.0, 0.0], [0.0, 10.0])
                .expect("cobb angle");
        assert!(valid.is_non_degenerate());
        for spacing in [
            [0.0, 1.0],
            [1.0, 0.0],
            [-1.0, 1.0],
            [1.0, -1.0],
            [f64::NAN, 1.0],
            [1.0, f64::NAN],
            [f64::INFINITY, 1.0],
            [1.0, f64::NEG_INFINITY],
        ] {
            assert!(valid.angle_deg(spacing).is_none(), "spacing {spacing:?}");
        }

        let zero = CobbAngleMeasurement::new([
            LineMeasurement {
                a: [1.0, 1.0],
                b: [1.0, 1.0],
            },
            LineMeasurement {
                a: [0.0, 0.0],
                b: [1.0, 0.0],
            },
        ])
        .expect("finite endpoints");
        assert!(!zero.is_non_degenerate());
        assert!(zero.angle_deg([1.0, 1.0]).is_none());

        let non_finite = CobbAngleMeasurement {
            lines: [
                LineMeasurement {
                    a: [f64::NAN, 0.0],
                    b: [1.0, 0.0],
                },
                LineMeasurement {
                    a: [0.0, 0.0],
                    b: [0.0, 1.0],
                },
            ],
        };
        assert!(!non_finite.is_valid());
        assert!(non_finite.angle_deg([1.0, 1.0]).is_none());
        assert!(CobbAngleMeasurement::from_points(
            [0.0, 0.0],
            [1.0, 0.0],
            [0.0, 0.0],
            [f64::INFINITY, 1.0],
        )
        .is_none());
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

    #[test]
    fn cross_ruler_axes_are_perpendicular_and_ticks_measure_mm_at_angles_with_non_square_spacing() {
        let spacing = [0.8, 0.6];
        for angle in [0.0, 45.0, 90.0] {
            let ruler = CrossRulerMeasurement::new([20.25, 13.5], angle).unwrap();
            let center = ruler.physical_point_at_mm(spacing, 0, 0.0);
            assert!((center[0] - pixel_to_physical(ruler.center, spacing)[0]).abs() < 1e-12);
            assert!((center[1] - pixel_to_physical(ruler.center, spacing)[1]).abs() < 1e-12);
            let d0 = cross_axis_direction(angle, 0);
            let d1 = cross_axis_direction(angle, 1);
            assert!((d0[0] * d1[0] + d0[1] * d1[1]).abs() < 1e-12);
            for axis in [0usize, 1usize] {
                let a = ruler.physical_point_at_mm(spacing, axis, 1.0);
                let b = ruler.physical_point_at_mm(spacing, axis, 2.0);
                let length = (b[0] - a[0]).hypot(b[1] - a[1]);
                assert!((length - 1.0).abs() < 1e-12, "angle {angle} axis {axis}");
                let origin = ruler.physical_point_at_mm(spacing, axis, 0.0);
                let d = [(a[0] - origin[0]), (a[1] - origin[1])];
                assert!((d[0].hypot(d[1]) - 1.0).abs() < 1e-12);
            }
        }
    }

    #[test]
    fn cross_ruler_move_rotate_keeps_center_and_clamps_inside_image() {
        let mut ruler = CrossRulerMeasurement::centered([10.0, 10.0], 32, 32).unwrap();
        assert_eq!(ruler.angle_deg, 0.0);
        assert!(ruler.rotate(-1.0, 1));
        assert_eq!(ruler.angle_deg, -1.0);
        assert!(ruler.rotate(1.0, 1));
        assert_eq!(ruler.angle_deg, 0.0);
        assert!(ruler.rotate(90.0, 1));
        assert_eq!(ruler.angle_deg, 90.0);
        let center = ruler.center;
        assert!(ruler.rotate(1.0, 1));
        assert_eq!(ruler.center, center);
        assert!(!ruler.move_center(-100.0, 0.0, 32, 32) || ruler.center[0] == 0.0);
        ruler.center = [1.0, 1.0];
        assert!(ruler.move_center(-50.0, -50.0, 32, 32));
        assert_eq!(ruler.center, [0.0, 0.0]);
        assert!(!ruler.move_center(-1.0, 0.0, 32, 32));
    }

    #[test]
    fn frame_limits_follow_rotated_axes_and_non_square_spacing() {
        let spacing = [0.5, 2.0];
        let mut ruler = CrossRulerMeasurement::new([4.5, 4.5], 90.0).unwrap();
        assert!(ruler.adjust_frame(0, 1000, spacing, 10, 10));
        assert!(ruler.adjust_frame(1, -1000, spacing, 10, 10));
        assert_eq!(ruler.frame_tenths, [25, -100]);
        assert!(!ruler.adjust_frame(0, 1, spacing, 10, 10));
        assert!(ruler.adjust_frame(0, -26, spacing, 10, 10));
        assert_eq!(ruler.frame_tenths, [-1, -100]);

        let mut diagonal = CrossRulerMeasurement::new([4.5, 4.5], 45.0).unwrap();
        assert!(diagonal.adjust_frame(0, 30, [1.0; 2], 10, 10));
        assert!(diagonal.adjust_frame(1, 100, [1.0; 2], 10, 10));
        assert_eq!(diagonal.frame_tenths, [30, 40]);
        assert!(diagonal.move_frame([0.0, 3.0], [1.0; 2], 10, 10));
        assert!(diagonal.center[1] < 4.6);
        assert_eq!(diagonal.frame_tenths, [30, 40]);
        assert!(!diagonal.rotate_frame(-1.0, 8, [1.0; 2], 10, 10));
        assert_eq!(diagonal.angle_deg, 45.0);
    }

    #[test]
    fn cross_ruler_tick_and_label_steps_follow_zoom_and_1_2_5_series() {
        // At 1 logical point per 0.01 mm, 0.5 mm is 50 points: label step 0.5.
        assert_eq!(cross_label_step_mm(0.01, 48.0), 0.5);
        assert_eq!(cross_tick_step_mm(0.5, 0.01, 8.0), 0.1);
        // 1 mm per point: 0.5 mm is 0.5 pt, 50 mm is 50 pt -> step 50.
        assert_eq!(cross_label_step_mm(1.0, 48.0), 50.0);
        assert_eq!(cross_subdivisions(50.0), 5.0);
        // Subdivided step is 10 points; for step 20 it is 5 points, so only
        // labelled ticks remain.
        assert_eq!(cross_tick_step_mm(50.0, 1.0, 8.0), 10.0);
        assert_eq!(cross_tick_step_mm(20.0, 1.0, 8.0), 20.0);
        // Huge mm per point above the last step falls back to 500.
        assert_eq!(cross_label_step_mm(1000.0, 48.0), 500.0);
        for step in CROSS_LABEL_STEPS_MM {
            assert!(cross_subdivisions(step) >= 4.0);
        }
    }
    #[test]
    fn ellipse_scale_factor_uses_percent_and_inverts_outward() {
        let plus = ellipse_scale_factor(1, 1, 10.0).unwrap();
        assert!((plus - 1.1).abs() < 1e-12);
        let minus = ellipse_scale_factor(-1, 1, 10.0).unwrap();
        assert!((minus - 1.0 / 1.1).abs() < 1e-12);
        assert!((plus * minus - 1.0).abs() < 1e-12);
        let repeated = ellipse_scale_factor(1, 3, 25.0).unwrap();
        assert!((repeated - 1.25_f64.powi(3)).abs() < 1e-12);
        let inverse = ellipse_scale_factor(-1, 3, 25.0).unwrap();
        assert!((repeated * inverse - 1.0).abs() < 1e-12);
        assert!(ellipse_scale_factor(1, 1, 1.0).is_some());
        assert!(ellipse_scale_factor(1, 1, 50.0).is_some());
        for (direction, steps, percent) in [
            (0, 1, 10.0),
            (1, 0, 10.0),
            (1, 1, 0.0),
            (1, 1, -5.0),
            (1, 1, f64::NAN),
            (1, 1, f64::INFINITY),
        ] {
            assert!(
                ellipse_scale_factor(direction, steps, percent).is_none(),
                "{direction}/{steps}/{percent}"
            );
        }
        // Away from bounds +/- with the configured percent are reversible.
        let mut ellipse = EllipseMeasurement::new([20.0, 20.0], [4.0, 2.0]).unwrap();
        let start = ellipse;
        assert!(ellipse.scale_radii(
            ellipse_scale_factor(1, 1, 25.0).unwrap(),
            [1.0, 1.0],
            64,
            64
        ));
        assert!(ellipse.scale_radii(
            ellipse_scale_factor(-1, 1, 25.0).unwrap(),
            [1.0, 1.0],
            64,
            64
        ));
        assert!((ellipse.radii_mm[0] - start.radii_mm[0]).abs() < 1e-9);
        assert!((ellipse.radii_mm[1] - start.radii_mm[1]).abs() < 1e-9);
        // Ten fractional 0.1-pixel moves keep the fractional position.
        let mut moving = EllipseMeasurement::new([32.0, 32.0], [2.0, 2.0]).unwrap();
        for _ in 0..10 {
            assert!(moving.move_center(-0.1, 0.0, [1.0, 1.0], 64, 64));
        }
        assert!(
            (moving.center[0] - 31.0).abs() < 1e-9,
            "{}",
            moving.center[0]
        );
        let mut resized = EllipseMeasurement::new([32.0, 32.0], [2.0, 2.0]).unwrap();
        for _ in 0..10 {
            assert!(resized.resize_width_mm(0.1, [1.0, 1.0], 64, 64));
        }
        assert!((resized.radii_mm[0] - 3.0).abs() < 1e-9);
        assert_eq!(resized.radii_mm[1], 2.0);
    }

    #[test]
    fn n11i0_ellipse_stats_exclude_masked_samples_and_mark_coverage() {
        let columns = 5usize;
        let rows = 5usize;
        let invalid =
            |x: usize, y: usize| (x == 3 && y == 2) || (x == 2 && y == 3) || (x == 4 && y == 4);
        let value = |x: usize, y: usize| match (x, y) {
            (2, 2) | (2, 1) => 0.0,
            (1, 2) | (1, 1) => -1000.0,
            (3, 2) => 5000.0,
            (2, 3) => f64::NAN,
            (4, 4) => 0.0,
            _ => 100.0,
        };
        let hu: Vec<f64> = (0..columns * rows)
            .map(|index| value(index % columns, index / columns))
            .collect();
        let mask = crate::frame::CoverageMask::from_validity(columns * rows, |index| {
            !invalid(index % columns, index / columns)
        })
        .expect("mask");
        let image = Image::new(columns, rows, [1.0, 1.0], hu.clone())
            .expect("image")
            .with_coverage(mask)
            .expect("mask");

        // Fully covered ellipse: identical to the unmasked image.
        let full = EllipseMeasurement::new([1.0, 1.0], [0.4, 0.4]).expect("ellipse");
        let full_stats = ellipse_stats(&image, &full);
        let unmasked = Image::new(columns, rows, [1.0, 1.0], hu).expect("unmasked");
        assert_eq!(full_stats, ellipse_stats(&unmasked, &full));
        assert_eq!(full_stats.count, 1);
        assert_eq!(full_stats.mean, Some(-1000.0));
        assert_eq!(full_stats.inside_pixels, 1);
        assert_eq!(full_stats.covered_pixels, 1);
        assert!(!full_stats.is_partial_coverage());
        assert!(!full_stats.has_no_coverage());

        // Partial ellipse: only the three covered pixel centers contribute.
        let partial = EllipseMeasurement::new([2.0, 2.0], [1.0, 1.0]).expect("ellipse");
        let stats = ellipse_stats(&image, &partial);
        assert_eq!(stats.inside_pixels, 5);
        assert_eq!(stats.covered_pixels, 3);
        assert!(stats.is_partial_coverage());
        assert_eq!(stats.count, 3);
        assert_eq!(stats.min, Some(-1000.0));
        assert_eq!(stats.max, Some(0.0));
        let mean = -1000.0 / 3.0;
        assert!((stats.mean.expect("mean") - mean).abs() < 1e-12);
        let sd = (2_000_000.0_f64 / 9.0).sqrt();
        assert!((stats.sd.expect("sd") - sd).abs() < 1e-12);
        assert!((stats.area_mm2 - std::f64::consts::PI).abs() < 1e-12);

        // Empty masked ellipse: no samples, no density, geometric area kept.
        let empty = EllipseMeasurement::new([4.0, 4.0], [0.4, 0.4]).expect("ellipse");
        let empty_stats = ellipse_stats(&image, &empty);
        assert_eq!(empty_stats.inside_pixels, 1);
        assert_eq!(empty_stats.covered_pixels, 0);
        assert!(empty_stats.has_no_coverage());
        assert!(!empty_stats.is_partial_coverage());
        assert_eq!(empty_stats.count, 0);
        assert_eq!(empty_stats.mean, None);
        assert_eq!(empty_stats.min, None);
        assert_eq!(empty_stats.max, None);
        assert_eq!(empty_stats.sd, None);
        assert!((empty_stats.area_mm2 - std::f64::consts::PI * 0.16).abs() < 1e-12);
    }
}
