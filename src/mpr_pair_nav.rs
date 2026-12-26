//! Coordinated navigation controller of the linked MPR pair (N16e/N16f).
//!
//! The controller owns the N16b physical model beside the N16d display. Tab
//! projection cycling, common scrolling/jumps from the active covering place
//! (otherwise the neighbour), point selection, per-place corrections, shared
//! physical scale/pan/W-C and the crosshair toggle are routed here. The N16f
//! temporary correction triptych of the active date lives beside the pair and
//! never moves or duplicates the neighbour. User input is not wired until
//! N16g; fast navigation is accumulated and planes are prepared once on
//! `flush`.

use super::*;
use kddv_native::mpr::PlaneKind;
use kddv_native::mpr_orientation::{MprOrientation, PlaneAxes};
use kddv_native::mpr_pair::{PairError, PairMpr};
use kddv_native::mpr_view::{adjacent_projection, MprProjection, MprSlabMode, MprView};
use kddv_native::sync::SyncError;
use kddv_native::sync_view::SyncView;
use kddv_native::workspace::PlaceId;

fn finite2(value: [f64; 2]) -> bool {
    value[0].is_finite() && value[1].is_finite()
}

fn finite3(value: [f64; 3]) -> bool {
    value.iter().all(|component| component.is_finite())
}

struct PairCommittedBackup {
    model: PairMpr,
    framing_mm: [f64; 2],
    last_covered_place: Option<PlaceId>,
    cameras: [Camera; 2],
}

/// Pure navigation controller of a linked pair MPR. Both `model` (working
/// target of pending steps) and `committed` (last successfully shown view)
/// exist so a refused preparation rolls back to the last agreed state.
pub(super) struct PairMprController {
    model: PairMpr,
    committed: PairMpr,
    pub(super) ui: PairMprUi,
    pub(super) correction: Option<PairCorrection>,
    view: SyncView,
    framing_mm: [f64; 2],
    pan_mm: [f64; 2],
    pending_steps: i64,
    last_covered_place: Option<PlaceId>,
    texture_limit: usize,
    committed_ui_backup: Option<PairCommittedBackup>,
    /// Temporary thick-slab selector draft of the linked pair.
    pub(super) slab_dialog: Option<MprSlabDialog>,
    correction_commit_pending: bool,
    /// 2D context restored by `V`/2D after the pair is published.
    pub(super) origin: Option<PairOrigin>,
}

impl PairMprController {
    pub(super) fn new(
        model: PairMpr,
        dates: [PairViewDate; 2],
        active_place: PlaceId,
        approximate_link: bool,
        budget_bytes: usize,
    ) -> Result<Self, PairViewError> {
        Self::new_with_limit(
            model,
            dates,
            active_place,
            approximate_link,
            budget_bytes,
            usize::MAX,
        )
    }

    pub(super) fn new_with_limit(
        model: PairMpr,
        dates: [PairViewDate; 2],
        active_place: PlaceId,
        approximate_link: bool,
        budget_bytes: usize,
        texture_limit: usize,
    ) -> Result<Self, PairViewError> {
        let ui = PairMprUi::new_with_limit(
            &model,
            dates,
            active_place,
            approximate_link,
            budget_bytes,
            texture_limit,
        )?;
        let view = SyncView::new(1.0).map_err(PairViewError::Sync)?;
        let mut controller = Self {
            committed: model.clone(),
            model,
            ui,
            correction: None,
            view,
            framing_mm: [0.0; 2],
            pan_mm: [0.0; 2],
            pending_steps: 0,
            last_covered_place: None,
            texture_limit,
            committed_ui_backup: None,
            slab_dialog: None,
            correction_commit_pending: false,
            origin: None,
        };
        let active = controller.ui.view.active_place();
        let covered = if controller.place_covered(&controller.model, active) {
            Some(active)
        } else {
            controller
                .other_place_of(&controller.model, active)
                .filter(|other| controller.place_covered(&controller.model, *other))
        };
        controller.last_covered_place = covered;
        controller.center_pair();
        controller.refresh_cameras();
        Ok(controller)
    }

    pub(super) fn model(&self) -> &PairMpr {
        &self.model
    }

    pub(super) fn committed_model(&self) -> &PairMpr {
        &self.committed
    }

    pub(super) fn set_texture_limit(&mut self, max_texture_side: usize) {
        self.texture_limit = max_texture_side;
        self.ui.set_texture_limit(max_texture_side);
        if let Some(correction) = self.correction.as_mut() {
            correction.ui.set_texture_limit(max_texture_side);
        }
    }

    pub(super) fn commit_textures(&mut self) {
        self.committed_ui_backup = None;
        self.ui.commit_display();
        if let Some(correction) = self.correction.as_mut() {
            correction.ui.commit_display();
        }
    }

    /// Apply the completed coordinated slab request transactionally. A
    /// refusal restores the previously shown pair, its points and slab mode.
    pub(super) fn poll_slab(&mut self) -> Option<Result<bool, PairViewError>> {
        let result = self.ui.view.poll_slab(&self.model)?;
        match result {
            Ok(_) => {
                let backup = PairCommittedBackup {
                    model: self.committed.clone(),
                    framing_mm: self.framing_mm,
                    last_covered_place: self.last_covered_place,
                    cameras: self.ui.cameras,
                };
                let projection_changed = self.committed.projection() != self.model.projection();
                self.committed_ui_backup = Some(backup);
                self.committed = self.model.clone();
                if projection_changed {
                    self.center_pair();
                }
                self.refresh_cameras();
                self.refresh_last_covered();
                if self.correction_commit_pending {
                    self.correction = None;
                    self.correction_commit_pending = false;
                }
                Some(Ok(true))
            }
            Err(error) => {
                self.model = self.committed.clone();
                self.ui.view.restore_slab_selection();
                self.correction_commit_pending = false;
                Some(Err(error))
            }
        }
    }

    pub(super) fn slab_mode(&self) -> MprSlabMode {
        self.ui.view.slab_mode()
    }

    pub(super) fn slab_thickness_mm(&self) -> f64 {
        self.ui.view.slab_thickness_mm()
    }

    pub(super) fn slab_pending(&self) -> bool {
        self.ui.view.slab_pending()
    }

    pub(super) fn shown_slab_spec(&self) -> Option<kddv_native::mpr_slab::SlabSpec> {
        self.ui.view.shown_slab_spec()
    }

    fn apply_slab_selection_change(&mut self) -> Result<bool, PairViewError> {
        let candidate = self.model.clone();
        self.ui.set_texture_limit(self.texture_limit);
        match self.ui.apply_model(&candidate) {
            Ok(_) => {
                if self.ui.view.slab_pending() {
                    self.refresh_last_covered();
                    return Ok(true);
                }
                let backup = PairCommittedBackup {
                    model: self.committed.clone(),
                    framing_mm: self.framing_mm,
                    last_covered_place: self.last_covered_place,
                    cameras: self.ui.cameras,
                };
                let projection_changed = self.committed.projection() != self.model.projection();
                self.committed_ui_backup = Some(backup);
                self.committed = self.model.clone();
                if projection_changed {
                    self.center_pair();
                }
                self.refresh_cameras();
                self.refresh_last_covered();
                Ok(true)
            }
            Err(error) => {
                self.model = self.committed.clone();
                self.ui.view.restore_slab_selection();
                Err(error)
            }
        }
    }

    pub(super) fn set_slab_choice(
        &mut self,
        mode: MprSlabMode,
        thickness_mm: f64,
    ) -> Result<bool, PairViewError> {
        let mut changed = self.ui.view.set_slab_mode(mode);
        match self.ui.view.set_slab_thickness_mm(thickness_mm) {
            Ok(updated) => changed |= updated,
            Err(error) => {
                return Err(PairViewError::Slab {
                    place: self.ui.view.places()[0],
                    error,
                })
            }
        }
        if !changed {
            return Ok(false);
        }
        self.apply_slab_selection_change()?;
        Ok(true)
    }

    pub(super) fn set_slab_mode(&mut self, mode: MprSlabMode) -> Result<bool, PairViewError> {
        if !self.ui.view.set_slab_mode(mode) {
            return Ok(false);
        }
        self.apply_slab_selection_change()?;
        Ok(true)
    }

    pub(super) fn step_slab_thickness_preset(
        &mut self,
        direction: i32,
    ) -> Result<bool, PairViewError> {
        if !self.ui.view.step_slab_thickness_preset(direction) {
            return Ok(false);
        }
        self.apply_slab_selection_change()?;
        Ok(true)
    }

    pub(super) fn rollback_textures(&mut self) -> bool {
        let rolled = self.ui.rollback_display();
        if rolled {
            self.ui.view.restore_slab_selection();
        }
        let Some(backup) = self.committed_ui_backup.take() else {
            return rolled;
        };
        self.model = backup.model.clone();
        self.committed = backup.model;
        self.framing_mm = backup.framing_mm;
        self.last_covered_place = backup.last_covered_place;
        self.ui.cameras = backup.cameras;
        true
    }

    pub(super) fn projection(&self) -> MprProjection {
        self.model.projection()
    }

    pub(super) fn active_place(&self) -> PlaceId {
        self.ui.view.active_place()
    }

    pub(super) fn pending_steps(&self) -> i64 {
        self.pending_steps
    }

    pub(super) fn last_covered_place(&self) -> Option<PlaceId> {
        self.last_covered_place
    }

    pub(super) fn correction_active(&self) -> bool {
        self.correction.is_some()
    }

    pub(super) fn correction_point_patient(&self) -> Option<[f64; 3]> {
        self.correction.as_ref().map(PairCorrection::point_patient)
    }

    pub(super) fn correction_active_projection(&self) -> Option<MprProjection> {
        self.correction
            .as_ref()
            .map(PairCorrection::active_projection)
    }

    pub(super) fn correction_comparison_projection(&self) -> Option<MprProjection> {
        self.correction
            .as_ref()
            .map(|correction| correction.comparison_projection)
    }

    pub(super) fn correction_plane_key(&self, projection: MprProjection) -> Option<FrameKey> {
        self.correction
            .as_ref()
            .and_then(|correction| correction.plane_key(projection))
    }

    pub(super) fn correction_plane_keys(&self) -> Option<[Option<FrameKey>; 3]> {
        self.correction.as_ref().map(PairCorrection::plane_keys)
    }

    fn correction_reserved_bytes(&self, active: PlaceId) -> Result<usize, PairViewError> {
        let pair_peak = self
            .ui
            .view
            .current_peak_bytes()
            .ok_or(PairViewError::Overflow)?;
        let active_volume = self
            .ui
            .view
            .view_for(active)
            .ok_or(PairViewError::UnknownPlace(active))?
            .volume
            .bytes_used();
        pair_peak
            .checked_sub(active_volume)
            .ok_or(PairViewError::Overflow)
    }

    fn sync_correction(&mut self) -> Result<bool, PairViewError> {
        let Some(active) = self.correction.as_ref().map(|c| c.active_place) else {
            return Ok(false);
        };
        let reserved = self.correction_reserved_bytes(active)?;
        let slot = self.ui.view.window_slot();
        let values = self.ui.view.window_values();
        let Some(correction) = self.correction.as_mut() else {
            return Ok(false);
        };
        correction.ui.set_reserved_bytes(reserved);
        correction.ui.set_texture_limit(self.texture_limit);
        match correction.ui.sync_frames(slot, values) {
            Ok(()) => Ok(true),
            Err(failure) => Err(PairViewError::Correction {
                message: format!(
                    "Пара MPR, поправка места {}: {}",
                    active.number(),
                    failure.message
                ),
                preserved: failure.preserved,
            }),
        }
    }

    fn other_place_of(&self, model: &PairMpr, place: PlaceId) -> Option<PlaceId> {
        let places = model.places();
        if places[0] == place {
            Some(places[1])
        } else if places[1] == place {
            Some(places[0])
        } else {
            None
        }
    }

    fn place_covered(&self, model: &PairMpr, place: PlaceId) -> bool {
        let Some(point) = model.point_patient(place) else {
            return false;
        };
        let Some(view) = self.ui.view.view_for(place) else {
            return false;
        };
        view.volume.sample_patient(point).is_some()
    }

    pub(super) fn place_in_coverage(&self, place: PlaceId) -> bool {
        self.place_covered(&self.model, place)
    }

    fn updated_last_covered(&self, model: &PairMpr, previous: Option<PlaceId>) -> Option<PlaceId> {
        let active = self.ui.view.active_place();
        if self.place_covered(model, active) {
            Some(active)
        } else if let Some(other) = self.other_place_of(model, active) {
            if self.place_covered(model, other) {
                Some(other)
            } else {
                previous
            }
        } else {
            previous
        }
    }

    fn refresh_last_covered(&mut self) {
        let next = self.updated_last_covered(&self.model, self.last_covered_place);
        self.last_covered_place = next;
    }

    /// Navigation originates at the active place while it covers the target,
    /// otherwise at the neighbour. When both are outside coverage the last
    /// covered place is retained as the way back through the last covered
    /// position.
    fn navigation_place(&self, model: &PairMpr, last_covered: Option<PlaceId>) -> Option<PlaceId> {
        let active = self.ui.view.active_place();
        if self.place_covered(model, active) {
            return Some(active);
        }
        if let Some(other) = self.other_place_of(model, active) {
            if self.place_covered(model, other) {
                return Some(other);
            }
        }
        let places = model.places();
        last_covered
            .filter(|place| places.contains(place))
            .or_else(|| places.contains(&active).then_some(active))
    }

    fn step_length(&self, model: &PairMpr, place: PlaceId) -> Option<f64> {
        let normal = model.basis(place)?.normal;
        let view = self.ui.view.view_for(place)?;
        MprOrientation::physical_step(view.volume.as_ref(), normal)
    }

    fn camera_target(&self, index: usize) -> Option<([f64; 2], [f64; 2])> {
        let place = *self.ui.view.places().get(index)?;
        let PairPaneState::Ready(pane) = self.ui.view.pane_at(index)? else {
            return None;
        };
        let point = self.model.point_patient(place)?;
        let pixel = pane.plane.patient_to_pixel(point);
        if !finite2(pixel) {
            return None;
        }
        let spacing = pane.image().pixel_spacing();
        let physical = measure::pixel_to_physical(pixel, spacing);
        let image = pane.image();
        Some((physical, [image.display_width(), image.display_height()]))
    }

    // One offset in screen millimetres keeps both landmarks aligned. Freeze
    // it while scrolling so losing a short date cannot move its neighbour.
    fn center_pair(&mut self) {
        let mut sum = [0.0; 2];
        let mut low = [f64::NEG_INFINITY; 2];
        let mut high = [f64::INFINITY; 2];
        let mut count = 0.0;
        for index in 0..2 {
            let Some((point, size)) = self.camera_target(index) else {
                continue;
            };
            for axis in 0..2 {
                sum[axis] += size[axis] * 0.5 - point[axis];
                low[axis] = low[axis].max(-point[axis]);
                high[axis] = high[axis].min(size[axis] - point[axis]);
            }
            count += 1.0;
        }
        self.framing_mm = std::array::from_fn(|axis| {
            if count > 0.0 && low[axis] <= high[axis] {
                (sum[axis] / count).clamp(low[axis], high[axis])
            } else {
                0.0
            }
        });
    }

    fn target_camera(&self, index: usize) -> Option<Camera> {
        let (point, size) = self.camera_target(index)?;
        let center =
            std::array::from_fn(|axis| point[axis] + self.framing_mm[axis] + self.pan_mm[axis]);
        Camera::physical(center, self.view.points_per_mm(), size[0], size[1])
    }

    fn refresh_cameras(&mut self) {
        let cameras = [self.target_camera(0), self.target_camera(1)];
        for (index, camera) in cameras.into_iter().enumerate() {
            if let Some(camera) = camera {
                self.ui.cameras[index] = camera;
            }
        }
    }

    fn commit_candidate(&mut self, candidate: PairMpr) -> Result<bool, PairViewError> {
        if candidate == self.committed && !self.ui.view.slab_pending() {
            self.model = candidate;
            return Ok(false);
        }
        self.ui.set_texture_limit(self.texture_limit);
        match self.ui.apply_model(&candidate) {
            Ok(_) => {
                let projection_changed = self.model.projection() != candidate.projection();
                if self.ui.view.slab_pending() {
                    self.model = candidate;
                    self.refresh_last_covered();
                    return Ok(true);
                }
                self.committed_ui_backup = Some(PairCommittedBackup {
                    model: self.committed.clone(),
                    framing_mm: self.framing_mm,
                    last_covered_place: self.last_covered_place,
                    cameras: self.ui.cameras,
                });
                self.model = candidate;
                self.committed = self.model.clone();
                if projection_changed {
                    self.center_pair();
                }
                self.refresh_cameras();
                self.refresh_last_covered();
                Ok(true)
            }
            Err(error) => {
                self.model = self.committed.clone();
                self.ui.view.restore_slab_selection();
                Err(error)
            }
        }
    }

    /// Open the temporary three-plane correction view of the active date.
    /// The comparison projection is remembered and the other date is not
    /// duplicated or moved. The call is transactional: on refusal the pair
    /// view stays exactly as before and the action can be repeated.
    pub(super) fn open_correction(&mut self) -> Result<bool, PairViewError> {
        if self.correction.is_some() {
            return Ok(false);
        }
        self.flush()?;
        self.ui.view.cancel_slab_pending();
        self.correction_commit_pending = false;
        let active = self.ui.view.active_place();
        let comparison = self.model.projection();
        let date = self
            .ui
            .view
            .date(active)
            .cloned()
            .ok_or(PairViewError::UnknownPlace(active))?;
        let point = self
            .model
            .point_patient(active)
            .ok_or(PairViewError::UnknownPlace(active))?;
        let frames = self
            .model
            .frames(active)
            .ok_or(PairViewError::InvalidBasis(active))?;
        if date.volume.sample_patient(point).is_none() {
            return Err(PairViewError::Correction {
                message: format!(
                    "Пара MPR, поправка места {}: цель вне покрытия.",
                    active.number()
                ),
                preserved: true,
            });
        }
        let view = MprView::from_patient_target(
            std::sync::Arc::clone(&date.volume),
            date.key,
            point,
            comparison,
            Some(frames),
        )
        .ok_or(PairViewError::InvalidBasis(active))?;
        let budget = self.ui.view.budget_bytes();
        let reserved = self.correction_reserved_bytes(active)?;
        let mut correction = PairCorrection::new(active, comparison, view, budget);
        correction.ui.set_reserved_bytes(reserved);
        correction.ui.crosshair_visible = self.ui.crosshair_visible();
        let slot = self.ui.view.window_slot();
        let values = self.ui.view.window_values();
        correction.ui.set_texture_limit(self.texture_limit);
        correction
            .ui
            .sync_frames(slot, values)
            .map_err(|failure| PairViewError::Correction {
                message: format!(
                    "Пара MPR, поправка места {}: {}",
                    active.number(),
                    failure.message
                ),
                preserved: true,
            })?;
        self.correction = Some(correction);
        Ok(true)
    }

    /// Repeated `M`: accept the correction point and tilt of the active date,
    /// return the pair to the remembered comparison projection through the
    /// new active point and the unchanged neighbour point. A refusal keeps the
    /// last agreed pair view and the open correction so the action can be
    /// retried.
    pub(super) fn commit_correction(&mut self) -> Result<bool, PairViewError> {
        if self.correction.is_none() {
            return Ok(false);
        }
        self.flush()?;
        let Some(correction) = self.correction.as_ref() else {
            return Ok(false);
        };
        let active = correction.active_place;
        let comparison = correction.comparison_projection;
        let point = correction.point_patient();
        let frames = correction
            .frames()
            .ok_or(PairViewError::InvalidBasis(active))?;
        let retained = correction.pane_bytes().ok_or(PairViewError::Overflow)?;
        let mut candidate = self.model.clone();
        candidate
            .set_point_patient(active, point)
            .map_err(PairViewError::Model)?;
        candidate
            .set_frames(active, frames)
            .map_err(PairViewError::Model)?;
        candidate.set_projection(comparison);
        if candidate == self.committed && !self.ui.view.slab_pending() {
            self.model = candidate;
            self.correction = None;
            self.correction_commit_pending = false;
            return Ok(true);
        }
        self.ui.set_texture_limit(self.texture_limit);
        let backup = PairCommittedBackup {
            model: self.committed.clone(),
            framing_mm: self.framing_mm,
            last_covered_place: self.last_covered_place,
            cameras: self.ui.cameras,
        };
        self.ui.apply_model_retaining(&candidate, retained)?;
        self.committed_ui_backup = Some(backup);
        if self.ui.view.slab_pending() {
            self.model = candidate;
            self.correction_commit_pending = true;
            return Ok(true);
        }
        self.model = candidate.clone();
        self.committed = candidate;
        self.refresh_cameras();
        self.refresh_last_covered();
        self.correction = None;
        self.correction_commit_pending = false;
        Ok(true)
    }

    /// `M` toggles between the pair and the active-date correction triptych.
    pub(super) fn toggle_correction(&mut self) -> Result<bool, PairViewError> {
        if self.correction.is_some() {
            self.commit_correction()
        } else {
            self.open_correction()
        }
    }

    /// Queue physical steps along the current projection normal (pair) or
    /// the active correction panel normal (only the active date). No plane is
    /// sampled and no pane is prepared until `flush`.
    pub(super) fn scroll(&mut self, delta: i32, steps: u32) -> bool {
        if delta == 0 || steps == 0 {
            return false;
        }
        let amount = i64::from(delta).saturating_mul(i64::from(steps));
        self.pending_steps = self.pending_steps.saturating_add(amount);
        true
    }

    /// Apply all accumulated steps to the model one by one (so a leader
    /// switch or a return from outside coverage follows the same rules as
    /// individual commands), then prepare both panes once. In the correction
    /// triptych only the active date's point moves and its three planes are
    /// prepared transactionally.
    pub(super) fn flush(&mut self) -> Result<bool, PairViewError> {
        if self.pending_steps == 0 {
            return Ok(false);
        }
        let pending = std::mem::take(&mut self.pending_steps);
        if self.correction.is_some() {
            let direction = if pending > 0 { 1 } else { -1 };
            let steps = u32::try_from(pending.unsigned_abs()).unwrap_or(u32::MAX);
            let moved = self
                .correction
                .as_mut()
                .is_some_and(|correction| correction.ui.view.scroll_active(direction, steps));
            if !moved {
                return Ok(false);
            }
            return self.sync_correction();
        }
        let sign = if pending > 0 { 1.0 } else { -1.0 };
        let mut candidate = self.model.clone();
        let mut last_covered = self.last_covered_place;
        for _ in 0..pending.unsigned_abs() {
            let Some(origin) = self.navigation_place(&candidate, last_covered) else {
                return Err(PairViewError::Model(PairError::UnknownPlace));
            };
            let Some(normal) = candidate.basis(origin).map(|basis| basis.normal) else {
                return Err(PairViewError::Model(PairError::UnknownPlace));
            };
            let Some(step_mm) = self.step_length(&candidate, origin) else {
                return Err(PairViewError::Geometry(origin));
            };
            let distance = sign * step_mm;
            let step = [
                normal[0] * distance,
                normal[1] * distance,
                normal[2] * distance,
            ];
            let mut next = candidate.clone();
            next.step_from(origin, step).map_err(PairViewError::Model)?;
            if let Some(covered) = self.updated_last_covered(&next, None) {
                last_covered = Some(covered);
            } else if self.place_covered(&candidate, origin) {
                // Stop even a batched drag at the last visible plane. An
                // already uncovered pair (manual correction) can still return.
                break;
            }
            candidate = next;
        }
        let changed = self.commit_candidate(candidate)?;
        self.last_covered_place = last_covered;
        Ok(changed)
    }

    pub(super) fn cycle_projection(&mut self) -> Result<MprProjection, PairViewError> {
        self.flush()?;
        if let Some(correction) = self.correction.as_mut() {
            correction.ui.view.cycle_projection();
            return Ok(correction.ui.view.active_projection());
        }
        let mut candidate = self.model.clone();
        let next = candidate.cycle_projection();
        self.commit_candidate(candidate)?;
        Ok(next)
    }

    /// Plain `H`/`L` inside the correction triptych selects the neighbour
    /// pane in the usual single-MPR order without wrapping or changing the
    /// pair projection.
    pub(super) fn select_correction_panel(&mut self, delta: i32) -> Result<bool, PairViewError> {
        if self.correction.is_none() || delta == 0 {
            return Ok(false);
        }
        self.flush()?;
        let Some(correction) = self.correction.as_mut() else {
            return Ok(false);
        };
        let current = correction.ui.view.active_projection();
        let Some(target) = adjacent_projection(current, delta) else {
            return Ok(false);
        };
        if current == target {
            return Ok(false);
        }
        correction.ui.view.set_active_projection(target);
        correction.ui.pointer_panel = Some(target);
        Ok(true)
    }

    pub(super) fn activate_correction_panel(
        &mut self,
        projection: MprProjection,
    ) -> Result<bool, PairViewError> {
        if self.correction.is_none() {
            return Ok(false);
        }
        self.flush()?;
        let Some(correction) = self.correction.as_mut() else {
            return Ok(false);
        };
        if correction.ui.view.active_projection() == projection {
            return Ok(false);
        }
        correction.ui.view.set_active_projection(projection);
        correction.ui.pointer_panel = Some(projection);
        Ok(true)
    }

    /// Rotate around the active correction panel normal (R+H/L). Only the
    /// active date's basis changes; the active plane and the neighbour stay
    /// exact. A refused resample restores the last agreed correction view.
    pub(super) fn rotate_correction(
        &mut self,
        direction: i32,
        steps: u32,
    ) -> Result<bool, PairViewError> {
        if self.correction.is_none() || direction == 0 || steps == 0 {
            return Ok(false);
        }
        self.flush()?;
        let angle = f64::from(direction) * f64::from(steps);
        let rotated = self
            .correction
            .as_mut()
            .is_some_and(|correction| correction.ui.view.rotate_active(angle));
        if !rotated {
            return Ok(false);
        }
        self.sync_correction()
    }

    /// Reset the active correction date to its exact series basis (and its
    /// usual snap along the active base normal); the neighbour is untouched.
    pub(super) fn reset_correction_orientation(&mut self) -> Result<bool, PairViewError> {
        if self.correction.is_none() {
            return Ok(false);
        }
        self.flush()?;
        let reset = self
            .correction
            .as_mut()
            .is_some_and(|correction| correction.ui.view.reset_orientation());
        if !reset {
            return Ok(false);
        }
        self.sync_correction()
    }

    /// Move the correction crosshair by image pixels on the active panel's
    /// axes. Only the active date point changes.
    pub(super) fn move_correction_point(
        &mut self,
        column_delta: i32,
        row_delta: i32,
        steps: u32,
    ) -> Result<bool, PairViewError> {
        if self.correction.is_none() || (column_delta == 0 && row_delta == 0) || steps == 0 {
            return Ok(false);
        }
        self.flush()?;
        let factor = i32::try_from(steps).unwrap_or(i32::MAX);
        let column = column_delta.saturating_mul(factor);
        let row = row_delta.saturating_mul(factor);
        let moved = self
            .correction
            .as_mut()
            .is_some_and(|correction| correction.ui.view.move_in_plane_pixels(column, row));
        if !moved {
            return Ok(false);
        }
        self.sync_correction()
    }

    pub(super) fn set_active_place(&mut self, place: PlaceId) -> Result<bool, PairViewError> {
        if self.correction.is_some() {
            return Ok(false);
        }
        self.flush()?;
        if self.ui.view.active_place() == place {
            return Ok(false);
        }
        let mut candidate = self.model.clone();
        candidate.set_leader(place).map_err(PairViewError::Model)?;
        let model_changed = self.commit_candidate(candidate)?;
        let active_changed = self.ui.view.set_active_place(place);
        Ok(model_changed || active_changed)
    }

    /// Jump to the first/last physical coverage edge of the navigation place.
    /// The exact in-plane target stays unrounded; the other date follows with
    /// the same local displacement components.
    pub(super) fn jump_boundary(&mut self, last: bool) -> Result<bool, PairViewError> {
        self.flush()?;
        if self.correction.is_some() {
            let moved = self
                .correction
                .as_mut()
                .is_some_and(|correction| correction.ui.view.jump_active_boundary(last));
            if !moved {
                return Ok(false);
            }
            return self.sync_correction();
        }
        let origin = self
            .navigation_place(&self.model, self.last_covered_place)
            .ok_or(PairViewError::Model(PairError::UnknownPlace))?;
        let point = self
            .model
            .point_patient(origin)
            .ok_or(PairViewError::Model(PairError::UnknownPlace))?;
        let normal = self
            .model
            .basis(origin)
            .map(|basis| basis.normal)
            .ok_or(PairViewError::Model(PairError::UnknownPlace))?;
        let volume = self
            .ui
            .view
            .view_for(origin)
            .ok_or(PairViewError::Geometry(origin))?
            .volume
            .clone();
        let Some((lower, upper)) = MprOrientation::movement_range(&volume, point, normal) else {
            return Ok(false);
        };
        let distance = if last { upper } else { lower };
        if !distance.is_finite() || distance.abs() <= 1e-12 {
            return Ok(false);
        }
        let step = [
            normal[0] * distance,
            normal[1] * distance,
            normal[2] * distance,
        ];
        let mut candidate = self.model.clone();
        candidate
            .step_from(origin, step)
            .map_err(PairViewError::Model)?;
        self.commit_candidate(candidate)
    }

    /// Select a physical point in one date and lead both dates there through
    /// the shared local displacement. Dates are never subtracted from each
    /// other.
    pub(super) fn select_point(
        &mut self,
        place: PlaceId,
        point_patient: [f64; 3],
    ) -> Result<bool, PairViewError> {
        if self.correction.is_some() {
            return Ok(false);
        }
        self.flush()?;
        if !finite3(point_patient) {
            return Err(PairViewError::Model(PairError::NonFinite));
        }
        let current = self
            .model
            .point_patient(place)
            .ok_or(PairViewError::Model(PairError::UnknownPlace))?;
        let delta = [
            point_patient[0] - current[0],
            point_patient[1] - current[1],
            point_patient[2] - current[2],
        ];
        if delta.iter().all(|value| *value == 0.0) {
            return Ok(false);
        }
        let mut candidate = self.model.clone();
        candidate
            .step_from(place, delta)
            .map_err(PairViewError::Model)?;
        self.commit_candidate(candidate)
    }

    /// Correct only one date by a displacement in its active projection basis
    /// `[column, row, normal]` millimetres, like the N15 per-place correction.
    pub(super) fn correct_basis_mm(
        &mut self,
        place: PlaceId,
        delta_basis_mm: [f64; 3],
    ) -> Result<bool, PairViewError> {
        if self.correction.is_some() {
            return Ok(false);
        }
        self.flush()?;
        if !finite3(delta_basis_mm) {
            return Err(PairViewError::Model(PairError::NonFinite));
        }
        if delta_basis_mm.iter().all(|value| *value == 0.0) {
            return Ok(false);
        }
        let mut candidate = self.model.clone();
        candidate
            .correct_basis(place, delta_basis_mm)
            .map_err(PairViewError::Model)?;
        self.commit_candidate(candidate)
    }

    pub(super) fn correct_depth(
        &mut self,
        place: PlaceId,
        delta_steps: i32,
    ) -> Result<bool, PairViewError> {
        if delta_steps == 0 {
            return Ok(false);
        }
        self.flush()?;
        let Some(step_mm) = self.step_length(&self.model, place) else {
            return Err(PairViewError::Geometry(place));
        };
        self.correct_basis_mm(place, [0.0, 0.0, f64::from(delta_steps) * step_mm])
    }

    pub(super) fn correct_shift_mm(
        &mut self,
        place: PlaceId,
        column_mm: f64,
        row_mm: f64,
    ) -> Result<bool, PairViewError> {
        self.correct_basis_mm(place, [column_mm, row_mm, 0.0])
    }

    pub(super) fn correct_shift_by_points(
        &mut self,
        place: PlaceId,
        dx_points: f64,
        dy_points: f64,
    ) -> Result<bool, PairViewError> {
        if !dx_points.is_finite() || !dy_points.is_finite() {
            return Err(PairViewError::Model(PairError::NonFinite));
        }
        let scale = self.view.points_per_mm();
        self.correct_basis_mm(place, [-dx_points / scale, -dy_points / scale, 0.0])
    }

    pub(super) fn view_scale(&self) -> SyncView {
        self.view
    }

    pub(super) fn pan_mm(&self) -> [f64; 2] {
        self.pan_mm
    }

    pub(super) fn set_view_scale(&mut self, view: SyncView) -> bool {
        if self.view == view {
            return false;
        }
        self.view = view;
        self.refresh_cameras();
        true
    }

    pub(super) fn zoom_by_factor(&mut self, factor: f64) -> Result<bool, PairViewError> {
        let next = self.view.scaled_by(factor).map_err(PairViewError::Sync)?;
        Ok(self.set_view_scale(next))
    }

    pub(super) fn pan_by_points(
        &mut self,
        dx_points: f64,
        dy_points: f64,
    ) -> Result<bool, PairViewError> {
        if !dx_points.is_finite() || !dy_points.is_finite() {
            return Err(PairViewError::Sync(SyncError::NonFinite));
        }
        let scale = self.view.points_per_mm();
        let next = [
            self.pan_mm[0] - dx_points / scale,
            self.pan_mm[1] - dy_points / scale,
        ];
        if !finite2(next) {
            return Err(PairViewError::Sync(SyncError::NonFinite));
        }
        if next == self.pan_mm {
            return Ok(false);
        }
        self.pan_mm = next;
        self.refresh_cameras();
        Ok(true)
    }

    /// Fit the active covered date (or the first ready one) into a viewport
    /// with one common physical scale and clear the common pan.
    pub(super) fn reset_view(&mut self, viewport_width: f64, viewport_height: f64) -> bool {
        let active = self.ui.view.active_place();
        let mut fit = None;
        for place in [active, PlaceId::ONE, PlaceId::TWO] {
            let Some(index) = self.ui.view.place_index(place) else {
                continue;
            };
            let Some(PairPaneState::Ready(pane)) = self.ui.view.pane_at(index) else {
                continue;
            };
            let image = pane.image();
            if let Some(next) = SyncView::fit(
                viewport_width,
                viewport_height,
                image.display_width(),
                image.display_height(),
            ) {
                fit = Some(next);
                break;
            }
        }
        let Some(next) = fit else {
            return false;
        };
        let previous = self.framing_mm;
        self.center_pair();
        let changed = next != self.view || self.pan_mm != [0.0, 0.0] || previous != self.framing_mm;
        self.view = next;
        self.pan_mm = [0.0, 0.0];
        self.refresh_cameras();
        changed
    }

    pub(super) fn apply_window(&mut self, slot: WindowSlot, values: WindowValues) -> [bool; 2] {
        let changed = self.ui.apply_window(slot, values);
        if let Some(correction) = self.correction.as_mut() {
            correction.ui.apply_window(slot, values);
        }
        changed
    }

    pub(super) fn window_slot(&self) -> WindowSlot {
        self.ui.view.window_slot()
    }

    pub(super) fn window_values(&self) -> WindowValues {
        self.ui.view.window_values()
    }

    pub(super) fn set_crosshair_visible(&mut self, visible: bool) -> bool {
        let changed = self.ui.set_crosshair_visible(visible);
        if let Some(correction) = self.correction.as_mut() {
            correction.ui.crosshair_visible = visible;
        }
        changed
    }

    pub(super) fn crosshair_visible(&self) -> bool {
        self.ui.crosshair_visible()
    }

    pub(super) fn correction_crosshair_overlay(
        &self,
        projection: MprProjection,
    ) -> Option<CrosshairOverlay> {
        self.correction
            .as_ref()
            .and_then(|correction| correction.ui.crosshair_overlay(projection))
    }

    pub(super) fn active_frame_key(&self) -> Option<FrameKey> {
        if let Some(correction) = &self.correction {
            let active = correction.ui.active_projection();
            return correction.ui.frame_key_for(active);
        }
        let place = self.ui.view.active_place();
        self.ui.view.shown_plane_key(place)
    }

    fn orientation_frames(orientation: &MprOrientation) -> [PlaneAxes; 3] {
        [
            orientation.frame(PlaneKind::Axial),
            orientation.frame(PlaneKind::Sagittal),
            orientation.frame(PlaneKind::Coronal),
        ]
    }

    /// Exact frames and plane reference position of the shown active plane,
    /// stored beside a new MPR measurement for lossless return.
    pub(super) fn active_plane_geometry(&self) -> Option<([PlaneAxes; 3], [f64; 3])> {
        if let Some(correction) = &self.correction {
            let orientation = correction.ui.view.orientation()?;
            let frames = Self::orientation_frames(orientation);
            let projection = correction.ui.active_projection();
            let position = correction
                .ui
                .active_pane()
                .and_then(|pane| pane.plane.as_ref())
                .map(|plane| plane.position)
                .or_else(|| {
                    correction
                        .ui
                        .view
                        .oblique_plane(projection)
                        .ok()
                        .map(|plane| plane.position)
                })?;
            return Some((frames, position));
        }
        let place = self.ui.view.active_place();
        let view = self.ui.view.view_for(place)?;
        let orientation = view.orientation()?;
        let frames = Self::orientation_frames(orientation);
        let projection = view.active_projection();
        let position = view.oblique_plane(projection).ok()?.position;
        Some((frames, position))
    }

    pub(super) fn owns_measurement_key(&self, key: FrameKey) -> bool {
        let FrameKey::Mpr {
            generation, series, ..
        } = key
        else {
            return false;
        };
        if let Some(correction) = &self.correction {
            return correction.ui.view.key.generation == generation
                && correction.ui.view.key.series == series;
        }
        self.model.places().into_iter().any(|place| {
            self.ui
                .view
                .view_for(place)
                .is_some_and(|view| view.key.generation == generation && view.key.series == series)
        })
    }

    /// Jump the pair (or its active-date correction triptych) to a saved MPR
    /// measurement plane. The other date keeps its own point and basis.
    pub(super) fn jump_to_measurement(
        &mut self,
        key: FrameKey,
        exact: Option<([PlaneAxes; 3], [f64; 3])>,
    ) -> Result<bool, PairViewError> {
        let FrameKey::Mpr {
            generation,
            series,
            geometry,
        } = key
        else {
            return Ok(false);
        };
        self.flush()?;
        if self.slab_mode().is_slab() {
            self.set_slab_mode(MprSlabMode::Normal)?;
            self.flush()?;
        }
        if self.correction.is_some() {
            let Some(correction) = self.correction.as_mut() else {
                return Ok(false);
            };
            if correction.ui.view.key.generation != generation
                || correction.ui.view.key.series != series
            {
                return Ok(false);
            }
            if correction.ui.view.slab_mode().is_slab() {
                correction.ui.view.set_slab_mode(MprSlabMode::Normal);
            }
            let changed = correction.ui.view.jump_to_plane_key(geometry, exact);
            if !changed {
                return Ok(false);
            }
            let projection = correction.ui.active_projection();
            correction.ui.pointer_panel = Some(projection);
            return self.sync_correction();
        }
        let active_place = self.ui.view.active_place();
        let mut target_place = None;
        for place in self.model.places() {
            if place == active_place {
                continue;
            }
            if self
                .ui
                .view
                .view_for(place)
                .is_some_and(|view| view.key.generation == generation && view.key.series == series)
            {
                target_place = Some(place);
                break;
            }
        }
        let active_matches = self
            .ui
            .view
            .view_for(active_place)
            .is_some_and(|view| view.key.generation == generation && view.key.series == series);
        let Some(place) = active_matches.then_some(active_place).or(target_place) else {
            return Ok(false);
        };
        let mut probe = self
            .ui
            .view
            .view_for(place)
            .ok_or(PairViewError::UnknownPlace(place))?
            .clone();
        let changed_view = probe.jump_to_plane_key(geometry, exact);
        if !changed_view {
            let active_changed = self.ui.view.set_active_place(place);
            return Ok(active_changed);
        }
        let frames = probe
            .orientation()
            .map(Self::orientation_frames)
            .ok_or(PairViewError::InvalidBasis(place))?;
        let projection = probe.active_projection();
        let point = probe.point_patient();
        let mut candidate = self.model.clone();
        candidate.set_projection(projection);
        candidate
            .set_frames(place, frames)
            .map_err(PairViewError::Model)?;
        candidate
            .set_point_patient(place, point)
            .map_err(PairViewError::Model)?;
        candidate.set_leader(place).map_err(PairViewError::Model)?;
        let model_changed = self.commit_candidate(candidate)?;
        let active_changed = self.ui.view.set_active_place(place);
        Ok(model_changed || active_changed)
    }

    pub(super) fn active_image(&self) -> Option<&frame::Image> {
        if let Some(correction) = &self.correction {
            return correction.ui.active_pane().map(|pane| pane.frame.image());
        }
        let place = self.ui.view.active_place();
        self.ui.view.pane(place).and_then(PairPaneState::image)
    }

    pub(super) fn active_camera(&self) -> Option<Camera> {
        if let Some(correction) = &self.correction {
            let index = correction.ui.active_projection().index();
            return correction.ui.cameras.get(index).copied();
        }
        let place = self.ui.view.active_place();
        let index = self.ui.view.place_index(place)?;
        self.ui.cameras.get(index).copied()
    }

    /// Exact stack-local points of both dates after accepting the current
    /// correction point (without transferring oblique orientations to 2D).
    pub(super) fn accepted_points_local(
        &mut self,
    ) -> Result<([PlaceId; 2], [[f64; 3]; 2]), PairViewError> {
        self.flush()?;
        let mut candidate = self.model.clone();
        if let Some(correction) = &self.correction {
            let point = correction.point_patient();
            candidate
                .set_point_patient(correction.active_place, point)
                .map_err(PairViewError::Model)?;
        }
        let places = candidate.places();
        let first = candidate
            .point_local(places[0])
            .ok_or(PairViewError::UnknownPlace(places[0]))?;
        let second = candidate
            .point_local(places[1])
            .ok_or(PairViewError::UnknownPlace(places[1]))?;
        Ok((places, [first, second]))
    }

    /// Move the pair's common physical point by whole pixels in the active
    /// date's shown plane. Both dates follow through the shared local
    /// displacement; a point outside coverage cannot be moved by pixels.
    pub(super) fn move_point_in_plane(
        &mut self,
        column_delta: i32,
        row_delta: i32,
        steps: u32,
    ) -> Result<bool, PairViewError> {
        if self.correction.is_some() || (column_delta == 0 && row_delta == 0) || steps == 0 {
            return Ok(false);
        }
        self.flush()?;
        let active = self.ui.view.active_place();
        let Some(PairPaneState::Ready(pane)) = self.ui.view.pane(active) else {
            return Ok(false);
        };
        let factor = i32::try_from(steps).unwrap_or(i32::MAX);
        let column = column_delta.saturating_mul(factor);
        let row = row_delta.saturating_mul(factor);
        let spacing = pane.image().pixel_spacing();
        let column_mm = f64::from(column) * spacing[1];
        let row_mm = f64::from(row) * spacing[0];
        let mut delta = [0.0; 3];
        for axis in 0..3 {
            delta[axis] =
                pane.plane.column_dir[axis] * column_mm + pane.plane.row_dir[axis] * row_mm;
        }
        let mut candidate = self.model.clone();
        candidate
            .step_from(active, delta)
            .map_err(PairViewError::Model)?;
        self.commit_candidate(candidate)
    }

    /// Common physical zoom around a viewport-local pointer anchor. Keeps the
    /// image point under the pointer fixed in both dates.
    pub(super) fn zoom_at_points(
        &mut self,
        factor: f64,
        anchor_points: [f64; 2],
        viewport: [f64; 2],
    ) -> Result<bool, PairViewError> {
        if self.correction.is_some() || !factor.is_finite() || factor <= 0.0 {
            return Ok(false);
        }
        if !finite2(anchor_points) || !finite2(viewport) || viewport[0] <= 0.0 || viewport[1] <= 0.0
        {
            return Err(PairViewError::Sync(SyncError::NonFinite));
        }
        let active = self.ui.view.active_place();
        let index = self
            .ui
            .view
            .place_index(active)
            .ok_or(PairViewError::UnknownPlace(active))?;
        let point_patient = self
            .model
            .point_patient(active)
            .ok_or(PairViewError::UnknownPlace(active))?;
        let Some(PairPaneState::Ready(pane)) = self.ui.view.pane_at(index) else {
            return Ok(false);
        };
        let pixel = pane.plane.patient_to_pixel(point_patient);
        if !finite2(pixel) {
            return Ok(false);
        }
        let old_scale = self.view.points_per_mm();
        let next_view = self.view.scaled_by(factor).map_err(PairViewError::Sync)?;
        let new_scale = next_view.points_per_mm();
        let offset = [
            anchor_points[0] - viewport[0] * 0.5,
            anchor_points[1] - viewport[1] * 0.5,
        ];
        let next_pan = [
            self.pan_mm[0] + offset[0] / old_scale - offset[0] / new_scale,
            self.pan_mm[1] + offset[1] / old_scale - offset[1] / new_scale,
        ];
        if !finite2(next_pan) {
            return Err(PairViewError::Sync(SyncError::NonFinite));
        }
        let changed = next_view != self.view || next_pan != self.pan_mm;
        if !changed {
            return Ok(false);
        }
        self.view = next_view;
        self.pan_mm = next_pan;
        self.refresh_cameras();
        Ok(true)
    }
}
