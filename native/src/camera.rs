//! Image camera geometry independent of GPU and egui.
//!
//! The image is described in physical units (`display_width`/`display_height`
//! already include `PixelSpacing`). An independent camera keeps a single zoom
//! factor relative to the fit-to-viewport scale and the image point placed at
//! the viewport centre, so resizing the window keeps that point in the centre.
//! A linked camera stores an absolute physical scale in logical points per
//! millimetre instead, so window resize and grid expansion preserve the same
//! physical level and centre without accumulating a fit-relative zoom.

/// Smallest zoom relative to fit.
pub const MIN_ZOOM: f64 = 0.1;
/// Largest zoom relative to fit.
pub const MAX_ZOOM: f64 = 32.0;
/// Smallest physical screen scale of a linked view: logical points per mm.
pub const MIN_POINTS_PER_MM: f64 = 0.01;
/// Largest physical screen scale of a linked view: logical points per mm.
pub const MAX_POINTS_PER_MM: f64 = 100.0;
/// Keyboard zoom step in percent of the current scale: `1..=10`.
pub const KEYBOARD_ZOOM_MIN_PERCENT: u32 = 1;
pub const KEYBOARD_ZOOM_MAX_PERCENT: u32 = 10;
/// Default keyboard zoom step (2%).
pub const KEYBOARD_ZOOM_DEFAULT_PERCENT: u32 = 2;
/// Right-drag zoom sensitivity is independent of the keyboard percentage:
/// every 100 logical points of drag changes the scale by this base (0.9).
pub const DRAG_ZOOM_BASE: f64 = 0.9;
/// Vertical right-drag distance that equals one 10% absolute sensitivity step.
pub const DRAG_ZOOM_STEP_POINTS: f64 = 100.0;
/// Pan step in logical screen points per key press.
pub const PAN_STEP_POINTS: f64 = 24.0;

/// Identity of the frame series whose camera is currently active. A reset is
/// bound to a frame that was actually shown, never to a stale response/error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraKey {
    Synthetic,
    File(u64),
    Series { generation: u64, series: usize },
}

/// Screen rectangle in viewport-local logical points (origin top-left, y down).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenRect {
    pub min: [f64; 2],
    pub max: [f64; 2],
}

impl ScreenRect {
    pub fn width(&self) -> f64 {
        self.max[0] - self.min[0]
    }

    pub fn height(&self) -> f64 {
        self.max[1] - self.min[1]
    }

    pub fn center(&self) -> [f64; 2] {
        [
            (self.min[0] + self.max[0]) * 0.5,
            (self.min[1] + self.max[1]) * 0.5,
        ]
    }
}

/// Camera state separate from the replaceable image frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    zoom: f64,
    center: [f64; 2],
    /// Linked views use a common absolute physical scale instead of the
    /// fit-relative `zoom` field.
    fixed_scale: Option<f64>,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            center: [0.0, 0.0],
            fixed_scale: None,
        }
    }
}

fn valid_size(width: f64, height: f64) -> bool {
    width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0
}

fn valid_point(point: [f64; 2]) -> bool {
    point[0].is_finite() && point[1].is_finite()
}

fn zoom_factor_for(direction: i32, steps: u32, step_percent: u32) -> f64 {
    if steps == 0 || direction == 0 {
        return 1.0;
    }
    let percent = step_percent.clamp(KEYBOARD_ZOOM_MIN_PERCENT, KEYBOARD_ZOOM_MAX_PERCENT);
    let base = 1.0 - f64::from(percent) / 100.0;
    let exponent = f64::from(steps);
    if direction > 0 {
        (1.0 / base).powf(exponent)
    } else {
        base.powf(exponent)
    }
}

/// Geometric factor for one or more keyboard zoom gesture steps at
/// `step_percent` percent: `b = 1 - p/100`, zoom-in is `b^-steps`, zoom-out
/// `b^steps`. Positive direction zooms in, negative zooms out.
pub fn zoom_factor(direction: i32, steps: u32, step_percent: u32) -> f64 {
    zoom_factor_for(direction, steps, step_percent)
}

/// Factor for a vertical right-button drag: upward (negative delta) zooms in,
/// downward zooms out. Non-finite input is neutral. Deliberately uses the
/// fixed `DRAG_ZOOM_BASE` and never the keyboard step setting.
pub fn drag_zoom_factor(vertical_delta_points: f64) -> f64 {
    if !vertical_delta_points.is_finite() {
        return 1.0;
    }
    let steps = -vertical_delta_points / DRAG_ZOOM_STEP_POINTS;
    (1.0 / DRAG_ZOOM_BASE).powf(steps)
}

impl Camera {
    /// Fit the whole image into the viewport, centred, with zoom 1.
    pub fn fit(image_width: f64, image_height: f64) -> Self {
        let mut camera = Self::default();
        camera.reset_fit(image_width, image_height);
        camera
    }

    pub fn reset_fit(&mut self, image_width: f64, image_height: f64) {
        self.zoom = 1.0;
        self.fixed_scale = None;
        if valid_size(image_width, image_height) {
            self.center = [image_width * 0.5, image_height * 0.5];
        } else {
            self.center = [0.0, 0.0];
        }
    }

    /// Camera with an absolute physical scale (logical points per mm) and an
    /// image point at the viewport centre. Invalid input is rejected.
    pub fn physical(
        center: [f64; 2],
        points_per_mm: f64,
        image_width: f64,
        image_height: f64,
    ) -> Option<Self> {
        if !valid_point(center)
            || !valid_size(image_width, image_height)
            || !points_per_mm.is_finite()
            || points_per_mm <= 0.0
        {
            return None;
        }
        let mut camera = Self {
            zoom: 1.0,
            center,
            fixed_scale: Some(points_per_mm.clamp(MIN_POINTS_PER_MM, MAX_POINTS_PER_MM)),
        };
        camera.clamp_center(image_width, image_height);
        Some(camera)
    }

    /// Absolute physical scale when the camera is linked, otherwise None.
    pub fn physical_scale(&self) -> Option<f64> {
        self.fixed_scale
    }

    pub fn zoom(&self) -> f64 {
        self.zoom
    }

    /// Image point (in physical units) placed at the viewport centre.
    pub fn center(&self) -> [f64; 2] {
        self.center
    }

    /// Uniform fit-to-viewport scale in logical points per physical unit.
    pub fn fit_scale(
        viewport_width: f64,
        viewport_height: f64,
        image_width: f64,
        image_height: f64,
    ) -> Option<f64> {
        if !valid_size(viewport_width, viewport_height) || !valid_size(image_width, image_height) {
            return None;
        }
        let scale = (viewport_width / image_width).min(viewport_height / image_height);
        (scale.is_finite() && scale > 0.0).then_some(scale)
    }

    /// Current screen scale: fit scale times relative zoom.
    pub fn scale(
        &self,
        viewport_width: f64,
        viewport_height: f64,
        image_width: f64,
        image_height: f64,
    ) -> Option<f64> {
        let fit = Self::fit_scale(viewport_width, viewport_height, image_width, image_height)?;
        if let Some(scale) = self
            .fixed_scale
            .filter(|scale| scale.is_finite() && *scale > 0.0)
        {
            return Some(scale);
        }
        let zoom = if self.zoom.is_finite() {
            self.zoom.clamp(MIN_ZOOM, MAX_ZOOM)
        } else {
            1.0
        };
        let scale = fit * zoom;
        (scale.is_finite() && scale > 0.0).then_some(scale)
    }

    /// Full image rectangle in viewport-local points. It can extend beyond the
    /// viewport when zoomed or panned; the painter clips to the viewport.
    pub fn screen_rect(
        &self,
        viewport_width: f64,
        viewport_height: f64,
        image_width: f64,
        image_height: f64,
    ) -> Option<ScreenRect> {
        if !valid_size(image_width, image_height) || !valid_point(self.center) {
            return None;
        }
        let scale = self.scale(viewport_width, viewport_height, image_width, image_height)?;
        let min = [
            viewport_width * 0.5 - self.center[0] * scale,
            viewport_height * 0.5 - self.center[1] * scale,
        ];
        let max = [min[0] + image_width * scale, min[1] + image_height * scale];
        if min[0].is_finite() && min[1].is_finite() && max[0].is_finite() && max[1].is_finite() {
            Some(ScreenRect { min, max })
        } else {
            None
        }
    }

    /// Image point under a viewport-local point.
    pub fn image_point_at(
        &self,
        viewport_point: [f64; 2],
        viewport_width: f64,
        viewport_height: f64,
        image_width: f64,
        image_height: f64,
    ) -> Option<[f64; 2]> {
        if !valid_point(viewport_point) || !valid_point(self.center) {
            return None;
        }
        let scale = self.scale(viewport_width, viewport_height, image_width, image_height)?;
        let point = [
            self.center[0] + (viewport_point[0] - viewport_width * 0.5) / scale,
            self.center[1] + (viewport_point[1] - viewport_height * 0.5) / scale,
        ];
        valid_point(point).then_some(point)
    }

    /// Viewport-local point where an image point is drawn.
    pub fn viewport_point_of(
        &self,
        image_point: [f64; 2],
        viewport_width: f64,
        viewport_height: f64,
        image_width: f64,
        image_height: f64,
    ) -> Option<[f64; 2]> {
        if !valid_point(image_point) || !valid_point(self.center) {
            return None;
        }
        let scale = self.scale(viewport_width, viewport_height, image_width, image_height)?;
        let point = [
            viewport_width * 0.5 + (image_point[0] - self.center[0]) * scale,
            viewport_height * 0.5 + (image_point[1] - self.center[1]) * scale,
        ];
        valid_point(point).then_some(point)
    }

    fn clamp_center(&mut self, image_width: f64, image_height: f64) {
        if !valid_point(self.center) {
            self.center = [image_width * 0.5, image_height * 0.5];
        }
        // The viewport centre never leaves the image, so the image can never
        // be panned completely out of view.
        self.center[0] = self.center[0].clamp(0.0, image_width);
        self.center[1] = self.center[1].clamp(0.0, image_height);
    }

    /// Zoom by a positive factor around a viewport-local anchor. The image
    /// point under the anchor stays put, also when the zoom limit is reached;
    /// only the pan-bound correction at an image edge can move it afterwards.
    pub fn zoom_by_factor(
        &mut self,
        factor: f64,
        image_width: f64,
        image_height: f64,
        viewport_width: f64,
        viewport_height: f64,
        anchor: [f64; 2],
    ) -> bool {
        if !factor.is_finite()
            || factor <= 0.0
            || !valid_point(anchor)
            || !valid_size(image_width, image_height)
            || !valid_point(self.center)
        {
            return false;
        }
        let fit = Self::fit_scale(viewport_width, viewport_height, image_width, image_height);
        let (old_scale, new_scale, fixed) = if let Some(scale) = self
            .fixed_scale
            .filter(|scale| scale.is_finite() && *scale > 0.0)
        {
            if fit.is_none() {
                return false;
            }
            let new_scale = (scale * factor).clamp(MIN_POINTS_PER_MM, MAX_POINTS_PER_MM);
            if new_scale == scale {
                return false;
            }
            (scale, new_scale, true)
        } else {
            let Some(fit) = fit else {
                return false;
            };
            let old_zoom = if self.zoom.is_finite() {
                self.zoom.clamp(MIN_ZOOM, MAX_ZOOM)
            } else {
                1.0
            };
            let new_zoom = (old_zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
            if new_zoom == old_zoom {
                return false;
            }
            (fit * old_zoom, fit * new_zoom, false)
        };
        let offset = [
            anchor[0] - viewport_width * 0.5,
            anchor[1] - viewport_height * 0.5,
        ];
        let image_anchor = [
            self.center[0] + offset[0] / old_scale,
            self.center[1] + offset[1] / old_scale,
        ];
        if !valid_point(image_anchor) {
            return false;
        }
        let old_center = self.center;
        let old_zoom = self.zoom;
        let old_fixed_scale = self.fixed_scale;
        if fixed {
            self.fixed_scale = Some(new_scale);
        } else {
            self.zoom = new_scale / fit.expect("independent camera has fit");
        }
        self.center = [
            image_anchor[0] - offset[0] / new_scale,
            image_anchor[1] - offset[1] / new_scale,
        ];
        self.clamp_center(image_width, image_height);
        self.zoom != old_zoom || self.fixed_scale != old_fixed_scale || self.center != old_center
    }

    /// Zoom by keyboard gesture steps around a viewport-local anchor.
    pub fn zoom_by_steps(
        &mut self,
        direction: i32,
        steps: u32,
        step_percent: u32,
        image_width: f64,
        image_height: f64,
        viewport_width: f64,
        viewport_height: f64,
        anchor: [f64; 2],
    ) -> bool {
        self.zoom_by_factor(
            zoom_factor_for(direction, steps, step_percent),
            image_width,
            image_height,
            viewport_width,
            viewport_height,
            anchor,
        )
    }

    /// Move the image by a screen delta in logical points, independent of zoom.
    pub fn pan_by_points(
        &mut self,
        dx_points: f64,
        dy_points: f64,
        image_width: f64,
        image_height: f64,
        viewport_width: f64,
        viewport_height: f64,
    ) -> bool {
        if !dx_points.is_finite()
            || !dy_points.is_finite()
            || !valid_size(image_width, image_height)
            || !valid_point(self.center)
        {
            return false;
        }
        let Some(scale) = self.scale(viewport_width, viewport_height, image_width, image_height)
        else {
            return false;
        };
        let old_center = self.center;
        self.center = [
            self.center[0] - dx_points / scale,
            self.center[1] - dy_points / scale,
        ];
        self.clamp_center(image_width, image_height);
        self.center != old_center
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, eps: f64) -> bool {
        (a - b).abs() <= eps
    }

    fn close_point(a: [f64; 2], b: [f64; 2], eps: f64) -> bool {
        close(a[0], b[0], eps) && close(a[1], b[1], eps)
    }

    #[test]
    fn fit_preserves_non_square_pixel_aspect_ratio_three_quarters() {
        // 300 wide by 400 high physical units (ratio 0.75) in an 800x600 view.
        let camera = Camera::fit(300.0, 400.0);
        let rect = camera
            .screen_rect(800.0, 600.0, 300.0, 400.0)
            .expect("valid viewport");
        let fit = Camera::fit_scale(800.0, 600.0, 300.0, 400.0).unwrap();
        assert!(close(fit, 1.5, 1e-12));
        assert!(close(rect.width(), 450.0, 1e-9));
        assert!(close(rect.height(), 600.0, 1e-9));
        assert!(close(rect.width() / rect.height(), 0.75, 1e-9));
        assert!(close_point(rect.center(), [400.0, 300.0], 1e-9));
        assert!(close_point(rect.min, [175.0, 0.0], 1e-9));
        assert!(close_point(rect.max, [625.0, 600.0], 1e-9));
    }

    #[test]
    fn fit_with_wide_image_uses_single_uniform_scale() {
        // 400 wide by 100 high (ratio 4) in a 600x600 view.
        let camera = Camera::fit(400.0, 100.0);
        let rect = camera.screen_rect(600.0, 600.0, 400.0, 100.0).unwrap();
        assert!(close(rect.width(), 600.0, 1e-9));
        assert!(close(rect.height(), 150.0, 1e-9));
        assert!(close_point(rect.center(), [300.0, 300.0], 1e-9));
    }

    #[test]
    fn center_and_offset_anchor_survive_reversible_zoom() {
        let image = (1000.0, 800.0);
        let view = (800.0, 600.0);
        let mut camera = Camera::fit(image.0, image.1);

        // Pan the image right and down; the image point under the centre moves.
        assert!(camera.pan_by_points(40.0, 60.0, image.0, image.1, view.0, view.1));
        let center_before = camera.center();
        let anchor = [610.0, 170.0];
        // Keyboard zoom about the viewport centre keeps the centre point.
        assert!(camera.zoom_by_steps(
            1,
            1,
            KEYBOARD_ZOOM_DEFAULT_PERCENT,
            image.0,
            image.1,
            view.0,
            view.1,
            [view.0 * 0.5, view.1 * 0.5,]
        ));
        assert!(close_point(camera.center(), center_before, 1e-9));

        // Offset-anchor zoom keeps the image point under that anchor.
        let zoomed_once = camera;
        let image_under_anchor = camera
            .image_point_at(anchor, view.0, view.1, image.0, image.1)
            .unwrap();
        assert!(camera.zoom_by_factor(1.25, image.0, image.1, view.0, view.1, anchor));
        let after_in = camera
            .image_point_at(anchor, view.0, view.1, image.0, image.1)
            .unwrap();
        assert!(close_point(after_in, image_under_anchor, 1e-9));

        // Reversing the offset zoom returns to the previous camera.
        assert!(camera.zoom_by_factor(0.8, image.0, image.1, view.0, view.1, anchor));
        assert!(close_point(camera.center(), zoomed_once.center(), 1e-9));
        assert!(close(camera.zoom(), zoomed_once.zoom(), 1e-12));

        // Reversing the first zoom returns to the fit zoom and centre.
        assert!(camera.zoom_by_steps(
            -1,
            1,
            KEYBOARD_ZOOM_DEFAULT_PERCENT,
            image.0,
            image.1,
            view.0,
            view.1,
            [view.0 * 0.5, view.1 * 0.5,]
        ));
        assert!(close(camera.zoom(), 1.0, 1e-12));
    }

    #[test]
    fn keyboard_zoom_directions_are_reciprocal_and_centred() {
        let image = (300.0, 400.0);
        let view = (800.0, 600.0);
        let mut camera = Camera::fit(image.0, image.1);
        let known = camera.center();
        let base = 1.0 - f64::from(KEYBOARD_ZOOM_DEFAULT_PERCENT) / 100.0;
        assert!(camera.zoom_by_steps(
            1,
            1,
            KEYBOARD_ZOOM_DEFAULT_PERCENT,
            image.0,
            image.1,
            view.0,
            view.1,
            [400.0, 300.0]
        ));
        assert!(close(camera.zoom(), 1.0 / base, 1e-12));
        assert!(close_point(camera.center(), known, 1e-9));
        assert!(camera.zoom_by_steps(
            -1,
            1,
            KEYBOARD_ZOOM_DEFAULT_PERCENT,
            image.0,
            image.1,
            view.0,
            view.1,
            [400.0, 300.0]
        ));
        assert!(close(camera.zoom(), 1.0, 1e-12));
        assert!(close_point(camera.center(), known, 1e-9));
        assert!(close(
            zoom_factor(1, 2, KEYBOARD_ZOOM_DEFAULT_PERCENT),
            (1.0 / base).powi(2),
            1e-12
        ));
        assert!(close(
            zoom_factor(-1, 2, KEYBOARD_ZOOM_DEFAULT_PERCENT),
            base.powi(2),
            1e-12
        ));
    }

    #[test]
    fn zoom_limits_keep_anchor_and_stay_finite() {
        let image = (1000.0, 1000.0);
        let view = (500.0, 500.0);
        let anchor = [100.0, 100.0];

        let mut high = Camera::fit(image.0, image.1);
        high.zoom = 31.0;
        let before = high
            .image_point_at(anchor, view.0, view.1, image.0, image.1)
            .unwrap();
        assert!(high.zoom_by_factor(2.0, image.0, image.1, view.0, view.1, anchor));
        assert!(close(high.zoom(), MAX_ZOOM, 1e-12));
        let after = high
            .image_point_at(anchor, view.0, view.1, image.0, image.1)
            .unwrap();
        assert!(
            close_point(before, after, 1e-9),
            "anchor preserved at zoom limit"
        );
        assert!(!high.zoom_by_factor(2.0, image.0, image.1, view.0, view.1, anchor));

        let mut low = Camera::fit(image.0, image.1);
        low.zoom = 0.11;
        let anchor = [450.0, 450.0];
        let before = low
            .image_point_at(anchor, view.0, view.1, image.0, image.1)
            .unwrap();
        assert!(low.zoom_by_factor(0.1, image.0, image.1, view.0, view.1, anchor));
        assert!(close(low.zoom(), MIN_ZOOM, 1e-12));
        let after = low
            .image_point_at(anchor, view.0, view.1, image.0, image.1)
            .unwrap();
        assert!(
            close_point(before, after, 1e-9),
            "anchor preserved at min zoom"
        );

        // Bad factors and anchors do nothing and never produce NaN/Inf.
        let snapshot = low;
        assert!(!low.zoom_by_factor(f64::NAN, image.0, image.1, view.0, view.1, anchor));
        assert!(!low.zoom_by_factor(0.0, image.0, image.1, view.0, view.1, anchor));
        assert!(!low.zoom_by_factor(f64::INFINITY, image.0, image.1, view.0, view.1, anchor));
        assert!(!low.zoom_by_factor(2.0, image.0, image.1, view.0, view.1, [f64::NAN, 0.0]));
        assert_eq!(low, snapshot);
    }

    #[test]
    fn pan_directions_move_image_with_screen_points_and_limits() {
        let image = (1000.0, 1000.0);
        let view = (400.0, 400.0);
        let mut camera = Camera::fit(image.0, image.1);
        let initial = camera
            .screen_rect(view.0, view.1, image.0, image.1)
            .unwrap();

        // Panning image right/down by 24 points moves the rect by exactly 24.
        assert!(camera.pan_by_points(
            PAN_STEP_POINTS,
            PAN_STEP_POINTS,
            image.0,
            image.1,
            view.0,
            view.1
        ));
        let moved = camera
            .screen_rect(view.0, view.1, image.0, image.1)
            .unwrap();
        assert!(close(moved.min[0], initial.min[0] + 24.0, 1e-9));
        assert!(close(moved.min[1], initial.min[1] + 24.0, 1e-9));

        // Zoomed in, the same 24-point pan still moves the image by 24 points.
        assert!(camera.zoom_by_steps(
            1,
            3,
            KEYBOARD_ZOOM_DEFAULT_PERCENT,
            image.0,
            image.1,
            view.0,
            view.1,
            [200.0, 200.0]
        ));
        let before = camera
            .screen_rect(view.0, view.1, image.0, image.1)
            .unwrap();
        assert!(camera.pan_by_points(-PAN_STEP_POINTS, 0.0, image.0, image.1, view.0, view.1));
        let after = camera
            .screen_rect(view.0, view.1, image.0, image.1)
            .unwrap();
        assert!(close(after.min[0], before.min[0] - 24.0, 1e-9));

        // Huge pan is clamped so the image is never completely lost.
        assert!(camera.pan_by_points(1.0e9, 1.0e9, image.0, image.1, view.0, view.1));
        assert_eq!(camera.center(), [0.0, 0.0]);
        let clamped = camera
            .screen_rect(view.0, view.1, image.0, image.1)
            .unwrap();
        assert!(clamped.min[0] <= view.0 * 0.5 + 1e-9);
        assert!(clamped.max[0] >= view.0 * 0.5 - 1e-9);
        assert!(clamped.max[1] >= view.1 * 0.5 - 1e-9);
        assert!(!camera.pan_by_points(10.0, 0.0, image.0, image.1, view.0, view.1));
        assert!(!camera.pan_by_points(f64::NAN, 0.0, image.0, image.1, view.0, view.1));
    }

    #[test]
    fn resize_keeps_relative_zoom_and_image_point_at_centre() {
        let image = (1000.0, 500.0);
        let old_view = (800.0, 600.0);
        let mut camera = Camera::fit(image.0, image.1);
        assert!(camera.zoom_by_factor(
            2.0,
            image.0,
            image.1,
            old_view.0,
            old_view.1,
            [200.0, 150.0]
        ));
        assert!(camera.pan_by_points(55.0, -35.0, image.0, image.1, old_view.0, old_view.1));
        let center_point = camera.center();
        assert!(close_point(
            camera
                .image_point_at(
                    [old_view.0 * 0.5, old_view.1 * 0.5],
                    old_view.0,
                    old_view.1,
                    image.0,
                    image.1
                )
                .unwrap(),
            center_point,
            1e-9
        ));

        let new_view = (1000.0, 520.0);
        assert_eq!(camera.center(), center_point);
        assert!(close(camera.zoom(), 2.0, 1e-12));
        let center_after = camera
            .image_point_at(
                [new_view.0 * 0.5, new_view.1 * 0.5],
                new_view.0,
                new_view.1,
                image.0,
                image.1,
            )
            .unwrap();
        assert!(close_point(center_after, center_point, 1e-9));
        let rect = camera
            .screen_rect(new_view.0, new_view.1, image.0, image.1)
            .unwrap();
        assert!(close_point(
            camera
                .viewport_point_of(center_point, new_view.0, new_view.1, image.0, image.1)
                .unwrap(),
            [new_view.0 * 0.5, new_view.1 * 0.5],
            1e-9
        ));
        // Scale is relative to the new fit, not an absolute pixel scale.
        let new_fit = Camera::fit_scale(new_view.0, new_view.1, image.0, image.1).unwrap();
        assert!(close(rect.width(), image.0 * new_fit * 2.0, 1e-9));
    }

    #[test]
    fn zero_sizes_are_rejected_without_panicking() {
        let mut camera = Camera::fit(1000.0, 1000.0);
        let snapshot = camera;
        assert!(Camera::fit_scale(0.0, 100.0, 10.0, 10.0).is_none());
        assert!(Camera::fit_scale(100.0, 0.0, 10.0, 10.0).is_none());
        assert!(Camera::fit_scale(100.0, 100.0, 0.0, 10.0).is_none());
        assert!(Camera::fit_scale(f64::NAN, 100.0, 10.0, 10.0).is_none());
        assert!(camera.screen_rect(0.0, 100.0, 1000.0, 1000.0).is_none());
        assert!(camera
            .image_point_at([0.0, 0.0], 0.0, 100.0, 1000.0, 1000.0)
            .is_none());
        assert!(!camera.zoom_by_factor(1.1, 1000.0, 1000.0, 0.0, 100.0, [0.0, 0.0]));
        assert!(!camera.pan_by_points(10.0, 0.0, 1000.0, 1000.0, 0.0, 100.0));
        assert_eq!(camera, snapshot);
    }

    #[test]
    fn keyboard_zoom_percent_values_are_numeric_and_reversible() {
        let image = (1000.0, 800.0);
        let view = (800.0, 600.0);
        for percent in [KEYBOARD_ZOOM_MIN_PERCENT, 2, KEYBOARD_ZOOM_MAX_PERCENT] {
            let base = 1.0 - f64::from(percent) / 100.0;
            let in_factor = zoom_factor(1, 1, percent);
            let out_factor = zoom_factor(-1, 1, percent);
            assert!(in_factor > 1.0, "{percent}% zooms in");
            assert!(out_factor < 1.0, "{percent}% zooms out");
            assert!(close(in_factor, 1.0 / base, 1e-12));
            assert!(close(out_factor, base, 1e-12));
            assert!(close(in_factor * out_factor, 1.0, 1e-12));

            let mut camera = Camera::fit(image.0, image.1);
            let known = camera.center();
            assert!(camera.zoom_by_steps(
                1,
                1,
                percent,
                image.0,
                image.1,
                view.0,
                view.1,
                [view.0 * 0.5, view.1 * 0.5]
            ));
            assert!(close(camera.zoom(), in_factor, 1e-12));
            assert!(close_point(camera.center(), known, 1e-9));
            assert!(camera.zoom_by_steps(
                -1,
                1,
                percent,
                image.0,
                image.1,
                view.0,
                view.1,
                [view.0 * 0.5, view.1 * 0.5]
            ));
            assert!(close(camera.zoom(), 1.0, 1e-12));
            assert!(close_point(camera.center(), known, 1e-9));
        }
        // 10% equals the historical 0.9 base.
        assert!(close(zoom_factor(1, 1, 10), 1.0 / 0.9, 1e-12));
        assert!(close(zoom_factor(-1, 1, 10), 0.9, 1e-12));
    }

    #[test]
    fn several_keyboard_steps_equal_one_coalesced_step() {
        let image = (1000.0, 800.0);
        let view = (800.0, 600.0);
        let anchor = [view.0 * 0.5, view.1 * 0.5];
        for percent in [1, 2, 5, 10] {
            for direction in [1, -1] {
                let one = zoom_factor(direction, 1, percent);
                let combined = zoom_factor(direction, 7, percent);
                assert!(close(combined, one.powi(7), 1e-12));

                let mut single = Camera::fit(image.0, image.1);
                for _ in 0..7 {
                    assert!(single.zoom_by_steps(
                        direction, 1, percent, image.0, image.1, view.0, view.1, anchor
                    ));
                }
                let mut coalesced = Camera::fit(image.0, image.1);
                assert!(coalesced.zoom_by_steps(
                    direction, 7, percent, image.0, image.1, view.0, view.1, anchor
                ));
                assert!(close(single.zoom(), coalesced.zoom(), 1e-10));
                assert!(close_point(single.center(), coalesced.center(), 1e-9));
            }
        }
    }

    #[test]
    fn keyboard_percent_does_not_scale_anchor_or_pointer_zoom() {
        let image = (1000.0, 800.0);
        let view = (800.0, 600.0);
        let anchor = [610.0, 170.0];
        for percent in [1, 2, 10] {
            let mut camera = Camera::fit(image.0, image.1);
            assert!(camera.pan_by_points(25.0, -35.0, image.0, image.1, view.0, view.1));
            let image_under_anchor = camera
                .image_point_at(anchor, view.0, view.1, image.0, image.1)
                .unwrap();
            assert!(camera.zoom_by_steps(1, 1, percent, image.0, image.1, view.0, view.1, anchor));
            let after = camera
                .image_point_at(anchor, view.0, view.1, image.0, image.1)
                .unwrap();
            assert!(close_point(after, image_under_anchor, 1e-9));
        }
        // Pointer drag remains the fixed 0.9 per 100 points regardless of p.
        assert!(close(drag_zoom_factor(-100.0), 1.0 / 0.9, 1e-12));
        assert!(close(drag_zoom_factor(100.0), 0.9, 1e-12));
    }

    #[test]
    fn drag_zoom_factor_sign_and_non_finite_guard() {
        assert!(drag_zoom_factor(-100.0) > 1.0);
        assert!(drag_zoom_factor(100.0) < 1.0);
        assert!(close(drag_zoom_factor(0.0), 1.0, 1e-12));
        assert!(close(drag_zoom_factor(-100.0), 1.0 / DRAG_ZOOM_BASE, 1e-12));
        assert!(close(drag_zoom_factor(100.0), DRAG_ZOOM_BASE, 1e-12));
        assert_eq!(drag_zoom_factor(f64::NAN), 1.0);
        assert_eq!(drag_zoom_factor(f64::INFINITY), 1.0);
    }

    #[test]
    fn physical_camera_keeps_scale_and_center_across_resize_and_zoom_bounds() {
        let image = (400.0, 300.0);
        let old_view = (800.0, 600.0);
        let new_view = (300.0, 900.0);
        let mut camera =
            Camera::physical([123.0, 77.0], 5.0, image.0, image.1).expect("physical camera");
        assert_eq!(camera.physical_scale(), Some(5.0));
        assert!(close(
            camera
                .scale(old_view.0, old_view.1, image.0, image.1)
                .unwrap(),
            5.0,
            1e-12
        ));
        // Resize preserves the absolute points-per-mm scale and centre.
        assert!(close(
            camera
                .scale(new_view.0, new_view.1, image.0, image.1)
                .unwrap(),
            5.0,
            1e-12
        ));
        assert!(close_point(camera.center(), [123.0, 77.0], 1e-12));
        let center_at = camera
            .image_point_at(
                [new_view.0 * 0.5, new_view.1 * 0.5],
                new_view.0,
                new_view.1,
                image.0,
                image.1,
            )
            .unwrap();
        assert!(close_point(center_at, [123.0, 77.0], 1e-9));

        // Anchor zoom keeps the image point and clamps to the common bounds.
        let anchor = [120.0, 240.0];
        let before = camera
            .image_point_at(anchor, new_view.0, new_view.1, image.0, image.1)
            .unwrap();
        assert!(camera.zoom_by_factor(2.0, image.0, image.1, new_view.0, new_view.1, anchor));
        assert_eq!(camera.physical_scale(), Some(10.0));
        let after = camera
            .image_point_at(anchor, new_view.0, new_view.1, image.0, image.1)
            .unwrap();
        assert!(close_point(after, before, 1e-9));
        assert!(camera.zoom_by_factor(1.0e9, image.0, image.1, new_view.0, new_view.1, anchor));
        assert_eq!(camera.physical_scale(), Some(MAX_POINTS_PER_MM));
        assert!(!camera.zoom_by_factor(2.0, image.0, image.1, new_view.0, new_view.1, anchor));
        assert!(camera.zoom_by_factor(1.0e-12, image.0, image.1, new_view.0, new_view.1, anchor));
        assert_eq!(camera.physical_scale(), Some(MIN_POINTS_PER_MM));

        // An independent reset returns to the fit-relative mode.
        camera.reset_fit(image.0, image.1);
        assert_eq!(camera.physical_scale(), None);
        assert_eq!(camera.zoom(), 1.0);
        assert!(close_point(camera.center(), [200.0, 150.0], 1e-12));
    }
}
