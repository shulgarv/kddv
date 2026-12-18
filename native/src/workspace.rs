//! Layout, focus and per-place state for independent viewing windows.
//!
//! The workspace model is independent of egui: it owns the generation, one
//! shared immutable catalog and four stable place identifiers. Textures and
//! input routing are intentionally outside this module. Preset definitions are
//! shared; each place remembers its selected preset and manual W/C.

use std::sync::Arc;

use crate::camera::{Camera, CameraKey};
use crate::decode::RequestAddress;
use crate::dicom::LoadError;
use crate::frame::{Image, WindowChoice, WindowLevels, WindowSlot, WindowValues};
use crate::series::Catalog;
use crate::session::{ResponseOutcome, Session};
use crate::slice_geometry::SliceStack;
use crate::sync::{StepOutcome, SyncController, SyncDirection, SyncError, SyncSliceTarget};

/// Stable identity of one viewing place, independent from series numbers,
/// layout slots and focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PlaceId(u8);

impl PlaceId {
    pub const ONE: Self = Self(0);
    pub const TWO: Self = Self(1);
    pub const THREE: Self = Self(2);
    pub const FOUR: Self = Self(3);
    pub const ALL: [Self; 4] = [Self::ONE, Self::TWO, Self::THREE, Self::FOUR];

    pub const fn index(self) -> usize {
        self.0 as usize
    }

    pub const fn number(self) -> u8 {
        self.0 + 1
    }
}

impl Default for PlaceId {
    fn default() -> Self {
        Self::ONE
    }
}

/// Visible grid size: 1×1, 1×2 side by side, 2×2 row-major.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layout {
    #[default]
    Single,
    Pair,
    Grid,
}

impl Layout {
    pub const ALL: [Self; 3] = [Self::Single, Self::Pair, Self::Grid];

    pub const fn visible_count(self) -> usize {
        match self {
            Self::Single => 1,
            Self::Pair => 2,
            Self::Grid => 4,
        }
    }

    /// Columns and rows used to draw the visible places in row-major order.
    pub const fn columns_rows(self) -> (usize, usize) {
        match self {
            Self::Single => (1, 1),
            Self::Pair => (2, 1),
            Self::Grid => (2, 2),
        }
    }
}

/// State owned by one place/window.
pub struct Place {
    id: PlaceId,
    session: Session,
    camera: Camera,
    camera_key: Option<CameraKey>,
    window: WindowChoice,
}

impl Place {
    fn unassigned(id: PlaceId, catalog: Arc<Catalog>, generation: u64) -> Self {
        Self {
            id,
            session: Session::unassigned(catalog, generation),
            camera: Camera::default(),
            camera_key: None,
            window: WindowChoice::default(),
        }
    }

    fn from_session(id: PlaceId, session: Session) -> Self {
        Self {
            id,
            session,
            camera: Camera::default(),
            camera_key: None,
            window: WindowChoice::default(),
        }
    }

    pub fn id(&self) -> PlaceId {
        self.id
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    pub fn session_mut(&mut self) -> &mut Session {
        &mut self.session
    }

    pub fn assignment_revision(&self) -> u64 {
        self.session.assignment_revision()
    }

    pub fn is_filled(&self) -> bool {
        self.session.assigned_series().is_some()
    }

    pub fn camera(&self) -> Camera {
        self.camera
    }

    pub fn camera_mut(&mut self) -> &mut Camera {
        &mut self.camera
    }

    pub fn camera_key(&self) -> Option<CameraKey> {
        self.camera_key
    }

    pub fn set_camera_key(&mut self, key: Option<CameraKey>) {
        self.camera_key = key;
    }

    pub fn reset_camera(&mut self) {
        self.camera = Camera::default();
        self.camera_key = None;
    }

    pub fn window_choice(&self) -> WindowChoice {
        self.window
    }

    pub fn window_choice_mut(&mut self) -> &mut WindowChoice {
        &mut self.window
    }

    pub fn window_values(&self, levels: &WindowLevels) -> WindowValues {
        self.window.values(levels)
    }

    pub fn set_preset(&mut self, slot: WindowSlot) -> bool {
        self.window.set_preset(slot)
    }

    pub fn set_manual_window(&mut self, values: WindowValues) -> bool {
        self.window.set_manual(values)
    }

    pub fn clear_manual_window(&mut self) -> bool {
        self.window.clear_manual()
    }

    /// Route one addressed response to this place. A response for another
    /// place is stale even if series, slice, generation and local request id
    /// are identical; focus and visibility are never consulted.
    pub fn handle_address_response(
        &mut self,
        address: &RequestAddress,
        result: Result<Image, LoadError>,
        max_texture_side: usize,
        intermediate: bool,
    ) -> ResponseOutcome {
        if address.place != self.id {
            return ResponseOutcome::Stale;
        }
        self.session
            .handle_address_response(address, result, max_texture_side, intermediate)
    }

    /// Route one addressed budget refusal to this place. Another place's
    /// refusal is stale and changes neither request, shown frame nor error.
    pub fn handle_address_budget_refusal(
        &mut self,
        address: &RequestAddress,
        message: &'static str,
    ) -> bool {
        if address.place != self.id {
            return false;
        }
        self.session.handle_address_budget_refusal(address, message)
    }

    fn reset_for_generation(&mut self, catalog: Arc<Catalog>, generation: u64) {
        self.session = Session::unassigned(catalog, generation);
        self.camera = Camera::default();
        self.camera_key = None;
        self.window = WindowChoice::default();
    }
}

#[derive(Clone, Debug)]
struct SyncBinding {
    place: PlaceId,
    series: usize,
    assignment_revision: u64,
}

#[derive(Clone, Debug)]
struct SyncGroup {
    controller: SyncController,
    bindings: Vec<SyncBinding>,
    generation: u64,
}

impl SyncGroup {
    fn is_valid(&self, generation: u64, places: &[Place; 4]) -> bool {
        if self.generation != generation {
            return false;
        }
        self.bindings.iter().all(|binding| {
            let place = &places[binding.place.index()];
            place.assignment_revision() == binding.assignment_revision
                && place.session().assigned_series() == Some(binding.series)
        }) && self.bindings.len() == self.controller.members().count()
    }
}

/// One open catalog: shared immutable data plus four independent places, a
/// layout/order and the active focus.
pub struct Workspace {
    catalog: Arc<Catalog>,
    generation: u64,
    layout: Layout,
    order: [PlaceId; 4],
    active: PlaceId,
    expanded: bool,
    places: [Place; 4],
    sync: Option<SyncGroup>,
}

impl Workspace {
    /// New generation with the shared catalog and four empty places.
    pub fn new(generation: u64, catalog: Catalog) -> Self {
        Self::with_shared_catalog(generation, Arc::new(catalog))
    }

    pub fn with_shared_catalog(generation: u64, catalog: Arc<Catalog>) -> Self {
        let places = PlaceId::ALL.map(|id| Place::unassigned(id, Arc::clone(&catalog), generation));
        Self {
            catalog,
            generation,
            layout: Layout::Single,
            order: PlaceId::ALL,
            active: PlaceId::ONE,
            expanded: false,
            places,
            sync: None,
        }
    }

    /// Adapt an already assigned single-window session (existing tests and
    /// paths) to the workspace: place one keeps it, places two–four stay empty
    /// and share the same catalog.
    pub fn from_session(session: Session) -> Self {
        let catalog = session.shared_catalog();
        let generation = session.generation();
        let mut workspace = Self::with_shared_catalog(generation, catalog);
        workspace.places[PlaceId::ONE.index()] = Place::from_session(PlaceId::ONE, session);
        workspace
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    pub fn shared_catalog(&self) -> Arc<Catalog> {
        Arc::clone(&self.catalog)
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    /// Full saved place order. Visible places are the prefix selected by the
    /// current layout; identity itself never changes.
    pub fn order(&self) -> [PlaceId; 4] {
        self.order
    }

    pub fn visible(&self) -> &[PlaceId] {
        &self.order[..self.layout.visible_count()]
    }

    pub fn is_visible(&self, place: PlaceId) -> bool {
        self.visible().contains(&place)
    }

    pub fn active(&self) -> PlaceId {
        self.active
    }

    pub fn place(&self, place: PlaceId) -> &Place {
        &self.places[place.index()]
    }

    pub fn place_mut(&mut self, place: PlaceId) -> &mut Place {
        &mut self.places[place.index()]
    }

    pub fn active_place(&self) -> &Place {
        self.place(self.active)
    }

    pub fn active_place_mut(&mut self) -> &mut Place {
        let active = self.active;
        self.place_mut(active)
    }

    /// Move focus between visible places for temporary anchor placement
    /// without changing order, layout, cameras, assignments or link leader.
    pub fn activate_for_sync_setup(&mut self, place: PlaceId) -> bool {
        if place == self.active || !self.is_visible(place) {
            return false;
        }
        self.active = place;
        true
    }

    /// Apply an addressed response to the place named in its address.
    pub fn handle_address_response(
        &mut self,
        address: &RequestAddress,
        result: Result<Image, LoadError>,
        max_texture_side: usize,
        intermediate: bool,
    ) -> ResponseOutcome {
        let place = address.place;
        let outcome = self.place_mut(place).handle_address_response(
            address,
            result,
            max_texture_side,
            intermediate,
        );
        if matches!(outcome, ResponseOutcome::Shown { .. })
            && self.sync.is_some()
            && !self
                .sync
                .as_ref()
                .is_some_and(|group| group.is_valid(self.generation, &self.places))
        {
            self.sync = None;
        }
        outcome
    }

    /// Apply an addressed budget refusal only to the place and exact request
    /// it names; stale refusals leave every place untouched.
    pub fn handle_address_budget_refusal(
        &mut self,
        address: &RequestAddress,
        message: &'static str,
    ) -> bool {
        self.place_mut(address.place)
            .handle_address_budget_refusal(address, message)
    }

    /// True while a previously installed explicit synchronization group still
    /// matches the current generation and participant assignments.
    pub fn has_sync(&self) -> bool {
        self.sync
            .as_ref()
            .is_some_and(|group| group.is_valid(self.generation, &self.places))
    }

    pub fn sync_controller(&self) -> Option<&SyncController> {
        self.sync.as_ref().map(|group| &group.controller)
    }

    pub fn sync_controller_mut(&mut self) -> Option<&mut SyncController> {
        self.sync.as_mut().map(|group| &mut group.controller)
    }

    pub fn clear_sync(&mut self) -> bool {
        self.sync.take().is_some()
    }

    /// Install one explicit group built from the current assigned series
    /// geometry and immediately apply its common target to all participants.
    pub fn install_sync(&mut self, mut controller: SyncController) -> Result<(), SyncError> {
        if controller.member(self.active).is_some() && controller.set_leader(self.active).is_err() {
            return Err(SyncError::UnknownPlace);
        }
        let mut bindings = Vec::new();
        for member in controller.members() {
            let place = member.place();
            let session = self.place(place).session();
            let Some(series) = session.assigned_series() else {
                return Err(SyncError::UnassignedPlace);
            };
            let series_ref = self
                .catalog
                .series
                .get(series)
                .ok_or(SyncError::UnassignedPlace)?;
            let stack = SliceStack::from_series(series_ref).map_err(SyncError::Geometry)?;
            if &stack != member.stack() {
                return Err(SyncError::SeriesMismatch);
            }
            bindings.push(SyncBinding {
                place,
                series,
                assignment_revision: session.assignment_revision(),
            });
        }
        let group = SyncGroup {
            controller,
            bindings,
            generation: self.generation,
        };
        group.controller.plan()?;
        self.sync = Some(group);
        self.apply_sync_plan();
        Ok(())
    }

    /// Apply the controller's current plan to every participant session,
    /// including hidden places during expansion. Returns whether any target
    /// changed; invalid bindings or a non-finite target clear the group.
    pub fn apply_sync_plan(&mut self) -> bool {
        let updates = {
            let Some(group) = self.sync.as_ref() else {
                return false;
            };
            if !group.is_valid(self.generation, &self.places) {
                None
            } else {
                group.controller.plan().ok().and_then(|plan| {
                    let mut updates = Vec::with_capacity(plan.participants.len());
                    for participant in &plan.participants {
                        if !group
                            .bindings
                            .iter()
                            .any(|binding| binding.place == participant.place)
                        {
                            return None;
                        }
                        let index = match participant.slice {
                            SyncSliceTarget::Frame { index, .. } => Some(index),
                            SyncSliceTarget::OutOfCoverage { .. } => None,
                        };
                        updates.push((participant.place, index));
                    }
                    Some(updates)
                })
            }
        };
        let Some(updates) = updates else {
            self.sync = None;
            return false;
        };
        let mut changed = false;
        for (place, index) in updates {
            let session = self.place_mut(place).session_mut();
            changed |= match index {
                Some(index) => session.set_sync_slice(index),
                None => session.set_sync_out_of_coverage(),
            };
        }
        changed
    }

    /// Step from the exact common target along the active member's real
    /// planes. `None` means there is no active synchronized group/member and
    /// the caller should use the independent place route.
    pub fn sync_step_from_active(&mut self, delta: i32) -> Option<i32> {
        if delta == 0 {
            return None;
        }
        let active_member = {
            let Some(group) = self.sync.as_ref() else {
                return None;
            };
            if !group.is_valid(self.generation, &self.places) {
                None
            } else {
                Some(group.controller.member(self.active).is_some())
            }
        };
        match active_member {
            None => {
                self.sync = None;
                return None;
            }
            Some(false) => return None,
            Some(true) => {}
        }
        let mut failed = false;
        let mut moved = 0i32;
        let Some(group) = self.sync.as_mut() else {
            return None;
        };
        if group.controller.set_leader(self.active).is_err() {
            failed = true;
        }
        if !failed {
            let direction = if delta > 0 {
                SyncDirection::Next
            } else {
                SyncDirection::Previous
            };
            let sign = if delta > 0 { 1 } else { -1 };
            for _ in 0..delta.unsigned_abs() {
                match group.controller.step(direction) {
                    Ok(StepOutcome::Moved { .. }) => moved += sign,
                    Ok(StepOutcome::NoPlane) => break,
                    Err(_) => {
                        failed = true;
                        break;
                    }
                }
            }
        }
        if failed {
            self.sync = None;
            return None;
        }
        if moved != 0 {
            self.apply_sync_plan();
            if self.sync.is_none() {
                return None;
            }
        }
        Some(moved)
    }

    fn sync_follow_focus(&mut self) {
        let active = self.active;
        if let Some(group) = self.sync.as_mut() {
            if group.controller.member(active).is_some() {
                let _ = group.controller.set_leader(active);
            }
        }
    }

    pub fn active_session(&self) -> &Session {
        self.active_place().session()
    }

    pub fn active_session_mut(&mut self) -> &mut Session {
        self.active_place_mut().session_mut()
    }

    pub fn assign_series(&mut self, place: PlaceId, series: usize) -> bool {
        self.place_mut(place)
            .session_mut()
            .assign_series_index(series)
    }

    pub fn assign_series_key(
        &mut self,
        place: PlaceId,
        study_instance_uid: &str,
        series_instance_uid: &str,
    ) -> bool {
        self.place_mut(place)
            .session_mut()
            .select_series_key(study_instance_uid, series_instance_uid)
    }

    /// Assign a series key while keeping the previous frame and navigation
    /// until the new series actually decodes; on failure the assignment rolls
    /// back and the place keeps a local error for retry.
    pub fn assign_series_key_transactional(
        &mut self,
        place: PlaceId,
        study_instance_uid: &str,
        series_instance_uid: &str,
    ) -> bool {
        self.place_mut(place)
            .session_mut()
            .assign_series_key_transactional(study_instance_uid, series_instance_uid)
    }

    /// In a visible non-expanded grid move focus cyclically to the next free
    /// place after `origin`, skipping occupied and already loading places.
    /// Without a free place, in 1×1 or when expanded, stay where focus is.
    pub fn focus_next_free_after(&mut self, origin: PlaceId) -> bool {
        if self.layout == Layout::Single || self.expanded {
            return false;
        }
        let visible = self.visible().to_vec();
        let Some(start) = visible.iter().position(|&place| place == origin) else {
            return false;
        };
        for step in 1..=visible.len() {
            let candidate = visible[(start + step) % visible.len()];
            let place = self.place(candidate);
            if place.is_filled() || place.session().is_loading() {
                continue;
            }
            if self.active == candidate {
                return false;
            }
            self.active = candidate;
            self.sync_follow_focus();
            return true;
        }
        false
    }

    pub fn clear_place(&mut self, place: PlaceId) -> bool {
        let was_member = self
            .sync
            .as_ref()
            .is_some_and(|group| group.bindings.iter().any(|binding| binding.place == place));
        let cleared = self.place_mut(place).session_mut().clear_assignment();
        if cleared && was_member {
            self.sync = None;
        }
        if cleared && place == self.active {
            self.collapse();
        }
        cleared
    }

    /// Layouts show a fixed prefix of the grid; hiding a place never moves it.
    pub fn set_layout(&mut self, layout: Layout) -> bool {
        if self.layout == layout {
            return false;
        }
        if !self.is_visible_in_layout(self.active, layout) {
            self.active = self.order[0];
        }
        self.layout = layout;
        self.expanded = false;
        self.sync = None;
        true
    }

    /// Focus a visible place. H/L-like stepping uses `focus_step`.
    pub fn focus_place(&mut self, place: PlaceId) -> bool {
        if place == self.active || !self.is_visible(place) {
            return false;
        }
        if self.expanded && !self.place(place).is_filled() {
            return false;
        }
        self.active = place;
        self.sync_follow_focus();
        true
    }

    /// Move focus cyclically over visible places, including empty ones in the
    /// grid. In expanded mode only filled places of the current grid are
    /// visited; in 1×1 there is nowhere to move.
    pub fn focus_step(&mut self, delta: i32) -> bool {
        if delta == 0 {
            return false;
        }
        let visible = self.visible();
        if visible.len() <= 1 {
            return false;
        }
        let candidates: Vec<PlaceId> = if self.expanded {
            visible
                .iter()
                .copied()
                .filter(|&place| self.place(place).is_filled())
                .collect()
        } else {
            visible.to_vec()
        };
        if candidates.is_empty() {
            return false;
        }
        let current = candidates.iter().position(|&place| place == self.active);
        let next = match current {
            Some(current) => {
                (current as i64 + i64::from(delta)).rem_euclid(candidates.len() as i64) as usize
            }
            None if delta > 0 => 0,
            None => candidates.len() - 1,
        };
        let next_place = candidates[next];
        if next_place == self.active {
            return false;
        }
        self.active = next_place;
        self.sync_follow_focus();
        true
    }

    /// Expand the active filled place over the grid without reordering it.
    pub fn expand(&mut self) -> bool {
        if self.expanded || self.layout.visible_count() <= 1 || !self.active_place().is_filled() {
            return false;
        }
        self.expanded = true;
        true
    }

    /// Return from expansion to the grid, keeping the last shown place active.
    pub fn collapse(&mut self) -> bool {
        if !self.expanded {
            return false;
        }
        self.expanded = false;
        true
    }

    pub fn expanded(&self) -> bool {
        self.expanded
    }

    pub fn toggle_expanded(&mut self) -> bool {
        if self.expanded {
            self.collapse()
        } else {
            self.expand()
        }
    }

    /// Restore a saved grid context (active place, layout and expansion)
    /// without touching assignments, navigation, cameras or windows. Used when
    /// a temporary single-series MPR returns to the 2D grid.
    pub fn restore_context(&mut self, place: PlaceId, layout: Layout, expanded: bool) -> bool {
        if !self.is_visible_in_layout(place, layout) {
            return false;
        }
        let mut changed = false;
        let layout_changed = self.layout != layout;
        if layout_changed {
            self.layout = layout;
            changed = true;
        }
        if self.active != place {
            self.active = place;
            changed = true;
        }
        let expanded = expanded && layout.visible_count() > 1 && self.place(place).is_filled();
        if self.expanded != expanded {
            self.expanded = expanded;
            changed = true;
        }
        if layout_changed {
            self.sync = None;
        }
        if changed {
            self.sync_follow_focus();
        }
        changed
    }

    fn is_visible_in_layout(&self, place: PlaceId, layout: Layout) -> bool {
        self.order[..layout.visible_count()].contains(&place)
    }

    /// Begin a new generation: clear all assignments, shown/requested state,
    /// cameras, window selections and layout focus; keep only the new catalog.
    pub fn reset_generation(&mut self, generation: u64, catalog: Catalog) {
        self.catalog = Arc::new(catalog);
        self.generation = generation;
        self.layout = Layout::Single;
        self.order = PlaceId::ALL;
        self.active = PlaceId::ONE;
        self.expanded = false;
        self.sync = None;
        for place in &mut self.places {
            place.reset_for_generation(Arc::clone(&self.catalog), generation);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::WindowLevel;
    use crate::series::{FrameRef, Series};
    use std::path::PathBuf;

    fn frame(name: &str) -> FrameRef {
        FrameRef::file(PathBuf::from(format!("{name}.dcm")), name.to_string(), 0.0)
    }

    fn catalog() -> Catalog {
        Catalog {
            series: vec![
                Series {
                    study_instance_uid: "study.1".to_string(),
                    series_instance_uid: "series.1".to_string(),
                    series_number: Some(1),
                    frames: vec![frame("s0f0"), frame("s0f1"), frame("s0f2")],
                    ..Series::default()
                },
                Series {
                    study_instance_uid: "study.1".to_string(),
                    series_instance_uid: "series.2".to_string(),
                    series_number: Some(2),
                    frames: vec![frame("s1f0"), frame("s1f1")],
                    ..Series::default()
                },
            ],
            skipped: 0,
            sources_total: 1,
            sources_failed: 0,
        }
    }

    fn workspace() -> Workspace {
        Workspace::new(7, catalog())
    }

    #[test]
    fn empty_place_is_not_series_zero_and_shares_the_catalog() {
        let workspace = workspace();
        assert_eq!(workspace.order(), PlaceId::ALL);
        assert_eq!(workspace.visible(), &PlaceId::ALL[..1]);
        assert_eq!(workspace.active(), PlaceId::ONE);
        for id in PlaceId::ALL {
            let place = workspace.place(id);
            assert_eq!(place.id(), id);
            assert_eq!(place.session().assigned_series(), None);
            assert_eq!(place.session().requested(), None);
            assert_eq!(place.session().shown(), None);
            assert_eq!(place.assignment_revision(), 0);
            assert!(!place.is_filled());
        }
        // All four places observe the same immutable catalog allocation.
        assert!(Arc::ptr_eq(
            &workspace.place(PlaceId::ONE).session().shared_catalog(),
            &workspace.place(PlaceId::FOUR).session().shared_catalog()
        ));
        assert!(Arc::ptr_eq(
            &workspace.place(PlaceId::ONE).session().shared_catalog(),
            &workspace.shared_catalog()
        ));
    }

    #[test]
    fn shrinking_keeps_visible_focus_or_returns_to_first_without_reordering() {
        for active in PlaceId::ALL {
            let mut workspace = workspace();
            assert!(workspace.set_layout(Layout::Grid));
            workspace.focus_place(active);
            assert!(workspace.set_layout(Layout::Pair));
            assert_eq!(workspace.visible(), &[PlaceId::ONE, PlaceId::TWO]);
            assert_eq!(
                workspace.active(),
                if active == PlaceId::TWO {
                    active
                } else {
                    PlaceId::ONE
                }
            );
            assert!(workspace.set_layout(Layout::Grid));
            assert_eq!(workspace.visible(), &PlaceId::ALL);
            workspace.focus_place(active);
            assert!(workspace.set_layout(Layout::Single));
            assert_eq!(workspace.visible(), &[PlaceId::ONE]);
            assert_eq!(workspace.active(), PlaceId::ONE);
            assert!(workspace.set_layout(Layout::Grid));
            assert_eq!(workspace.order(), PlaceId::ALL);
        }
    }

    #[test]
    fn repeated_layout_and_focus_are_noops() {
        let mut workspace = workspace();
        assert!(!workspace.set_layout(Layout::Single));
        assert!(!workspace.focus_place(PlaceId::ONE));
        assert!(!workspace.focus_step(1));
        assert!(!workspace.focus_step(-1));

        assert!(workspace.set_layout(Layout::Pair));
        let order = workspace.order();
        assert!(!workspace.set_layout(Layout::Pair));
        assert_eq!(workspace.order(), order);
        assert_eq!(workspace.visible(), &[PlaceId::ONE, PlaceId::TWO]);
        assert!(!workspace.focus_place(PlaceId::THREE));
    }

    #[test]
    fn shrinking_from_fourth_keeps_window_presets_in_their_rows() {
        let mut workspace = workspace();
        assert!(workspace.set_layout(Layout::Grid));
        for id in PlaceId::ALL {
            assert!(workspace.assign_series(id, 0));
            workspace.place_mut(id).set_preset(if id.index() < 2 {
                WindowSlot::Two
            } else {
                WindowSlot::Three
            });
        }
        assert!(workspace.focus_place(PlaceId::FOUR));
        for layout in [Layout::Pair, Layout::Grid] {
            assert!(workspace.set_layout(layout));
            for (index, &id) in workspace.visible().iter().enumerate() {
                let expected = if index < 2 {
                    WindowSlot::Two
                } else {
                    WindowSlot::Three
                };
                assert_eq!(workspace.place(id).window_choice().preset(), expected);
            }
        }
    }

    #[test]
    fn layout_change_preserves_data_cameras_and_windows() {
        let mut workspace = workspace();
        assert!(workspace.set_layout(Layout::Grid));
        assert!(workspace.assign_series(PlaceId::ONE, 0));
        assert!(workspace.assign_series(PlaceId::TWO, 1));
        assert!(workspace.assign_series(PlaceId::FOUR, 1));
        workspace
            .place_mut(PlaceId::ONE)
            .camera_mut()
            .zoom_by_factor(2.0, 100.0, 100.0, 100.0, 100.0, [50.0, 50.0]);
        workspace
            .place_mut(PlaceId::ONE)
            .set_preset(WindowSlot::Three);
        workspace
            .place_mut(PlaceId::ONE)
            .set_manual_window(WindowValues::new(800, 100).unwrap());
        workspace
            .place_mut(PlaceId::TWO)
            .set_preset(WindowSlot::Two);
        workspace
            .place_mut(PlaceId::TWO)
            .camera_mut()
            .reset_fit(40.0, 80.0);
        let _ = workspace.place_mut(PlaceId::ONE).session_mut().sync();
        let shown_before = workspace.place(PlaceId::TWO).session().requested();
        let camera_one = workspace.place(PlaceId::ONE).camera();
        let camera_two = workspace.place(PlaceId::TWO).camera();
        let window_one = workspace.place(PlaceId::ONE).window_choice();
        let window_two = workspace.place(PlaceId::TWO).window_choice();

        assert!(workspace.set_layout(Layout::Pair));
        assert!(workspace.set_layout(Layout::Single));
        assert!(workspace.set_layout(Layout::Grid));

        assert_eq!(
            workspace.place(PlaceId::ONE).session().assigned_series(),
            Some(0)
        );
        assert_eq!(
            workspace.place(PlaceId::TWO).session().assigned_series(),
            Some(1)
        );
        assert_eq!(
            workspace.place(PlaceId::FOUR).session().assigned_series(),
            Some(1)
        );
        assert_eq!(
            workspace.place(PlaceId::TWO).session().requested(),
            shown_before
        );
        assert_eq!(workspace.place(PlaceId::ONE).camera(), camera_one);
        assert_eq!(workspace.place(PlaceId::TWO).camera(), camera_two);
        assert_eq!(workspace.place(PlaceId::ONE).window_choice(), window_one);
        assert_eq!(workspace.place(PlaceId::TWO).window_choice(), window_two);
    }

    #[test]
    fn expansion_does_not_reorder_and_cycles_only_filled_grid_places() {
        let mut workspace = workspace();
        assert!(workspace.set_layout(Layout::Grid));
        assert!(workspace.assign_series(PlaceId::ONE, 0));
        assert!(workspace.assign_series(PlaceId::THREE, 1));
        assert!(workspace.expand());
        let order = workspace.order();
        assert_eq!(workspace.layout(), Layout::Grid);
        assert_eq!(workspace.active(), PlaceId::ONE);

        // Empty place two/four are skipped while expanded.
        assert!(workspace.focus_step(1));
        assert_eq!(workspace.active(), PlaceId::THREE);
        assert!(workspace.focus_step(1));
        assert_eq!(workspace.active(), PlaceId::ONE);
        assert_eq!(workspace.order(), order);

        // Expansion over the grid never reorders.
        assert!(workspace.collapse());
        assert!(workspace.expand());
        assert_eq!(workspace.order(), order);

        // In the grid focus includes empty places in row-major order.
        assert!(workspace.collapse());
        assert_eq!(workspace.active(), PlaceId::ONE);
        assert!(workspace.focus_step(1));
        assert_eq!(workspace.active(), PlaceId::TWO);
        assert!(workspace.focus_step(1));
        assert_eq!(workspace.active(), PlaceId::THREE);
    }

    #[test]
    fn empty_active_cannot_expand_and_expanding_layout_change_collapses() {
        let mut workspace = workspace();
        assert!(workspace.set_layout(Layout::Pair));
        assert!(!workspace.expand());
        assert!(workspace.assign_series(PlaceId::ONE, 0));
        assert!(workspace.expand());
        assert!(workspace.expanded());
        assert!(workspace.set_layout(Layout::Grid));
        assert!(!workspace.expanded());

        assert!(workspace.assign_series(PlaceId::THREE, 1));
        assert!(workspace.expand());
        assert!(workspace.focus_step(1));
        assert_eq!(workspace.active(), PlaceId::THREE);
        assert!(workspace.collapse());
        assert_eq!(workspace.active(), PlaceId::THREE);
        assert!(!workspace.expanded());
        assert!(!workspace.collapse());
        assert!(workspace.toggle_expanded());
        assert!(workspace.expanded());
        assert!(workspace.toggle_expanded());
        assert!(!workspace.expanded());
    }

    #[test]
    fn clearing_only_the_expanded_target_returns_to_the_grid() {
        let mut workspace = workspace();
        assert!(workspace.set_layout(Layout::Pair));
        assert!(!workspace.assign_series_key(PlaceId::TWO, "other", "series.1"));
        assert!(!workspace.place(PlaceId::TWO).is_filled());
        assert!(workspace.assign_series_key(PlaceId::TWO, "study.1", "series.1"));
        assert_eq!(
            workspace.place(PlaceId::TWO).session().assigned_series(),
            Some(0)
        );
        assert!(!workspace.active_place().is_filled());
        assert!(workspace.assign_series(PlaceId::ONE, 1));
        assert!(workspace.focus_place(PlaceId::TWO));
        assert!(workspace.expand());
        assert!(workspace.clear_place(PlaceId::ONE));
        assert!(workspace.expanded());
        assert!(workspace.clear_place(PlaceId::TWO));
        assert!(!workspace.expanded());
        assert_eq!(workspace.layout(), Layout::Pair);
        assert_eq!(workspace.active(), PlaceId::TWO);
        assert!(!workspace.expand());
        assert!(!workspace.active_place().is_filled());
    }

    #[test]
    fn two_places_with_the_same_series_navigate_independently() {
        let mut workspace = workspace();
        assert!(workspace.set_layout(Layout::Pair));
        assert!(workspace.assign_series(PlaceId::ONE, 0));
        assert!(workspace.assign_series(PlaceId::TWO, 0));
        // Repeating the same series on the same place keeps the slice.
        assert!(workspace
            .place_mut(PlaceId::ONE)
            .session_mut()
            .navigate_slice(1));
        assert_eq!(
            workspace
                .place(PlaceId::ONE)
                .session()
                .requested_position()
                .slice,
            1
        );
        assert!(!workspace.assign_series(PlaceId::ONE, 0));
        assert_eq!(
            workspace
                .place(PlaceId::ONE)
                .session()
                .requested_position()
                .slice,
            1
        );

        assert!(workspace
            .place_mut(PlaceId::TWO)
            .session_mut()
            .navigate_slice(2));
        assert_eq!(
            workspace
                .place(PlaceId::ONE)
                .session()
                .requested_position()
                .slice,
            1
        );
        assert_eq!(
            workspace
                .place(PlaceId::TWO)
                .session()
                .requested_position()
                .slice,
            2
        );
        // Each place has its own camera and window choice.
        let mut one_camera = workspace.place(PlaceId::ONE).camera();
        one_camera.reset_fit(10.0, 10.0);
        one_camera.zoom_by_factor(3.0, 10.0, 10.0, 10.0, 10.0, [5.0, 5.0]);
        *workspace.place_mut(PlaceId::ONE).camera_mut() = one_camera;
        assert_ne!(
            workspace.place(PlaceId::ONE).camera(),
            workspace.place(PlaceId::TWO).camera()
        );
        workspace
            .place_mut(PlaceId::ONE)
            .set_preset(WindowSlot::Four);
        assert_eq!(
            workspace.place(PlaceId::ONE).window_choice().preset(),
            WindowSlot::Four
        );
        assert_eq!(
            workspace.place(PlaceId::TWO).window_choice().preset(),
            WindowSlot::One
        );
    }

    #[test]
    fn presets_are_shared_while_manual_override_and_selection_are_per_place() {
        let defaults = WindowLevels::default();
        let custom = WindowLevel::new("Тест", 900, -50).expect("valid preset");
        let levels = WindowLevels::from_array([
            defaults.level(WindowSlot::One).clone(),
            custom.clone(),
            defaults.level(WindowSlot::Three).clone(),
            defaults.level(WindowSlot::Four).clone(),
        ]);
        let mut workspace = workspace();
        workspace
            .place_mut(PlaceId::ONE)
            .set_preset(WindowSlot::Two);
        workspace
            .place_mut(PlaceId::TWO)
            .set_preset(WindowSlot::Two);
        let manual = WindowValues::new(321, 45).expect("valid manual");
        workspace.place_mut(PlaceId::ONE).set_manual_window(manual);

        assert_eq!(workspace.place(PlaceId::ONE).window_values(&levels), manual);
        assert_eq!(
            workspace.place(PlaceId::TWO).window_values(&levels),
            custom.values()
        );
        // Changing the shared preset updates the other place immediately.
        let renamed = WindowLevel::new("Тест 2", 1000, 0).expect("valid preset");
        let levels = WindowLevels::from_array([
            defaults.level(WindowSlot::One).clone(),
            renamed.clone(),
            defaults.level(WindowSlot::Three).clone(),
            defaults.level(WindowSlot::Four).clone(),
        ]);
        assert_eq!(
            workspace.place(PlaceId::TWO).window_values(&levels),
            renamed.values()
        );
        assert_eq!(
            workspace.place(PlaceId::ONE).window_values(&levels),
            manual,
            "manual W/C stays on its own place"
        );
    }

    #[test]
    fn assignment_revision_changes_only_when_the_series_or_clear_changes() {
        let mut workspace = workspace();
        assert_eq!(workspace.place(PlaceId::ONE).assignment_revision(), 0);
        assert!(workspace.assign_series(PlaceId::ONE, 0));
        assert_eq!(workspace.place(PlaceId::ONE).assignment_revision(), 1);
        assert!(!workspace.assign_series(PlaceId::ONE, 0));
        assert_eq!(workspace.place(PlaceId::ONE).assignment_revision(), 1);
        assert!(workspace
            .place_mut(PlaceId::ONE)
            .session_mut()
            .navigate_slice(1));
        assert_eq!(workspace.place(PlaceId::ONE).assignment_revision(), 1);
        assert!(workspace.assign_series(PlaceId::ONE, 1));
        assert_eq!(workspace.place(PlaceId::ONE).assignment_revision(), 2);
        assert!(workspace.clear_place(PlaceId::ONE));
        assert_eq!(workspace.place(PlaceId::ONE).assignment_revision(), 3);
        assert!(!workspace.clear_place(PlaceId::ONE));
        assert!(!workspace.assign_series(PlaceId::ONE, 99));
    }

    #[test]
    fn new_generation_clears_assignments_cameras_and_windows() {
        let mut workspace = workspace();
        assert!(workspace.set_layout(Layout::Grid));
        assert!(workspace.assign_series(PlaceId::ONE, 0));
        assert!(workspace.assign_series(PlaceId::FOUR, 1));
        workspace
            .place_mut(PlaceId::FOUR)
            .camera_mut()
            .reset_fit(50.0, 50.0);
        workspace
            .place_mut(PlaceId::FOUR)
            .camera_mut()
            .zoom_by_factor(2.0, 50.0, 50.0, 50.0, 50.0, [25.0, 25.0]);
        workspace
            .place_mut(PlaceId::FOUR)
            .set_preset(WindowSlot::Four);
        workspace
            .place_mut(PlaceId::FOUR)
            .set_manual_window(WindowValues::new(600, 40).unwrap());
        workspace
            .place_mut(PlaceId::FOUR)
            .set_camera_key(Some(CameraKey::Series {
                generation: 7,
                series: 0,
            }));
        assert!(workspace.focus_place(PlaceId::FOUR));

        workspace.reset_generation(8, catalog());
        assert_eq!(workspace.generation(), 8);
        assert_eq!(workspace.layout(), Layout::Single);
        assert_eq!(workspace.active(), PlaceId::ONE);
        assert_eq!(workspace.order(), PlaceId::ALL);
        assert!(!workspace.expanded());
        for id in PlaceId::ALL {
            let place = workspace.place(id);
            assert_eq!(place.session().generation(), 8);
            assert_eq!(place.session().assigned_series(), None);
            assert_eq!(place.session().requested(), None);
            assert_eq!(place.session().shown(), None);
            assert_eq!(place.assignment_revision(), 0);
            assert_eq!(place.camera(), Camera::default());
            assert_eq!(place.camera_key(), None);
            assert_eq!(place.window_choice(), WindowChoice::default());
        }
    }

    #[test]
    fn from_session_keeps_single_view_behavior_and_shares_catalog() {
        let session = Session::new(catalog());
        let workspace = Workspace::from_session(session);
        assert_eq!(workspace.active(), PlaceId::ONE);
        assert_eq!(
            workspace.place(PlaceId::ONE).session().assigned_series(),
            Some(0)
        );
        assert_eq!(
            workspace
                .place(PlaceId::ONE)
                .session()
                .requested_position()
                .slice,
            0
        );
        assert_eq!(
            workspace.place(PlaceId::TWO).session().assigned_series(),
            None
        );
        assert!(Arc::ptr_eq(
            &workspace.place(PlaceId::ONE).session().shared_catalog(),
            &workspace.place(PlaceId::TWO).session().shared_catalog()
        ));
    }
}
