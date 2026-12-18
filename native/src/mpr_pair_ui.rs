//! Coordinated display of the two dates of a linked pair MPR (N16d).
//!
//! Both date views are prepared from the shared N16b physical model before
//! either replacement is published. The coordinator owns the shown state,
//! out-of-coverage states, labels, measurement keys and the CPU budget of the
//! pair panes; the egui wrapper only uploads/reuses textures and draws the two
//! equal areas. Navigation and input wiring are outside this module (N16e/g).

use super::*;
use kddv_native::cancel::CancelFlag;
use kddv_native::frame::{FrameState, WindowLevels, WindowSlot, WindowValues};
use kddv_native::measure::FrameKey;
use kddv_native::mpr::{PlaneGeometry, SampleError};
use kddv_native::mpr_load::{BudgetStage, MprLoadError, MprSeriesKey};
use kddv_native::mpr_orientation::{ObliquePlane, PlaneGeometryKey};
use kddv_native::mpr_pair::{PairError, PairMpr};
use kddv_native::mpr_view::{MprProjection, MprView};
use kddv_native::sync::SyncError;
use kddv_native::workspace::PlaceId;
use std::sync::Arc;

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Static display identity of one date of the linked pair.
#[derive(Clone, Debug)]
pub(super) struct PairViewDate {
    pub(super) place: PlaceId,
    pub(super) key: MprSeriesKey,
    pub(super) volume: Arc<kddv_native::mpr::MprVolume>,
    pub(super) date: String,
    pub(super) series: String,
}

/// One actually sampled pane of one date.
pub(super) struct PairPane {
    pub(super) projection: MprProjection,
    pub(super) geometry: PlaneGeometry,
    pub(super) plane: ObliquePlane,
    pub(super) geometry_key: PlaneGeometryKey,
    pub(super) frame: FrameState,
    pub(super) frame_key: FrameKey,
}

impl PairPane {
    pub(super) fn image(&self) -> &frame::Image {
        self.frame.image()
    }
}

/// Shown pane or the explicit empty state for a target outside source
/// coverage. The empty state has no pixels, HU, FrameKey or measurements and
/// is not a build error.
pub(super) enum PairPaneState {
    Ready(PairPane),
    OutOfCoverage {
        projection: MprProjection,
        point_patient: [f64; 3],
    },
}

impl PairPaneState {
    pub(super) fn ready(&self) -> Option<&PairPane> {
        match self {
            Self::Ready(pane) => Some(pane),
            Self::OutOfCoverage { .. } => None,
        }
    }

    pub(super) fn image(&self) -> Option<&frame::Image> {
        self.ready().map(PairPane::image)
    }

    pub(super) fn frame_key(&self) -> Option<FrameKey> {
        self.ready().map(|pane| pane.frame_key)
    }

    pub(super) fn out_of_coverage(&self) -> bool {
        matches!(self, Self::OutOfCoverage { .. })
    }

    pub(super) fn projection(&self) -> MprProjection {
        match self {
            Self::Ready(pane) => pane.projection,
            Self::OutOfCoverage { projection, .. } => *projection,
        }
    }
}

/// Observable fields of one date pane label. `date`, `series`, `projection`,
/// `tilt_deg`, `active` and `approximate_link` stay distinguishable even when
/// both dates use the same projection.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct PairPaneLabel {
    pub(super) place: PlaceId,
    pub(super) date: String,
    pub(super) series: String,
    pub(super) series_number: usize,
    pub(super) projection: MprProjection,
    pub(super) projection_label: String,
    pub(super) tilt_deg: f64,
    pub(super) interpolated: bool,
    pub(super) active: bool,
    pub(super) approximate_link: bool,
    pub(super) out_of_coverage: bool,
}

/// Summary of one successful transactional publication.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct PairUpdate {
    pub(super) changed: [bool; 2],
    pub(super) sampled: [bool; 2],
}

/// Refusal reasons of a pair view update. No error path mutates the published
/// view: the first date, labels, focus, camera owners and measurement keys keep
/// their previous values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PairViewError {
    PlacesMismatch,
    UnknownPlace(PlaceId),
    InvalidBasis(PlaceId),
    Geometry(PlaceId),
    Sample {
        place: PlaceId,
        error: SampleError,
    },
    Budget {
        required_bytes: usize,
        budget_bytes: usize,
    },
    Correction {
        message: String,
        preserved: bool,
    },
    TextureLimit,
    Overflow,
    Model(PairError),
    Sync(SyncError),
}

impl PairViewError {
    pub(super) fn message(&self) -> String {
        match self {
            Self::PlacesMismatch => "Пара MPR: места дат не совпадают с моделью.".to_string(),
            Self::UnknownPlace(place) => {
                format!("Пара MPR: место {} не входит в пару.", place.number())
            }
            Self::InvalidBasis(place) => {
                format!(
                    "Пара MPR, место {}: несовместимый базис плоскостей.",
                    place.number()
                )
            }
            Self::Geometry(place) => {
                format!(
                    "Пара MPR, место {}: геометрия плоскости недоступна.",
                    place.number()
                )
            }
            Self::Sample { place, error } => {
                format!("Пара MPR, место {}: {}", place.number(), error.message())
            }
            Self::Budget {
                required_bytes,
                budget_bytes,
            } => MprLoadError::BudgetExceeded {
                stage: BudgetStage::PlaneUpdate,
                required_bytes: *required_bytes,
                budget_bytes: *budget_bytes,
            }
            .message(),
            Self::Correction { message, .. } => message.clone(),
            Self::TextureLimit => "Размер плоскости MPR превышает лимит GPU".to_string(),
            Self::Overflow => MprLoadError::Overflow.message(),
            Self::Model(error) => error.message().to_string(),
            Self::Sync(error) => error.message().to_string(),
        }
    }
}

struct PairDisplayBackup {
    views: [MprView; 2],
    panes: [Option<Option<PairPaneState>>; 2],
}

/// Coordinated two-date MPR view state, independent of textures and cameras.
pub(super) struct PairMprView {
    sides: [PairViewDate; 2],
    views: [MprView; 2],
    panes: [Option<PairPaneState>; 2],
    active_place: PlaceId,
    approximate_link: bool,
    budget_bytes: usize,
    window_slot: WindowSlot,
    window_values: WindowValues,
    texture_limit: usize,
    display_backup: Option<PairDisplayBackup>,
    #[cfg(test)]
    pub(super) sample_builds: [u64; 2],
    #[cfg(test)]
    pub(super) transition_peak_bytes: usize,
    #[cfg(test)]
    fail_sample_place: Option<PlaceId>,
}

impl PairMprView {
    pub(super) fn new(
        model: &PairMpr,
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
        model: &PairMpr,
        dates: [PairViewDate; 2],
        active_place: PlaceId,
        approximate_link: bool,
        budget_bytes: usize,
        texture_limit: usize,
    ) -> Result<Self, PairViewError> {
        let model_places = model.places();
        let mut ordered: [Option<PairViewDate>; 2] = [None, None];
        for date in dates {
            let index = model_places
                .iter()
                .position(|place| *place == date.place)
                .ok_or(PairViewError::UnknownPlace(date.place))?;
            if ordered[index].replace(date).is_some() {
                return Err(PairViewError::PlacesMismatch);
            }
        }
        let first = ordered[0].take().ok_or(PairViewError::PlacesMismatch)?;
        let second = ordered[1].take().ok_or(PairViewError::PlacesMismatch)?;
        if active_place != model_places[0] && active_place != model_places[1] {
            return Err(PairViewError::UnknownPlace(active_place));
        }
        let sides = [first, second];
        let views = Self::views_for_model(model, &sides)?;
        let defaults = WindowLevels::default();
        let window_slot = WindowSlot::default();
        let window_values = defaults.level(window_slot).values();
        let mut view = Self {
            sides,
            views,
            panes: [None, None],
            active_place,
            approximate_link,
            budget_bytes,
            window_slot,
            window_values,
            texture_limit,
            display_backup: None,
            #[cfg(test)]
            sample_builds: [0; 2],
            #[cfg(test)]
            transition_peak_bytes: 0,
            #[cfg(test)]
            fail_sample_place: None,
        };
        view.apply_model(model)?;
        Ok(view)
    }

    fn views_for_model(
        model: &PairMpr,
        sides: &[PairViewDate; 2],
    ) -> Result<[MprView; 2], PairViewError> {
        let projection = model.projection();
        let mut views = Vec::with_capacity(2);
        for side in sides {
            let place = side.place;
            let point = model
                .point_patient(place)
                .ok_or(PairViewError::UnknownPlace(place))?;
            let frames = model
                .frames(place)
                .ok_or(PairViewError::UnknownPlace(place))?;
            let view = MprView::from_patient_target(
                Arc::clone(&side.volume),
                side.key,
                point,
                projection,
                Some(frames),
            )
            .ok_or(PairViewError::InvalidBasis(place))?;
            views.push(view);
        }
        views.try_into().map_err(|_| PairViewError::PlacesMismatch)
    }

    /// Prepare both date replacements from `model` and publish them together.
    /// On any refusal neither date, its label, focus nor its shown measurement
    /// key changes.
    pub(super) fn apply_model(&mut self, model: &PairMpr) -> Result<PairUpdate, PairViewError> {
        self.apply_model_retaining(model, 0)
    }

    /// Transactional pair update while additional controlled bytes (for
    /// example the open correction triptych) stay alive until publication.
    pub(super) fn apply_model_retaining(
        &mut self,
        model: &PairMpr,
        retained_bytes: usize,
    ) -> Result<PairUpdate, PairViewError> {
        if model.places() != [self.sides[0].place, self.sides[1].place] {
            return Err(PairViewError::PlacesMismatch);
        }
        let draft_views = Self::views_for_model(model, &self.sides)?;
        let projection = model.projection();
        let mut peak = 0usize;
        for side in &self.sides {
            peak = peak
                .checked_add(side.volume.bytes_used())
                .ok_or(PairViewError::Overflow)?;
        }
        peak = peak
            .checked_add(retained_bytes)
            .ok_or(PairViewError::Overflow)?;
        for state in self.panes.iter().flatten() {
            if let PairPaneState::Ready(pane) = state {
                peak = peak
                    .checked_add(pane.image().bytes_used())
                    .ok_or(PairViewError::Overflow)?;
            }
        }
        let mut reuse = [false; 2];
        let mut out_of_coverage = [false; 2];
        let mut changed = [false; 2];
        let mut planned_planes: [Option<(ObliquePlane, PlaneGeometryKey)>; 2] = [None, None];
        for index in 0..2 {
            let place = self.sides[index].place;
            let view = &draft_views[index];
            let covered = view.volume.sample_patient(view.point_patient()).is_some();
            let was_out = self.panes[index]
                .as_ref()
                .is_some_and(PairPaneState::out_of_coverage);
            if !covered {
                out_of_coverage[index] = true;
                changed[index] = !was_out;
                continue;
            }
            let plane = view
                .oblique_plane(projection)
                .map_err(|error| PairViewError::Sample { place, error })?;
            let key = plane.identity();
            let same = matches!(
                self.panes[index].as_ref(),
                Some(PairPaneState::Ready(pane))
                    if pane.projection == projection && pane.geometry_key == key
            );
            if same {
                reuse[index] = true;
                continue;
            }
            let bytes = plane.sample_bytes().ok_or(PairViewError::Overflow)?;
            peak = peak.checked_add(bytes).ok_or(PairViewError::Overflow)?;
            planned_planes[index] = Some((plane, key));
            changed[index] = true;
        }
        if peak > self.budget_bytes {
            return Err(PairViewError::Budget {
                required_bytes: peak,
                budget_bytes: self.budget_bytes,
            });
        }
        let mut prepared: [Option<PairPaneState>; 2] = [None, None];
        for index in 0..2 {
            let place = self.sides[index].place;
            if reuse[index] {
                continue;
            }
            if out_of_coverage[index] {
                prepared[index] = Some(PairPaneState::OutOfCoverage {
                    projection,
                    point_patient: draft_views[index].point_patient(),
                });
                continue;
            }
            let (plane, key) = planned_planes[index]
                .take()
                .ok_or(PairViewError::Geometry(place))?;
            #[cfg(test)]
            if self.fail_sample_place == Some(place) {
                return Err(PairViewError::Sample {
                    place,
                    error: SampleError::Geometry,
                });
            }
            let geometry = draft_views[index]
                .plane_geometry(projection)
                .ok_or(PairViewError::Geometry(place))?;
            let cancel = CancelFlag::new();
            let image = draft_views[index]
                .sample_oblique_plane(&plane, &cancel)
                .map_err(|error| PairViewError::Sample { place, error })?;
            let view = &draft_views[index];
            let frame_key = FrameKey::Mpr {
                generation: view.key.generation,
                series: view.key.series,
                geometry: key,
            };
            let frame =
                FrameState::from_image_with_window(image, self.window_slot, self.window_values);
            prepared[index] = Some(PairPaneState::Ready(PairPane {
                projection,
                geometry,
                plane,
                geometry_key: key,
                frame,
                frame_key,
            }));
            #[cfg(test)]
            {
                self.sample_builds[index] += 1;
            }
        }
        #[cfg(test)]
        {
            self.transition_peak_bytes = peak;
        }
        let mut exceeds_limit = false;
        for index in 0..2 {
            let state = if reuse[index] {
                self.panes[index].as_ref()
            } else {
                prepared[index].as_ref()
            };
            if let Some(PairPaneState::Ready(pane)) = state {
                let image = pane.image();
                if !fits_texture(image.columns(), image.rows(), self.texture_limit) {
                    exceeds_limit = true;
                    break;
                }
            }
        }
        if exceeds_limit {
            return Err(PairViewError::TextureLimit);
        }
        let display_changed = reuse.iter().any(|reused| !*reused)
            || draft_views
                .iter()
                .zip(&self.views)
                .any(|(draft, current)| !draft.same_display_state(current));
        let had_panes = self.panes.iter().any(|state| state.is_some());
        if had_panes {
            if display_changed {
                let mut old_panes: [Option<Option<PairPaneState>>; 2] = [None, None];
                for index in 0..2 {
                    if !reuse[index] {
                        old_panes[index] = Some(self.panes[index].take());
                    }
                }
                self.display_backup = Some(PairDisplayBackup {
                    views: self.views.clone(),
                    panes: old_panes,
                });
            }
        } else {
            self.display_backup = None;
        }
        // Both replacements are ready and fit texture limits: publish together.
        for index in 0..2 {
            if !reuse[index] {
                self.panes[index] = prepared[index].take();
            }
        }
        self.views = draft_views;
        Ok(PairUpdate {
            changed,
            sampled: [
                !reuse[0] && !out_of_coverage[0],
                !reuse[1] && !out_of_coverage[1],
            ],
        })
    }

    pub(super) fn set_texture_limit(&mut self, max_texture_side: usize) {
        self.texture_limit = max_texture_side;
    }

    pub(super) fn commit_display(&mut self) {
        self.display_backup = None;
    }

    pub(super) fn rollback_display(&mut self) -> bool {
        let Some(backup) = self.display_backup.take() else {
            return false;
        };
        for (index, state) in backup.panes.into_iter().enumerate() {
            if let Some(old) = state {
                self.panes[index] = old;
            }
        }
        self.views = backup.views;
        true
    }

    pub(super) fn places(&self) -> [PlaceId; 2] {
        [self.sides[0].place, self.sides[1].place]
    }

    pub(super) fn place_index(&self, place: PlaceId) -> Option<usize> {
        self.sides.iter().position(|side| side.place == place)
    }

    pub(super) fn pane_at(&self, index: usize) -> Option<&PairPaneState> {
        self.panes.get(index)?.as_ref()
    }

    pub(super) fn pane(&self, place: PlaceId) -> Option<&PairPaneState> {
        self.place_index(place)
            .and_then(|index| self.pane_at(index))
    }

    pub(super) fn view_for(&self, place: PlaceId) -> Option<&MprView> {
        self.place_index(place).map(|index| &self.views[index])
    }

    pub(super) fn date(&self, place: PlaceId) -> Option<&PairViewDate> {
        self.place_index(place).map(|index| &self.sides[index])
    }

    pub(super) fn shown_plane_key(&self, place: PlaceId) -> Option<FrameKey> {
        self.pane(place).and_then(PairPaneState::frame_key)
    }

    pub(super) fn shown_plane_keys(&self) -> [Option<FrameKey>; 2] {
        [
            self.panes[0].as_ref().and_then(PairPaneState::frame_key),
            self.panes[1].as_ref().and_then(PairPaneState::frame_key),
        ]
    }

    pub(super) fn active_place(&self) -> PlaceId {
        self.active_place
    }

    pub(super) fn set_active_place(&mut self, place: PlaceId) -> bool {
        if self.place_index(place).is_none() || self.active_place == place {
            return false;
        }
        self.active_place = place;
        true
    }

    pub(super) fn approximate_link(&self) -> bool {
        self.approximate_link
    }

    pub(super) fn set_approximate_link(&mut self, approximate: bool) -> bool {
        if self.approximate_link == approximate {
            return false;
        }
        self.approximate_link = approximate;
        true
    }

    pub(super) fn budget_bytes(&self) -> usize {
        self.budget_bytes
    }

    pub(super) fn window_slot(&self) -> WindowSlot {
        self.window_slot
    }

    pub(super) fn window_values(&self) -> WindowValues {
        self.window_values
    }

    /// Controlled bytes of both volumes plus every currently shown pane.
    pub(super) fn current_peak_bytes(&self) -> Option<usize> {
        let mut total = 0usize;
        for side in &self.sides {
            total = total.checked_add(side.volume.bytes_used())?;
        }
        for state in self.panes.iter().flatten() {
            if let PairPaneState::Ready(pane) = state {
                total = total.checked_add(pane.image().bytes_used())?;
            }
        }
        Some(total)
    }

    fn frame_tilt_deg(&self, index: usize, projection: MprProjection) -> f64 {
        let Some(orientation) = self.views[index].orientation() else {
            return 0.0;
        };
        let current = orientation.frame(projection.kind());
        let base = orientation.base_frame(projection.kind());
        dot3(current.normal, base.normal)
            .clamp(-1.0, 1.0)
            .acos()
            .to_degrees()
    }

    fn label_at(&self, index: usize) -> Option<PairPaneLabel> {
        let side = &self.sides[index];
        let state = self.panes[index].as_ref()?;
        let projection = state.projection();
        let (projection_label, tilt_deg, interpolated, out_of_coverage) = match state {
            PairPaneState::Ready(pane) => (
                self.views[index].projection_label(projection),
                pane.plane.tilt_from_base_deg,
                pane.geometry_key.is_interpolated(),
                false,
            ),
            PairPaneState::OutOfCoverage { .. } => (
                format!("{} · вне покрытия", projection.name()),
                self.frame_tilt_deg(index, projection),
                false,
                true,
            ),
        };
        Some(PairPaneLabel {
            place: side.place,
            date: side.date.clone(),
            series: side.series.clone(),
            series_number: side.key.series + 1,
            projection,
            projection_label,
            tilt_deg,
            interpolated,
            active: side.place == self.active_place,
            approximate_link: self.approximate_link,
            out_of_coverage,
        })
    }

    pub(super) fn label(&self, place: PlaceId) -> Option<PairPaneLabel> {
        self.place_index(place)
            .and_then(|index| self.label_at(index))
    }

    pub(super) fn labels(&self) -> [PairPaneLabel; 2] {
        [
            self.label_at(0).expect("pair view has two labels"),
            self.label_at(1).expect("pair view has two labels"),
        ]
    }

    /// Shared W/C updates all ready panes without touching planes or keys.
    pub(super) fn apply_window(&mut self, slot: WindowSlot, values: WindowValues) -> [bool; 2] {
        if self.window_slot == slot && self.window_values == values {
            return [false; 2];
        }
        self.window_slot = slot;
        self.window_values = values;
        let mut changed = [false; 2];
        for index in 0..2 {
            if let Some(PairPaneState::Ready(pane)) = self.panes[index].as_mut() {
                changed[index] = pane.frame.set_preset(slot, values);
            }
        }
        changed
    }

    #[cfg(test)]
    pub(super) fn set_fail_sample_place(&mut self, place: Option<PlaceId>) {
        self.fail_sample_place = place;
    }
}

pub(super) fn pair_label_text(label: &PairPaneLabel) -> String {
    let mut text = format!(
        "{} · {} · сер. {} · {}",
        label.date, label.series, label.series_number, label.projection_label
    );
    if label.interpolated && !label.projection_label.contains("интерп.") {
        text.push_str(" · интерп.");
    }
    if label.tilt_deg > 1e-6 && !label.projection_label.contains("косая") {
        text.push_str(&format!(" · косая {:.1}°", label.tilt_deg));
    }
    if label.active {
        text.push_str(" · активна");
    }
    if label.approximate_link {
        text.push_str(" · ≈");
    }
    text
}

/// Two equal side-by-side areas in fixed pair place order.
pub(super) fn equal_pair_rects(area: egui::Rect) -> [egui::Rect; 2] {
    let mid = area.min.x + area.width() / 2.0;
    [
        egui::Rect::from_min_max(area.min, egui::pos2(mid, area.max.y)),
        egui::Rect::from_min_max(egui::pos2(mid, area.min.y), area.max),
    ]
}

/// Compact pair MPR mouse controls (including rotation of the active date
/// in the correction triptych). Deterministic geometry so tests and the
/// pointer map use the same rectangles as drawing.
pub(super) fn pair_toolbar_buttons(
    area: egui::Rect,
    correction: bool,
) -> Vec<(PointerAction, &'static str, egui::Rect)> {
    let specs: &[(PointerAction, &'static str, f32)] = if correction {
        &[
            (PointerAction::PairToggleCorrection, "Пара", 42.0),
            (PointerAction::PairCycleProjection, "Проекция", 66.0),
            (PointerAction::PairRotateLeft, "−1°", 34.0),
            (PointerAction::PairRotateRight, "+1°", 34.0),
            (PointerAction::PairResetRotation, "Сброс", 46.0),
            (PointerAction::PairToggleCrosshair, "Скрест.", 56.0),
            (PointerAction::ReturnTo2D, "2D", 32.0),
        ]
    } else {
        &[
            (PointerAction::PairCycleProjection, "Проекция", 66.0),
            (PointerAction::PairToggleCorrection, "Поправка", 68.0),
            (PointerAction::PairToggleCrosshair, "Скрест.", 56.0),
            (PointerAction::ReturnTo2D, "2D", 32.0),
        ]
    };
    let gap = 4.0;
    let total: f32 = specs.iter().map(|(_, _, width)| *width).sum::<f32>()
        + gap * (specs.len().saturating_sub(1) as f32);
    let mut x = (area.max.x - 6.0 - total).max(area.min.x + 4.0);
    let y = area.min.y + 6.0;
    let mut result = Vec::with_capacity(specs.len());
    for (action, label, width) in specs {
        let rect = egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(*width, 22.0));
        result.push((*action, *label, rect));
        x += *width + gap;
    }
    result
}

pub(super) fn draw_pair_toolbar(
    ui: &egui::Ui,
    area: egui::Rect,
    correction: bool,
    pointer_map: &mut PointerMap,
) -> Vec<(PointerAction, egui::Rect)> {
    if !area.width().is_finite()
        || !area.height().is_finite()
        || area.width() < 80.0
        || area.height() < 32.0
    {
        return Vec::new();
    }
    let hover = ui
        .input(|input| input.pointer.hover_pos())
        .is_some_and(|pointer| pointer.y >= area.min.y && pointer.y <= area.max.y);
    let mut result = Vec::new();
    for (action, label, rect) in pair_toolbar_buttons(area, correction) {
        if rect.max.x > area.max.x + 0.5 {
            continue;
        }
        let hovered = hover
            && ui
                .input(|input| input.pointer.hover_pos())
                .is_some_and(|pointer| rect.contains(pointer));
        paint_compact_action(ui, rect, label, hovered);
        pointer_map.push_action(
            kddv_native::view_grid::GridRect::new(
                f64::from(rect.min.x),
                f64::from(rect.min.y),
                f64::from(rect.max.x),
                f64::from(rect.max.y),
            ),
            action,
        );
        result.push((action, rect));
    }
    result
}

/// Egui wrapper owning per-date cameras, textures and equal-area drawing.
pub(super) struct PairMprUi {
    pub(super) view: PairMprView,
    pub(super) cameras: [Camera; 2],
    pub(super) panel_geometries: [Option<ViewGeometry>; 2],
    textures: [Option<egui::TextureHandle>; 2],
    crosshair_visible: bool,
    uploaded_key: [Option<PlaneGeometryKey>; 2],
    texture_projection: [Option<MprProjection>; 2],
    texture_dims: [(usize, usize); 2],
    texture_dirty: [bool; 2],
    #[cfg(test)]
    pub(super) texture_loads: [u64; 2],
    #[cfg(test)]
    pub(super) texture_reuses: [u64; 2],
}

impl PairMprUi {
    pub(super) fn new(
        model: &PairMpr,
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
        model: &PairMpr,
        dates: [PairViewDate; 2],
        active_place: PlaceId,
        approximate_link: bool,
        budget_bytes: usize,
        texture_limit: usize,
    ) -> Result<Self, PairViewError> {
        let view = PairMprView::new_with_limit(
            model,
            dates,
            active_place,
            approximate_link,
            budget_bytes,
            texture_limit,
        )?;
        let mut ui = Self {
            view,
            cameras: [Camera::default(); 2],
            panel_geometries: [None, None],
            textures: [None, None],
            crosshair_visible: false,
            uploaded_key: [None, None],
            texture_projection: [None, None],
            texture_dims: [(0, 0); 2],
            texture_dirty: [false; 2],
            #[cfg(test)]
            texture_loads: [0; 2],
            #[cfg(test)]
            texture_reuses: [0; 2],
        };
        for index in 0..2 {
            if let Some(PairPaneState::Ready(pane)) = ui.view.pane_at(index) {
                let image = pane.image();
                ui.cameras[index] = Camera::fit(image.display_width(), image.display_height());
            }
        }
        Ok(ui)
    }

    /// Transactional update from the physical model. A refusal leaves panes,
    /// labels, focus, cameras and textures exactly as before.
    pub(super) fn apply_model(&mut self, model: &PairMpr) -> Result<PairUpdate, PairViewError> {
        self.apply_model_retaining(model, 0)
    }

    pub(super) fn apply_model_retaining(
        &mut self,
        model: &PairMpr,
        retained_bytes: usize,
    ) -> Result<PairUpdate, PairViewError> {
        let update = self.view.apply_model_retaining(model, retained_bytes)?;
        Ok(update)
    }

    pub(super) fn set_texture_limit(&mut self, max_texture_side: usize) {
        self.view.set_texture_limit(max_texture_side);
    }

    pub(super) fn commit_display(&mut self) {
        self.view.commit_display();
    }

    pub(super) fn rollback_display(&mut self) -> bool {
        self.view.rollback_display()
    }

    fn reconcile_after_update(&mut self) {
        let mut ready: [Option<(PlaneGeometryKey, MprProjection, (usize, usize))>; 2] =
            [None, None];
        for index in 0..2 {
            if let Some(PairPaneState::Ready(pane)) = self.view.pane_at(index) {
                ready[index] = Some((
                    pane.geometry_key,
                    pane.projection,
                    (pane.image().columns(), pane.image().rows()),
                ));
            }
        }
        for index in 0..2 {
            if let Some((key, projection, dims)) = ready[index] {
                let same = self.uploaded_key[index] == Some(key) && self.textures[index].is_some();
                if same {
                    continue;
                }
                let reuse = self.textures[index].is_some()
                    && self.texture_projection[index] == Some(projection)
                    && self.texture_dims[index] == dims;
                if reuse {
                    #[cfg(test)]
                    {
                        self.texture_reuses[index] += 1;
                    }
                } else {
                    self.textures[index] = None;
                }
                self.texture_projection[index] = Some(projection);
                self.texture_dims[index] = dims;
                self.uploaded_key[index] = Some(key);
                self.texture_dirty[index] = true;
            } else {
                self.textures[index] = None;
                self.uploaded_key[index] = None;
                self.texture_projection[index] = None;
                self.texture_dims[index] = (0, 0);
                self.texture_dirty[index] = false;
            }
        }
    }

    pub(super) fn ensure_textures(
        &mut self,
        ctx: &egui::Context,
        max_texture_side: usize,
    ) -> Result<(), &'static str> {
        let mut needs_upload = false;
        let mut exceeds_limit = false;
        for index in 0..2 {
            let Some(PairPaneState::Ready(pane)) = self.view.pane_at(index) else {
                continue;
            };
            let same = self.uploaded_key[index] == Some(pane.geometry_key)
                && self.textures[index].is_some();
            if !same || self.texture_dirty[index] {
                needs_upload = true;
            }
            let image = pane.image();
            if !fits_texture(image.columns(), image.rows(), max_texture_side) {
                exceeds_limit = true;
            }
        }
        if needs_upload && exceeds_limit {
            self.view.rollback_display();
            return Err("Размер плоскости MPR превышает лимит GPU");
        }
        self.reconcile_after_update();
        for index in 0..2 {
            let upload = if self.textures[index].is_none() || self.texture_dirty[index] {
                let Some(PairPaneState::Ready(pane)) = self.view.pane_at(index) else {
                    continue;
                };
                let image = pane.image();
                let (columns, rows) = (image.columns(), image.rows());
                if !fits_texture(columns, rows, max_texture_side) {
                    self.view.rollback_display();
                    return Err("Размер плоскости MPR превышает лимит GPU");
                }
                Some((columns, rows, pane.projection, gray_image(&pane.frame)))
            } else {
                None
            };
            let Some((columns, rows, projection, gray)) = upload else {
                continue;
            };
            if let Some(texture) = &mut self.textures[index] {
                texture.set(gray, egui::TextureOptions::LINEAR);
            } else {
                let name = format!(
                    "pair-mpr-{}-{}-{}x{}",
                    self.view.places()[index].number(),
                    projection.index(),
                    columns,
                    rows
                );
                self.textures[index] =
                    Some(ctx.load_texture(name, gray, egui::TextureOptions::LINEAR));
            }
            self.texture_dirty[index] = false;
            #[cfg(test)]
            {
                self.texture_loads[index] += 1;
            }
        }
        self.view.commit_display();
        Ok(())
    }

    pub(super) fn texture_id(&self, index: usize) -> Option<egui::TextureId> {
        self.textures
            .get(index)?
            .as_ref()
            .map(|texture| texture.id())
    }

    pub(super) fn apply_window(&mut self, slot: WindowSlot, values: WindowValues) -> [bool; 2] {
        let changed = self.view.apply_window(slot, values);
        for index in 0..2 {
            if changed[index] {
                self.texture_dirty[index] = true;
            }
        }
        changed
    }

    pub(super) fn labels(&self) -> [PairPaneLabel; 2] {
        self.view.labels()
    }

    pub(super) fn set_crosshair_visible(&mut self, visible: bool) -> bool {
        if self.crosshair_visible == visible {
            return false;
        }
        self.crosshair_visible = visible;
        true
    }

    pub(super) fn crosshair_visible(&self) -> bool {
        self.crosshair_visible
    }

    /// Crosshair of one date at the exact physical target of its shown plane.
    /// A hidden crosshair never changes the target itself.
    pub(super) fn crosshair_overlay(&self, index: usize) -> Option<CrosshairOverlay> {
        if !self.crosshair_visible {
            return None;
        }
        let place = *self.view.places().get(index)?;
        let PairPaneState::Ready(pane) = self.view.pane_at(index)? else {
            return None;
        };
        let view = self.view.view_for(place)?;
        let center = pane.plane.patient_to_pixel(view.point_patient());
        if !center.iter().all(|value| value.is_finite()) {
            return None;
        }
        let directions = view
            .intersection_pixel_lines(pane.projection)
            .map(|lines| [lines[0].1.direction, lines[1].1.direction])
            .unwrap_or([[1.0, 0.0], [0.0, 1.0]]);
        Some(CrosshairOverlay { center, directions })
    }

    pub(super) fn draw(
        &self,
        ui: &mut egui::Ui,
        overlays: &[ToolOverlay; 2],
        show_zoom_frame: bool,
    ) -> (bool, [Option<ViewGeometry>; 2]) {
        let full = ui.available_rect_before_wrap();
        let _ = ui.allocate_rect(full, egui::Sense::hover());
        let rects = equal_pair_rects(full);
        let labels = self.view.labels();
        let texture_ids = [self.texture_id(0), self.texture_id(1)];
        let mut showed = false;
        let mut geometries = [None; 2];
        for index in 0..2 {
            let rect = rects[index];
            let active = labels[index].active;
            let mut empty = true;
            if let Some(PairPaneState::Ready(pane)) = self.view.pane_at(index) {
                empty = false;
                let crosshair = self.crosshair_overlay(index);
                let drawn = draw_frame_image_in_area(
                    ui,
                    &pane.frame,
                    texture_ids[index],
                    &self.cameras[index],
                    show_zoom_frame,
                    &overlays[index],
                    rect,
                    crosshair,
                );
                geometries[index] = drawn.geometry;
                showed |= drawn.showed;
            }
            draw_pair_chrome(
                ui,
                rect,
                &pair_label_text(&labels[index]),
                active,
                empty,
                labels[index].out_of_coverage,
            );
        }
        (showed, geometries)
    }
}

/// Outcome of drawing the active pair view or its correction triptych.
pub(super) struct PairDrawOutcome {
    pub(super) showed: bool,
    pub(super) active_geometry: Option<ViewGeometry>,
    pub(super) panel_geometries: Option<[Option<ViewGeometry>; 2]>,
    pub(super) correction_geometries: Option<[Option<ViewGeometry>; 3]>,
}

/// Draw the active pair view, toolbar and local notice in one place so
/// `main.rs` only routes the viewer mode.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_pair_mode(
    ui: &mut egui::Ui,
    pair: &PairMprController,
    overlays_pane: Option<&[ToolOverlay; 2]>,
    overlays_correction: Option<&[ToolOverlay; 3]>,
    show_zoom_frame: bool,
    notice: Option<&str>,
    place_pointer_map: &mut PointerMap,
) -> PairDrawOutcome {
    let full = ui.available_rect_before_wrap();
    let mut outcome = PairDrawOutcome {
        showed: false,
        active_geometry: None,
        panel_geometries: None,
        correction_geometries: None,
    };
    if let Some(correction) = &pair.correction {
        let overlay_column = overlays_correction.expect("pair correction overlays");
        let (showed, geometries, active_geometry) =
            draw_mpr_triptych(ui, &correction.ui, overlay_column, show_zoom_frame);
        outcome.correction_geometries = Some(geometries);
        outcome.showed = showed;
        outcome.active_geometry = active_geometry;
    } else {
        let overlays = overlays_pane.expect("pair overlays");
        let (showed, geometries) = pair.ui.draw(ui, overlays, show_zoom_frame);
        outcome.panel_geometries = Some(geometries);
        outcome.showed = showed;
        outcome.active_geometry = pair
            .ui
            .view
            .place_index(pair.active_place())
            .and_then(|index| geometries[index]);
    }
    let _ = draw_pair_toolbar(ui, full, pair.correction.is_some(), place_pointer_map);
    if let (Some(notice), Some(geometry)) = (notice, outcome.active_geometry) {
        let painter = ui
            .painter()
            .with_clip_rect(geometry.area.intersect(ui.clip_rect()));
        painter.text(
            geometry.area.min + egui::vec2(8.0, 30.0),
            egui::Align2::LEFT_TOP,
            notice,
            egui::FontId::proportional(12.0),
            SETTINGS_ERROR_COLOR,
        );
    }
    outcome
}

fn draw_pair_chrome(
    ui: &mut egui::Ui,
    area: egui::Rect,
    label: &str,
    active: bool,
    empty: bool,
    out_of_coverage: bool,
) {
    if area.width() <= 0.0 || area.height() <= 0.0 {
        return;
    }
    let painter = ui.painter().with_clip_rect(area);
    if empty {
        painter.rect_filled(area, 0.0, egui::Color32::from_rgb(18, 20, 24));
        if out_of_coverage {
            painter.text(
                area.center(),
                egui::Align2::CENTER_CENTER,
                "Вне покрытия · нет данных",
                egui::FontId::proportional(13.0),
                egui::Color32::from_rgb(190, 196, 200),
            );
        }
    }
    let border = if active {
        egui::Stroke::new(2.0, LOADER_PRIMARY)
    } else {
        egui::Stroke::new(1.0, egui::Color32::from_white_alpha(28))
    };
    painter.rect_stroke(area, 0.0, border, egui::StrokeKind::Inside);
    let font = egui::FontId::proportional(11.0);
    let galley = painter.layout_no_wrap(
        label.to_owned(),
        font,
        egui::Color32::from_rgb(232, 240, 236),
    );
    let pad = egui::vec2(4.0, 2.0);
    let label_rect =
        egui::Rect::from_min_size(area.min + egui::vec2(6.0, 6.0), galley.size() + pad * 2.0);
    if label_rect.intersects(area) {
        painter.rect_filled(
            label_rect,
            2.0,
            egui::Color32::from_rgba_premultiplied(8, 8, 10, 190),
        );
        painter.galley(
            label_rect.min + pad,
            galley,
            egui::Color32::from_rgb(232, 240, 236),
        );
    }
}
