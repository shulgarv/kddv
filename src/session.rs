//! Directory navigation state and decode request tracking, independent of egui.

use std::sync::Arc;

use crate::decode::RequestAddress;
use crate::dicom::LoadError;
use crate::frame::Image;
use crate::series::Catalog;
use crate::source::FrameSource;
use crate::workspace::PlaceId;

/// Position in the catalog: series index and slice index.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Position {
    pub series: usize,
    pub slice: usize,
}

/// One decode request handed to the single worker thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodeRequest {
    pub generation: u64,
    pub assignment_revision: u64,
    pub id: u64,
    pub position: Position,
    pub source: FrameSource,
    pub sop_instance_uid: String,
    /// Declared frame dimensions from the catalog header; zero when unknown
    /// (synthetic test catalogs). Used to validate/reserve before decoding.
    pub columns: usize,
    pub rows: usize,
}

/// One decode response produced by the worker thread.
#[derive(Debug)]
pub struct DecodeResponse {
    pub generation: u64,
    pub id: u64,
    pub result: Result<Image, LoadError>,
}

/// Identity of the frame whose pixels are currently shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShownFrame {
    pub position: Position,
    pub sop_instance_uid: String,
}

/// What the UI should do after a worker response.
#[derive(Debug)]
pub enum ResponseOutcome {
    Stale,
    Shown {
        image: Image,
        position: Position,
        sop_instance_uid: String,
    },
    Failed {
        position: Position,
        message: &'static str,
    },
}

/// One place of a linked pair MPR load: its stable place id plus the study
/// generation and series index requested for that place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PairMprPlace {
    pub place: PlaceId,
    pub generation: u64,
    pub series: usize,
}

/// Address of one paired MPR request: both places, their generations/series
/// and the loader request id. Results are published only for the exact same
/// address and still-live places.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PairMprAddress {
    pub request_id: u64,
    pub places: [PairMprPlace; 2],
}

impl PairMprAddress {
    /// Canonical address for two distinct places (ordered by `PlaceId`) and
    /// two distinct generation/series pairs. Returns `None` otherwise.
    pub fn new(request_id: u64, mut places: [PairMprPlace; 2]) -> Option<Self> {
        if places[0].place == places[1].place {
            return None;
        }
        if places[0].place > places[1].place {
            places.swap(0, 1);
        }
        if places[0].generation == places[1].generation && places[0].series == places[1].series {
            return None;
        }
        Some(Self { request_id, places })
    }

    pub fn place(&self, place: PlaceId) -> Option<PairMprPlace> {
        self.places
            .iter()
            .copied()
            .find(|entry| entry.place == place)
    }

    /// True when `live` names the same two places with the exact generation
    /// and series; input order is normalized.
    pub fn matches_live(&self, mut live: [PairMprPlace; 2]) -> bool {
        if live[0].place == live[1].place {
            return false;
        }
        if live[0].place > live[1].place {
            live.swap(0, 1);
        }
        live == self.places
    }
}

/// Phase of one linked pair MPR load tracked by `PairMprSession`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PairMprPhase {
    #[default]
    Idle,
    Loading,
    Ready,
    Failed,
}

/// Outcome classification when applying a pair MPR result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairMprAcceptance {
    Applied,
    StaleRequest,
    ContextChanged,
}

/// Session state machine for one paired MPR load request. It validates both
/// places, generations, series and the request id before a result can replace
/// the coordinated view; stale or half-pair state is never published.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PairMprSession {
    address: Option<PairMprAddress>,
    phase: PairMprPhase,
    failed_place: Option<PlaceId>,
    error_message: Option<String>,
}

impl PairMprSession {
    pub fn new() -> Self {
        Self::default()
    }

    /// Start a new request, replacing and invalidating any previous address.
    pub fn begin(&mut self, address: PairMprAddress) {
        self.address = Some(address);
        self.phase = PairMprPhase::Loading;
        self.failed_place = None;
        self.error_message = None;
    }

    /// Cancel the active request (Esc, leaving the pair, or F5).
    pub fn cancel(&mut self) {
        *self = Self::default();
    }

    pub fn address(&self) -> Option<PairMprAddress> {
        self.address
    }

    pub fn phase(&self) -> PairMprPhase {
        self.phase
    }

    pub fn failed_place(&self) -> Option<PlaceId> {
        self.failed_place
    }

    pub fn error_message(&self) -> Option<&str> {
        self.error_message.as_deref()
    }

    /// True when the address is the active loading request and both places
    /// still match their generation and series in the live snapshot.
    pub fn is_live(&self, address: &PairMprAddress, live: [PairMprPlace; 2]) -> bool {
        self.address == Some(*address)
            && self.phase == PairMprPhase::Loading
            && address.matches_live(live)
    }

    /// Apply one finished result. A late/replaced request id or mismatching
    /// place, generation or series is rejected without changing state.
    pub fn accept(
        &mut self,
        address: &PairMprAddress,
        live: [PairMprPlace; 2],
        result: Result<(), (PlaceId, String)>,
    ) -> PairMprAcceptance {
        if self.address != Some(*address) || self.phase != PairMprPhase::Loading {
            return PairMprAcceptance::StaleRequest;
        }
        if !address.matches_live(live) {
            return PairMprAcceptance::ContextChanged;
        }
        match result {
            Ok(()) => {
                self.phase = PairMprPhase::Ready;
                self.failed_place = None;
                self.error_message = None;
            }
            Err((place, message)) => {
                if address.place(place).is_none() {
                    return PairMprAcceptance::StaleRequest;
                }
                self.phase = PairMprPhase::Failed;
                self.failed_place = Some(place);
                self.error_message = Some(message);
            }
        }
        PairMprAcceptance::Applied
    }
}

/// The decoder pixel budget does not bound either GPU texture dimension.
pub fn fits_texture(columns: usize, rows: usize, max_side: usize) -> bool {
    columns <= max_side && rows <= max_side
}

#[derive(Clone, Copy, Debug)]
struct Outstanding {
    id: u64,
    position: Position,
    assignment_revision: u64,
}

/// State of the committed assignment/navigation while a grid place waits for
/// a newly selected series to decode.
#[derive(Clone, Debug)]
struct AssignmentRollback {
    requested: Option<Position>,
    assigned_series: Option<usize>,
    out_of_coverage: bool,
    shown: Option<ShownFrame>,
    error: Option<(&'static str, Position)>,
}

/// Navigation and in-flight request state for one active place/single view.
///
/// `requested` is the target the user navigated to; `shown` is the frame whose
/// pixels are actually displayed. Fast navigation accumulates in `requested`,
/// and stale responses are recognized by request id. The catalog is shared
/// through an `Arc` so several places never copy it. An unassigned session has
/// no requested position at all: an empty place is not series 0.
pub struct Session {
    catalog: Arc<Catalog>,
    generation: u64,
    assigned_series: Option<usize>,
    out_of_coverage: bool,
    requested: Option<Position>,
    shown: Option<ShownFrame>,
    outstanding: Option<Outstanding>,
    error: Option<(&'static str, Position)>,
    next_request_id: u64,
    assignment_revision: u64,
    assignment_rollback: Option<AssignmentRollback>,
    assignment_error: Option<&'static str>,
}

impl Session {
    pub fn new(catalog: Catalog) -> Self {
        Self::with_generation(catalog, 0)
    }

    /// New study generation: local request ids start over, and responses from
    /// another generation are always stale even when their local id matches.
    pub fn with_generation(catalog: Catalog, generation: u64) -> Self {
        Self::with_shared_catalog(Arc::new(catalog), generation)
    }

    /// Assigned single-place session sharing an immutable catalog.
    pub fn with_shared_catalog(catalog: Arc<Catalog>, generation: u64) -> Self {
        Self {
            catalog,
            generation,
            assigned_series: Some(0),
            out_of_coverage: false,
            requested: Some(Position::default()),
            shown: None,
            outstanding: None,
            error: None,
            next_request_id: 1,
            assignment_revision: 1,
            assignment_rollback: None,
            assignment_error: None,
        }
    }

    /// Empty place/session with a shared catalog and no assigned series.
    pub fn unassigned(catalog: Arc<Catalog>, generation: u64) -> Self {
        Self {
            catalog,
            generation,
            assigned_series: None,
            out_of_coverage: false,
            requested: None,
            shown: None,
            outstanding: None,
            error: None,
            next_request_id: 1,
            assignment_revision: 0,
            assignment_rollback: None,
            assignment_error: None,
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn shared_catalog(&self) -> Arc<Catalog> {
        Arc::clone(&self.catalog)
    }

    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    /// Requested target, or `None` for an empty place.
    pub fn requested(&self) -> Option<Position> {
        self.requested
    }

    /// Compatibility view of the requested target. Empty places should be
    /// checked through `requested()`/`assigned_series()` instead of treating
    /// this default as series 0.
    pub fn requested_position(&self) -> Position {
        self.requested.unwrap_or_default()
    }

    pub fn assigned_series(&self) -> Option<usize> {
        self.assigned_series
    }

    /// Identity of this place for a linked pair MPR request: its generation
    /// and assigned series, or `None` for an empty place.
    pub fn pair_mpr_place(&self, place: PlaceId) -> Option<PairMprPlace> {
        Some(PairMprPlace {
            place,
            generation: self.generation,
            series: self.assigned_series?,
        })
    }

    /// True when the place keeps its assigned date/series but the common
    /// linked target is outside this series' depth coverage. It is neither
    /// empty nor an error and has no requested slice index or shown pixels.
    pub fn is_out_of_coverage(&self) -> bool {
        self.out_of_coverage
    }

    /// Increments whenever the assigned/requested series changes or is
    /// cleared, so late work for an earlier assignment can be rejected.
    pub fn assignment_revision(&self) -> u64 {
        self.assignment_revision
    }

    /// True while a transactional grid series replacement waits for its
    /// first decode result and can still roll back to the shown series.
    pub fn has_pending_assignment(&self) -> bool {
        self.assignment_rollback.is_some()
    }

    /// Assign a catalog series to this session/place. Repeating the currently
    /// assigned series is a no-op that keeps the requested slice.
    pub fn assign_series_index(&mut self, series: usize) -> bool {
        if self.catalog.series.get(series).is_none() {
            return false;
        }
        if self.assigned_series() == Some(series) {
            return false;
        }
        self.set_requested(Position { series, slice: 0 });
        true
    }

    /// Remove the assignment and any shown/requested identity of this place.
    pub(crate) fn clear_assignment(&mut self) -> bool {
        if self.assigned_series.is_none() {
            return false;
        }
        self.assigned_series = None;
        self.out_of_coverage = false;
        self.requested = None;
        self.shown = None;
        self.outstanding = None;
        self.error = None;
        self.assignment_rollback = None;
        self.assignment_error = None;
        self.assignment_revision += 1;
        true
    }

    pub fn shown(&self) -> Option<&ShownFrame> {
        self.shown.as_ref()
    }

    pub fn is_loading(&self) -> bool {
        self.outstanding.is_some()
    }

    /// Request id currently awaited by the session, if any.
    pub fn outstanding_id(&self) -> Option<u64> {
        self.outstanding.as_ref().map(|outstanding| outstanding.id)
    }

    /// Position submitted to the decoder, which may lag behind requested().
    pub fn outstanding_position(&self) -> Option<Position> {
        self.outstanding.map(|request| request.position)
    }

    pub fn error_message(&self) -> Option<&'static str> {
        self.error
            .map(|(message, _)| message)
            .or(self.assignment_error)
    }

    /// True when the last failure rolled a grid series assignment back to
    /// the previous assignment/navigation instead of dropping the frame.
    pub fn assignment_error_message(&self) -> Option<&'static str> {
        self.assignment_error
    }

    pub fn series_count(&self) -> usize {
        self.catalog.series.len()
    }

    pub fn series_frame_count(&self, series: usize) -> usize {
        self.catalog
            .series
            .get(series)
            .map_or(0, |series| series.frames.len())
    }

    fn set_requested(&mut self, position: Position) {
        let series_changed = self.assigned_series != Some(position.series);
        if self.requested != Some(position) || self.out_of_coverage || series_changed {
            self.assignment_error = None;
            if series_changed {
                self.assignment_revision += 1;
                // A → B → A may happen before sync. Never reuse the first
                // request across assignments, even at the same position.
                self.outstanding = None;
            }
            self.assigned_series = Some(position.series);
            self.out_of_coverage = false;
            self.requested = Some(position);
            self.error = None;
        }
    }

    /// Jump to an exact series/slice (saved measurement navigation). A
    /// pending grid replacement is cancelled so the target is not rolled back.
    pub fn navigate_to_position(&mut self, series: usize, slice: usize) -> bool {
        let Some(entry) = self.catalog.series.get(series) else {
            return false;
        };
        if entry.frames.is_empty() {
            return false;
        }
        let position = Position {
            series,
            slice: slice.min(entry.frames.len() - 1),
        };
        if self.requested == Some(position) && !self.out_of_coverage && self.error.is_none() {
            return false;
        }
        self.assignment_rollback = None;
        self.assignment_error = None;
        self.error = None;
        self.set_requested(position);
        true
    }

    /// Move the requested slice within the requested series. Returns true
    /// only when the target actually changed.
    pub fn navigate_slice(&mut self, delta: i32) -> bool {
        if delta == 0 || self.catalog.series.is_empty() {
            return false;
        }
        let Some(current) = self.requested else {
            return false;
        };
        let Some(series) = self.catalog.series.get(current.series) else {
            return false;
        };
        let len = series.frames.len();
        if len == 0 {
            return false;
        }
        let next = (current.slice as i64 + i64::from(delta)).clamp(0, (len - 1) as i64) as usize;
        if next == current.slice {
            return false;
        }
        self.set_requested(Position {
            series: current.series,
            slice: next,
        });
        true
    }

    /// Jump to the first or last slice of the requested series in one
    /// position change, without walking the intermediate slices. Returns true
    /// only when the target actually changed, so a jump on the boundary does
    /// not create another request.
    pub fn navigate_slice_boundary(&mut self, last: bool) -> bool {
        if self.catalog.series.is_empty() {
            return false;
        }
        let Some(current) = self.requested else {
            return false;
        };
        let Some(series) = self.catalog.series.get(current.series) else {
            return false;
        };
        let len = series.frames.len();
        if len == 0 {
            return false;
        }
        let slice = if last { len - 1 } else { 0 };
        if slice == current.slice {
            return false;
        }
        self.set_requested(Position {
            series: current.series,
            slice,
        });
        true
    }

    /// Align the requested and logically shown source slice with the MPR
    /// common point without decoding. Any outstanding decode becomes stale so
    /// a late 2D response cannot move the shown position backwards.
    pub fn align_shown_source_slice(&mut self, slice: usize) -> bool {
        let Some(current) = self.requested else {
            return false;
        };
        let Some(series) = self.catalog.series.get(current.series) else {
            return false;
        };
        let Some(frame) = series.frames.get(slice) else {
            return false;
        };
        let changed = current.slice != slice
            || self.shown.as_ref().is_some_and(|shown| {
                shown.position.slice != slice || shown.sop_instance_uid != frame.sop_instance_uid
            });
        self.outstanding = None;
        self.error = None;
        self.requested = Some(Position {
            series: current.series,
            slice,
        });
        if let Some(shown) = &mut self.shown {
            if shown.position.series == current.series {
                shown.position.slice = slice;
                shown.sop_instance_uid = frame.sop_instance_uid.clone();
            }
        }
        changed
    }

    /// Forget the logical shown frame without moving the requested target.
    /// Used when a cached 2D frame cannot be replaced from an MPR volume:
    /// stale pixels are dropped and the next `sync` decodes the same target.
    pub fn invalidate_shown_frame(&mut self) {
        self.shown = None;
        self.outstanding = None;
        self.error = None;
    }

    /// Give an assigned place that has no requested slice (out of coverage)
    /// an actual source slice for temporary anchor navigation without changing
    /// its assignment identity. A place with a requested slice is untouched.
    pub fn ensure_source_position(&mut self) -> bool {
        let Some(series) = self.assigned_series else {
            return false;
        };
        if self.requested.is_some() && !self.out_of_coverage {
            return false;
        }
        if self.series_frame_count(series) == 0 {
            return false;
        }
        self.assignment_error = None;
        self.out_of_coverage = false;
        self.requested = Some(Position { series, slice: 0 });
        self.error = None;
        self.shown = None;
        self.outstanding = None;
        true
    }

    /// Restore a saved navigation position without copying pixels. A changed
    /// target drops the mismatching shown frame so the next sync decodes the
    /// restored slice instead of presenting an old frame as current.
    pub fn restore_navigation_state(
        &mut self,
        requested: Option<Position>,
        out_of_coverage: bool,
    ) -> bool {
        if self.requested == requested && self.out_of_coverage == out_of_coverage {
            return false;
        }
        if out_of_coverage {
            if self.assigned_series.is_none() {
                return false;
            }
            return self.set_sync_out_of_coverage();
        }
        let Some(position) = requested else {
            if self.assigned_series.is_none() {
                return false;
            }
            self.requested = None;
            self.out_of_coverage = false;
            self.error = None;
            self.outstanding = None;
            self.shown = None;
            return true;
        };
        if self.assigned_series != Some(position.series)
            || position.slice >= self.series_frame_count(position.series)
        {
            return false;
        }
        self.requested = Some(position);
        self.out_of_coverage = false;
        self.error = None;
        self.assignment_rollback = None;
        self.assignment_error = None;
        self.outstanding = None;
        if self
            .shown
            .as_ref()
            .is_some_and(|shown| shown.position != position)
        {
            self.shown = None;
        }
        true
    }

    /// Update the required real slice of the current assigned series from a
    /// linked plan without changing the assignment revision. A rejected slice
    /// index leaves the session untouched.
    pub fn set_sync_slice(&mut self, slice: usize) -> bool {
        let Some(series) = self.assigned_series else {
            return false;
        };
        if slice >= self.series_frame_count(series) {
            return false;
        }
        let next = Position { series, slice };
        let changed = self.out_of_coverage || self.requested != Some(next);
        if changed {
            self.assignment_error = None;
            self.out_of_coverage = false;
            self.requested = Some(next);
            self.error = None;
        }
        changed
    }

    /// Keep the date/series assignment but drop pixels, tools, pending work
    /// and errors because the linked common target left depth coverage.
    pub fn set_sync_out_of_coverage(&mut self) -> bool {
        if self.assigned_series.is_none() {
            return false;
        }
        let changed = !self.out_of_coverage
            || self.requested.is_some()
            || self.shown.is_some()
            || self.outstanding.is_some()
            || self.error.is_some()
            || self.assignment_rollback.is_some()
            || self.assignment_error.is_some();
        self.out_of_coverage = true;
        self.requested = None;
        self.shown = None;
        self.outstanding = None;
        self.error = None;
        self.assignment_rollback = None;
        self.assignment_error = None;
        changed
    }

    fn select_series_index(&mut self, next: usize) -> bool {
        if self.catalog.series.is_empty() || next >= self.catalog.series.len() {
            return false;
        }
        if self.assigned_series() == Some(next) {
            return false;
        }
        // Direct series stepping always replaces the previous assignment;
        // only list assignment in a grid keeps a rollback transaction.
        self.assignment_rollback = None;
        self.assignment_error = None;
        self.set_requested(Position {
            series: next,
            slice: 0,
        });
        true
    }

    /// Switch to the next/previous series starting at its first slice.
    pub fn navigate_series(&mut self, delta: i32) -> bool {
        if delta == 0 || self.catalog.series.is_empty() {
            return false;
        }
        let Some(current) = self.assigned_series else {
            return false;
        };
        let count = self.catalog.series.len();
        let next = (current as i64 + i64::from(delta)).clamp(0, (count - 1) as i64) as usize;
        self.select_series_index(next)
    }

    /// Switch to a series identified by stable study/series UIDs, as used by
    /// the temporary series list. Unknown keys do not move the session.
    pub fn select_series_key(
        &mut self,
        study_instance_uid: &str,
        series_instance_uid: &str,
    ) -> bool {
        let index = self.catalog.series.iter().position(|series| {
            series.study_instance_uid == study_instance_uid
                && series.series_instance_uid == series_instance_uid
        });
        match index {
            Some(index) => self.select_series_index(index),
            None => false,
        }
    }

    /// Assign a stable series key for a grid place. The committed frame,
    /// camera, W/C and navigation stay intact until the new series decodes.
    /// Failure restores the previous assignment and exposes a local error.
    pub fn assign_series_key_transactional(
        &mut self,
        study_instance_uid: &str,
        series_instance_uid: &str,
    ) -> bool {
        let index = self.catalog.series.iter().position(|series| {
            series.study_instance_uid == study_instance_uid
                && series.series_instance_uid == series_instance_uid
        });
        let Some(index) = index else {
            return false;
        };
        if self.assigned_series() == Some(index) {
            return false;
        }
        let cancels_pending = self
            .assignment_rollback
            .as_ref()
            .is_some_and(|rollback| rollback.assigned_series == Some(index));
        if cancels_pending {
            // Choosing the committed series again cancels the pending
            // replacement without decoding it.
            self.restore_assignment_rollback(None);
            return true;
        }
        if self.assignment_rollback.is_none() {
            self.assignment_rollback = Some(AssignmentRollback {
                requested: self.requested,
                assigned_series: self.assigned_series,
                out_of_coverage: self.out_of_coverage,
                shown: self.shown.clone(),
                error: self.error,
            });
        }
        self.assignment_error = None;
        self.set_requested(Position {
            series: index,
            slice: 0,
        });
        true
    }

    /// Return a decode request if the requested target is neither shown nor
    /// already awaiting the same request. Only the last target is kept.
    pub fn sync(&mut self) -> Option<DecodeRequest> {
        if self.catalog.series.is_empty() {
            return None;
        }
        if self.out_of_coverage {
            self.outstanding = None;
            return None;
        }
        let Some(requested) = self.requested else {
            self.outstanding = None;
            return None;
        };
        self.catalog
            .series
            .get(requested.series)
            .and_then(|series| series.frames.get(requested.slice))?;

        if self
            .error
            .as_ref()
            .is_some_and(|(_, position)| *position != requested)
        {
            self.error = None;
        }

        if self
            .shown
            .as_ref()
            .is_some_and(|shown| shown.position == requested)
        {
            // Navigation returned to the frame already on screen: cancel any
            // waiting request instead of reading the same frame again.
            self.outstanding = None;
            return None;
        }

        if self
            .error
            .as_ref()
            .is_some_and(|(_, position)| *position == requested)
        {
            // Do not retry a failed frame without an explicit navigation.
            self.outstanding = None;
            return None;
        }

        if self
            .outstanding
            .as_ref()
            .is_some_and(|outstanding| outstanding.position == requested)
        {
            return None;
        }

        let series = self.catalog.series.get(requested.series)?;
        let frame = series.frames.get(requested.slice)?;
        let id = self.next_request_id;
        self.next_request_id += 1;
        self.outstanding = Some(Outstanding {
            id,
            position: requested,
            assignment_revision: self.assignment_revision,
        });
        Some(DecodeRequest {
            generation: self.generation,
            assignment_revision: self.assignment_revision,
            id,
            position: requested,
            source: frame.source.clone(),
            sop_instance_uid: frame.sop_instance_uid.clone(),
            columns: frame.columns,
            rows: frame.rows,
        })
    }

    /// A continuous drag can advance its target faster than decoding. Keep
    /// exactly one useful request, never one beyond the target or behind us.
    pub fn pending_on_drag_path(&self) -> bool {
        let (Some(shown), Some(pending), Some(to)) =
            (&self.shown, self.outstanding, self.requested)
        else {
            return false;
        };
        let from = shown.position;
        let via = pending.position;
        from.series == to.series
            && via.series == to.series
            && ((from.slice < via.slice && via.slice < to.slice)
                || (from.slice > via.slice && via.slice > to.slice))
    }

    /// Apply a worker response. Only the response matching the newest request
    /// and current target can change the displayed frame or error.
    pub fn handle_response(
        &mut self,
        response: DecodeResponse,
        max_texture_side: usize,
    ) -> ResponseOutcome {
        self.apply_response(response, max_texture_side, false)
    }

    /// Apply an addressed response. Generation, assignment revision, request
    /// id and position must all match the currently outstanding request.
    /// Place identity is checked by the owning `Place` before this call.
    pub fn handle_address_response(
        &mut self,
        address: &RequestAddress,
        result: Result<Image, LoadError>,
        max_texture_side: usize,
        intermediate: bool,
    ) -> ResponseOutcome {
        if address.generation != self.generation
            || address.assignment_revision != self.assignment_revision
        {
            return ResponseOutcome::Stale;
        }
        let Some(requested) = self.requested else {
            return ResponseOutcome::Stale;
        };
        let Some(outstanding) = self.outstanding else {
            return ResponseOutcome::Stale;
        };
        if outstanding.id != address.request_id
            || outstanding.assignment_revision != address.assignment_revision
            || outstanding.position != address.position
            || (!intermediate && outstanding.position != requested)
        {
            return ResponseOutcome::Stale;
        }
        self.outstanding = None;
        self.finish_response(outstanding.position, result, max_texture_side)
    }

    /// Note that submitting the current request was refused by the shared
    /// budget. The shown frame, camera and caption stay untouched; only the
    /// pending indicator is cleared and a local message is kept.
    pub fn note_budget_refusal(&mut self, message: &'static str) -> bool {
        let Some(requested) = self.requested else {
            return false;
        };
        if self.outstanding.is_none() {
            return false;
        }
        self.outstanding = None;
        if self.assignment_rollback.is_some() {
            self.restore_assignment_rollback(Some(message));
            return true;
        }
        self.error = Some((message, requested));
        true
    }

    /// Note a budget refusal only when it still addresses the outstanding
    /// request, current generation/assignment and exact position. A late
    /// refusal for a replaced target must not clear the new request or touch
    /// the shown frame.
    pub fn handle_address_budget_refusal(
        &mut self,
        address: &RequestAddress,
        message: &'static str,
    ) -> bool {
        if address.generation != self.generation
            || address.assignment_revision != self.assignment_revision
            || self.out_of_coverage
        {
            return false;
        }
        let Some(requested) = self.requested else {
            return false;
        };
        let Some(outstanding) = self.outstanding else {
            return false;
        };
        if outstanding.id != address.request_id
            || outstanding.assignment_revision != address.assignment_revision
            || outstanding.position != address.position
            || outstanding.position != requested
        {
            return false;
        }
        self.note_budget_refusal(message)
    }

    /// Only during a held drag, present a successful intermediate frame under
    /// its own identity. The caller must sync the latest target afterwards.
    pub fn handle_drag_response(
        &mut self,
        response: DecodeResponse,
        max_texture_side: usize,
    ) -> ResponseOutcome {
        let intermediate = self.pending_on_drag_path()
            && response
                .result
                .as_ref()
                .is_ok_and(|image| fits_texture(image.columns(), image.rows(), max_texture_side));
        self.apply_response(response, max_texture_side, intermediate)
    }

    fn apply_response(
        &mut self,
        response: DecodeResponse,
        max_texture_side: usize,
        intermediate: bool,
    ) -> ResponseOutcome {
        if response.generation != self.generation {
            return ResponseOutcome::Stale;
        }
        let Some(requested) = self.requested else {
            return ResponseOutcome::Stale;
        };
        let Some(outstanding) = self.outstanding else {
            return ResponseOutcome::Stale;
        };
        if outstanding.assignment_revision != self.assignment_revision
            || outstanding.id != response.id
            || (!intermediate && outstanding.position != requested)
        {
            return ResponseOutcome::Stale;
        }
        self.outstanding = None;
        self.finish_response(outstanding.position, response.result, max_texture_side)
    }

    fn finish_response(
        &mut self,
        position: Position,
        result: Result<Image, LoadError>,
        max_texture_side: usize,
    ) -> ResponseOutcome {
        let Some(frame) = self
            .catalog
            .series
            .get(position.series)
            .and_then(|series| series.frames.get(position.slice))
        else {
            return ResponseOutcome::Stale;
        };
        let sop_instance_uid = frame.sop_instance_uid.clone();

        match result {
            Ok(image) if fits_texture(image.columns(), image.rows(), max_texture_side) => {
                self.error = None;
                self.assignment_error = None;
                self.assignment_rollback = None;
                self.shown = Some(ShownFrame {
                    position,
                    sop_instance_uid: sop_instance_uid.clone(),
                });
                ResponseOutcome::Shown {
                    image,
                    position,
                    sop_instance_uid,
                }
            }
            Ok(_) => self.fail_response(position, "Image exceeds GPU texture size limit"),
            Err(error) => self.fail_response(position, error.message()),
        }
    }

    fn fail_response(&mut self, position: Position, message: &'static str) -> ResponseOutcome {
        if self.assignment_rollback.is_some() {
            self.restore_assignment_rollback(Some(message));
            return ResponseOutcome::Failed { position, message };
        }
        self.error = Some((message, position));
        // Old pixels must not be shown as the new slice.
        self.shown = None;
        ResponseOutcome::Failed { position, message }
    }

    fn restore_assignment_rollback(&mut self, message: Option<&'static str>) {
        let Some(rollback) = self.assignment_rollback.take() else {
            return;
        };
        self.requested = rollback.requested;
        self.assigned_series = rollback.assigned_series;
        self.out_of_coverage = rollback.out_of_coverage;
        self.shown = rollback.shown;
        self.error = rollback.error;
        self.outstanding = None;
        self.assignment_revision += 1;
        self.assignment_error = message;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::Image;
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
            skipped: 2,
            sources_total: 1,
            sources_failed: 0,
        }
    }

    fn image(value: f64) -> Image {
        Image::new(1, 1, [1.0, 1.0], vec![value]).expect("valid test image")
    }

    fn response(id: u64, result: Result<Image, LoadError>) -> DecodeResponse {
        DecodeResponse {
            generation: 0,
            id,
            result,
        }
    }

    fn apply_shown(session: &mut Session, id: u64) {
        let outcome = session.handle_response(response(id, Ok(image(1.0))), 8192);
        assert!(matches!(outcome, ResponseOutcome::Shown { .. }));
    }

    #[test]
    fn initial_request_is_first_slice_of_first_series() {
        let mut session = Session::new(catalog());
        let request = session.sync().expect("initial request");
        assert_eq!(request.id, 1);
        assert_eq!(
            request.position,
            Position {
                series: 0,
                slice: 0
            }
        );
        assert_eq!(request.source, FrameSource::File(PathBuf::from("s0f0.dcm")));
        assert_eq!(request.sop_instance_uid, "s0f0");
        assert!(session.is_loading());
        assert!(session.sync().is_none());
    }

    #[test]
    fn rapid_keys_accumulate_from_requested_and_only_latest_is_requested() {
        let mut session = Session::new(catalog());
        let first = session.sync().unwrap();
        apply_shown(&mut session, first.id);

        // Same frame: J, J, K -> final target is slice 1, one request.
        assert!(session.navigate_slice(1));
        assert!(session.navigate_slice(1));
        assert!(session.navigate_slice(-1));
        assert_eq!(
            session.requested_position(),
            Position {
                series: 0,
                slice: 1
            }
        );
        let second = session.sync().expect("one request for final target");
        assert_eq!(second.position.slice, 1);

        // Next frame: J again before the previous request finishes.
        assert!(session.navigate_slice(1));
        let third = session.sync().expect("new target replaces old");
        assert!(third.id > second.id);
        assert_eq!(third.position.slice, 2);

        // Stale success and stale error from the replaced request are ignored.
        let stale = session.handle_response(response(second.id, Ok(image(2.0))), 8192);
        assert!(matches!(stale, ResponseOutcome::Stale));
        assert_eq!(
            session.shown().unwrap().position,
            Position {
                series: 0,
                slice: 0
            }
        );
        let stale_err = session.handle_response(response(second.id, Err(LoadError::Corrupt)), 8192);
        assert!(matches!(stale_err, ResponseOutcome::Stale));

        apply_shown(&mut session, third.id);
        assert_eq!(
            session.shown().unwrap().position,
            Position {
                series: 0,
                slice: 2
            }
        );
        assert_eq!(session.shown().unwrap().sop_instance_uid, "s0f2");
    }

    #[test]
    fn boundaries_stop_without_reading_same_frame_again() {
        let mut session = Session::new(catalog());
        let first = session.sync().unwrap();
        apply_shown(&mut session, first.id);

        assert!(!session.navigate_slice(-1));
        assert!(session.sync().is_none());

        // Move to the last slice of the first series; next key is clamped.
        assert!(session.navigate_slice(1));
        let second = session.sync().unwrap();
        apply_shown(&mut session, second.id);
        assert!(session.navigate_slice(1));
        let third = session.sync().unwrap();
        apply_shown(&mut session, third.id);
        assert_eq!(
            session.shown().unwrap().position,
            Position {
                series: 0,
                slice: 2
            }
        );

        assert!(!session.navigate_slice(1));
        assert!(session.sync().is_none());
        assert!(!session.is_loading());

        // Series boundaries do not move.
        assert!(!session.navigate_series(-1));
        assert!(session.sync().is_none());
    }

    #[test]
    fn stable_series_key_selects_first_slice_and_unknown_key_does_not_move() {
        let mut session = Session::new(catalog());
        let first = session.sync().unwrap();
        apply_shown(&mut session, first.id);
        assert!(session.navigate_slice(1));
        let second = session.sync().unwrap();
        apply_shown(&mut session, second.id);

        assert!(!session.select_series_key("study.1", "missing"));
        assert!(!session.select_series_key("study.2", "series.2"));
        assert_eq!(
            session.requested_position(),
            Position {
                series: 0,
                slice: 1,
            }
        );

        assert!(session.select_series_key("study.1", "series.2"));
        assert_eq!(
            session.requested_position(),
            Position {
                series: 1,
                slice: 0,
            }
        );
        // Selecting the already requested series keeps its current slice.
        assert!(session.navigate_slice(1));
        assert!(!session.select_series_key("study.1", "series.2"));
        assert_eq!(
            session.requested_position(),
            Position {
                series: 1,
                slice: 1,
            }
        );
    }

    #[test]
    fn returning_to_shown_frame_cancels_pending_without_rereading() {
        let mut session = Session::new(catalog());
        let first = session.sync().unwrap();
        apply_shown(&mut session, first.id);

        assert!(session.navigate_slice(1));
        let pending = session.sync().unwrap();
        assert_eq!(pending.position.slice, 1);

        assert!(session.navigate_slice(-1));
        assert_eq!(
            session.requested_position(),
            Position {
                series: 0,
                slice: 0
            }
        );
        assert!(session.sync().is_none());
        assert!(!session.is_loading());

        // The cancelled request's late success or error is stale.
        let late_ok = session.handle_response(response(pending.id, Ok(image(1.0))), 8192);
        assert!(matches!(late_ok, ResponseOutcome::Stale));
        let late_err = session.handle_response(response(pending.id, Err(LoadError::Io)), 8192);
        assert!(matches!(late_err, ResponseOutcome::Stale));
        assert_eq!(
            session.shown().unwrap().position,
            Position {
                series: 0,
                slice: 0
            }
        );
    }

    #[test]
    fn invalidating_logically_aligned_frame_requests_the_same_slice_again() {
        let mut session = Session::new(catalog());
        let first = session.sync().unwrap();
        apply_shown(&mut session, first.id);

        // MPR alignment changes the logical shown slice without decoding.
        assert!(session.align_shown_source_slice(2));
        assert_eq!(session.shown().unwrap().position.slice, 2);
        assert_eq!(session.shown().unwrap().sop_instance_uid, "s0f2");
        assert!(session.sync().is_none());

        // If no exact cached frame can be restored, drop the stale identity
        // and decode the same target again instead of retrying an old frame.
        session.invalidate_shown_frame();
        assert!(session.shown().is_none());
        assert_eq!(
            session.requested_position(),
            Position {
                series: 0,
                slice: 2
            }
        );
        let request = session.sync().expect("re-decode after invalidation");
        assert_eq!(request.position.slice, 2);
        assert_eq!(request.sop_instance_uid, "s0f2");

        let late = session.handle_response(response(first.id, Ok(image(9.0))), 8192);
        assert!(matches!(late, ResponseOutcome::Stale));
        apply_shown(&mut session, request.id);
        assert_eq!(session.shown().unwrap().position.slice, 2);
    }

    #[test]
    fn switching_series_while_loading_starts_at_first_slice_and_ignores_old_result() {
        let mut session = Session::new(catalog());
        let first = session.sync().unwrap();
        apply_shown(&mut session, first.id);

        assert!(session.navigate_slice(1));
        let old = session.sync().unwrap();
        assert_eq!(
            old.position,
            Position {
                series: 0,
                slice: 1
            }
        );

        assert!(session.navigate_series(1));
        assert_eq!(
            session.requested_position(),
            Position {
                series: 1,
                slice: 0
            }
        );
        let new = session.sync().unwrap();
        assert_eq!(
            new.position,
            Position {
                series: 1,
                slice: 0
            }
        );
        assert_eq!(new.sop_instance_uid, "s1f0");
        assert_ne!(new.sop_instance_uid, old.sop_instance_uid);

        // Late success and late error for the old series must not overwrite.
        assert!(matches!(
            session.handle_response(response(old.id, Ok(image(2.0))), 8192),
            ResponseOutcome::Stale
        ));
        assert!(matches!(
            session.handle_response(response(old.id, Err(LoadError::Corrupt)), 8192),
            ResponseOutcome::Stale
        ));
        assert_eq!(
            session.shown().unwrap().position,
            Position {
                series: 0,
                slice: 0
            }
        );

        apply_shown(&mut session, new.id);
        assert_eq!(
            session.shown().unwrap().position,
            Position {
                series: 1,
                slice: 0
            }
        );
        assert_eq!(session.shown().unwrap().sop_instance_uid, "s1f0");

        // Back to previous series also starts from slice 0.
        assert!(session.navigate_series(-1));
        let back = session.sync().unwrap();
        assert_eq!(
            back.position,
            Position {
                series: 0,
                slice: 0
            }
        );
        assert_eq!(back.sop_instance_uid, "s0f0");
    }

    #[test]
    fn switching_series_before_first_frame_never_shows_old_identity() {
        let mut session = Session::new(catalog());
        let first = session.sync().unwrap();
        assert_eq!(first.sop_instance_uid, "s0f0");
        assert!(session.navigate_series(1));
        let second = session.sync().unwrap();
        assert_eq!(second.sop_instance_uid, "s1f0");
        assert!(matches!(
            session.handle_response(response(first.id, Ok(image(1.0))), 8192),
            ResponseOutcome::Stale
        ));
        assert!(session.shown().is_none());
        apply_shown(&mut session, second.id);
        assert_eq!(session.shown().unwrap().sop_instance_uid, "s1f0");
    }

    #[test]
    fn error_clears_old_pixels_and_navigation_still_works() {
        let mut session = Session::new(catalog());
        let first = session.sync().unwrap();
        apply_shown(&mut session, first.id);

        assert!(session.navigate_slice(1));
        let failing = session.sync().unwrap();
        let outcome = session.handle_response(response(failing.id, Err(LoadError::Corrupt)), 8192);
        match outcome {
            ResponseOutcome::Failed { position, message } => {
                assert_eq!(
                    position,
                    Position {
                        series: 0,
                        slice: 1
                    }
                );
                assert_eq!(message, LoadError::Corrupt.message());
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        assert!(session.shown().is_none());
        assert_eq!(session.error_message(), Some(LoadError::Corrupt.message()));
        // No automatic retry of the failed target.
        assert!(session.sync().is_none());
        assert!(!session.is_loading());

        // Navigation from the failed target succeeds.
        assert!(session.navigate_slice(1));
        assert_eq!(session.error_message(), None);
        let next = session.sync().expect("request after navigation");
        assert_eq!(
            next.position,
            Position {
                series: 0,
                slice: 2
            }
        );
        apply_shown(&mut session, next.id);
        assert_eq!(
            session.shown().unwrap().position,
            Position {
                series: 0,
                slice: 2
            }
        );
        assert_eq!(session.error_message(), None);
    }

    #[test]
    fn stale_success_after_newer_error_and_stale_error_after_newer_success() {
        let mut session = Session::new(catalog());
        let first = session.sync().unwrap();
        apply_shown(&mut session, first.id);

        assert!(session.navigate_slice(1));
        let second = session.sync().unwrap();
        assert!(session.navigate_slice(1));
        let third = session.sync().unwrap();

        // Newer request succeeds; older error must not clear it.
        apply_shown(&mut session, third.id);
        assert!(matches!(
            session.handle_response(response(second.id, Err(LoadError::TooLarge)), 8192),
            ResponseOutcome::Stale
        ));
        assert_eq!(
            session.shown().unwrap().position,
            Position {
                series: 0,
                slice: 2
            }
        );

        // Navigate to another series, newer request fails; older success
        // must not restore pixels over the error state.
        assert!(session.navigate_series(1));
        let fourth = session.sync().unwrap();
        let outcome =
            session.handle_response(response(fourth.id, Err(LoadError::Unsupported)), 8192);
        assert!(matches!(outcome, ResponseOutcome::Failed { .. }));
        assert!(session.shown().is_none());

        assert!(session.navigate_slice(1));
        let fifth = session.sync().unwrap();
        assert!(matches!(
            session.handle_response(response(fifth.id, Ok(image(3.0))), 8192),
            ResponseOutcome::Shown { .. }
        ));
        // Late old success from before the error is ignored.
        assert!(matches!(
            session.handle_response(response(fifth.id, Ok(image(4.0))), 8192),
            ResponseOutcome::Stale
        ));
        assert_eq!(session.shown().unwrap().sop_instance_uid, "s1f1");
    }

    #[test]
    fn texture_limit_failure_preserves_old_pixels_only_until_result() {
        let mut session = Session::new(catalog());
        let first = session.sync().unwrap();
        apply_shown(&mut session, first.id);

        assert!(session.navigate_slice(1));
        let second = session.sync().unwrap();
        let outcome = session.handle_response(response(second.id, Ok(image(1.0))), 0);
        assert!(matches!(outcome, ResponseOutcome::Failed { .. }));
        assert!(session.shown().is_none());
        assert_eq!(
            session.error_message(),
            Some("Image exceeds GPU texture size limit")
        );
    }

    #[test]
    fn texture_limit_checks_both_dimensions() {
        assert!(fits_texture(8192, 2, 8192));
        assert!(!fits_texture(32768, 2, 8192));
        assert!(!fits_texture(2, 32768, 8192));
    }

    #[test]
    fn generation_change_restarts_local_ids_and_rejects_same_id_old_responses() {
        let mut old = Session::with_generation(catalog(), 1);
        let old_request = old.sync().expect("old generation request");
        assert_eq!(old_request.generation, 1);
        assert_eq!(old_request.id, 1);

        let mut new = Session::with_generation(catalog(), 2);
        let new_request = new.sync().expect("new generation request");
        assert_eq!(new_request.generation, 2);
        assert_eq!(
            new_request.id, 1,
            "local ids start over in a new generation"
        );

        // Same local id, but from the old generation: late success and error
        // must not touch the new generation.
        let late_ok = DecodeResponse {
            generation: 1,
            id: new_request.id,
            result: Ok(image(42.0)),
        };
        assert!(matches!(
            new.handle_response(late_ok, 8192),
            ResponseOutcome::Stale
        ));
        assert!(new.shown().is_none());
        assert!(new.is_loading());
        let late_err = DecodeResponse {
            generation: 1,
            id: new_request.id,
            result: Err(LoadError::Corrupt),
        };
        assert!(matches!(
            new.handle_response(late_err, 8192),
            ResponseOutcome::Stale
        ));
        assert_eq!(new.error_message(), None);
        assert!(new.is_loading());

        let current = DecodeResponse {
            generation: 2,
            id: new_request.id,
            result: Ok(image(7.0)),
        };
        assert!(matches!(
            new.handle_response(current, 8192),
            ResponseOutcome::Shown { .. }
        ));
        assert_eq!(new.shown().unwrap().sop_instance_uid, "s0f0");
    }
    #[test]
    fn slice_boundary_jump_is_one_position_change_and_uses_requested_series() {
        let mut session = Session::new(catalog());
        let first = session.sync().expect("initial request");
        assert_eq!(
            first.position,
            Position {
                series: 0,
                slice: 0
            }
        );
        // Already at the first boundary: no change, no extra request id.
        assert!(!session.navigate_slice_boundary(false));
        assert!(session.sync().is_none());

        assert!(session.navigate_slice_boundary(true));
        assert_eq!(
            session.requested_position(),
            Position {
                series: 0,
                slice: 2
            }
        );
        let last = session.sync().expect("last slice request");
        assert_eq!(last.id, 2);
        assert_eq!(
            last.position,
            Position {
                series: 0,
                slice: 2
            }
        );
        // Already on the last boundary: no repeated request.
        assert!(!session.navigate_slice_boundary(true));
        assert!(session.sync().is_none());

        // Jump in the requested series while another series is still shown.
        let mut session2 = Session::new(catalog());
        let initial = session2.sync().expect("initial request");
        apply_shown(&mut session2, initial.id);
        assert!(session2.navigate_series(1));
        assert_eq!(
            session2.requested_position(),
            Position {
                series: 1,
                slice: 0
            }
        );
        assert!(session2.navigate_slice_boundary(true));
        assert_eq!(
            session2.requested_position(),
            Position {
                series: 1,
                slice: 1
            }
        );
        let request = session2.sync().expect("last slice of requested series");
        assert_eq!(
            request.position,
            Position {
                series: 1,
                slice: 1
            }
        );
    }

    #[test]
    fn unassigned_session_is_empty_and_not_series_zero() {
        let shared = Arc::new(catalog());
        let mut session = Session::unassigned(Arc::clone(&shared), 4);
        assert_eq!(session.generation(), 4);
        assert_eq!(session.requested(), None);
        assert_eq!(session.assigned_series(), None);
        assert_eq!(session.assignment_revision(), 0);
        assert!(session.shown().is_none());
        assert!(session.sync().is_none());
        assert!(!session.navigate_slice(1));
        assert!(!session.navigate_slice_boundary(true));
        assert!(!session.navigate_series(1));
        assert!(!session.select_series_key("study.1", "missing"));
        assert!(!session.align_shown_source_slice(0));
        assert!(matches!(
            session.handle_response(response(1, Ok(image(1.0))), 8192),
            ResponseOutcome::Stale
        ));
        // The shared catalog is still readable and not copied per session.
        assert_eq!(session.catalog().series.len(), 2);
        assert!(Arc::ptr_eq(&session.shared_catalog(), &shared));
        assert!(session.select_series_key("study.1", "series.1"));
        assert_eq!(session.assigned_series(), Some(0));
        assert_eq!(session.assignment_revision(), 1);
        assert!(session.shown().is_none());
        assert_eq!(session.sync().unwrap().position, Position::default());
    }

    #[test]
    fn returning_to_a_series_before_sync_invalidates_the_first_request() {
        for late in [Ok(image(2.0)), Err(LoadError::Corrupt)] {
            let mut session = Session::new(catalog());
            let first = session.sync().unwrap();
            let revision = session.assignment_revision();
            assert!(session.assign_series_index(1));
            assert!(session.assign_series_index(0));
            assert_eq!(session.assignment_revision(), revision + 2);
            assert!(!session.is_loading());
            assert!(matches!(
                session.handle_response(response(first.id, late), 8192),
                ResponseOutcome::Stale
            ));
            assert!(session.shown().is_none());
            assert!(session.error_message().is_none());

            let fresh = session.sync().unwrap();
            assert_eq!(fresh.position, first.position);
            assert_ne!(fresh.id, first.id);
            apply_shown(&mut session, fresh.id);
        }
    }

    #[test]
    fn assignment_and_clear_track_revision_without_rereading_same_series() {
        let catalog = catalog();
        let mut session = Session::unassigned(Arc::new(catalog), 3);
        assert!(session.assign_series_index(0));
        assert_eq!(session.assignment_revision(), 1);
        assert_eq!(
            session.requested_position(),
            Position {
                series: 0,
                slice: 0,
            }
        );
        assert!(session.navigate_slice(1));
        assert_eq!(session.assignment_revision(), 1);
        assert!(!session.assign_series_index(0));
        assert_eq!(
            session.requested_position().slice,
            1,
            "repeating the assigned series keeps the slice"
        );
        assert_eq!(session.assignment_revision(), 1);
        assert!(!session.assign_series_index(99));

        assert!(session.assign_series_index(1));
        assert_eq!(session.assignment_revision(), 2);
        assert_eq!(
            session.requested_position(),
            Position {
                series: 1,
                slice: 0,
            }
        );
        let request = session.sync().expect("request for assigned series");
        assert_eq!(request.position.series, 1);
        assert!(session.clear_assignment());
        assert_eq!(session.assignment_revision(), 3);
        assert!(session.requested().is_none());
        assert!(session.shown().is_none());
        assert!(!session.is_loading());
        assert!(!session.clear_assignment());
        assert!(session.sync().is_none());
    }

    #[test]
    fn single_slice_series_boundary_jump_does_not_issue_a_request() {
        let mut session = Session::new(Catalog {
            series: vec![Series {
                study_instance_uid: "study.1".to_string(),
                series_instance_uid: "series.1".to_string(),
                series_number: Some(1),
                frames: vec![frame("only")],
                ..Series::default()
            }],
            skipped: 0,
            sources_total: 1,
            sources_failed: 0,
        });
        assert!(!session.navigate_slice_boundary(false));
        assert!(!session.navigate_slice_boundary(true));
        let request = session.sync().expect("initial single request");
        assert_eq!(
            request.position,
            Position {
                series: 0,
                slice: 0
            }
        );
        assert!(!session.navigate_slice_boundary(true));
        assert!(!session.navigate_slice_boundary(false));
        assert!(session.sync().is_none());
    }

    fn pair_place(place: PlaceId, generation: u64, series: usize) -> PairMprPlace {
        PairMprPlace {
            place,
            generation,
            series,
        }
    }

    #[test]
    fn n16c_pair_address_normalizes_places_and_checks_generation_series_and_place() {
        let older = pair_place(PlaceId::TWO, 1, 1);
        let newer = pair_place(PlaceId::ONE, 1, 0);
        let address = PairMprAddress::new(7, [older, newer]).expect("address");
        assert_eq!(address.request_id, 7);
        assert_eq!(address.places, [newer, older]);
        assert_eq!(address.place(PlaceId::ONE), Some(newer));
        assert_eq!(address.place(PlaceId::TWO), Some(older));
        assert_eq!(address.place(PlaceId::THREE), None);
        assert!(address.matches_live([older, newer]));
        assert!(address.matches_live([newer, older]));
        assert!(!address.matches_live([older, pair_place(PlaceId::ONE, 2, 0)]));
        assert!(!address.matches_live([older, pair_place(PlaceId::ONE, 1, 9)]));
        assert!(!address.matches_live([older, pair_place(PlaceId::THREE, 1, 0)]));

        assert!(PairMprAddress::new(1, [newer, newer]).is_none());
        let same_key = pair_place(PlaceId::TWO, 1, 0);
        assert!(PairMprAddress::new(1, [newer, same_key]).is_none());
    }

    #[test]
    fn n16c_pair_session_rejects_stale_request_context_and_keeps_state() {
        let older = pair_place(PlaceId::ONE, 1, 0);
        let newer = pair_place(PlaceId::TWO, 1, 1);
        let address = PairMprAddress::new(10, [newer, older]).expect("address");
        let live = [older, newer];
        let mut session = PairMprSession::new();
        assert_eq!(session.phase(), PairMprPhase::Idle);
        assert!(session.address().is_none());

        session.begin(address);
        assert_eq!(session.phase(), PairMprPhase::Loading);
        assert_eq!(session.address(), Some(address));
        assert!(session.is_live(&address, live));

        let stale_id = PairMprAddress {
            request_id: 9,
            ..address
        };
        assert_eq!(
            session.accept(&stale_id, live, Ok(())),
            PairMprAcceptance::StaleRequest
        );
        assert_eq!(session.phase(), PairMprPhase::Loading);

        let wrong_generation = [older, pair_place(PlaceId::TWO, 2, 1)];
        assert_eq!(
            session.accept(&address, wrong_generation, Ok(())),
            PairMprAcceptance::ContextChanged
        );
        let wrong_series = [pair_place(PlaceId::ONE, 1, 5), newer];
        assert_eq!(
            session.accept(&address, wrong_series, Ok(())),
            PairMprAcceptance::ContextChanged
        );
        let wrong_place = [older, pair_place(PlaceId::FOUR, 1, 1)];
        assert_eq!(
            session.accept(&address, wrong_place, Ok(())),
            PairMprAcceptance::ContextChanged
        );
        assert_eq!(session.phase(), PairMprPhase::Loading);
        assert!(session.error_message().is_none());

        assert_eq!(
            session.accept(&address, live, Ok(())),
            PairMprAcceptance::Applied
        );
        assert_eq!(session.phase(), PairMprPhase::Ready);
        assert!(!session.is_live(&address, live));
        assert_eq!(
            session.accept(&address, live, Ok(())),
            PairMprAcceptance::StaleRequest
        );

        let next = PairMprAddress::new(11, [newer, older]).expect("next address");
        session.begin(next);
        assert_eq!(
            session.accept(&address, live, Ok(())),
            PairMprAcceptance::StaleRequest
        );
        assert_eq!(session.address(), Some(next));
        assert_eq!(session.phase(), PairMprPhase::Loading);

        let message = "Бюджет MPR".to_string();
        assert_eq!(
            session.accept(&next, live, Err((PlaceId::TWO, message.clone()))),
            PairMprAcceptance::Applied
        );
        assert_eq!(session.phase(), PairMprPhase::Failed);
        assert_eq!(session.failed_place(), Some(PlaceId::TWO));
        assert_eq!(session.error_message(), Some(message.as_str()));
        assert_eq!(
            session.accept(&next, live, Err((PlaceId::THREE, message))),
            PairMprAcceptance::StaleRequest
        );
        assert_eq!(session.failed_place(), Some(PlaceId::TWO));

        session.cancel();
        assert_eq!(session.phase(), PairMprPhase::Idle);
        assert!(session.address().is_none());
        assert!(session.failed_place().is_none());
        assert!(session.error_message().is_none());
    }

    #[test]
    fn n16c_session_place_identity_uses_generation_and_assigned_series() {
        let mut session = Session::unassigned(Arc::new(catalog()), 5);
        assert_eq!(session.pair_mpr_place(PlaceId::TWO), None);
        assert!(session.assign_series_index(1));
        assert_eq!(
            session.pair_mpr_place(PlaceId::TWO),
            Some(pair_place(PlaceId::TWO, 5, 1))
        );
        let assigned = Session::with_generation(catalog(), 6);
        assert_eq!(
            assigned.pair_mpr_place(PlaceId::ONE),
            Some(pair_place(PlaceId::ONE, 6, 0))
        );
    }
}
