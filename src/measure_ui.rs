//! Measurement overlay drawing and tool handling for the binary.
//! Pure geometry lives in `kddv_native::measure`.

use super::*;
use kddv_native::label;

pub(super) const ZOOM_FRAME_COLOR: egui::Color32 = egui::Color32::from_rgb(250, 192, 56);
// Temporary measurement mode frame and overlay colours.
pub(super) const TOOL_FRAME_COLOR: egui::Color32 = egui::Color32::from_rgb(190, 140, 255);
pub(super) const MEASURE_LINE_COLOR: egui::Color32 = egui::Color32::from_rgb(255, 184, 77);
pub(super) const MEASURE_FIXED_COLOR: egui::Color32 = egui::Color32::from_rgb(255, 209, 137);
pub(super) const MEASURE_ACTIVE_COLOR: egui::Color32 = egui::Color32::from_rgb(255, 228, 150);
pub(super) const MEASURE_MARKER_RADIUS: f32 = 4.0;
pub(super) const MEASURE_HIT_RADIUS: f32 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ToolDragState {
    LineEndpoint,
    CobbEndpoint {
        previous: CobbAngleDraft,
    },
    CenterMove {
        start_center: [f64; 2],
        start_pixel: [f64; 2],
    },
    EllipseResizeWidth,
    EllipseResizeHeight,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum EllipseHandle {
    Width,
    Height,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct EllipseCacheKey {
    pub(super) frame: FrameKey,
    pub(super) center_bits: [u64; 2],
    pub(super) radii_bits: [u64; 2],
}

impl EllipseCacheKey {
    pub(super) fn new(frame: FrameKey, ellipse: EllipseMeasurement) -> Self {
        Self {
            frame,
            center_bits: [ellipse.center[0].to_bits(), ellipse.center[1].to_bits()],
            radii_bits: [ellipse.radii_mm[0].to_bits(), ellipse.radii_mm[1].to_bits()],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ToolKind {
    Ruler,
    Ellipse,
    CrossRuler,
    CobbAngle,
}

/// Two independent Cobb lines being drawn or edited on one shown plane.
/// Missing lines are `None`; the order of lines and endpoints is not fixed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct CobbAngleDraft {
    pub(super) lines: [Option<LineMeasurement>; 2],
    pub(super) active_line: usize,
    pub(super) active_end: usize,
}

impl CobbAngleDraft {
    pub(super) fn pending() -> Self {
        Self {
            lines: [None, None],
            active_line: 0,
            active_end: 1,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.lines.iter().all(Option::is_none)
    }

    pub(super) fn both_lines(&self) -> bool {
        self.lines.iter().all(Option::is_some)
    }

    pub(super) fn missing_line_index(&self) -> Option<usize> {
        self.lines.iter().position(Option::is_none)
    }

    pub(super) fn current_line(&self) -> Option<LineMeasurement> {
        self.lines.get(self.active_line).copied().flatten()
    }

    pub(super) fn current_point(&self) -> Option<[f64; 2]> {
        let line = self.current_line()?;
        Some(if self.active_end == 0 { line.a } else { line.b })
    }

    pub(super) fn begin_line(&mut self, index: usize, point: [f64; 2]) {
        if index < 2 {
            self.lines[index] = Some(LineMeasurement { a: point, b: point });
            self.active_line = index;
            self.active_end = 1;
        }
    }

    pub(super) fn set_active_point(
        &mut self,
        point: [f64; 2],
        columns: usize,
        rows: usize,
    ) -> bool {
        if !point.iter().all(|value| value.is_finite()) {
            return false;
        }
        let point = measure::clamp_pixel(point, columns, rows);
        let Some(slot) = self.lines.get_mut(self.active_line) else {
            return false;
        };
        let Some(line) = slot.as_mut() else {
            return false;
        };
        let target = if self.active_end == 0 {
            &mut line.a
        } else {
            &mut line.b
        };
        if *target == point {
            return false;
        }
        *target = point;
        true
    }

    pub(super) fn switch_end(&mut self) -> bool {
        if self.is_empty() {
            return false;
        }
        let next = (self.active_line * 2 + self.active_end + 1) % 4;
        self.active_line = next / 2;
        self.active_end = next % 2;
        true
    }

    pub(super) fn measurement(&self) -> Option<CobbAngleMeasurement> {
        let first = self.lines[0]?;
        let second = self.lines[1]?;
        CobbAngleMeasurement::new([first, second])
    }

    pub(super) fn anchor_point(&self) -> Option<[f64; 2]> {
        if let Some(line) = self.current_line() {
            Some(line.midpoint())
        } else {
            self.lines
                .iter()
                .flatten()
                .next()
                .map(LineMeasurement::midpoint)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ToolDraft {
    /// Shift+D armed on this frame: waiting for the first point, with no
    /// line, markers, length or zoom anchor yet.
    RulerPending,
    Ruler(LineDraft),
    Ellipse(EllipseMeasurement),
    CrossRuler(CrossRulerMeasurement),
    CobbAngle(CobbAngleDraft),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ActiveTool {
    pub(super) key: FrameKey,
    pub(super) kind: ToolKind,
    pub(super) draft: ToolDraft,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ToolCommand {
    Ruler,
    Ellipse,
    CrossRuler,
    CobbAngle,
}

#[derive(Clone, Debug)]
pub(super) struct OverlayMeasurement {
    pub(super) measurement: Measurement,
    pub(super) ellipse_stats: Option<EllipseStats>,
}

#[derive(Clone, Debug)]
pub(super) struct OverlayDraft {
    pub(super) kind: ToolKind,
    pub(super) draft: ToolDraft,
    pub(super) ellipse_stats: Option<EllipseStats>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct ToolOverlay {
    pub(super) fixed: Vec<OverlayMeasurement>,
    pub(super) draft: Option<OverlayDraft>,
    pub(super) density: DensityMetrics,
    pub(super) colors: settings::MeasurementColors,
    pub(super) interpolated: bool,
}

pub(super) const INTERPOLATED_DENSITY_NOTE: &str = "интерп. срез";

pub(super) fn measurement_color(
    kind: ToolKind,
    draft: bool,
    colors: settings::MeasurementColors,
) -> egui::Color32 {
    let chosen = match kind {
        ToolKind::Ruler | ToolKind::CobbAngle => colors.line,
        ToolKind::CrossRuler => colors.ruler,
        ToolKind::Ellipse => colors.ellipse,
    };
    match chosen {
        Some(color) => egui::Color32::from_rgb(color.r, color.g, color.b),
        None => {
            if draft {
                MEASURE_LINE_COLOR
            } else {
                MEASURE_FIXED_COLOR
            }
        }
    }
}

// A narrow dark edge keeps bright measurements legible over white anatomy.
fn contrast_stroke(stroke: egui::Stroke) -> egui::Stroke {
    egui::Stroke::new(stroke.width + 1.5, egui::Color32::from_black_alpha(170))
}

fn measure_segment(painter: &egui::Painter, points: [egui::Pos2; 2], stroke: egui::Stroke) {
    painter.line_segment(points, contrast_stroke(stroke));
    painter.line_segment(points, stroke);
}

pub(super) fn draw_measure_line(
    painter: &egui::Painter,
    line: &LineMeasurement,
    spacing: [f64; 2],
    to_screen: &dyn Fn([f64; 2]) -> Option<egui::Pos2>,
    active_end: Option<usize>,
    draft: bool,
    color: egui::Color32,
) {
    let (Some(a), Some(b)) = (to_screen(line.a), to_screen(line.b)) else {
        return;
    };
    measure_segment(
        painter,
        [a, b],
        egui::Stroke::new(if draft { 2.0 } else { 1.5 }, color),
    );
    for (index, point) in [a, b].into_iter().enumerate() {
        let active = active_end == Some(index);
        let marker_color = if active { MEASURE_ACTIVE_COLOR } else { color };
        painter.circle_filled(
            point,
            if active {
                MEASURE_MARKER_RADIUS + 1.0
            } else {
                MEASURE_MARKER_RADIUS
            },
            marker_color,
        );
    }
    let text = format!("{:.1} мм", line.length_mm(spacing));
    let midpoint = egui::pos2((a.x + b.x) * 0.5, (a.y + b.y) * 0.5);
    painter.text(
        midpoint + egui::vec2(8.0, -8.0),
        egui::Align2::LEFT_BOTTOM,
        text,
        egui::FontId::proportional(12.0),
        color,
    );
}

pub(super) fn cobb_angle_label(
    measurement: &CobbAngleMeasurement,
    spacing: [f64; 2],
) -> Option<String> {
    measurement
        .angle_deg(spacing)
        .map(|angle| format!("{:.1}°", angle))
}

pub(super) fn cobb_label_rect(
    bounds: egui::Rect,
    panel: egui::Rect,
    width: f32,
    height: f32,
) -> Option<egui::Rect> {
    if !width.is_finite()
        || !height.is_finite()
        || width <= 0.0
        || height <= 0.0
        || ![bounds, panel].iter().all(|rect| {
            rect.min.x.is_finite()
                && rect.min.y.is_finite()
                && rect.max.x.is_finite()
                && rect.max.y.is_finite()
        })
    {
        return None;
    }
    let placement = label::place_ellipse_label(
        label::Rect::new(
            f64::from(bounds.min.x),
            f64::from(bounds.min.y),
            f64::from(bounds.max.x),
            f64::from(bounds.max.y),
        ),
        label::Rect::new(
            f64::from(panel.min.x),
            f64::from(panel.min.y),
            f64::from(panel.max.x),
            f64::from(panel.max.y),
        ),
        f64::from(width),
        f64::from(height),
    );
    let rect = egui::Rect::from_min_max(
        egui::pos2(placement.rect.min_x as f32, placement.rect.min_y as f32),
        egui::pos2(placement.rect.max_x as f32, placement.rect.max_y as f32),
    );
    (rect.width() > 0.0 && rect.height() > 0.0).then_some(rect)
}

fn draw_cobb_label(
    label_painter: &egui::Painter,
    panel_rect: egui::Rect,
    bounds: egui::Rect,
    text: &str,
    outline_color: egui::Color32,
) -> Option<egui::Rect> {
    let font = egui::FontId::proportional(ELLIPSE_LABEL_FONT_PX);
    let galley = label_painter.layout_no_wrap(text.to_owned(), font, ELLIPSE_LABEL_TEXT_COLOR);
    let label_width = f64::from(galley.size().x) + 2.0 * ELLIPSE_LABEL_PAD_X;
    let label_height = f64::from(galley.size().y) + 2.0 * ELLIPSE_LABEL_PAD_Y;
    let rect = cobb_label_rect(bounds, panel_rect, label_width as f32, label_height as f32)?;
    label_painter.rect_filled(rect, 3.0, ELLIPSE_LABEL_BACKGROUND);
    label_painter.rect_stroke(
        rect,
        3.0,
        egui::Stroke::new(1.0, outline_color),
        egui::StrokeKind::Inside,
    );
    label_painter.galley(
        egui::pos2(
            rect.min.x + ELLIPSE_LABEL_PAD_X as f32,
            rect.min.y + ELLIPSE_LABEL_PAD_Y as f32,
        ),
        galley,
        ELLIPSE_LABEL_TEXT_COLOR,
    );
    Some(rect)
}

#[allow(clippy::too_many_arguments)]
fn draw_cobb_lines(
    painter: &egui::Painter,
    label_painter: &egui::Painter,
    panel_rect: egui::Rect,
    lines: &[(usize, LineMeasurement)],
    label: Option<String>,
    to_screen: &dyn Fn([f64; 2]) -> Option<egui::Pos2>,
    active: Option<(usize, usize)>,
    draft: bool,
    color: egui::Color32,
) {
    let mut bounds: Option<egui::Rect> = None;
    for (line_index, line) in lines {
        let (Some(a), Some(b)) = (to_screen(line.a), to_screen(line.b)) else {
            continue;
        };
        let active_line = active.is_some_and(|(index, _)| index == *line_index);
        let stroke = egui::Stroke::new(
            if draft && active_line {
                2.5
            } else if draft {
                2.0
            } else {
                1.5
            },
            color,
        );
        measure_segment(painter, [a, b], stroke);
        for (end_index, point) in [(0usize, a), (1usize, b)] {
            let is_active = active == Some((*line_index, end_index));
            painter.circle_filled(
                point,
                if is_active {
                    MEASURE_MARKER_RADIUS + 1.0
                } else {
                    MEASURE_MARKER_RADIUS
                },
                if is_active {
                    MEASURE_ACTIVE_COLOR
                } else {
                    color
                },
            );
            bounds = Some(match bounds {
                Some(rect) => egui::Rect::from_min_max(
                    egui::pos2(rect.min.x.min(point.x), rect.min.y.min(point.y)),
                    egui::pos2(rect.max.x.max(point.x), rect.max.y.max(point.y)),
                ),
                None => egui::Rect::from_min_max(point, point),
            });
        }
    }
    if let (Some(text), Some(bounds)) = (label, bounds) {
        draw_cobb_label(label_painter, panel_rect, bounds, &text, color);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_cobb_measurement(
    painter: &egui::Painter,
    label_painter: &egui::Painter,
    panel_rect: egui::Rect,
    measurement: &CobbAngleMeasurement,
    spacing: [f64; 2],
    to_screen: &dyn Fn([f64; 2]) -> Option<egui::Pos2>,
    draft: bool,
    color: egui::Color32,
) {
    let lines: Vec<(usize, LineMeasurement)> = measurement
        .lines
        .iter()
        .enumerate()
        .map(|(index, line)| (index, *line))
        .collect();
    draw_cobb_lines(
        painter,
        label_painter,
        panel_rect,
        &lines,
        cobb_angle_label(measurement, spacing),
        to_screen,
        None,
        draft,
        color,
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_cobb_draft(
    painter: &egui::Painter,
    label_painter: &egui::Painter,
    panel_rect: egui::Rect,
    draft: &CobbAngleDraft,
    spacing: [f64; 2],
    to_screen: &dyn Fn([f64; 2]) -> Option<egui::Pos2>,
    color: egui::Color32,
) {
    let lines: Vec<(usize, LineMeasurement)> = draft
        .lines
        .iter()
        .enumerate()
        .filter_map(|(index, line)| line.map(|line| (index, line)))
        .collect();
    let label = draft
        .measurement()
        .and_then(|measurement| cobb_angle_label(&measurement, spacing));
    draw_cobb_lines(
        painter,
        label_painter,
        panel_rect,
        &lines,
        label,
        to_screen,
        Some((draft.active_line, draft.active_end)),
        true,
        color,
    );
}

pub(super) fn ellipse_label_parts_for(
    stats: Option<EllipseStats>,
    metrics: DensityMetrics,
    interpolated: bool,
) -> Vec<String> {
    let stats = stats.unwrap_or(EllipseStats::EMPTY);
    let has_samples = stats.count > 0;
    let hu_value = |value: Option<f64>| -> String {
        if !has_samples {
            return "—".to_string();
        }
        match value {
            Some(value) => format!("{:.1} HU", value),
            None => "—".to_string(),
        }
    };
    let coverage_note = if stats.is_partial_coverage() {
        Some(format!(
            "частичное покрытие {}/{}",
            stats.covered_pixels, stats.inside_pixels
        ))
    } else if stats.has_no_coverage() && stats.inside_pixels > 0 {
        Some("нет покрытия".to_string())
    } else {
        None
    };
    if metrics.mean && !metrics.min && !metrics.max && !metrics.sd && !metrics.area {
        let mut parts = vec![hu_value(stats.mean)];
        if let Some(note) = coverage_note {
            parts.push(note);
        }
        if interpolated {
            parts.push(INTERPOLATED_DENSITY_NOTE.to_string());
        }
        return parts;
    }
    let mut parts = Vec::new();
    if metrics.mean {
        parts.push(format!("ср {}", hu_value(stats.mean)));
    }
    if metrics.min {
        parts.push(format!("мин {}", hu_value(stats.min)));
    }
    if metrics.max {
        parts.push(format!("макс {}", hu_value(stats.max)));
    }
    if metrics.sd {
        parts.push(format!("SD {}", hu_value(stats.sd)));
    }
    if metrics.area {
        parts.push(format!("площадь {:.1} мм²", stats.area_mm2));
    }
    if let Some(note) = coverage_note {
        parts.push(note);
    }
    if parts.is_empty() {
        if interpolated {
            return vec!["—".to_string(), INTERPOLATED_DENSITY_NOTE.to_string()];
        }
        return vec!["—".to_string()];
    }
    if interpolated {
        parts.push(INTERPOLATED_DENSITY_NOTE.to_string());
    }
    parts
}

#[cfg(test)]
pub(super) fn ellipse_label_parts(
    stats: Option<EllipseStats>,
    metrics: DensityMetrics,
) -> Vec<String> {
    ellipse_label_parts_for(stats, metrics, false)
}

#[cfg(test)]
pub(super) fn ellipse_label(stats: Option<EllipseStats>, metrics: DensityMetrics) -> String {
    ellipse_label_parts(stats, metrics).join(" · ")
}

pub(super) fn draw_measure_ellipse(
    painter: &egui::Painter,
    label_painter: &egui::Painter,
    panel_rect: egui::Rect,
    ellipse: &EllipseMeasurement,
    spacing: [f64; 2],
    to_screen: &dyn Fn([f64; 2]) -> Option<egui::Pos2>,
    stats: Option<EllipseStats>,
    metrics: DensityMetrics,
    interpolated: bool,
    draft: bool,
    color: egui::Color32,
) {
    let rx_px = ellipse.radii_mm[0] / spacing[1];
    let ry_px = ellipse.radii_mm[1] / spacing[0];
    let mut points = Vec::with_capacity(65);
    for step in 0..=64 {
        let angle = std::f64::consts::TAU * step as f64 / 64.0;
        let point = [
            ellipse.center[0] + rx_px * angle.cos(),
            ellipse.center[1] + ry_px * angle.sin(),
        ];
        let Some(screen) = to_screen(point) else {
            return;
        };
        points.push(screen);
    }
    let stroke = egui::Stroke::new(if draft { 2.0 } else { 1.5 }, color);
    painter.add(egui::Shape::line(points.clone(), contrast_stroke(stroke)));
    painter.add(egui::Shape::line(points.clone(), stroke));
    if draft {
        for point in [
            [ellipse.center[0] - rx_px, ellipse.center[1]],
            [ellipse.center[0] + rx_px, ellipse.center[1]],
            [ellipse.center[0], ellipse.center[1] - ry_px],
            [ellipse.center[0], ellipse.center[1] + ry_px],
        ] {
            if let Some(screen) = to_screen(point) {
                painter.circle_filled(screen, MEASURE_MARKER_RADIUS, MEASURE_ACTIVE_COLOR);
            }
        }
    }
    draw_ellipse_label(
        label_painter,
        panel_rect,
        &points,
        stats,
        metrics,
        interpolated,
        color,
    );
}

const ELLIPSE_LABEL_FONT_PX: f32 = 12.0;
const ELLIPSE_LABEL_PAD_X: f64 = 5.0;
const ELLIPSE_LABEL_PAD_Y: f64 = 2.5;
const ELLIPSE_LABEL_LINE_GAP: f64 = 2.0;
const ELLIPSE_LABEL_TEXT_COLOR: egui::Color32 = egui::Color32::from_rgb(255, 255, 255);
const ELLIPSE_LABEL_BACKGROUND: egui::Color32 =
    egui::Color32::from_rgba_premultiplied(8, 8, 10, 235);

fn draw_ellipse_label(
    label_painter: &egui::Painter,
    panel_rect: egui::Rect,
    contour: &[egui::Pos2],
    stats: Option<EllipseStats>,
    metrics: DensityMetrics,
    interpolated: bool,
    outline_color: egui::Color32,
) {
    let Some(first) = contour.first() else {
        return;
    };
    let mut min_x = f64::from(first.x);
    let mut max_x = min_x;
    let mut min_y = f64::from(first.y);
    let mut max_y = min_y;
    for point in contour.iter().skip(1) {
        min_x = min_x.min(f64::from(point.x));
        max_x = max_x.max(f64::from(point.x));
        min_y = min_y.min(f64::from(point.y));
        max_y = max_y.max(f64::from(point.y));
    }
    let ellipse_rect = label::Rect::new(min_x, min_y, max_x, max_y);
    let panel = label::Rect::new(
        f64::from(panel_rect.min.x),
        f64::from(panel_rect.min.y),
        f64::from(panel_rect.max.x),
        f64::from(panel_rect.max.y),
    );
    if !panel.is_finite() || panel.width() <= 0.0 || panel.height() <= 0.0 {
        return;
    }
    let parts = ellipse_label_parts_for(stats, metrics, interpolated);
    let font = egui::FontId::proportional(ELLIPSE_LABEL_FONT_PX);
    let max_text_width =
        (panel.width() - 2.0 * label::ELLIPSE_LABEL_MARGIN - 2.0 * ELLIPSE_LABEL_PAD_X - 1.0)
            .max(16.0);
    let measure = |text: &str| -> f64 {
        label_painter
            .layout_no_wrap(text.to_owned(), font.clone(), ELLIPSE_LABEL_TEXT_COLOR)
            .size()
            .x as f64
    };
    let lines = label::wrap_label_parts(&parts, max_text_width, &measure);
    let galleys: Vec<_> = lines
        .iter()
        .map(|line| {
            label_painter.layout_no_wrap(line.clone(), font.clone(), ELLIPSE_LABEL_TEXT_COLOR)
        })
        .collect();
    let text_width = galleys
        .iter()
        .map(|galley| f64::from(galley.size().x))
        .fold(0.0_f64, f64::max);
    let line_heights: Vec<f64> = galleys
        .iter()
        .map(|galley| f64::from(galley.size().y))
        .collect();
    let text_height = line_heights.iter().sum::<f64>()
        + ELLIPSE_LABEL_LINE_GAP * (line_heights.len().saturating_sub(1) as f64);
    let label_width = text_width + 2.0 * ELLIPSE_LABEL_PAD_X;
    let label_height = text_height + 2.0 * ELLIPSE_LABEL_PAD_Y;
    let placement = label::place_ellipse_label(ellipse_rect, panel, label_width, label_height);
    let rect = egui::Rect::from_min_max(
        egui::pos2(placement.rect.min_x as f32, placement.rect.min_y as f32),
        egui::pos2(placement.rect.max_x as f32, placement.rect.max_y as f32),
    );
    label_painter.rect_filled(rect, 3.0, ELLIPSE_LABEL_BACKGROUND);
    label_painter.rect_stroke(
        rect,
        3.0,
        egui::Stroke::new(1.0, outline_color),
        egui::StrokeKind::Inside,
    );
    let mut y = f64::from(rect.min.y) + ELLIPSE_LABEL_PAD_Y;
    for (galley, height) in galleys.into_iter().zip(line_heights) {
        label_painter.galley(
            egui::pos2(
                f64::from(rect.min.x) as f32 + ELLIPSE_LABEL_PAD_X as f32,
                y as f32,
            ),
            galley,
            ELLIPSE_LABEL_TEXT_COLOR,
        );
        y += height + ELLIPSE_LABEL_LINE_GAP;
    }
}

pub(super) fn line_rect_range(
    center: [f32; 2],
    direction: [f32; 2],
    rect: egui::Rect,
) -> Option<(f32, f32)> {
    let mut t_min = f32::NEG_INFINITY;
    let mut t_max = f32::INFINITY;
    for (c, d, low, high) in [
        (center[0], direction[0], rect.min.x, rect.max.x),
        (center[1], direction[1], rect.min.y, rect.max.y),
    ] {
        if d.abs() < 1e-6 {
            if c < low || c > high {
                return None;
            }
        } else {
            let a = (low - c) / d;
            let b = (high - c) / d;
            t_min = t_min.max(a.min(b));
            t_max = t_max.min(a.max(b));
            if t_min > t_max {
                return None;
            }
        }
    }
    (t_min.is_finite() && t_max.is_finite() && t_min <= t_max).then_some((t_min, t_max))
}

pub(super) fn ruler_number(value_mm: f64) -> String {
    if (value_mm - value_mm.round()).abs() < 1e-9 {
        format!("{}", value_mm.round() as i64)
    } else {
        format!("{:.1}", value_mm)
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_measure_cross(
    painter: &egui::Painter,
    ruler: &CrossRulerMeasurement,
    to_screen: &dyn Fn([f64; 2]) -> Option<egui::Pos2>,
    scale: f64,
    clip_rect: egui::Rect,
    draft: bool,
    color: egui::Color32,
) {
    if !(scale.is_finite() && scale > 0.0) {
        return;
    }
    let Some(center_screen) = to_screen(ruler.center) else {
        return;
    };
    let axes = [0, 1].map(|axis| {
        let [x, y] = cross_axis_direction(ruler.angle_deg, axis);
        egui::vec2(x as f32, y as f32)
    });
    let mm = ruler.frame_tenths.map(|n| f64::from(n) / 10.0);
    let spans = [0, 1].map(|i| axes[i] * (mm[i] * scale) as f32);
    let outside = [0, 1].map(|i| {
        if mm[1 - i] < 0.0 {
            axes[1 - i]
        } else {
            -axes[1 - i]
        }
    });
    let stroke = egui::Stroke::new(if draft { 1.5 } else { 1.25 }, color);
    let mut labels = RulerLabels {
        painter,
        color,
        pending: Vec::new(),
    };
    let both = mm[0] != 0.0 && mm[1] != 0.0;
    let compact = !draft && mm != [0.0; 2];
    let corner = center_screen + spans[0] + spans[1];
    for i in 0..2 {
        if mm[i] == 0.0 {
            continue;
        }
        let end = center_screen + spans[i];
        if compact {
            measure_segment(painter, [center_screen, end], stroke);
            if both {
                measure_segment(painter, [end, corner], stroke);
            } else {
                let cap = outside[i] * 6.0;
                for p in [center_screen, end] {
                    measure_segment(painter, [p - cap, p + cap], stroke);
                }
            }
        } else {
            // Clip before splitting into dashes, even at extreme zoom.
            let dir = axes[1 - i];
            if let Some((mut lo, mut hi)) =
                line_rect_range([end.x, end.y], [dir.x, dir.y], clip_rect)
            {
                if both {
                    let extent = (mm[1 - i] * scale) as f32;
                    lo = lo.max(extent.min(0.0));
                    hi = hi.min(extent.max(0.0));
                }
                if hi > lo {
                    let points = [end + dir * lo, end + dir * hi];
                    let guide = egui::Stroke::new(1.0, color);
                    for pen in [contrast_stroke(guide), guide] {
                        painter.extend(egui::Shape::dashed_line(&points, pen, 5.0, 3.0));
                    }
                }
            }
        }
        // Width above the first side, height beyond the opposite side.
        let far = i == 1 && both;
        let anchor = center_screen + spans[i] * 0.5;
        let (base, normal) = if far {
            (anchor + spans[0], -outside[i])
        } else {
            (anchor, outside[i])
        };
        if egui::Rect::from_two_pos(center_screen, end).intersects(clip_rect)
            || (both
                && egui::Rect::from_two_pos(center_screen + spans[1 - i], corner)
                    .intersects(clip_rect))
        {
            labels.put(
                base,
                normal,
                format!("{:.1} мм", mm[i].abs()),
                if compact || far { 5.0 } else { 15.0 },
                true,
            );
        }
    }
    if compact {
        labels.paint();
        return;
    }
    let mm_per_point = 1.0 / scale;
    let label_step = cross_label_step_mm(mm_per_point, CROSS_MIN_LABEL_GAP_POINTS).max(1.0);
    let tick_step = if scale >= CROSS_MIN_TICK_GAP_POINTS {
        1.0
    } else if scale * 5.0 >= CROSS_MIN_TICK_GAP_POINTS {
        5.0
    } else {
        cross_tick_step_mm(label_step, mm_per_point, CROSS_MIN_TICK_GAP_POINTS)
    };
    let per_label = (label_step / tick_step).round().max(1.0) as i64;
    let tick_points = (tick_step * scale) as f32;
    if !tick_points.is_finite() || tick_points <= 0.0 {
        return;
    }
    for i in 0..2 {
        let dir = axes[i];
        let Some((lo, hi)) = line_rect_range(
            [center_screen.x, center_screen.y],
            [dir.x, dir.y],
            clip_rect,
        ) else {
            continue;
        };
        measure_segment(
            painter,
            [center_screen + dir * lo, center_screen + dir * hi],
            stroke,
        );
        let first = (lo / tick_points).ceil() as i64;
        let last = (hi / tick_points).floor() as i64;
        if last.saturating_sub(first) > 20_000 {
            continue;
        }
        for index in first..=last {
            if index == 0 {
                continue;
            }
            let point = center_screen + dir * (index as f32 * tick_points);
            let value = (index as f64 * tick_step).abs();
            let (length, width) = if value % 10.0 == 0.0 {
                (12.0, 2.0)
            } else if value % 5.0 == 0.0 {
                (8.0, 1.5)
            } else {
                (4.0, 1.0)
            };
            measure_segment(
                painter,
                [point, point + outside[i] * length],
                egui::Stroke::new(width, color),
            );
            if index % per_label == 0 {
                labels.put(point, outside[i], ruler_number(value), 14.0, false);
            }
        }
    }
    painter.circle_filled(center_screen, 3.0, color);
    labels.paint();
}

struct RulerLabels<'a> {
    painter: &'a egui::Painter,
    color: egui::Color32,
    pending: Vec<(egui::Rect, std::sync::Arc<egui::Galley>)>,
}

impl RulerLabels<'_> {
    fn put(
        &mut self,
        base: egui::Pos2,
        normal: egui::Vec2,
        text: String,
        gap: f32,
        dimension: bool,
    ) {
        let font = egui::FontId::proportional(if dimension { 14.0 } else { 11.0 });
        let galley = self.painter.layout_no_wrap(text, font, self.color);
        let size = galley.size();
        let clip = self.painter.clip_rect().shrink(2.0);
        if clip.width() < size.x || clip.height() < size.y {
            return;
        }
        // Project the upright text bounds onto the outward normal.
        let radius = (size.x * normal.x.abs() + size.y * normal.y.abs()) * 0.5;
        for extra in [0.0, 20.0, 40.0, 60.0] {
            let mut center = base + normal * (gap + radius + extra);
            if dimension {
                center.x = center
                    .x
                    .clamp(clip.left() + size.x / 2.0, clip.right() - size.x / 2.0);
                center.y = center
                    .y
                    .clamp(clip.top() + size.y / 2.0, clip.bottom() - size.y / 2.0);
            }
            let rect = egui::Rect::from_center_size(center, size);
            if !clip.contains_rect(rect)
                || self
                    .pending
                    .iter()
                    .any(|(r, _)| r.expand(2.0).intersects(rect))
            {
                if dimension {
                    continue;
                }
                return;
            }
            self.pending.push((rect, galley));
            return;
        }
    }

    // Paint after both scales, so neither axis can strike through a dimension.
    fn paint(self) {
        for (rect, galley) in self.pending {
            for delta in [egui::Vec2::X, -egui::Vec2::X, egui::Vec2::Y, -egui::Vec2::Y] {
                self.painter.galley_with_override_text_color(
                    rect.min + delta,
                    galley.clone(),
                    egui::Color32::BLACK,
                );
            }
            self.painter.galley(rect.min, galley, self.color);
        }
    }
}

/// Prepare one frame's measurement overlay and return the ellipse cache keys
/// required by it. The caller prunes the cache to the visible frame set.
#[allow(clippy::too_many_arguments)]
pub(super) fn build_tool_overlay(
    frame_key: FrameKey,
    image: &frame::Image,
    fixed: &[Measurement],
    active: Option<(ToolKind, ToolDraft)>,
    cache: &mut HashMap<EllipseCacheKey, EllipseStats>,
    density: DensityMetrics,
    colors: settings::MeasurementColors,
) -> (ToolOverlay, Vec<EllipseCacheKey>) {
    let mut required_geometries = Vec::new();
    for measurement in fixed {
        if let Measurement::Ellipse(ellipse) = measurement {
            required_geometries.push(*ellipse);
        }
    }
    if let Some((_, ToolDraft::Ellipse(ellipse))) = active {
        required_geometries.push(ellipse);
    }
    let mut required_keys = Vec::with_capacity(required_geometries.len());
    let mut stats = Vec::with_capacity(required_geometries.len());
    let mut missing = Vec::new();
    for ellipse in &required_geometries {
        let cache_key = EllipseCacheKey::new(frame_key, *ellipse);
        required_keys.push(cache_key);
        if let Some(cached) = cache.get(&cache_key) {
            stats.push(*cached);
        } else {
            let computed = ellipse_stats(image, ellipse);
            stats.push(computed);
            missing.push((cache_key, computed));
        }
    }
    for (key, value) in missing {
        cache.insert(key, value);
    }
    let mut stat_index = 0usize;
    let mut fixed_overlay = Vec::with_capacity(fixed.len());
    for measurement in fixed {
        let ellipse_stats_value = if matches!(measurement, Measurement::Ellipse(_)) {
            let value = stats.get(stat_index).copied();
            stat_index += 1;
            value
        } else {
            None
        };
        fixed_overlay.push(OverlayMeasurement {
            measurement: *measurement,
            ellipse_stats: ellipse_stats_value,
        });
    }
    let draft = active.map(|(kind, draft)| {
        let ellipse_stats_value = if matches!(draft, ToolDraft::Ellipse(_)) {
            let value = stats.get(stat_index).copied();
            value
        } else {
            None
        };
        OverlayDraft {
            kind,
            draft,
            ellipse_stats: ellipse_stats_value,
        }
    });
    (
        ToolOverlay {
            fixed: fixed_overlay,
            draft,
            density,
            colors,
            interpolated: frame_key.is_interpolated(),
        },
        required_keys,
    )
}

/// Build an overlay only for the exact plane whose image is shown. A stale,
/// requested-only or refused replacement key never draws marks on another
/// plane's pixels.
#[allow(clippy::too_many_arguments)]
pub(super) fn build_shown_plane_overlay(
    shown_key: Option<FrameKey>,
    shown_image: Option<&frame::Image>,
    requested_key: FrameKey,
    fixed: &[Measurement],
    active: Option<(ToolKind, ToolDraft)>,
    cache: &mut HashMap<EllipseCacheKey, EllipseStats>,
    density: DensityMetrics,
    colors: settings::MeasurementColors,
) -> Option<(ToolOverlay, Vec<EllipseCacheKey>)> {
    if shown_key != Some(requested_key) {
        return None;
    }
    let image = shown_image?;
    Some(build_tool_overlay(
        requested_key,
        image,
        fixed,
        active,
        cache,
        density,
        colors,
    ))
}

impl KddvApp {
    pub(super) fn ellipse_axis_points(
        ellipse: &EllipseMeasurement,
        spacing: [f64; 2],
    ) -> [[f64; 2]; 4] {
        let rx_px = ellipse.radii_mm[0] / spacing[1];
        let ry_px = ellipse.radii_mm[1] / spacing[0];
        [
            [ellipse.center[0] - rx_px, ellipse.center[1]],
            [ellipse.center[0] + rx_px, ellipse.center[1]],
            [ellipse.center[0], ellipse.center[1] - ry_px],
            [ellipse.center[0], ellipse.center[1] + ry_px],
        ]
    }

    pub(super) fn ellipse_handle_at(
        &self,
        pos: egui::Pos2,
        geometry: ViewGeometry,
    ) -> Option<EllipseHandle> {
        let tool = self.active_tool.as_ref()?;
        if Some(tool.key) != self.current_frame_key() {
            return None;
        }
        let ToolDraft::Ellipse(ellipse) = tool.draft else {
            return None;
        };
        let (_, spacing, _, _) = self.current_image_meta()?;
        let points = Self::ellipse_axis_points(&ellipse, spacing);
        let mut best: Option<(f32, EllipseHandle)> = None;
        for (index, point) in points.into_iter().enumerate() {
            let screen = self.pixel_screen_pos(point, geometry)?;
            let distance = screen.distance(pos);
            let handle = if index < 2 {
                EllipseHandle::Width
            } else {
                EllipseHandle::Height
            };
            if distance <= MEASURE_HIT_RADIUS
                && best.is_none_or(|(previous, _)| distance < previous)
            {
                best = Some((distance, handle));
            }
        }
        best.map(|(_, handle)| handle)
    }

    /// Build the per-frame drawing data once. Ellipse statistics are cached
    /// by frame and exact geometry, so a repaint or W/C change with unchanged
    /// geometry never walks pixel centers again.
    pub(super) fn prepare_tool_overlay(&mut self) -> ToolOverlay {
        let Some(frame_key) = self.current_frame_key() else {
            self.ellipse_cache.clear();
            return ToolOverlay::default();
        };
        let Some(image) = self.current_image_ref().cloned() else {
            self.ellipse_cache.clear();
            return ToolOverlay::default();
        };
        let fixed = self.measurements.get(frame_key).to_vec();
        let active = self
            .active_tool
            .filter(|tool| tool.key == frame_key)
            .map(|tool| (tool.kind, tool.draft));
        let Some((overlay, required)) = build_shown_plane_overlay(
            self.current_frame_key(),
            Some(&image),
            frame_key,
            &fixed,
            active,
            &mut self.ellipse_cache,
            self.viewer_settings.density,
            self.viewer_settings.colors,
        ) else {
            self.ellipse_cache.clear();
            return ToolOverlay::default();
        };
        self.ellipse_cache
            .retain(|key, _| key.frame == frame_key && required.contains(key));
        overlay
    }

    /// Prepare overlays for both shown pair panes. Fixed marks stay on the
    /// exact generation/series/plane key shown by their own pane; a draft is
    /// allowed only on the active date and its currently shown plane.
    pub(super) fn prepare_pair_overlays(
        view: &PairMprView,
        measurements: &MeasurementStore,
        active_tool: Option<&ActiveTool>,
        cache: &mut HashMap<EllipseCacheKey, EllipseStats>,
        density: DensityMetrics,
        colors: settings::MeasurementColors,
    ) -> [ToolOverlay; 2] {
        let mut result: [ToolOverlay; 2] = std::array::from_fn(|_| ToolOverlay::default());
        let active_place = view.active_place();
        let places = view.places();
        let mut required_all = Vec::new();
        for index in 0..2 {
            let Some(state) = view.pane_at(index) else {
                continue;
            };
            let Some(pane) = state.ready() else {
                continue;
            };
            let key = pane.frame_key;
            let fixed = measurements.get(key).to_vec();
            let active = active_tool
                .filter(|tool| tool.key == key && places[index] == active_place)
                .map(|tool| (tool.kind, tool.draft));
            let Some((overlay, required)) = build_shown_plane_overlay(
                view.shown_plane_key(places[index]),
                Some(pane.image()),
                key,
                &fixed,
                active,
                cache,
                density,
                colors,
            ) else {
                continue;
            };
            required_all.extend(required);
            result[index] = overlay;
        }
        cache.retain(|cache_key, _| required_all.contains(cache_key));
        result
    }

    /// Prepare fixed measurements and ellipse statistics for every 2D place
    /// that is actually drawn. Keys include the generation, series and plane,
    /// so equal geometry of another series never shares readings or cache
    /// entries, while a repeated view of the same series/plane reuses the
    /// pinned measurements. Only the active place may show a tool draft.
    pub(super) fn prepare_directory_overlays(&mut self) -> [ToolOverlay; 4] {
        let mut result: [ToolOverlay; 4] = std::array::from_fn(|_| ToolOverlay::default());
        let generation = self.generation;
        let KddvApp {
            state,
            measurements,
            active_tool,
            ellipse_cache,
            viewer_settings,
            ..
        } = self;
        let ViewState::Directory(directory) = state else {
            return result;
        };
        let active_place = directory.workspace.active();
        let expanded = directory.workspace.expanded();
        let places: Vec<PlaceId> = if expanded {
            vec![active_place]
        } else {
            directory.workspace.visible().to_vec()
        };
        let mut required_all = Vec::new();
        for place_id in places {
            let Some(shown) = directory.workspace.place(place_id).session().shown() else {
                continue;
            };
            let Some(view) = directory.view(place_id) else {
                continue;
            };
            let key = FrameKey::Series {
                generation,
                series: shown.position.series,
                slice: shown.position.slice,
            };
            let image = view.frame.image();
            let fixed = measurements.get(key).to_vec();
            let active = active_tool
                .as_ref()
                .filter(|tool| place_id == active_place && tool.key == key)
                .map(|tool| (tool.kind, tool.draft));
            let (overlay, required) = build_tool_overlay(
                key,
                image,
                &fixed,
                active,
                ellipse_cache,
                viewer_settings.density,
                viewer_settings.colors,
            );
            required_all.extend(required);
            result[place_id.index()] = overlay;
        }
        ellipse_cache.retain(|cache_key, _| required_all.contains(cache_key));
        result
    }

    pub(super) fn draft_endpoint_at(
        &self,
        pos: egui::Pos2,
        geometry: ViewGeometry,
    ) -> Option<usize> {
        let tool = self.active_tool.as_ref()?;
        if Some(tool.key) != self.current_frame_key() {
            return None;
        }
        let ToolDraft::Ruler(draft) = tool.draft else {
            return None;
        };
        let mut best: Option<(f32, usize)> = None;
        for (index, point) in [draft.line.a, draft.line.b].into_iter().enumerate() {
            let screen = self.pixel_screen_pos(point, geometry)?;
            let distance = screen.distance(pos);
            if distance <= MEASURE_HIT_RADIUS
                && best.is_none_or(|(previous, _)| distance < previous)
            {
                best = Some((distance, index));
            }
        }
        best.map(|(_, index)| index)
    }

    pub(super) fn cobb_endpoint_at(
        &self,
        pos: egui::Pos2,
        geometry: ViewGeometry,
    ) -> Option<(usize, usize)> {
        let tool = self.active_tool.as_ref()?;
        if Some(tool.key) != self.current_frame_key() || tool.kind != ToolKind::CobbAngle {
            return None;
        }
        let ToolDraft::CobbAngle(draft) = tool.draft else {
            return None;
        };
        if !draft.both_lines() {
            return None;
        }
        let mut best: Option<(f32, (usize, usize))> = None;
        for (line_index, slot) in draft.lines.iter().enumerate() {
            let Some(line) = slot else {
                continue;
            };
            for (end_index, point) in [line.a, line.b].into_iter().enumerate() {
                let screen = self.pixel_screen_pos(point, geometry)?;
                let distance = screen.distance(pos);
                if distance <= MEASURE_HIT_RADIUS
                    && best.is_none_or(|(previous, _)| distance < previous)
                {
                    best = Some((distance, (line_index, end_index)));
                }
            }
        }
        best.map(|(_, target)| target)
    }

    pub(super) fn tool_anchor_viewport(&self) -> Option<[f64; 2]> {
        let tool = self.active_tool.as_ref()?;
        if Some(tool.key) != self.current_frame_key() {
            return None;
        }
        let geometry = self.active_view_geometry()?;
        let (_, spacing, _, _) = self.current_image_meta()?;
        let point = match tool.draft {
            ToolDraft::RulerPending => return None,
            ToolDraft::Ruler(draft) => draft.line.midpoint(),
            ToolDraft::Ellipse(ellipse) => ellipse.center,
            ToolDraft::CrossRuler(ruler) => ruler.center,
            ToolDraft::CobbAngle(draft) => draft.anchor_point()?,
        };
        let physical = measure::pixel_to_physical(point, spacing);
        self.camera().viewport_point_of(
            physical,
            geometry.viewport_width(),
            geometry.viewport_height(),
            geometry.image_width,
            geometry.image_height,
        )
    }

    pub(super) fn start_tool(&mut self, kind: ToolKind, now: Duration) -> bool {
        if let Some(message) = self.mpr.as_ref().and_then(MprUi::slab_measurement_refusal) {
            self.mpr_notice = Some(message);
            return false;
        }
        if let Some(message) = self.pair_slab_measurement_refusal() {
            self.pair_notice = Some(message);
            return false;
        }
        let Some((key, spacing, columns, rows)) = self.current_image_meta() else {
            return false;
        };
        let Some(geometry) = self.active_view_geometry() else {
            return false;
        };
        let draft = match kind {
            ToolKind::Ruler => ToolDraft::RulerPending,
            ToolKind::CobbAngle => ToolDraft::CobbAngle(CobbAngleDraft::pending()),
            ToolKind::Ellipse => {
                let Some(center) = self.visible_image_center_pixel(spacing, geometry) else {
                    return false;
                };
                if !self
                    .current_image_ref()
                    .is_some_and(|image| image.is_point_covered(center))
                {
                    return false;
                }
                let Some(ellipse) = EllipseMeasurement::centered(center, spacing, columns, rows)
                else {
                    return false;
                };
                ToolDraft::Ellipse(ellipse)
            }
            ToolKind::CrossRuler => {
                let Some(center) = self.visible_image_center_pixel(spacing, geometry) else {
                    return false;
                };
                if !self
                    .current_image_ref()
                    .is_some_and(|image| image.is_point_covered(center))
                {
                    return false;
                }
                let Some(ruler) = CrossRulerMeasurement::centered(center, columns, rows) else {
                    return false;
                };
                ToolDraft::CrossRuler(ruler)
            }
        };
        let was_slice = self.gestures.is_slice_active();
        self.reset_gestures();
        if was_slice {
            self.scroll_trace.end_hold(now, true);
        }
        self.gestures.set_tool_mode(true);
        self.gestures
            .set_tool_slice_keys(kind == ToolKind::CrossRuler);
        self.active_tool = Some(ActiveTool { key, kind, draft });
        true
    }

    pub(super) fn toggle_tool(&mut self, kind: ToolKind, now: Duration) -> bool {
        if self
            .active_tool
            .as_ref()
            .is_some_and(|tool| tool.kind == kind)
        {
            self.reset_gestures();
            false
        } else {
            self.start_tool(kind, now)
        }
    }

    pub(super) fn switch_tool_end(&mut self) -> bool {
        if !self.active_tool_on_shown_frame() {
            return false;
        }
        let Some(tool) = self.active_tool.as_mut() else {
            return false;
        };
        match &mut tool.draft {
            ToolDraft::Ruler(draft) => {
                draft.switch_end();
                true
            }
            ToolDraft::CobbAngle(draft) => draft.switch_end(),
            ToolDraft::RulerPending | ToolDraft::Ellipse(_) | ToolDraft::CrossRuler(_) => false,
        }
    }

    pub(super) fn commit_active_tool(&mut self) -> bool {
        let Some(tool) = self.active_tool.as_ref() else {
            return false;
        };
        if Some(tool.key) != self.current_frame_key() {
            return false;
        }
        let measurement = match &tool.draft {
            ToolDraft::RulerPending => None,
            ToolDraft::Ruler(draft) => draft.commit(),
            ToolDraft::Ellipse(ellipse) => {
                if !ellipse.is_valid() {
                    None
                } else if self
                    .current_image_ref()
                    .is_some_and(|image| ellipse_stats(image, ellipse).count > 0)
                {
                    Some(Measurement::Ellipse(*ellipse))
                } else {
                    None
                }
            }
            ToolDraft::CrossRuler(ruler) => {
                ruler.is_valid().then_some(Measurement::CrossRuler(*ruler))
            }
            ToolDraft::CobbAngle(draft) => draft.measurement().and_then(|measurement| {
                let valid_angle = self
                    .current_image_meta()
                    .is_some_and(|(_, spacing, _, _)| measurement.angle_deg(spacing).is_some());
                let covered = self.current_image_ref().is_some_and(|image| {
                    measurement.lines.iter().all(|line| {
                        image.is_point_covered(line.a) && image.is_point_covered(line.b)
                    })
                });
                (measurement.is_non_degenerate() && valid_angle && covered)
                    .then_some(Measurement::CobbAngle(measurement))
            }),
        };
        let Some(measurement) = measurement else {
            return false;
        };
        let key = tool.key;
        self.measurements.push(key, measurement);
        if let FrameKey::Mpr { geometry, .. } = key {
            let exact = self
                .mpr
                .as_ref()
                .and_then(|mpr| {
                    let orientation = mpr.view.orientation()?;
                    let frames = [
                        orientation.frame(kddv_native::mpr::PlaneKind::Axial),
                        orientation.frame(kddv_native::mpr::PlaneKind::Sagittal),
                        orientation.frame(kddv_native::mpr::PlaneKind::Coronal),
                    ];
                    let projection: MprProjection = geometry.kind().into();
                    let position = mpr
                        .active_pane()
                        .and_then(|pane| pane.plane.as_ref())
                        .map(|plane| plane.position)
                        .or_else(|| {
                            mpr.view
                                .oblique_plane(projection)
                                .ok()
                                .map(|plane| plane.position)
                        })?;
                    Some((frames, position))
                })
                .or_else(|| {
                    self.pair
                        .as_ref()
                        .and_then(|pair| pair.active_plane_geometry())
                });
            if let Some((frames, position)) = exact {
                self.measurements.remember_mpr_plane(key, frames, position);
            }
        }
        self.reset_gestures();
        true
    }

    fn apply_cobb_key_move(&mut self, dx: f64, dy: f64, steps: u32) -> bool {
        if !self.active_tool_on_shown_frame() {
            return false;
        }
        let Some((_, spacing, columns, rows)) = self.current_image_meta() else {
            return false;
        };
        let Some(geometry) = self.active_view_geometry() else {
            return false;
        };
        let Some(tool) = self.active_tool.as_ref() else {
            return false;
        };
        let ToolDraft::CobbAngle(draft) = tool.draft else {
            return false;
        };
        let missing = draft.current_line().is_none();
        let start = if missing {
            let Some(center) = self.visible_image_center_pixel(spacing, geometry) else {
                return false;
            };
            if !self
                .current_image_ref()
                .is_some_and(|image| image.is_point_covered(center))
            {
                return false;
            }
            center
        } else {
            let Some(point) = draft.current_point() else {
                return false;
            };
            point
        };
        let steps_f = f64::from(steps);
        let target = measure::clamp_pixel(
            [start[0] + dx * steps_f, start[1] + dy * steps_f],
            columns,
            rows,
        );
        if target == start
            || !self
                .current_image_ref()
                .is_some_and(|image| image.is_point_covered(target))
        {
            return false;
        }
        let Some(tool) = self.active_tool.as_mut() else {
            return false;
        };
        let ToolDraft::CobbAngle(draft) = &mut tool.draft else {
            return false;
        };
        if missing {
            let Some(index) = draft.missing_line_index() else {
                return false;
            };
            let selected_end = draft.active_end;
            draft.begin_line(index, start);
            draft.active_end = selected_end;
        }
        draft.set_active_point(target, columns, rows)
    }

    pub(super) fn apply_tool_action(&mut self, key: ViewerKey, shift: bool, steps: u32) -> bool {
        if !self.active_tool_on_shown_frame() {
            return false;
        }
        let Some(tool) = self.active_tool.as_ref() else {
            return false;
        };
        let kind = tool.kind;
        let speed = self.viewer_settings.ellipse_speed;
        match key {
            ViewerKey::H | ViewerKey::J | ViewerKey::K | ViewerKey::L => {
                let Some((_, spacing, columns, rows)) = self.current_image_meta() else {
                    return false;
                };
                let (dx, dy) = match key {
                    ViewerKey::H => (-1.0, 0.0),
                    ViewerKey::J => (0.0, 1.0),
                    ViewerKey::K => (0.0, -1.0),
                    ViewerKey::L => (1.0, 0.0),
                    _ => unreachable!(),
                };
                if kind == ToolKind::CobbAngle {
                    return self.apply_cobb_key_move(dx, dy, steps);
                }
                let steps_f = f64::from(steps);
                let pending_center = if matches!(
                    self.active_tool.as_ref().map(|tool| tool.draft),
                    Some(ToolDraft::RulerPending)
                ) {
                    self.active_view_geometry()
                        .and_then(|geometry| self.visible_image_center_pixel(spacing, geometry))
                } else {
                    None
                };
                if matches!(
                    self.active_tool.as_ref().map(|tool| tool.draft),
                    Some(ToolDraft::RulerPending)
                ) {
                    let Some(center) = pending_center else {
                        return false;
                    };
                    if !self
                        .current_image_ref()
                        .is_some_and(|image| image.is_point_covered(center))
                    {
                        return false;
                    }
                }
                let Some(tool) = self.active_tool.as_mut() else {
                    return false;
                };
                if matches!(tool.draft, ToolDraft::RulerPending) {
                    let Some(center) = pending_center else {
                        return false;
                    };
                    let mut draft = LineDraft {
                        line: LineMeasurement {
                            a: center,
                            b: center,
                        },
                        active_end: 1,
                    };
                    let moved = draft.move_active(dx * steps_f, dy * steps_f, columns, rows);
                    if moved {
                        tool.draft = ToolDraft::Ruler(draft);
                    }
                    return moved;
                }
                match &mut tool.draft {
                    ToolDraft::RulerPending => false,
                    ToolDraft::Ruler(draft) => {
                        draft.move_active(dx * steps_f, dy * steps_f, columns, rows)
                    }
                    ToolDraft::CrossRuler(ruler) => {
                        if self.gestures.r_held() && matches!(key, ViewerKey::H | ViewerKey::L) {
                            ruler.rotate_frame(dx, steps, spacing, columns, rows)
                        } else if shift {
                            let axis = usize::from(dx == 0.0);
                            ruler.adjust_frame(
                                axis,
                                ((dx + dy) * steps_f) as i32,
                                spacing,
                                columns,
                                rows,
                            )
                        } else {
                            ruler.move_frame([dx * steps_f, dy * steps_f], spacing, columns, rows)
                        }
                    }
                    ToolDraft::Ellipse(ellipse) => {
                        if kind == ToolKind::Ellipse && shift {
                            match key {
                                ViewerKey::H => ellipse.resize_width_mm(
                                    -speed.resize_mm * steps_f,
                                    spacing,
                                    columns,
                                    rows,
                                ),
                                ViewerKey::L => ellipse.resize_width_mm(
                                    speed.resize_mm * steps_f,
                                    spacing,
                                    columns,
                                    rows,
                                ),
                                ViewerKey::J => ellipse.resize_height_mm(
                                    speed.resize_mm * steps_f,
                                    spacing,
                                    columns,
                                    rows,
                                ),
                                ViewerKey::K => ellipse.resize_height_mm(
                                    -speed.resize_mm * steps_f,
                                    spacing,
                                    columns,
                                    rows,
                                ),
                                _ => false,
                            }
                        } else {
                            ellipse.move_center(
                                dx * steps_f * speed.move_px,
                                dy * steps_f * speed.move_px,
                                spacing,
                                columns,
                                rows,
                            )
                        }
                    }
                    ToolDraft::CobbAngle(_) => false,
                }
            }
            ViewerKey::ZoomIn | ViewerKey::ZoomOut => {
                if kind == ToolKind::Ellipse {
                    let direction = if key == ViewerKey::ZoomIn { 1 } else { -1 };
                    let Some(factor) =
                        measure::ellipse_scale_factor(direction, steps, speed.scale_percent)
                    else {
                        return false;
                    };
                    let Some((_, spacing, columns, rows)) = self.current_image_meta() else {
                        return false;
                    };
                    let Some(tool) = self.active_tool.as_mut() else {
                        return false;
                    };
                    match &mut tool.draft {
                        ToolDraft::Ellipse(ellipse) => {
                            ellipse.scale_radii(factor, spacing, columns, rows)
                        }
                        ToolDraft::RulerPending
                        | ToolDraft::Ruler(_)
                        | ToolDraft::CrossRuler(_)
                        | ToolDraft::CobbAngle(_) => false,
                    }
                } else {
                    let direction = if key == ViewerKey::ZoomIn { 1 } else { -1 };
                    self.zoom_camera(direction, steps)
                }
            }
            ViewerKey::R
            | ViewerKey::Z
            | ViewerKey::A
            | ViewerKey::ArrowUp
            | ViewerKey::ArrowDown => false,
        }
    }

    pub(super) fn pointer_pixel_clamped(
        &self,
        pos: egui::Pos2,
        geometry: ViewGeometry,
    ) -> Option<[f64; 2]> {
        let (_, spacing, columns, rows) = self.current_image_meta()?;
        let local = [
            f64::from(pos.x - geometry.area.min.x),
            f64::from(pos.y - geometry.area.min.y),
        ];
        let physical = self.camera().image_point_at(
            local,
            geometry.viewport_width(),
            geometry.viewport_height(),
            geometry.image_width,
            geometry.image_height,
        )?;
        Some(measure::clamp_pixel(
            measure::physical_to_pixel(physical, spacing),
            columns,
            rows,
        ))
    }

    pub(super) fn update_tool_drag(&mut self, pos: egui::Pos2, geometry: ViewGeometry) -> bool {
        if !self.active_tool_on_shown_frame() {
            return false;
        }
        let Some((_, spacing, columns, rows)) = self.current_image_meta() else {
            return false;
        };
        let Some(pixel) = self.pointer_pixel_clamped(pos, geometry) else {
            return false;
        };
        let Some(drag) = self.tool_drag else {
            return false;
        };
        let covered = self
            .current_image_ref()
            .is_some_and(|image| image.is_point_covered(pixel));
        let Some(tool) = self.active_tool.as_mut() else {
            return false;
        };
        match &mut tool.draft {
            ToolDraft::RulerPending => false,
            ToolDraft::Ruler(draft) => draft.set_active_point(pixel, columns, rows),
            ToolDraft::CrossRuler(ruler) => {
                let ToolDragState::CenterMove {
                    start_center,
                    start_pixel,
                } = drag
                else {
                    return false;
                };
                ruler.center = start_center;
                ruler.move_frame(
                    [pixel[0] - start_pixel[0], pixel[1] - start_pixel[1]],
                    spacing,
                    columns,
                    rows,
                )
            }
            ToolDraft::CobbAngle(draft) => match drag {
                ToolDragState::CobbEndpoint { .. } => {
                    covered && draft.set_active_point(pixel, columns, rows)
                }
                _ => false,
            },
            ToolDraft::Ellipse(ellipse) => match drag {
                ToolDragState::LineEndpoint | ToolDragState::CobbEndpoint { .. } => false,
                ToolDragState::CenterMove {
                    start_center,
                    start_pixel,
                } => {
                    ellipse.center = start_center;
                    ellipse.move_center(
                        pixel[0] - start_pixel[0],
                        pixel[1] - start_pixel[1],
                        spacing,
                        columns,
                        rows,
                    )
                }
                ToolDragState::EllipseResizeWidth => {
                    let radius = (pixel[0] - ellipse.center[0]).abs() * spacing[1];
                    ellipse.set_width_mm(radius, spacing, columns, rows)
                }
                ToolDragState::EllipseResizeHeight => {
                    let radius = (pixel[1] - ellipse.center[1]).abs() * spacing[0];
                    ellipse.set_height_mm(radius, spacing, columns, rows)
                }
            },
        }
    }

    /// Begin drawing a ruler with a primary-button press on the image. The
    /// press itself is not a measurement: release with no movement returns to
    /// the waiting state.
    pub(super) fn start_ruler_pointer(&mut self, pixel: [f64; 2]) -> bool {
        if !self.active_tool_on_shown_frame() {
            return false;
        }
        if !self
            .current_image_ref()
            .is_some_and(|image| image.is_point_covered(pixel))
        {
            return false;
        }
        let Some(tool) = self.active_tool.as_mut() else {
            return false;
        };
        if tool.kind != ToolKind::Ruler {
            return false;
        }
        tool.draft = ToolDraft::Ruler(LineDraft {
            line: LineMeasurement { a: pixel, b: pixel },
            active_end: 1,
        });
        self.tool_drag = Some(ToolDragState::LineEndpoint);
        self.pointer_gesture = Some(PointerGesture::ToolDrag);
        true
    }

    /// Begin a Cobb-angle line with a primary-button press inside covered
    /// pixels. A zero-length gesture is restored to the previous draft.
    pub(super) fn start_cobb_pointer(&mut self, pixel: [f64; 2]) -> bool {
        if !self.active_tool_on_shown_frame() {
            return false;
        }
        if !self
            .current_image_ref()
            .is_some_and(|image| image.is_point_covered(pixel))
        {
            return false;
        }
        let Some(tool) = self.active_tool.as_mut() else {
            return false;
        };
        if tool.kind != ToolKind::CobbAngle {
            return false;
        }
        let ToolDraft::CobbAngle(draft) = &mut tool.draft else {
            return false;
        };
        let Some(index) = draft.missing_line_index() else {
            return false;
        };
        let previous = *draft;
        draft.begin_line(index, pixel);
        self.tool_drag = Some(ToolDragState::CobbEndpoint { previous });
        self.pointer_gesture = Some(PointerGesture::ToolDrag);
        true
    }

    pub(super) fn start_cobb_endpoint_drag(&mut self, line: usize, end: usize) -> bool {
        if !self.active_tool_on_shown_frame() {
            return false;
        }
        let Some(tool) = self.active_tool.as_mut() else {
            return false;
        };
        let ToolDraft::CobbAngle(draft) = &mut tool.draft else {
            return false;
        };
        if draft.lines.get(line).and_then(|slot| *slot).is_none() {
            return false;
        }
        let previous = *draft;
        draft.active_line = line;
        draft.active_end = end;
        self.tool_drag = Some(ToolDragState::CobbEndpoint { previous });
        self.pointer_gesture = Some(PointerGesture::ToolDrag);
        true
    }

    /// End a primary-button tool drag. A zero-length ruler gesture leaves no
    /// draft behind; a degenerate Cobb line restores the previous draft.
    pub(super) fn release_tool_drag(&mut self) {
        let drag = self.tool_drag.take();
        self.pointer_gesture = None;
        if let Some(tool) = self.active_tool.as_mut() {
            let reset_ruler = match (&drag, &mut tool.draft) {
                (Some(ToolDragState::LineEndpoint), ToolDraft::Ruler(draft)) => {
                    !draft.line.is_non_degenerate()
                }
                (Some(ToolDragState::CobbEndpoint { previous }), ToolDraft::CobbAngle(draft)) => {
                    if draft
                        .current_line()
                        .is_some_and(|line| !line.is_non_degenerate())
                    {
                        *draft = *previous;
                    }
                    false
                }
                _ => false,
            };
            if reset_ruler {
                tool.draft = ToolDraft::RulerPending;
            }
        }
    }
}
