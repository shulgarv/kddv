//! Temporary draft for placing common anchors on 2–4 filled places of the 2D
//! grid. The model has no egui, images or threads: it keeps only metadata,
//! validates the currently shown source frame and collects frame/pixel points.
//! The workspace synchronization group stays untouched until the last point is
//! confirmed; cancelling restores the saved positions, cameras, focus and link
//! without keeping pixel copies.

use crate::camera::{Camera, CameraKey};
use crate::session::Position;
use crate::slice_geometry::SliceStack;
use crate::sync::{SyncAnchor, SyncController, SyncError, SyncMember, MAX_MEMBERS, MIN_MEMBERS};
use crate::workspace::{Layout, PlaceId, Workspace};

/// Why anchor placement cannot start or accept the current point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupError {
    Unavailable,
    ConfirmTilt,
    GridRequired,
    ActiveEmpty,
    GroupSize,
    Unassigned,
    Sync(SyncError),
    Incomplete,
    FrameNotShown,
    FrameNotCurrent,
    NoGeometry,
    OutsideImage,
    NonFinite,
    AssignmentChanged,
    GenerationChanged,
}

impl SetupError {
    pub fn message(self) -> &'static str {
        match self {
            Self::ConfirmTilt => "Наклон до 5°. Вдали от ориентира уровни могут расходиться.",
            Self::Unavailable => "Настройка ориентиров сейчас недоступна.",
            Self::GridRequired => {
                "Настройка ориентиров доступна только в сетке из двух или четырёх окон."
            }
            Self::ActiveEmpty => "Активное окно не заполнено серией.",
            Self::GroupSize => "Для связи нужно от двух до четырёх заполненных мест текущей сетки.",
            Self::Unassigned => "Не все места сетки назначены сериями.",
            Self::Sync(error) => error.message(),
            Self::Incomplete => "Не все ориентиры установлены.",
            Self::FrameNotShown => "Кадр ещё не показан: дождитесь загрузки.",
            Self::FrameNotCurrent => "Показан не актуальный кадр: дождитесь загрузки.",
            Self::NoGeometry => "Область снимка ещё не готова.",
            Self::OutsideImage => "Прицел вне изображения: сдвиньте снимок под прицел.",
            Self::NonFinite => "Нечисловая точка или геометрия ориентира.",
            Self::AssignmentChanged => "Назначение серии изменилось: настройка недоступна.",
            Self::GenerationChanged => "Поколение сменилось: черновик ориентиров уничтожен.",
        }
    }
}

/// One accepted anchor: the shown source frame and fractional pixel coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SetupAnchor {
    pub frame_index: usize,
    pub pixel: [f64; 2],
}

/// What accepting the current point did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnchorAccept {
    /// The next filled place became current and focus moved to it.
    Next,
    /// The last point was stored; the caller may build and install the group.
    Complete,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct PlaceSnapshot {
    camera: Camera,
    camera_key: Option<CameraKey>,
    requested: Option<Position>,
    out_of_coverage: bool,
    assignment_revision: u64,
    series: Option<usize>,
}

impl PlaceSnapshot {
    fn from_workspace(workspace: &Workspace, place: PlaceId) -> Self {
        let target = workspace.place(place);
        let session = target.session();
        Self {
            camera: target.camera(),
            camera_key: target.camera_key(),
            requested: session.requested(),
            out_of_coverage: session.is_out_of_coverage(),
            assignment_revision: session.assignment_revision(),
            series: session.assigned_series(),
        }
    }

    fn matches_binding(self, workspace: &Workspace, place: PlaceId) -> bool {
        let session = workspace.place(place).session();
        session.assignment_revision() == self.assignment_revision
            && session.assigned_series() == self.series
    }
}

#[derive(Clone, Copy, Debug)]
struct FrameMeta {
    pixel_spacing: [f64; 2],
    columns: usize,
    rows: usize,
}

/// One temporary anchor placement session over the current grid.
#[derive(Debug, PartialEq)]
pub struct SyncSetupDraft {
    approximate: bool,
    generation: u64,
    leader: PlaceId,
    places: Vec<PlaceId>,
    current: usize,
    anchors: [Option<SetupAnchor>; 4],
    snapshots: [PlaceSnapshot; 4],
    error: Option<SetupError>,
}

impl SyncSetupDraft {
    /// Validate the current grid, assignments and all member geometries before
    /// starting. The filled visible places are visited cyclically from the
    /// active filled place, skipping empty places.
    pub fn begin(workspace: &mut Workspace) -> Result<Self, SetupError> {
        Self::begin_with_confirmation(workspace, false)
    }

    /// Read-only preflight for the menu. Revalidate on confirmation.
    pub fn preview_tilt(workspace: &Workspace) -> Result<Option<f64>, SetupError> {
        Self::inspect_grid(workspace).map(|(_, tilt)| tilt)
    }

    fn inspect_grid(workspace: &Workspace) -> Result<(Vec<PlaceId>, Option<f64>), SetupError> {
        if workspace.layout() == Layout::Single || workspace.expanded() {
            return Err(SetupError::GridRequired);
        }
        let active = workspace.active();
        if !workspace.place(active).is_filled() {
            return Err(SetupError::ActiveEmpty);
        }
        let visible = workspace.visible();
        let filled = visible
            .iter()
            .filter(|&&place| workspace.place(place).is_filled())
            .count();
        if !(MIN_MEMBERS..=MAX_MEMBERS).contains(&filled) {
            return Err(SetupError::GroupSize);
        }
        let Some(start) = visible.iter().position(|&place| place == active) else {
            return Err(SetupError::GridRequired);
        };
        let mut places = Vec::with_capacity(filled);
        for offset in 0..visible.len() {
            let place = visible[(start + offset) % visible.len()];
            if workspace.place(place).is_filled() {
                places.push(place);
            }
        }
        if places.len() != filled {
            return Err(SetupError::GroupSize);
        }
        let mut members = Vec::with_capacity(filled);
        for &place in &places {
            let session = workspace.place(place).session();
            let series_index = session.assigned_series().ok_or(SetupError::Unassigned)?;
            let series = workspace
                .catalog()
                .series
                .get(series_index)
                .ok_or(SetupError::Unassigned)?;
            let member =
                SyncMember::from_series(place, series, 0, [0.0, 0.0]).map_err(SetupError::Sync)?;
            members.push(member);
        }
        let controller =
            SyncController::with_axis_policy(active, members, true).map_err(SetupError::Sync)?;
        Ok((places, controller.tilt_degrees()))
    }

    pub fn begin_with_confirmation(
        workspace: &mut Workspace,
        confirmed: bool,
    ) -> Result<Self, SetupError> {
        let active = workspace.active();
        let (places, tilt) = Self::inspect_grid(workspace)?;
        let approximate = tilt.is_some();
        if approximate && !confirmed {
            return Err(SetupError::ConfirmTilt);
        }
        let snapshots = PlaceId::ALL.map(|place| PlaceSnapshot::from_workspace(workspace, place));
        let draft = Self {
            approximate,
            generation: workspace.generation(),
            leader: active,
            places,
            current: 0,
            anchors: [None; 4],
            snapshots,
            error: None,
        };
        let first = draft.current_place();
        workspace.activate_for_sync_setup(first);
        let _ = workspace
            .place_mut(first)
            .session_mut()
            .ensure_source_position();
        Ok(draft)
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn leader(&self) -> PlaceId {
        self.leader
    }

    pub fn places(&self) -> &[PlaceId] {
        &self.places
    }

    pub fn current_index(&self) -> usize {
        self.current
    }

    pub fn current_place(&self) -> PlaceId {
        self.places[self.current]
    }

    pub fn error(&self) -> Option<SetupError> {
        self.error
    }

    pub fn set_error(&mut self, error: Option<SetupError>) {
        self.error = error;
    }

    fn generation_matches(&self, workspace: &Workspace) -> bool {
        self.generation == workspace.generation()
    }

    fn bindings_match(&self, workspace: &Workspace) -> bool {
        self.places
            .iter()
            .all(|&place| self.snapshots[place.index()].matches_binding(workspace, place))
    }

    fn fail<T>(&mut self, error: SetupError) -> Result<T, SetupError> {
        self.error = Some(error);
        Err(error)
    }

    /// Accept the crosshair point only when the current place shows the exact
    /// requested source frame and the point lies on real pixel centres. Never
    /// clamps the point or reuses a field/old frame coordinate.
    pub fn accept_current(
        &mut self,
        workspace: &mut Workspace,
        pixel: [f64; 2],
    ) -> Result<AnchorAccept, SetupError> {
        if !self.generation_matches(workspace) {
            return self.fail(SetupError::GenerationChanged);
        }
        if !self.bindings_match(workspace) {
            return self.fail(SetupError::AssignmentChanged);
        }
        let place = self.current_place();
        let (series_index, position, frame) = {
            let session = workspace.place(place).session();
            let Some(series_index) = session.assigned_series() else {
                return self.fail(SetupError::Unassigned);
            };
            let Some(position) = session.requested() else {
                return self.fail(SetupError::FrameNotShown);
            };
            let Some(shown) = session.shown() else {
                return self.fail(SetupError::FrameNotShown);
            };
            if shown.position != position || position.series != series_index {
                return self.fail(SetupError::FrameNotCurrent);
            }
            let Some(series) = workspace.catalog().series.get(series_index) else {
                return self.fail(SetupError::Unassigned);
            };
            let Some(frame) = series.frames.get(position.slice) else {
                return self.fail(SetupError::FrameNotCurrent);
            };
            if shown.sop_instance_uid != frame.sop_instance_uid {
                return self.fail(SetupError::FrameNotCurrent);
            }
            (
                series_index,
                position,
                FrameMeta {
                    pixel_spacing: frame.pixel_spacing,
                    columns: frame.columns,
                    rows: frame.rows,
                },
            )
        };
        if !pixel.iter().all(|value| value.is_finite())
            || !frame
                .pixel_spacing
                .iter()
                .all(|value| value.is_finite() && *value > 0.0)
        {
            return self.fail(SetupError::NonFinite);
        }
        if frame.columns == 0 || frame.rows == 0 {
            return self.fail(SetupError::NoGeometry);
        }
        let max_column = frame.columns.saturating_sub(1) as f64;
        let max_row = frame.rows.saturating_sub(1) as f64;
        if pixel[0] < 0.0 || pixel[0] > max_column || pixel[1] < 0.0 || pixel[1] > max_row {
            return self.fail(SetupError::OutsideImage);
        }
        let Some(series) = workspace.catalog().series.get(series_index) else {
            return self.fail(SetupError::Unassigned);
        };
        let stack = match SliceStack::from_series(series) {
            Ok(stack) => stack,
            Err(error) => return self.fail(SetupError::Sync(SyncError::Geometry(error))),
        };
        if let Err(error) = SyncAnchor::from_frame(&stack, position.slice, pixel) {
            return self.fail(SetupError::Sync(error));
        }
        self.anchors[place.index()] = Some(SetupAnchor {
            frame_index: position.slice,
            pixel,
        });
        self.error = None;
        if self.current + 1 >= self.places.len() {
            return Ok(AnchorAccept::Complete);
        }
        self.current += 1;
        let next = self.places[self.current];
        workspace.activate_for_sync_setup(next);
        let _ = workspace
            .place_mut(next)
            .session_mut()
            .ensure_source_position();
        Ok(AnchorAccept::Next)
    }

    /// Build the explicit group from all stored anchors in fixed place order.
    /// The original active place stays the leader.
    pub fn build_controller(&self, workspace: &Workspace) -> Result<SyncController, SetupError> {
        if !self.generation_matches(workspace) {
            return Err(SetupError::GenerationChanged);
        }
        if !self.bindings_match(workspace) {
            return Err(SetupError::AssignmentChanged);
        }
        let mut members = Vec::with_capacity(self.places.len());
        for &place in &self.places {
            let snapshot = self.snapshots[place.index()];
            let anchor = self.anchors[place.index()].ok_or(SetupError::Incomplete)?;
            let session = workspace.place(place).session();
            let series_index = session
                .assigned_series()
                .filter(|&series| Some(series) == snapshot.series)
                .ok_or(SetupError::AssignmentChanged)?;
            let series = workspace
                .catalog()
                .series
                .get(series_index)
                .ok_or(SetupError::Unassigned)?;
            let member = SyncMember::from_series(place, series, anchor.frame_index, anchor.pixel)
                .map_err(SetupError::Sync)?;
            members.push(member);
        }
        SyncController::with_axis_policy(self.leader, members, self.approximate)
            .map_err(SetupError::Sync)
    }

    /// Restore saved positions, cameras and focus. An installed link was never
    /// changed during the draft, so it stays as it was. A changed generation
    /// returns false without touching the new session.
    pub fn cancel(self, workspace: &mut Workspace) -> bool {
        if !self.generation_matches(workspace) {
            return false;
        }
        for place in PlaceId::ALL {
            let snapshot = self.snapshots[place.index()];
            let restore_navigation = snapshot.matches_binding(workspace, place);
            let target = workspace.place_mut(place);
            *target.camera_mut() = snapshot.camera;
            target.set_camera_key(snapshot.camera_key);
            if restore_navigation {
                let session = target.session_mut();
                session.restore_navigation_state(snapshot.requested, snapshot.out_of_coverage);
            }
        }
        workspace.activate_for_sync_setup(self.leader);
        true
    }
}
