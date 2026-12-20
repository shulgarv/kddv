//! Pure placement and wrapping for the ellipse density label, independent of
//! egui. Screen coordinates are logical points with the y axis downward.

/// Gap between the ellipse bounding box and an outside label.
pub const ELLIPSE_LABEL_GAP: f64 = 8.0;
/// Margin kept between the label and the panel edges.
pub const ELLIPSE_LABEL_MARGIN: f64 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl Rect {
    pub fn new(min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> Self {
        Self {
            min_x,
            min_y,
            max_x,
            max_y,
        }
    }

    pub fn width(&self) -> f64 {
        self.max_x - self.min_x
    }

    pub fn height(&self) -> f64 {
        self.max_y - self.min_y
    }

    pub fn center_x(&self) -> f64 {
        (self.min_x + self.max_x) * 0.5
    }

    pub fn center_y(&self) -> f64 {
        (self.min_y + self.max_y) * 0.5
    }

    pub fn is_finite(&self) -> bool {
        self.min_x.is_finite()
            && self.min_y.is_finite()
            && self.max_x.is_finite()
            && self.max_y.is_finite()
    }

    pub fn translated(&self, dx: f64, dy: f64) -> Self {
        Self::new(
            self.min_x + dx,
            self.min_y + dy,
            self.max_x + dx,
            self.max_y + dy,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LabelSide {
    Right,
    Left,
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LabelPlacement {
    pub rect: Rect,
    pub side: LabelSide,
    /// Area of the label rectangle that still lies over the ellipse after
    /// clamping to the panel (0 when a free side was found).
    pub overlap_ellipse: f64,
}

pub fn overlap_area(a: Rect, b: Rect) -> f64 {
    let width = (a.max_x.min(b.max_x) - a.min_x.max(b.min_x)).max(0.0);
    let height = (a.max_y.min(b.max_y) - a.min_y.max(b.min_y)).max(0.0);
    width * height
}

fn clamp_rect(rect: Rect, panel: Rect) -> Rect {
    let min_x = if rect.width() <= panel.width() {
        rect.min_x.clamp(panel.min_x, panel.max_x - rect.width())
    } else {
        panel.min_x
    };
    let min_y = if rect.height() <= panel.height() {
        rect.min_y.clamp(panel.min_y, panel.max_y - rect.height())
    } else {
        panel.min_y
    };
    let shifted = rect.translated(min_x - rect.min_x, min_y - rect.min_y);
    if rect.width() > panel.width() || rect.height() > panel.height() {
        // Keep the origin at the panel's top-left, extending only to the
        // right/bottom where the panel cannot contain the label anyway.
        shifted
    } else {
        shifted
    }
}

fn candidate(ellipse: Rect, width: f64, height: f64, side: LabelSide, gap: f64) -> Rect {
    let min_x = match side {
        LabelSide::Right => ellipse.max_x + gap,
        LabelSide::Left => ellipse.min_x - gap - width,
        LabelSide::Top | LabelSide::Bottom => ellipse.center_x() - width * 0.5,
    };
    let min_y = match side {
        LabelSide::Bottom => ellipse.max_y + gap,
        LabelSide::Top => ellipse.min_y - gap - height,
        LabelSide::Right | LabelSide::Left => ellipse.center_y() - height * 0.5,
    };
    Rect::new(min_x, min_y, min_x + width, min_y + height)
}

/// Place a `width` x `height` label outside the ellipse bounding box.
///
/// Preference is right, left, top, bottom. Each candidate is clamped into the
/// panel so it is never cut off at panel edges when it fits; the first one
/// that does not overlap the ellipse wins. If no side is free, choose the
/// candidate with minimal overlap with the ellipse (ties keep preference
/// order) while still keeping it inside the panel as far as its size allows.
pub fn place_ellipse_label(ellipse: Rect, panel: Rect, width: f64, height: f64) -> LabelPlacement {
    if !ellipse.is_finite()
        || !panel.is_finite()
        || !width.is_finite()
        || !height.is_finite()
        || width < 0.0
        || height < 0.0
        || panel.width() < 0.0
        || panel.height() < 0.0
    {
        return LabelPlacement {
            rect: Rect::new(panel.min_x, panel.min_y, panel.min_x, panel.min_y),
            side: LabelSide::Right,
            overlap_ellipse: 0.0,
        };
    }
    let inner = Rect::new(
        panel.min_x + ELLIPSE_LABEL_MARGIN,
        panel.min_y + ELLIPSE_LABEL_MARGIN,
        panel.max_x - ELLIPSE_LABEL_MARGIN,
        panel.max_y - ELLIPSE_LABEL_MARGIN,
    );
    let panel = if inner.width() >= 0.0 && inner.height() >= 0.0 {
        inner
    } else {
        panel
    };
    let sides = [
        LabelSide::Right,
        LabelSide::Left,
        LabelSide::Top,
        LabelSide::Bottom,
    ];
    let mut best: Option<LabelPlacement> = None;
    for side in sides {
        let raw = candidate(ellipse, width, height, side, ELLIPSE_LABEL_GAP);
        let rect = clamp_rect(raw, panel);
        let overlap = overlap_area(rect, ellipse);
        let placement = LabelPlacement {
            rect,
            side,
            overlap_ellipse: overlap,
        };
        if overlap <= 0.0 {
            return placement;
        }
        if best.is_none_or(|previous| overlap < previous.overlap_ellipse) {
            best = Some(placement);
        }
    }
    best.unwrap_or(LabelPlacement {
        rect: Rect::new(panel.min_x, panel.min_y, panel.min_x, panel.min_y),
        side: LabelSide::Right,
        overlap_ellipse: 0.0,
    })
}

/// Greedily wrap metric parts at `" · "` boundaries so each line's measured
/// width fits `max_width` when possible. A single part is never split.
pub fn wrap_label_parts(
    parts: &[String],
    max_width: f64,
    measure: &dyn Fn(&str) -> f64,
) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    for part in parts {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if current.is_empty() {
            current.push_str(part);
            continue;
        }
        let candidate = format!("{current} · {part}");
        let width = measure(&candidate);
        if width.is_finite() && width <= max_width {
            current = candidate;
        } else {
            lines.push(std::mem::take(&mut current));
            current.push_str(part);
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push("—".to_string());
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel(width: f64, height: f64) -> Rect {
        Rect::new(0.0, 0.0, width, height)
    }

    fn ellipse_rect(cx: f64, cy: f64, rx: f64, ry: f64) -> Rect {
        Rect::new(cx - rx, cy - ry, cx + rx, cy + ry)
    }

    #[test]
    fn center_prefers_right_and_stays_outside_the_contour() {
        let panel = panel(800.0, 600.0);
        let ellipse = ellipse_rect(400.0, 300.0, 60.0, 40.0);
        let placed = place_ellipse_label(ellipse, panel, 180.0, 24.0);
        assert_eq!(placed.side, LabelSide::Right);
        assert_eq!(placed.overlap_ellipse, 0.0);
        assert!((placed.rect.min_x - (ellipse.max_x + ELLIPSE_LABEL_GAP)).abs() < 1e-9);
        assert!((placed.rect.center_y() - ellipse.center_y()).abs() < 1e-9);
        assert!(placed.rect.max_x <= panel.max_x);
    }

    #[test]
    fn edges_choose_a_side_that_fits_inside_the_panel() {
        let panel = panel(300.0, 200.0);
        // Near the right edge, the right side cannot fit: left is chosen.
        let right_edge = ellipse_rect(270.0, 100.0, 20.0, 20.0);
        let placed = place_ellipse_label(right_edge, panel, 120.0, 22.0);
        assert_eq!(placed.side, LabelSide::Left);
        assert_eq!(placed.overlap_ellipse, 0.0);
        assert!(placed.rect.min_x >= panel.min_x);
        assert!(placed.rect.max_x <= panel.max_x);

        // Wide ellipse leaves no horizontal space, so bottom or top is chosen
        // (preference order tries top before bottom).
        let wide = ellipse_rect(150.0, 100.0, 148.0, 10.0);
        let placed = place_ellipse_label(wide, panel, 120.0, 22.0);
        assert!(matches!(placed.side, LabelSide::Top | LabelSide::Bottom));
        assert_eq!(placed.overlap_ellipse, 0.0);
        assert!(placed.rect.min_y >= panel.min_y);
        assert!(placed.rect.max_y <= panel.max_y);

        // Near the bottom, a tall ellipse forces the top side.
        let tall = ellipse_rect(150.0, 100.0, 140.0, 60.0);
        let placed = place_ellipse_label(tall, panel, 100.0, 22.0);
        assert_eq!(placed.side, LabelSide::Top);
        assert_eq!(placed.overlap_ellipse, 0.0);
    }

    #[test]
    fn corners_stay_inside_the_panel_without_overlapping() {
        let panel = panel(400.0, 300.0);
        for (cx, cy, rx, ry) in [
            (20.0, 20.0, 15.0, 12.0),
            (380.0, 20.0, 15.0, 12.0),
            (20.0, 280.0, 15.0, 12.0),
            (380.0, 280.0, 15.0, 12.0),
        ] {
            let ellipse = ellipse_rect(cx, cy, rx, ry);
            let placed = place_ellipse_label(ellipse, panel, 140.0, 24.0);
            assert_eq!(placed.overlap_ellipse, 0.0, "{cx}/{cy}");
            assert!(placed.rect.min_x >= panel.min_x, "{cx}/{cy}");
            assert!(placed.rect.max_x <= panel.max_x, "{cx}/{cy}");
            assert!(placed.rect.min_y >= panel.min_y, "{cx}/{cy}");
            assert!(placed.rect.max_y <= panel.max_y, "{cx}/{cy}");
        }
    }

    #[test]
    fn large_ellipse_chooses_minimal_overlap_and_stays_in_panel() {
        let panel = panel(400.0, 300.0);
        let huge = ellipse_rect(200.0, 150.0, 190.0, 140.0);
        let placed = place_ellipse_label(huge, panel, 200.0, 40.0);
        assert!(placed.overlap_ellipse > 0.0);
        assert!(placed.rect.min_x >= panel.min_x);
        assert!(placed.rect.max_x <= panel.max_x);
        assert!(placed.rect.min_y >= panel.min_y);
        assert!(placed.rect.max_y <= panel.max_y);
        // Deterministic for unchanged geometry (no jumping).
        assert_eq!(place_ellipse_label(huge, panel, 200.0, 40.0), placed);
        // Minimum overlap among the four candidate positions.
        let candidates = [
            LabelSide::Right,
            LabelSide::Left,
            LabelSide::Top,
            LabelSide::Bottom,
        ];
        let inner = Rect::new(
            panel.min_x + ELLIPSE_LABEL_MARGIN,
            panel.min_y + ELLIPSE_LABEL_MARGIN,
            panel.max_x - ELLIPSE_LABEL_MARGIN,
            panel.max_y - ELLIPSE_LABEL_MARGIN,
        );
        let min_overlap = candidates
            .into_iter()
            .map(|side| {
                let raw = candidate(huge, 200.0, 40.0, side, ELLIPSE_LABEL_GAP);
                overlap_area(clamp_rect(raw, inner), huge)
            })
            .fold(f64::INFINITY, f64::min);
        assert!((placed.overlap_ellipse - min_overlap).abs() < 1e-9);
    }

    #[test]
    fn placements_for_one_and_five_metrics_differ_only_by_measured_size() {
        let wide_panel = panel(500.0, 400.0);
        let ellipse = ellipse_rect(250.0, 200.0, 50.0, 40.0);
        let measure = |text: &str| text.chars().count() as f64 * 7.0;
        let one = wrap_label_parts(&["4.0 HU".to_string()], 300.0, &measure);
        let five = wrap_label_parts(
            &[
                "ср 4.0 HU".to_string(),
                "мин 1.0 HU".to_string(),
                "макс 7.0 HU".to_string(),
                "SD 2.0 HU".to_string(),
                "площадь 18.8 мм²".to_string(),
            ],
            300.0,
            &measure,
        );
        let size = |lines: &[String]| -> (f64, f64) {
            let width = lines.iter().map(|line| measure(line)).fold(0.0, f64::max) + 10.0;
            let height = lines.len() as f64 * 14.0 + 5.0;
            (width, height)
        };
        let (w1, h1) = size(&one);
        let (w5, h5) = size(&five);
        let placed_one = place_ellipse_label(ellipse, wide_panel, w1, h1);
        let placed_five = place_ellipse_label(ellipse, wide_panel, w5, h5);
        assert_eq!(placed_one.side, LabelSide::Right);
        assert_eq!(placed_one.overlap_ellipse, 0.0);
        assert!(placed_one.rect.width() == w1 && placed_one.rect.height() == h1);
        assert!(placed_five.rect.width() == w5 && placed_five.rect.height() == h5);
        assert!(placed_five.rect.max_x <= wide_panel.max_x);
        assert!(placed_five.rect.max_y <= wide_panel.max_y);
        assert!(five.len() >= one.len());

        // On a narrow panel the long label wraps further and stays inside.
        let narrow_panel = panel(180.0, 400.0);
        let wrapped = wrap_label_parts(
            &[
                "ср 4.0 HU".to_string(),
                "мин 1.0 HU".to_string(),
                "макс 7.0 HU".to_string(),
                "SD 2.0 HU".to_string(),
                "площадь 18.8 мм²".to_string(),
            ],
            140.0,
            &measure,
        );
        let (wn, hn) = size(&wrapped);
        let placed =
            place_ellipse_label(ellipse_rect(90.0, 200.0, 20.0, 20.0), narrow_panel, wn, hn);
        assert!(placed.rect.max_x <= narrow_panel.max_x);
        assert!(placed.rect.max_y <= narrow_panel.max_y);
        assert!(wrapped.len() > five.len());
    }

    #[test]
    fn narrow_panel_holds_label_at_its_left_edge_as_far_as_size_allows() {
        let panel = panel(120.0, 200.0);
        let ellipse = ellipse_rect(60.0, 100.0, 20.0, 20.0);
        let placed = place_ellipse_label(ellipse, panel, 180.0, 24.0);
        assert!((placed.rect.min_x - (panel.min_x + ELLIPSE_LABEL_MARGIN)).abs() < 1e-9);
        assert!(placed.rect.width() == 180.0);
        assert!(placed.rect.min_y >= ELLIPSE_LABEL_MARGIN);
    }

    #[test]
    fn one_metric_stays_one_line_and_five_metrics_wrap_between_metrics() {
        let measure = |text: &str| text.chars().count() as f64 * 7.0;
        let one = vec!["4.0 HU".to_string()];
        assert_eq!(wrap_label_parts(&one, 200.0, &measure), one);

        let five = vec![
            "ср 4.0 HU".to_string(),
            "мин 1.0 HU".to_string(),
            "макс 7.0 HU".to_string(),
            "SD 2.0 HU".to_string(),
            "площадь 18.8 мм²".to_string(),
        ];
        let lines = wrap_label_parts(&five, 150.0, &measure);
        assert!(lines.len() >= 2);
        for line in &lines {
            assert!(measure(line) <= 150.0, "{line}");
            // No metric is split across lines.
            for part in line.split(" · ") {
                assert!(five.iter().any(|metric| metric == part), "{part}");
            }
        }
        let joined = lines.join(" ");
        for item in &five {
            assert!(joined.contains(item), "{item}");
        }
        // Very narrow width still keeps one metric per line.
        let narrow = wrap_label_parts(&five, 1.0, &measure);
        assert_eq!(narrow.len(), 5);
    }
}
