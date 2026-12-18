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
use crate::session::{Position, ResponseOutcome, Session};
use crate::slice_geometry::SliceStack;
use crate::sync::{
    StepOutcome, SyncController, SyncDirection, SyncError, SyncParticipantPlan, SyncSliceTarget,
    PLANE_EQUALITY_TOLERANCE_MM,
};
use crate::sync_view::{self, SyncBaseline, SyncView};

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
    view: Option<SyncView>,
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

fn nearest_slice_for_depth(stack: &SliceStack, depth: f64) -> usize {
    let mut best = 0usize;
    let mut best_distance = f64::INFINITY;
    for (index, plane) in stack.frames.iter().enumerate() {
        let distance = (plane.depth_mm - depth).abs();
        if distance.is_finite() && distance < best_distance {
            best = index;
            best_distance = distance;
        }
    }
    best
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
    /// Valid group paused while one member's series replacement is decoding.
    /// A failed/cancelled replacement restores it; success drops it after
    /// restoring out-of-coverage companions to their real frames.
    sync_suspended: Option<SyncGroup>,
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
            sync_suspended: None,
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
            self.disconnect_sync();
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
        self.sync_suspended = None;
        self.sync.take().is_some()
    }

    /// Explicitly end the group and return every out-of-coverage member to
    /// an actual source frame so no window stays unavailable afterwards.
    /// Cameras and W/C choices stay as they are.
    pub fn disconnect_sync(&mut self) -> bool {
        let suspended = self.sync_suspended.take();
        let active = self.sync.take();
        let had = active.is_some() || suspended.is_some();
        for group in active.into_iter().chain(suspended) {
            self.restore_group_coverage(&group);
        }
        had
    }

    fn restore_group_coverage(&mut self, group: &SyncGroup) {
        let plan = group.controller.plan().ok();
        for binding in &group.bindings {
            let place = binding.place;
            let session = self.places[place.index()].session_mut();
            if !session.is_out_of_coverage() {
                continue;
            }
            let slice = match (group.controller.member(place), plan.as_ref()) {
                (Some(member), Some(plan)) => {
                    let depth = plan
                        .target(place)
                        .map(|target| target.target_mm[2])
                        .filter(|depth| depth.is_finite());
                    depth.map_or(0, |depth| nearest_slice_for_depth(member.stack(), depth))
                }
                _ => 0,
            };
            let _ = session.restore_navigation_state(
                Some(Position {
                    series: binding.series,
                    slice,
                }),
                false,
            );
        }
    }

    /// Pause a valid group while one member's grid series replacement decodes.
    pub fn suspend_sync_for_assignment(&mut self, place: PlaceId) -> bool {
        let Some(group) = self.sync.as_ref() else {
            return false;
        };
        if !group.is_valid(self.generation, &self.places)
            || !group.bindings.iter().any(|binding| binding.place == place)
        {
            return false;
        }
        if self.sync_suspended.is_some() {
            return false;
        }
        self.sync_suspended = self.sync.take();
        true
    }

    /// Restore a paused group after a cancelled or failed replacement, or
    /// drop it after a successful one. Out-of-coverage companions are given
    /// real frames when the group ends. Returns whether a paused group existed.
    pub fn resolve_suspended_sync(&mut self, place: PlaceId) -> bool {
        if self.sync_suspended.is_none() {
            return false;
        }
        let (pending, assigned, revision) = {
            let session = self.places[place.index()].session();
            (
                session.has_pending_assignment(),
                session.assigned_series(),
                session.assignment_revision(),
            )
        };
        if pending {
            return false;
        }
        let Some(mut group) = self.sync_suspended.take() else {
            return false;
        };
        let keep = assigned.is_some_and(|series| {
            group
                .bindings
                .iter()
                .any(|binding| binding.place == place && binding.series == series)
        });
        if !keep {
            self.restore_group_coverage(&group);
            return true;
        }
        let Some(binding) = group
            .bindings
            .iter_mut()
            .find(|binding| binding.place == place)
        else {
            self.restore_group_coverage(&group);
            return true;
        };
        binding.assignment_revision = revision;
        let others_valid = group.bindings.iter().all(|binding| {
            let target = &self.places[binding.place.index()];
            if binding.place == place {
                target.session().assigned_series() == Some(binding.series)
            } else {
                target.assignment_revision() == binding.assignment_revision
                    && target.session().assigned_series() == Some(binding.series)
            }
        });
        if !others_valid {
            self.restore_group_coverage(&group);
            return true;
        }
        group.generation = self.generation;
        self.sync = Some(group);
        self.apply_sync_plan();
        self.apply_sync_cameras();
        true
    }

    /// Restore a paused group exactly as it was (used when a requested change
    /// did not happen at all).
    pub fn cancel_suspended_sync(&mut self, place: PlaceId) -> bool {
        let (assigned, revision) = {
            let session = self.places[place.index()].session();
            (session.assigned_series(), session.assignment_revision())
        };
        let Some(mut group) = self.sync_suspended.take() else {
            return false;
        };
        let Some(binding) = group
            .bindings
            .iter_mut()
            .find(|binding| binding.place == place)
        else {
            self.restore_group_coverage(&group);
            return true;
        };
        if assigned != Some(binding.series) {
            self.restore_group_coverage(&group);
            return true;
        }
        binding.assignment_revision = revision;
        group.generation = self.generation;
        self.sync = Some(group);
        self.apply_sync_plan();
        self.apply_sync_cameras();
        true
    }

    pub fn has_suspended_sync(&self) -> bool {
        self.sync_suspended.is_some()
    }

    /// Install one explicit group built from the current assigned series
    /// geometry and immediately apply its common target to all participants.
    pub fn install_sync(&mut self, controller: SyncController) -> Result<(), SyncError> {
        self.install_sync_with_scale(controller, None)
    }

    /// Install one explicit group and, when given, its common physical screen
    /// scale in logical points per millimetre. The leader's W/C choice is
    /// copied to all members without changing the shared preset definitions.
    pub fn install_sync_with_scale(
        &mut self,
        mut controller: SyncController,
        points_per_mm: Option<f64>,
    ) -> Result<(), SyncError> {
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
        let view = match points_per_mm {
            Some(scale) => Some(SyncView::new(scale)?),
            None => None,
        };
        let leader = controller.leader();
        let member_places: Vec<PlaceId> = bindings.iter().map(|binding| binding.place).collect();
        let group = SyncGroup {
            controller,
            bindings,
            generation: self.generation,
            view,
        };
        group.controller.plan()?;
        self.sync_suspended = None;
        self.sync = Some(group);
        let leader_window = self.place(leader).window_choice();
        for place in member_places {
            *self.place_mut(place).window_choice_mut() = leader_window;
        }
        self.apply_sync_plan();
        self.apply_sync_cameras();
        Ok(())
    }

    /// Rebase an existing valid link group on exact stack-local targets
    /// (returning from a linked pair MPR) while preserving its bindings,
    /// axis policy, optional common scale and W/C choice.
    pub fn rebase_sync_targets(
        &mut self,
        leader: PlaceId,
        targets: &[(PlaceId, [f64; 3])],
        view: Option<SyncView>,
        window: Option<WindowChoice>,
    ) -> Result<bool, SyncError> {
        let (controller, member_places) = {
            let Some(group) = self.sync.as_ref() else {
                return Err(SyncError::UnknownPlace);
            };
            if !group.is_valid(self.generation, &self.places) {
                return Err(SyncError::UnknownPlace);
            }
            let controller = group.controller.rebase_targets(leader, targets)?;
            let places: Vec<PlaceId> = controller.members().map(|member| member.place()).collect();
            (controller, places)
        };
        {
            let Some(group) = self.sync.as_mut() else {
                return Err(SyncError::UnknownPlace);
            };
            group.controller = controller;
            if let Some(view) = view {
                group.view = Some(view);
            }
        }
        if let Some(choice) = window {
            for place in member_places {
                *self.place_mut(place).window_choice_mut() = choice;
            }
        }
        self.apply_sync_plan();
        self.apply_sync_cameras();
        Ok(true)
    }

    /// True when the valid group has a common physical view model.
    pub fn has_sync_view(&self) -> bool {
        self.sync.as_ref().is_some_and(|group| {
            group.view.is_some() && group.is_valid(self.generation, &self.places)
        })
    }

    /// True when `place` is a member of the currently valid group.
    pub fn sync_is_member(&self, place: PlaceId) -> bool {
        self.sync.as_ref().is_some_and(|group| {
            group.is_valid(self.generation, &self.places)
                && group.bindings.iter().any(|binding| binding.place == place)
        })
    }

    pub fn sync_view(&self) -> Option<SyncView> {
        let group = self.sync.as_ref()?;
        if !group.is_valid(self.generation, &self.places) {
            return None;
        }
        group.view
    }

    pub fn sync_baseline(&self) -> Option<SyncBaseline> {
        let group = self.sync.as_ref()?;
        if !group.is_valid(self.generation, &self.places) {
            return None;
        }
        let view = group.view?;
        Some(SyncBaseline::capture(&group.controller, view))
    }

    /// Initialize the common physical view if a legacy/library install left it
    /// without a scale. Cameras are recomputed from the supplied scale.
    pub fn sync_ensure_view(&mut self, points_per_mm: f64) -> Result<bool, SyncError> {
        let (valid, has_view) = match self.sync.as_ref() {
            Some(group) => (
                group.is_valid(self.generation, &self.places),
                group.view.is_some(),
            ),
            None => (false, false),
        };
        if !valid {
            self.sync = None;
            return Ok(false);
        }
        if has_view {
            return Ok(false);
        }
        let view = SyncView::new(points_per_mm)?;
        if let Some(group) = self.sync.as_mut() {
            group.view = Some(view);
        }
        self.apply_sync_cameras();
        Ok(true)
    }

    /// Propagate the source member's preset slot and manual W/C choice to all
    /// linked places, including hidden and out-of-coverage ones. Shared preset
    /// definitions are never changed here.
    pub fn sync_propagate_window_from(&mut self, source: PlaceId) -> bool {
        let places = {
            let Some(group) = self.sync.as_ref() else {
                return false;
            };
            if !group.is_valid(self.generation, &self.places)
                || !group.bindings.iter().any(|binding| binding.place == source)
            {
                return false;
            }
            group
                .bindings
                .iter()
                .map(|binding| binding.place)
                .collect::<Vec<_>>()
        };
        let choice = self.place(source).window_choice();
        let mut changed = false;
        for place in places {
            let target = self.place_mut(place);
            if target.window_choice() != choice {
                *target.window_choice_mut() = choice;
                changed = true;
            }
        }
        changed
    }

    fn sync_place_frame_index(
        &self,
        place: PlaceId,
        participant: &SyncParticipantPlan,
        binding_series: usize,
    ) -> Option<usize> {
        let session = self.places[place.index()].session();
        if session.assigned_series() != Some(binding_series) || session.is_out_of_coverage() {
            return None;
        }
        if let Some(shown) = session.shown() {
            if shown.position.series == binding_series {
                return Some(shown.position.slice);
            }
        }
        if let Some(requested) = session.requested() {
            if requested.series == binding_series {
                return Some(requested.slice);
            }
        }
        match participant.slice {
            SyncSliceTarget::Frame { index, .. } => Some(index),
            SyncSliceTarget::OutOfCoverage { .. } => None,
        }
    }

    /// Recompute every participant camera from the common physical scale and
    /// the exact controller target on its actual source plane. Out-of-coverage
    /// places keep their last camera; the group state remembers the target.
    pub fn apply_sync_cameras(&mut self) -> bool {
        let updates = {
            let Some(group) = self.sync.as_ref() else {
                return false;
            };
            if !group.is_valid(self.generation, &self.places) {
                None
            } else {
                match group.view {
                    None => Some(Vec::new()),
                    Some(view) => match group.controller.plan() {
                        Err(_) => None,
                        Ok(plan) => {
                            let mut updates = Vec::new();
                            let mut failed = false;
                            for participant in &plan.participants {
                                let Some(member) = group.controller.member(participant.place)
                                else {
                                    failed = true;
                                    break;
                                };
                                let Some(binding) = group
                                    .bindings
                                    .iter()
                                    .find(|binding| binding.place == participant.place)
                                else {
                                    failed = true;
                                    break;
                                };
                                let Some(frame_index) = self.sync_place_frame_index(
                                    participant.place,
                                    participant,
                                    binding.series,
                                ) else {
                                    continue;
                                };
                                let target = [participant.target_mm[0], participant.target_mm[1]];
                                let Some(camera) =
                                    sync_view::camera_for_target(member, frame_index, target, view)
                                else {
                                    failed = true;
                                    break;
                                };
                                updates.push((participant.place, camera));
                            }
                            if failed {
                                None
                            } else {
                                Some(updates)
                            }
                        }
                    },
                }
            }
        };
        let Some(updates) = updates else {
            self.sync = None;
            return false;
        };
        let mut changed = false;
        for (place, camera) in updates {
            let target = self.place_mut(place);
            if target.camera() != camera {
                *target.camera_mut() = camera;
                changed = true;
            }
        }
        changed
    }

    /// Local in-plane millimetre coordinates under a viewport-local pointer of
    /// the active member using its current physical camera.
    pub fn sync_local_at_viewport(
        &self,
        place: PlaceId,
        viewport: [f64; 2],
        anchor: [f64; 2],
    ) -> Option<[f64; 2]> {
        if !viewport
            .iter()
            .all(|value| value.is_finite() && *value > 0.0)
            || !anchor.iter().all(|value| value.is_finite())
        {
            return None;
        }
        let group = self.sync.as_ref()?;
        if !group.is_valid(self.generation, &self.places) {
            return None;
        }
        let member = group.controller.member(place)?;
        let binding = group
            .bindings
            .iter()
            .find(|binding| binding.place == place)?;
        let plan = group.controller.plan().ok()?;
        let participant = plan.target(place)?;
        let frame_index = self.sync_place_frame_index(place, participant, binding.series)?;
        let camera = self.places[place.index()].camera();
        let size = sync_view::image_size(member, frame_index)?;
        let physical = camera.image_point_at(anchor, viewport[0], viewport[1], size[0], size[1])?;
        sync_view::image_physical_to_local_mm(member, frame_index, physical)
    }

    /// Apply one common zoom from a gesture-start baseline around the active
    /// member's pointer anchor. The active member's image point under the
    /// pointer, and every member's scale, come from one group transform.
    pub fn sync_zoom_from_baseline(
        &mut self,
        baseline: SyncBaseline,
        place: PlaceId,
        anchor_local_mm: [f64; 2],
        offset_points: [f64; 2],
        factor: f64,
    ) -> Result<bool, SyncError> {
        if !anchor_local_mm.iter().all(|value| value.is_finite())
            || !offset_points.iter().all(|value| value.is_finite())
        {
            return Err(SyncError::NonFinite);
        }
        let (new_view, new_offset) = {
            let group = self.sync.as_ref().ok_or(SyncError::UnknownPlace)?;
            if !group.is_valid(self.generation, &self.places) {
                return Ok(false);
            }
            let Some(current_view) = group.view else {
                return Ok(false);
            };
            let member = group
                .controller
                .member(place)
                .ok_or(SyncError::UnknownPlace)?;
            let anchor = member.anchor().local_mm;
            let correction = group
                .controller
                .correction_mm(place)
                .ok_or(SyncError::UnknownPlace)?;
            let current_offset = group.controller.common_offset_mm();
            let new_view = baseline.view.scaled_by(factor)?;
            let scale = new_view.points_per_mm();
            let new_uv = [
                anchor_local_mm[0] - offset_points[0] / scale - anchor[0] - correction[0],
                anchor_local_mm[1] - offset_points[1] / scale - anchor[1] - correction[1],
            ];
            if !new_uv.iter().all(|value| value.is_finite()) {
                return Err(SyncError::NonFinite);
            }
            let new_offset = [new_uv[0], new_uv[1], current_offset[2]];
            if new_view == current_view && new_offset == current_offset {
                return Ok(false);
            }
            (new_view, new_offset)
        };
        {
            let group = self.sync.as_mut().ok_or(SyncError::UnknownPlace)?;
            group.controller.set_common_offset(new_offset)?;
            group.view = Some(new_view);
        }
        self.apply_sync_cameras();
        Ok(true)
    }

    /// Common zoom around a viewport-local anchor of the active member.
    pub fn sync_zoom_at_viewport(
        &mut self,
        place: PlaceId,
        factor: f64,
        viewport: [f64; 2],
        anchor: [f64; 2],
    ) -> Result<bool, SyncError> {
        let Some(baseline) = self.sync_baseline() else {
            return Ok(false);
        };
        let Some(anchor_local_mm) = self.sync_local_at_viewport(place, viewport, anchor) else {
            return Ok(false);
        };
        let offset_points = [anchor[0] - viewport[0] * 0.5, anchor[1] - viewport[1] * 0.5];
        self.sync_zoom_from_baseline(baseline, place, anchor_local_mm, offset_points, factor)
    }

    /// Apply one common pan from a gesture-start baseline in screen points.
    pub fn sync_pan_from_baseline(
        &mut self,
        baseline: SyncBaseline,
        dx_points: f64,
        dy_points: f64,
    ) -> Result<bool, SyncError> {
        if !dx_points.is_finite() || !dy_points.is_finite() {
            return Err(SyncError::NonFinite);
        }
        let (new_offset, view) = {
            let group = self.sync.as_ref().ok_or(SyncError::UnknownPlace)?;
            if !group.is_valid(self.generation, &self.places) {
                return Ok(false);
            }
            let Some(current_view) = group.view else {
                return Ok(false);
            };
            let current_offset = group.controller.common_offset_mm();
            let scale = baseline.view.points_per_mm();
            let new_offset = [
                baseline.offset_mm[0] - dx_points / scale,
                baseline.offset_mm[1] - dy_points / scale,
                current_offset[2],
            ];
            if !new_offset.iter().all(|value| value.is_finite()) {
                return Err(SyncError::NonFinite);
            }
            if new_offset == current_offset && current_view == baseline.view {
                return Ok(false);
            }
            (new_offset, baseline.view)
        };
        {
            let group = self.sync.as_mut().ok_or(SyncError::UnknownPlace)?;
            group.controller.set_common_offset(new_offset)?;
            group.view = Some(view);
        }
        self.apply_sync_cameras();
        Ok(true)
    }

    /// Common pan by screen points from the current group state.
    pub fn sync_pan_by_points(
        &mut self,
        dx_points: f64,
        dy_points: f64,
    ) -> Result<bool, SyncError> {
        let Some(baseline) = self.sync_baseline() else {
            return Ok(false);
        };
        self.sync_pan_from_baseline(baseline, dx_points, dy_points)
    }

    /// Common camera reset: fit the active member's current image in the
    /// active viewport and return every member to its anchor plus correction.
    /// The common depth offset stays untouched.
    pub fn sync_reset_view(
        &mut self,
        place: PlaceId,
        viewport: [f64; 2],
    ) -> Result<bool, SyncError> {
        if !viewport
            .iter()
            .all(|value| value.is_finite() && *value > 0.0)
        {
            return Ok(false);
        }
        let (new_view, new_offset) = {
            let group = self.sync.as_ref().ok_or(SyncError::UnknownPlace)?;
            if !group.is_valid(self.generation, &self.places) {
                return Ok(false);
            }
            let member = group
                .controller
                .member(place)
                .ok_or(SyncError::UnknownPlace)?;
            let binding = group
                .bindings
                .iter()
                .find(|binding| binding.place == place)
                .ok_or(SyncError::UnknownPlace)?;
            let plan = group.controller.plan()?;
            let participant = plan.target(place).ok_or(SyncError::UnknownPlace)?;
            let Some(frame_index) = self.sync_place_frame_index(place, participant, binding.series)
            else {
                return Ok(false);
            };
            let Some(new_view) = sync_view::fit_view(member, frame_index, viewport[0], viewport[1])
            else {
                return Ok(false);
            };
            let current_offset = group.controller.common_offset_mm();
            let new_offset = [0.0, 0.0, current_offset[2]];
            if group.view == Some(new_view) && new_offset == current_offset {
                return Ok(false);
            }
            (new_view, new_offset)
        };
        {
            let group = self.sync.as_mut().ok_or(SyncError::UnknownPlace)?;
            group.controller.set_common_offset(new_offset)?;
            group.view = Some(new_view);
        }
        self.apply_sync_cameras();
        Ok(true)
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

    /// Choose the series whose real planes drive common navigation. A
    /// covering active member leads directly; an active member outside its
    /// depth range hands leadership to the first covering member instead of
    /// getting stuck. If none covers the target, return via the nearest
    /// reachable edge in the requested direction without changing focus.
    fn sync_navigation_leader(&self, active: PlaceId, delta: i32) -> Option<PlaceId> {
        let group = self.sync.as_ref()?;
        if !group.is_valid(self.generation, &self.places)
            || group.controller.member(active).is_none()
        {
            return None;
        }
        let plan = group.controller.plan().ok()?;
        if plan
            .target(active)
            .is_some_and(|target| matches!(target.slice, SyncSliceTarget::Frame { .. }))
        {
            return Some(active);
        }
        let mut nearest = None;
        let mut distance = f64::INFINITY;
        for target in &plan.participants {
            let SyncSliceTarget::OutOfCoverage {
                first_depth_mm,
                last_depth_mm,
            } = target.slice
            else {
                return Some(target.place);
            };
            let gap = if delta > 0 {
                first_depth_mm - target.target_depth_mm()
            } else {
                target.target_depth_mm() - last_depth_mm
            };
            if gap > 0.0 && gap < distance {
                distance = gap;
                nearest = Some(target.place);
            }
        }
        nearest
    }

    /// Step from the exact common target along the active member's real
    /// planes. An out-of-coverage active place may hand the lead to a
    /// covering series. `None` means there is no active synchronized
    /// group/member and the caller should use the independent place route.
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
        let Some(leader) = self.sync_navigation_leader(self.active, delta) else {
            return Some(0);
        };
        let mut failed = false;
        let mut moved = 0i32;
        let Some(group) = self.sync.as_mut() else {
            return None;
        };
        if group.controller.set_leader(leader).is_err() {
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

    /// Jump the common target to the active member's first/last real plane.
    /// `None` means the independent place route owns this place.
    pub fn sync_jump_boundary(&mut self, active: PlaceId, last: bool) -> Option<bool> {
        let valid = self
            .sync
            .as_ref()
            .is_some_and(|group| group.is_valid(self.generation, &self.places));
        if !valid {
            if self.sync.is_some() {
                self.sync = None;
            }
            return None;
        }
        let (current_depth, chosen_depth, anchor_depth, correction_depth) = {
            let group = self.sync.as_ref()?;
            let member = group.controller.member(active)?;
            let anchor = member.anchor().local_mm;
            let correction = group.controller.correction_mm(active)?;
            let offset = group.controller.common_offset_mm();
            let target = anchor[2] + offset[2] + correction[2];
            let stack = member.stack();
            let index = if last { stack.len().checked_sub(1)? } else { 0 };
            let chosen = stack.frame_depth(index)?;
            (target, chosen, anchor[2], correction[2])
        };
        if (current_depth - chosen_depth).abs() <= PLANE_EQUALITY_TOLERANCE_MM {
            return Some(false);
        }
        let new_common = chosen_depth - anchor_depth - correction_depth;
        if !new_common.is_finite() {
            return Some(false);
        }
        let group = self.sync.as_mut()?;
        if group.controller.set_leader(active).is_err()
            || group.controller.set_common_depth(new_common).is_err()
        {
            self.sync = None;
            return None;
        }
        self.apply_sync_plan();
        if self.sync.is_none() {
            return None;
        }
        Some(true)
    }

    /// Frame count and the current or clamped edge index of an active linked
    /// place for left-button drag thresholds, including out-of-coverage.
    pub fn sync_slice_drag_context(&self, place: PlaceId) -> Option<(usize, usize)> {
        let group = self.sync.as_ref()?;
        if !group.is_valid(self.generation, &self.places) {
            return None;
        }
        let member = group.controller.member(place)?;
        let session = self.places[place.index()].session();
        let series = session.assigned_series()?;
        let count = session.series_frame_count(series);
        if count == 0 {
            return None;
        }
        let plan = group.controller.plan().ok()?;
        let participant = plan.target(place)?;
        let current = match participant.slice {
            SyncSliceTarget::Frame { index, .. } => index.min(count - 1),
            SyncSliceTarget::OutOfCoverage { .. } => {
                let first = member.stack().frame_depth(0)?;
                let last = member.stack().frame_depth(count - 1)?;
                if participant.target_mm[2] < first {
                    0
                } else if participant.target_mm[2] > last {
                    count - 1
                } else {
                    0
                }
            }
        };
        Some((count, current))
    }

    /// Per-place correction of the valid group, in local millimetres.
    pub fn sync_correction_mm(&self, place: PlaceId) -> Option<[f64; 3]> {
        let group = self.sync.as_ref()?;
        if !group.is_valid(self.generation, &self.places) {
            return None;
        }
        group.controller.correction_mm(place)
    }

    /// Move only this member's depth correction to its next/previous real
    /// plane. Neighbours keep their exact targets; the returned value is the
    /// signed number of moved steps, or `None` outside a valid group.
    pub fn sync_adjust_depth(&mut self, place: PlaceId, delta: i32) -> Option<i32> {
        let valid = {
            let group = self.sync.as_ref()?;
            group.is_valid(self.generation, &self.places)
                && group.controller.member(place).is_some()
        };
        if !valid {
            self.sync = None;
            return None;
        }
        if delta == 0 {
            return Some(0);
        }
        let sign = if delta > 0 { 1 } else { -1 };
        let mut moved = 0i32;
        for _ in 0..delta.unsigned_abs() {
            let next = {
                let Some(group) = self.sync.as_ref() else {
                    break;
                };
                let Some(member) = group.controller.member(place) else {
                    break;
                };
                let Some(correction) = group.controller.correction_mm(place) else {
                    break;
                };
                let offset = group.controller.common_offset_mm();
                let anchor = member.anchor().local_mm;
                let target = anchor[2] + offset[2] + correction[2];
                let stack = member.stack();
                let Some(first) = stack.frame_depth(0) else {
                    break;
                };
                let Some(last_index) = stack.len().checked_sub(1) else {
                    break;
                };
                let Some(last) = stack.frame_depth(last_index) else {
                    break;
                };
                let chosen =
                    if delta > 0 {
                        if target < first {
                            Some(0)
                        } else {
                            stack.frames.iter().position(|plane| {
                                plane.depth_mm > target + PLANE_EQUALITY_TOLERANCE_MM
                            })
                        }
                    } else if target > last {
                        Some(last_index)
                    } else {
                        stack.frames.iter().rposition(|plane| {
                            plane.depth_mm < target - PLANE_EQUALITY_TOLERANCE_MM
                        })
                    };
                let Some(index) = chosen else {
                    break;
                };
                let Some(depth) = stack.frame_depth(index) else {
                    break;
                };
                let mut updated = correction;
                updated[2] = depth - anchor[2] - offset[2];
                if !updated.iter().all(|value| value.is_finite()) {
                    break;
                }
                updated
            };
            let Some(group) = self.sync.as_mut() else {
                break;
            };
            if group.controller.set_correction(place, next).is_err() {
                break;
            }
            moved += sign;
        }
        if moved != 0 {
            self.apply_sync_plan();
            self.apply_sync_cameras();
        }
        Some(moved)
    }

    /// Shift the active member's in-plane correction by screen points from
    /// its current value (keyboard pan and wheel-free drags).
    pub fn sync_adjust_shift_by_points(
        &mut self,
        place: PlaceId,
        dx_points: f64,
        dy_points: f64,
    ) -> bool {
        if !dx_points.is_finite() || !dy_points.is_finite() {
            return false;
        }
        let Some(scale) = self.sync_view().map(SyncView::points_per_mm) else {
            return false;
        };
        let Some(current) = self.sync_correction_mm(place) else {
            return false;
        };
        let next = [
            current[0] - dx_points / scale,
            current[1] - dy_points / scale,
            current[2],
        ];
        self.sync_set_correction(place, next)
    }

    /// Shift the active member's in-plane correction from a drag-start
    /// baseline so repeated pointer moves do not accumulate rounding.
    pub fn sync_shift_from_baseline(
        &mut self,
        place: PlaceId,
        baseline: [f64; 3],
        dx_points: f64,
        dy_points: f64,
    ) -> bool {
        if !dx_points.is_finite()
            || !dy_points.is_finite()
            || !baseline.iter().all(|value| value.is_finite())
        {
            return false;
        }
        let Some(scale) = self.sync_view().map(SyncView::points_per_mm) else {
            return false;
        };
        let next = [
            baseline[0] - dx_points / scale,
            baseline[1] - dy_points / scale,
            baseline[2],
        ];
        self.sync_set_correction(place, next)
    }

    /// Set one member's full correction vector and refresh group cameras.
    pub fn sync_set_correction(&mut self, place: PlaceId, correction: [f64; 3]) -> bool {
        if !correction.iter().all(|value| value.is_finite()) {
            return false;
        }
        {
            let Some(group) = self.sync.as_ref() else {
                return false;
            };
            if !group.is_valid(self.generation, &self.places)
                || group.controller.member(place).is_none()
                || group.controller.correction_mm(place) == Some(correction)
            {
                return false;
            }
        }
        let Some(group) = self.sync.as_mut() else {
            return false;
        };
        if group.controller.set_correction(place, correction).is_err() {
            return false;
        }
        self.apply_sync_cameras();
        true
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
        let cleared = self.place_mut(place).session_mut().clear_assignment();
        if cleared && (self.sync.is_some() || self.sync_suspended.is_some()) {
            self.disconnect_sync();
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
        self.disconnect_sync();
        if !self.is_visible_in_layout(self.active, layout) {
            self.active = self.order[0];
        }
        self.layout = layout;
        self.expanded = false;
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
            self.disconnect_sync();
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
        self.sync_suspended = None;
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
