//! Keyboard and mouse action routing for the visible viewing windows.
//!
//! The workspace model owns layout, focus and expansion; this module owns the
//! transient routing state around it: the temporary layout chooser, pointer
//! capture until release and the compact hover/overlay hit regions recorded by
//! the drawing layer. It has no egui dependency so the same decisions can be
//! tested with pure values and through real egui events in the application.

use crate::view_grid::GridRect;
use crate::workspace::{Layout, PlaceId, Workspace};

/// Layout selected by a digit while the temporary chooser is open. Outside the
/// chooser the digits stay W/C presets, so this mapping is never global.
pub fn layout_for_choice_key(number: u8) -> Option<Layout> {
    match number {
        1 => Some(Layout::Single),
        2 => Some(Layout::Pair),
        4 => Some(Layout::Grid),
        _ => None,
    }
}

/// Compact pointer action recorded near a frame or in the snapshot line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerAction {
    /// Explicit return from the temporary single-series MPR opened from a grid
    /// back to the original 2D grid context.
    ReturnTo2D,
    /// Temporary button of the anchor placement draft accepts the current point.
    AcceptAnchorSetup,
    /// Temporary button of the anchor placement draft cancels the draft.
    CancelAnchorSetup,
    /// Compact link state in a place caption opens the temporary link menu.
    OpenSyncMenu,
    /// Linked pair MPR: cycle the common comparison projection (Tab).
    PairCycleProjection,
    /// Linked pair MPR: switch between the pair and the active-date correction.
    PairToggleCorrection,
    /// Linked pair MPR: show or hide the crosshairs (C).
    PairToggleCrosshair,
    /// Pair correction triptych: rotate the active date one degree counter-clockwise.
    PairRotateLeft,
    /// Pair correction triptych: rotate the active date one degree clockwise.
    PairRotateRight,
    /// Pair correction triptych: reset the active date orientation.
    PairResetRotation,
    /// Single MPR: open the temporary slab mode/thickness selector.
    OpenMprSlabMenu,
    /// Single MPR: adjust exact slab thickness by one downward step.
    MprSlabThicknessDown,
    /// Single MPR: adjust exact slab thickness by one upward step.
    MprSlabThicknessUp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerRegionKind {
    /// The region belongs to an overlaid control or placeholder: a press there
    /// must not start a view gesture or move focus.
    Blocked,
    Action(PointerAction),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerRegion {
    pub rect: GridRect,
    pub kind: PointerRegionKind,
}

/// Regions recorded by the last drawn grid frame. Later entries sit on top,
/// matching painter/interaction order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PointerMap {
    regions: Vec<PointerRegion>,
}

impl PointerMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.regions.clear();
    }

    pub fn push_blocked(&mut self, rect: GridRect) {
        if rect.has_positive_area() {
            self.regions.push(PointerRegion {
                rect,
                kind: PointerRegionKind::Blocked,
            });
        }
    }

    pub fn push_action(&mut self, rect: GridRect, action: PointerAction) {
        if rect.has_positive_area() {
            self.regions.push(PointerRegion {
                rect,
                kind: PointerRegionKind::Action(action),
            });
        }
    }

    pub fn at(&self, point: [f64; 2]) -> Option<PointerRegion> {
        self.regions
            .iter()
            .rev()
            .copied()
            .find(|region| region.rect.contains_inclusive(point))
    }

    pub fn regions(&self) -> &[PointerRegion] {
        &self.regions
    }
}

/// Transient grid input routing state kept beside the workspace.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewRoute {
    chooser_open: bool,
    captured: Option<PlaceId>,
}

impl ViewRoute {
    pub fn new() -> Self {
        Self::default()
    }

    /// New generation or leaving the viewer cancels every transient target.
    pub fn reset(&mut self) {
        self.chooser_open = false;
        self.captured = None;
    }

    pub fn chooser_open(&self) -> bool {
        self.chooser_open
    }

    pub fn open_chooser(&mut self) -> bool {
        if self.chooser_open {
            return false;
        }
        self.chooser_open = true;
        true
    }

    pub fn cancel_chooser(&mut self) -> bool {
        let was_open = self.chooser_open;
        self.chooser_open = false;
        was_open
    }

    /// Digit while the chooser is open selects a layout and closes the chooser.
    pub fn take_choice_number(&mut self, number: u8) -> Option<Layout> {
        if !self.chooser_open {
            return None;
        }
        let layout = layout_for_choice_key(number)?;
        self.chooser_open = false;
        Some(layout)
    }

    pub fn take_choice(&mut self, layout: Layout) -> bool {
        if !self.chooser_open {
            return false;
        }
        self.chooser_open = false;
        let _ = layout;
        true
    }

    /// Apply an explicit layout choice. Choosing the current layout while
    /// expanded still finishes the expansion: the choice is explicit.
    pub fn choose_layout(&mut self, workspace: &mut Workspace, layout: Layout) -> bool {
        self.chooser_open = false;
        if workspace.layout() == layout {
            workspace.collapse()
        } else {
            workspace.set_layout(layout)
        }
    }

    /// H/L: cyclic focus over visible places (including empty ones); while
    /// expanded only over filled places of this grid, without reordering.
    /// In 1×1 hidden places are never visited.
    pub fn focus_step(&mut self, workspace: &mut Workspace, delta: i32) -> bool {
        if self.chooser_open {
            return false;
        }
        workspace.focus_step(delta)
    }

    /// Explicit click on a visible place focuses it under the same expanded
    /// rules as the workspace model.
    pub fn focus_place(&mut self, workspace: &mut Workspace, place: PlaceId) -> bool {
        if self.chooser_open {
            return false;
        }
        workspace.focus_place(place)
    }

    /// Enter or an image double-click expands the active filled place or
    /// returns to the grid keeping the last shown place active.
    pub fn toggle_expand(&mut self, workspace: &mut Workspace) -> bool {
        if self.chooser_open {
            return false;
        }
        workspace.toggle_expanded()
    }

    pub fn begin_capture(&mut self, place: PlaceId) -> bool {
        if self.captured == Some(place) {
            return false;
        }
        self.captured = Some(place);
        true
    }

    pub fn captured(&self) -> Option<PlaceId> {
        self.captured
    }

    pub fn end_capture(&mut self) -> Option<PlaceId> {
        self.captured.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::series::{Catalog, FrameRef, Series};
    use std::path::PathBuf;

    fn frame(name: &str) -> FrameRef {
        FrameRef::file(PathBuf::from(format!("{name}.dcm")), name.to_string(), 0.0)
    }

    fn catalog() -> Catalog {
        Catalog {
            series: vec![Series {
                study_instance_uid: "study.1".to_string(),
                series_instance_uid: "series.1".to_string(),
                series_number: Some(1),
                frames: vec![frame("f0"), frame("f1")],
                ..Series::default()
            }],
            skipped: 0,
            sources_total: 1,
            sources_failed: 0,
        }
    }

    fn workspace() -> Workspace {
        Workspace::new(3, catalog())
    }

    #[test]
    fn chooser_digits_only_work_while_open_and_close_it() {
        assert_eq!(layout_for_choice_key(1), Some(Layout::Single));
        assert_eq!(layout_for_choice_key(2), Some(Layout::Pair));
        assert_eq!(layout_for_choice_key(3), None);
        assert_eq!(layout_for_choice_key(4), Some(Layout::Grid));

        let mut route = ViewRoute::new();
        assert!(!route.chooser_open());
        assert_eq!(route.take_choice_number(2), None);
        assert!(route.open_chooser());
        assert!(!route.open_chooser());
        assert_eq!(route.take_choice_number(3), None);
        assert!(route.chooser_open());
        assert_eq!(route.take_choice_number(2), Some(Layout::Pair));
        assert!(!route.chooser_open());
        assert_eq!(route.take_choice_number(4), None);

        assert!(route.open_chooser());
        assert!(route.take_choice(Layout::Grid));
        assert!(!route.take_choice(Layout::Grid));
        assert!(!route.chooser_open());
    }

    #[test]
    fn chooser_layout_change_collapses_expansion_even_for_the_same_layout() {
        let mut route = ViewRoute::new();
        let mut workspace = workspace();
        assert!(workspace.set_layout(Layout::Grid));
        assert!(workspace.assign_series(PlaceId::ONE, 0));
        assert!(workspace.expand());
        assert!(!route.chooser_open());

        // Choosing another layout finishes expansion through set_layout.
        assert!(route.choose_layout(&mut workspace, Layout::Pair));
        assert_eq!(workspace.layout(), Layout::Pair);
        assert!(!workspace.expanded());
        assert!(!route.chooser_open());

        // Choosing the current layout explicitly must also finish expansion.
        assert!(workspace.expand());
        assert!(route.choose_layout(&mut workspace, Layout::Pair));
        assert_eq!(workspace.layout(), Layout::Pair);
        assert!(!workspace.expanded());
    }

    #[test]
    fn focus_step_covers_empty_grid_places_and_never_hidden_windows() {
        let mut route = ViewRoute::new();
        let mut workspace = workspace();
        assert!(workspace.set_layout(Layout::Grid));
        assert!(route.focus_step(&mut workspace, 1));
        assert_eq!(workspace.active(), PlaceId::TWO);
        assert!(route.focus_step(&mut workspace, 1));
        assert_eq!(workspace.active(), PlaceId::THREE);
        assert!(route.focus_step(&mut workspace, 1));
        assert_eq!(workspace.active(), PlaceId::FOUR);
        // Empty places are valid focus targets in the grid.
        assert!(route.focus_step(&mut workspace, 1));
        assert_eq!(workspace.active(), PlaceId::ONE);
        assert!(route.focus_step(&mut workspace, -1));
        assert_eq!(workspace.active(), PlaceId::FOUR);

        // 1×1 has only one visible place; hidden windows never take focus.
        assert!(workspace.set_layout(Layout::Single));
        assert!(!route.focus_step(&mut workspace, 1));
        assert!(!route.focus_step(&mut workspace, -1));
        assert_eq!(workspace.active(), PlaceId::ONE);
        assert_eq!(workspace.visible(), &[PlaceId::ONE]);
        // Only the visible place can be focused by a click.
        assert!(!route.focus_place(&mut workspace, PlaceId::TWO));
        assert!(!route.focus_step(&mut workspace, 1));
    }

    #[test]
    fn expanded_focus_visits_only_filled_places_and_collapse_keeps_last() {
        let mut route = ViewRoute::new();
        let mut workspace = workspace();
        assert!(workspace.set_layout(Layout::Grid));
        assert!(workspace.assign_series(PlaceId::ONE, 0));
        assert!(workspace.assign_series(PlaceId::THREE, 0));
        assert!(workspace.expand());
        let order = workspace.order();
        assert!(route.focus_step(&mut workspace, 1));
        assert_eq!(workspace.active(), PlaceId::THREE);
        assert_eq!(workspace.order(), order);
        // The only other filled place is one; empty two/four stay skipped.
        assert!(route.focus_step(&mut workspace, 1));
        assert_eq!(workspace.active(), PlaceId::ONE);
        assert!(route.focus_step(&mut workspace, 1));
        assert_eq!(workspace.active(), PlaceId::THREE);
        assert!(route.toggle_expand(&mut workspace));
        assert!(!workspace.expanded());
        assert_eq!(workspace.active(), PlaceId::THREE);
        assert_eq!(workspace.order(), order);
    }

    #[test]
    fn chooser_blocks_focus_and_expansion_until_closed() {
        let mut route = ViewRoute::new();
        let mut workspace = workspace();
        assert!(workspace.set_layout(Layout::Pair));
        assert!(workspace.assign_series(PlaceId::ONE, 0));
        assert!(route.open_chooser());
        assert!(!route.focus_step(&mut workspace, 1));
        assert!(!route.focus_place(&mut workspace, PlaceId::TWO));
        assert!(!route.toggle_expand(&mut workspace));
        assert_eq!(workspace.active(), PlaceId::ONE);
        assert!(route.cancel_chooser());
        assert!(route.toggle_expand(&mut workspace));
        assert!(workspace.expanded());
    }

    #[test]
    fn pointer_map_prefers_later_regions_and_ignores_degenerate_rects() {
        let mut map = PointerMap::new();
        let cell = GridRect::new(0.0, 0.0, 100.0, 100.0);
        let button = GridRect::new(80.0, 10.0, 96.0, 28.0);
        map.push_blocked(cell);
        map.push_action(button, PointerAction::ReturnTo2D);
        assert_eq!(
            map.at([88.0, 18.0]).map(|region| region.kind),
            Some(PointerRegionKind::Action(PointerAction::ReturnTo2D))
        );
        assert_eq!(
            map.at([10.0, 10.0]).map(|region| region.kind),
            Some(PointerRegionKind::Blocked)
        );
        assert_eq!(
            map.at([100.0, 100.0]).map(|r| r.kind),
            Some(PointerRegionKind::Blocked)
        );
        assert!(map.at([-1.0, -1.0]).is_none());
        map.push_blocked(GridRect::new(200.0, 0.0, 200.0, 100.0));
        assert!(map.at([200.0, 10.0]).is_none());
        map.clear();
        assert!(map.at([10.0, 10.0]).is_none());
    }

    #[test]
    fn pointer_capture_holds_until_release_or_reset() {
        let mut route = ViewRoute::new();
        assert_eq!(route.captured(), None);
        assert!(route.begin_capture(PlaceId::TWO));
        assert_eq!(route.captured(), Some(PlaceId::TWO));
        assert!(!route.begin_capture(PlaceId::TWO));
        assert!(route.begin_capture(PlaceId::FOUR));
        assert_eq!(route.end_capture(), Some(PlaceId::FOUR));
        assert_eq!(route.captured(), None);
        assert!(route.begin_capture(PlaceId::ONE));
        route.reset();
        assert_eq!(route.captured(), None);
        assert!(!route.chooser_open());
    }
}
