//! Grid rectangles, hit testing and per-place display states without egui.
//!
//! Coordinates are logical screen points with the y axis downward, matching
//! `camera.rs` and the egui viewport. Internal dividers are snapped to physical
//! pixels so seams stay crisp at fractional DPI scales; the outer content
//! edges are kept exactly as measured. A zero-area cell is never returned and
//! never receives a hit.

use crate::session::Session;
use crate::workspace::{Layout, PlaceId};

/// Axis-aligned rectangle in logical screen points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridRect {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl GridRect {
    pub const fn new(min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> Self {
        Self {
            min_x,
            min_y,
            max_x,
            max_y,
        }
    }

    pub fn width(self) -> f64 {
        self.max_x - self.min_x
    }

    pub fn height(self) -> f64 {
        self.max_y - self.min_y
    }

    pub fn is_finite(self) -> bool {
        self.min_x.is_finite()
            && self.min_y.is_finite()
            && self.max_x.is_finite()
            && self.max_y.is_finite()
    }

    /// A cell is usable only when both sides are strictly positive.
    pub fn has_positive_area(self) -> bool {
        self.is_finite() && self.width() > 0.0 && self.height() > 0.0
    }

    /// Inclusive boundary test used for hit testing. Non-finite points and
    /// degenerate rectangles never contain anything.
    pub fn contains_inclusive(self, point: [f64; 2]) -> bool {
        self.has_positive_area()
            && point[0].is_finite()
            && point[1].is_finite()
            && point[0] >= self.min_x
            && point[0] <= self.max_x
            && point[1] >= self.min_y
            && point[1] <= self.max_y
    }

    pub fn intersect(self, other: Self) -> Option<Self> {
        let rect = Self::new(
            self.min_x.max(other.min_x),
            self.min_y.max(other.min_y),
            self.max_x.min(other.max_x),
            self.max_y.min(other.max_y),
        );
        rect.has_positive_area().then_some(rect)
    }
}

fn snap_to_pixels(value: f64, pixels_per_point: f64) -> f64 {
    let ppp = if pixels_per_point.is_finite() && pixels_per_point > 0.0 {
        pixels_per_point
    } else {
        1.0
    };
    let scaled = value * ppp;
    if scaled.is_finite() {
        scaled.round() / ppp
    } else {
        value
    }
}

/// Rectangles assigned to stable place identities for one visible layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlaceRects {
    order: [PlaceId; 4],
    rects: [Option<GridRect>; 4],
    visible_count: usize,
    content: Option<GridRect>,
}

impl PlaceRects {
    /// Split `area` for `layout`. `order` is the workspace order: the visible
    /// prefix fills the grid row by row. When `expanded`, only `active` keeps
    /// the whole content rectangle; the saved order is not changed.
    pub fn new(
        area: GridRect,
        layout: Layout,
        order: [PlaceId; 4],
        active: PlaceId,
        expanded: bool,
        pixels_per_point: f32,
    ) -> Self {
        let mut rects = [None; 4];
        let content = area.has_positive_area().then_some(area);
        let visible_count = if expanded { 1 } else { layout.visible_count() };
        let Some(content) = content else {
            return Self {
                order,
                rects,
                visible_count,
                content: None,
            };
        };
        if expanded {
            rects[active.index()] = Some(content);
            let mut displayed = order;
            displayed[0] = active;
            return Self {
                order: displayed,
                rects,
                visible_count,
                content: Some(content),
            };
        }
        let (columns, rows) = layout.columns_rows();
        let ppp = f64::from(pixels_per_point);
        let middle_x = snap_to_pixels((content.min_x + content.max_x) * 0.5, ppp)
            .clamp(content.min_x, content.max_x);
        let middle_y = snap_to_pixels((content.min_y + content.max_y) * 0.5, ppp)
            .clamp(content.min_y, content.max_y);
        for (slot, &place) in order.iter().enumerate().take(visible_count) {
            let column = slot % columns;
            let row = slot / columns;
            if row >= rows {
                break;
            }
            let (min_x, max_x) = if columns == 1 {
                (content.min_x, content.max_x)
            } else if column == 0 {
                (content.min_x, middle_x)
            } else {
                (middle_x, content.max_x)
            };
            let (min_y, max_y) = if rows == 1 {
                (content.min_y, content.max_y)
            } else if row == 0 {
                (content.min_y, middle_y)
            } else {
                (middle_y, content.max_y)
            };
            let rect = GridRect::new(min_x, min_y, max_x, max_y);
            if rect.has_positive_area() {
                rects[place.index()] = Some(rect);
            }
        }
        Self {
            order,
            rects,
            visible_count,
            content: Some(content),
        }
    }

    pub fn rect(&self, place: PlaceId) -> Option<GridRect> {
        self.rects[place.index()]
    }

    /// Place whose cell contains `point`. Shared seams belong to the later
    /// slot in row-major order (right or bottom neighbor), so every point in
    /// the content rectangle has one deterministic target and there is no
    /// dead seam between cells. Zero-area cells are skipped.
    pub fn hit(&self, point: [f64; 2]) -> Option<PlaceId> {
        let content = self.content?;
        if !point[0].is_finite()
            || !point[1].is_finite()
            || point[0] < content.min_x
            || point[0] > content.max_x
            || point[1] < content.min_y
            || point[1] > content.max_y
        {
            return None;
        }
        for slot in (0..self.visible_count).rev() {
            let place = self.order[slot];
            if self
                .rect(place)
                .is_some_and(|rect| rect.contains_inclusive(point))
            {
                return Some(place);
            }
        }
        None
    }

    pub fn visible_count(&self) -> usize {
        self.visible_count
    }
}

/// What one place should present, derived only from the session state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceDisplay {
    Empty,
    Loading,
    Failed,
    /// Assigned date/series is kept, but the linked target is outside its
    /// depth coverage: no pixels, HU, tools or measurements are shown.
    OutOfCoverage,
    Shown,
    /// The previously shown frame stays visible while a newer target is
    /// pending, refused or failed; labels keep describing the shown frame.
    Replacing,
}

impl PlaceDisplay {
    pub fn from_session(session: &Session) -> Self {
        if session.is_out_of_coverage() {
            return Self::OutOfCoverage;
        }
        let error = session.error_message().is_some();
        if let Some(shown) = session.shown() {
            let pending =
                session.is_loading() || session.requested() != Some(shown.position) || error;
            return if pending {
                Self::Replacing
            } else {
                Self::Shown
            };
        }
        if error {
            Self::Failed
        } else if session.assigned_series().is_none() {
            Self::Empty
        } else {
            Self::Loading
        }
    }

    pub fn shows_frame(self) -> bool {
        matches!(self, Self::Shown | Self::Replacing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area() -> GridRect {
        GridRect::new(10.0, 20.0, 810.0, 620.0)
    }

    fn order() -> [PlaceId; 4] {
        [PlaceId::ONE, PlaceId::TWO, PlaceId::THREE, PlaceId::FOUR]
    }

    #[test]
    fn single_layout_gives_the_whole_area_to_the_first_place() {
        let rects = PlaceRects::new(area(), Layout::Single, order(), PlaceId::ONE, false, 1.0);
        assert_eq!(rects.rect(PlaceId::ONE), Some(area()));
        for place in [PlaceId::TWO, PlaceId::THREE, PlaceId::FOUR] {
            assert_eq!(rects.rect(place), None);
        }
        assert_eq!(rects.hit([10.0, 20.0]), Some(PlaceId::ONE));
        assert_eq!(rects.hit([810.0, 620.0]), Some(PlaceId::ONE));
        assert_eq!(rects.hit([9.99, 20.0]), None);
        assert_eq!(rects.hit([10.0, 620.01]), None);
    }

    #[test]
    fn pair_layout_is_left_to_right_and_uses_the_saved_order() {
        let ordered = [PlaceId::THREE, PlaceId::ONE, PlaceId::TWO, PlaceId::FOUR];
        let rects = PlaceRects::new(area(), Layout::Pair, ordered, PlaceId::THREE, false, 1.0);
        let left = rects.rect(PlaceId::THREE).expect("left");
        let right = rects.rect(PlaceId::ONE).expect("right");
        assert_eq!(left, GridRect::new(10.0, 20.0, 410.0, 620.0));
        assert_eq!(right, GridRect::new(410.0, 20.0, 810.0, 620.0));
        assert_eq!(left.max_x, right.min_x);
        assert_eq!(rects.rect(PlaceId::TWO), None);
        assert_eq!(rects.rect(PlaceId::FOUR), None);
    }

    #[test]
    fn grid_layout_is_row_major_and_seams_hit_the_later_cell() {
        let rects = PlaceRects::new(area(), Layout::Grid, order(), PlaceId::ONE, false, 1.0);
        let one = rects.rect(PlaceId::ONE).unwrap();
        let two = rects.rect(PlaceId::TWO).unwrap();
        let three = rects.rect(PlaceId::THREE).unwrap();
        let four = rects.rect(PlaceId::FOUR).unwrap();
        assert_eq!(one, GridRect::new(10.0, 20.0, 410.0, 320.0));
        assert_eq!(two, GridRect::new(410.0, 20.0, 810.0, 320.0));
        assert_eq!(three, GridRect::new(10.0, 320.0, 410.0, 620.0));
        assert_eq!(four, GridRect::new(410.0, 320.0, 810.0, 620.0));
        assert_eq!(one.max_x, two.min_x);
        assert_eq!(one.max_y, three.min_y);
        assert_eq!(two.max_y, four.min_y);
        assert_eq!(three.max_x, four.min_x);
        // Vertical, horizontal and corner seams are never dead or ambiguous.
        assert_eq!(rects.hit([410.0, 100.0]), Some(PlaceId::TWO));
        assert_eq!(rects.hit([409.999, 100.0]), Some(PlaceId::ONE));
        assert_eq!(rects.hit([100.0, 320.0]), Some(PlaceId::THREE));
        assert_eq!(rects.hit([100.0, 319.999]), Some(PlaceId::ONE));
        assert_eq!(rects.hit([410.0, 320.0]), Some(PlaceId::FOUR));
        // Interior points map to their own place.
        assert_eq!(rects.hit([200.0, 200.0]), Some(PlaceId::ONE));
        assert_eq!(rects.hit([600.0, 200.0]), Some(PlaceId::TWO));
        assert_eq!(rects.hit([200.0, 500.0]), Some(PlaceId::THREE));
        assert_eq!(rects.hit([600.0, 500.0]), Some(PlaceId::FOUR));
        assert_eq!(rects.hit([f64::NAN, 100.0]), None);
    }

    #[test]
    fn dpi_snapping_keeps_seams_shared_and_within_the_area() {
        for ppp in [1.0f32, 1.25, 1.5, 2.0] {
            let rects = PlaceRects::new(area(), Layout::Grid, order(), PlaceId::ONE, false, ppp);
            let one = rects.rect(PlaceId::ONE).unwrap();
            let two = rects.rect(PlaceId::TWO).unwrap();
            let three = rects.rect(PlaceId::THREE).unwrap();
            let four = rects.rect(PlaceId::FOUR).unwrap();
            assert_eq!(one.max_x, two.min_x);
            assert_eq!(three.max_x, four.min_x);
            assert_eq!(one.max_y, three.min_y);
            assert_eq!(two.max_y, four.min_y);
            assert_eq!(one.min_x, 10.0);
            assert_eq!(four.max_x, 810.0);
            assert_eq!(one.min_y, 20.0);
            assert_eq!(four.max_y, 620.0);
            let scale = f64::from(ppp);
            for edge in [one.max_x, one.max_y] {
                let pixels = edge * scale;
                assert!(
                    (pixels - pixels.round()).abs() < 1e-6,
                    "ppp={ppp} edge={edge}"
                );
            }
        }
    }

    #[test]
    fn narrow_and_degenerate_areas_produce_no_usable_cells() {
        for area in [
            GridRect::new(0.0, 0.0, 0.0, 100.0),
            GridRect::new(0.0, 0.0, 100.0, 0.0),
            GridRect::new(0.0, 0.0, -10.0, 100.0),
            GridRect::new(f64::NAN, 0.0, 100.0, 100.0),
            GridRect::new(0.0, 0.0, f64::INFINITY, 100.0),
        ] {
            let rects = PlaceRects::new(area, Layout::Grid, order(), PlaceId::ONE, false, 1.0);
            for place in PlaceId::ALL {
                assert_eq!(rects.rect(place), None);
            }
            assert_eq!(rects.hit([0.0, 0.0]), None);
        }
        // Sub-pixel width at DPI 1 collapses one column after snapping; the
        // remaining column is still valid and the collapsed cell is inert.
        let rects = PlaceRects::new(
            GridRect::new(10.0, 10.0, 10.4, 100.0),
            Layout::Pair,
            order(),
            PlaceId::ONE,
            false,
            1.0,
        );
        assert_eq!(rects.rect(PlaceId::ONE), None);
        assert_eq!(
            rects.rect(PlaceId::TWO),
            Some(GridRect::new(10.0, 10.0, 10.4, 100.0))
        );
        assert_eq!(rects.hit([10.2, 50.0]), Some(PlaceId::TWO));
        // At DPI 2 the same logical width is a full physical pixel, so both
        // cells survive only when each is at least one physical pixel wide.
        let rects = PlaceRects::new(
            GridRect::new(10.0, 10.0, 11.0, 100.0),
            Layout::Pair,
            order(),
            PlaceId::ONE,
            false,
            2.0,
        );
        assert_eq!(
            rects.rect(PlaceId::ONE),
            Some(GridRect::new(10.0, 10.0, 10.5, 100.0))
        );
        assert_eq!(
            rects.rect(PlaceId::TWO),
            Some(GridRect::new(10.5, 10.0, 11.0, 100.0))
        );
    }

    #[test]
    fn expanding_keeps_only_the_active_place_in_the_saved_order() {
        let ordered = [PlaceId::TWO, PlaceId::FOUR, PlaceId::ONE, PlaceId::THREE];
        let rects = PlaceRects::new(area(), Layout::Grid, ordered, PlaceId::FOUR, true, 1.0);
        assert_eq!(rects.rect(PlaceId::FOUR), Some(area()));
        for place in [PlaceId::ONE, PlaceId::TWO, PlaceId::THREE] {
            assert_eq!(rects.rect(place), None);
        }
        assert_eq!(rects.hit([100.0, 100.0]), Some(PlaceId::FOUR));
    }

    #[test]
    fn display_states_distinguish_empty_loading_failed_shown_and_replacement() {
        use crate::frame::Image;
        use crate::series::{Catalog, FrameRef, Series};
        use crate::session::Position;
        use std::path::PathBuf;

        let catalog = Catalog {
            series: vec![Series {
                study_instance_uid: "study".into(),
                series_instance_uid: "series".into(),
                series_number: Some(1),
                frames: vec![
                    FrameRef::file(PathBuf::from("f0.dcm"), "sop0", 0.0),
                    FrameRef::file(PathBuf::from("f1.dcm"), "sop1", 1.0),
                ],
                ..Series::default()
            }],
            skipped: 0,
            sources_total: 1,
            sources_failed: 0,
        };
        let image = || Image::new(2, 2, [1.0, 1.0], vec![0.0; 4]).unwrap();

        let mut empty = Session::unassigned(std::sync::Arc::new(catalog.clone()), 0);
        assert_eq!(PlaceDisplay::from_session(&empty), PlaceDisplay::Empty);
        assert!(!PlaceDisplay::Empty.shows_frame());

        empty.assign_series_index(0);
        assert_eq!(PlaceDisplay::from_session(&empty), PlaceDisplay::Loading);
        let request = empty.sync().expect("request");
        assert_eq!(PlaceDisplay::from_session(&empty), PlaceDisplay::Loading);
        empty.handle_response(
            crate::session::DecodeResponse {
                generation: request.generation,
                id: request.id,
                result: Ok(image()),
            },
            8192,
        );
        assert_eq!(PlaceDisplay::from_session(&empty), PlaceDisplay::Shown);
        assert!(PlaceDisplay::Shown.shows_frame());

        // Navigating to another slice leaves the old shown frame visible
        // while the replacement is pending.
        empty.navigate_slice(1);
        assert_eq!(PlaceDisplay::from_session(&empty), PlaceDisplay::Replacing);
        assert!(PlaceDisplay::Replacing.shows_frame());
        let request = empty.sync().expect("slice request");
        empty.handle_response(
            crate::session::DecodeResponse {
                generation: request.generation,
                id: request.id,
                result: Err(crate::dicom::LoadError::Corrupt),
            },
            8192,
        );
        assert_eq!(PlaceDisplay::from_session(&empty), PlaceDisplay::Failed);
        assert!(!PlaceDisplay::Failed.shows_frame());

        // Budget refusal keeps the shown frame and is reported as replacement.
        let mut shown = Session::with_generation(catalog, 0);
        let request = shown.sync().unwrap();
        shown.handle_response(
            crate::session::DecodeResponse {
                generation: request.generation,
                id: request.id,
                result: Ok(image()),
            },
            8192,
        );
        assert!(shown.navigate_slice(1));
        let request = shown.sync().expect("pending");
        let _ = request;
        assert!(shown.note_budget_refusal("budget"));
        assert_eq!(PlaceDisplay::from_session(&shown), PlaceDisplay::Replacing);
        assert_eq!(
            shown.requested(),
            Some(Position {
                series: 0,
                slice: 1
            })
        );
    }
}
