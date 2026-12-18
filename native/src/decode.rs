//! Bounded 2D decode dispatcher with stable per-place request addresses.
//!
//! One persistent worker serves all four viewing places. Each place keeps at
//! most one waiting request (the latest replaces the previous one) and at most
//! one finished response. The worker visits ready places in round-robin order,
//! so a stream of updates for one place cannot evict or starve the others.
//! A response carries the exact address saved with its request: generation,
//! place, assignment revision, local request id and position. Publication
//! checks that address before exposing either success or error.
//!
//! Shared CPU budget and peak formula for one session:
//!
//! `peak_cpu = fixed_reserves + source_buffer + displayed_frames + in_flight`
//!
//! - `fixed_reserves`: thumbnail cache/results plus the two thumbnail
//!   workers' temporary source/frame buffers, and one MPR temporary working
//!   frame/source buffer. These are shared session reserves, not copies per
//!   window.
//! - `source_buffer`: one `dicom::MAX_FILE_BYTES` read/ZIP buffer for the
//!   single active decoder.
//! - `displayed_frames`: up to four stored frames (visible and hidden), each
//!   with exact `Image` bytes (HU + optional mask) and its 8-bit display copy.
//! - `in_flight`: one reservation per waiting/active/response frame, covering
//!   image bytes, the new display copy and the temporary 32-bit upload staging
//!   buffer. A replacement keeps the old displayed frame and the old finished
//!   response until the new one commits, so both old and new are counted. The
//!   same `Arc` catalog or moved `Image` is never counted twice.
//!
//! GPU textures are reported separately as a 4-byte-per-pixel estimate and
//! are not mixed with exact controlled CPU reservations.
//!
//! Dimensions and byte arithmetic are checked before allocating or queueing.
//! Replacing a pending request, cancelling one place, a new generation and a
//! refused budget release the corresponding reservation; the shared shown
//! frame remains untouched on a budget refusal.

use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use crate::cancel::CancelFlag;
use crate::dicom::{self, LoadError};
use crate::frame::{
    display_gray_bytes_for_pixels, display_staging_bytes_for_pixels, image_bytes_for_pixels,
    texture_estimate_bytes_for_pixels, Image,
};
use crate::memory::{policy_budget_bytes, system_memory_snapshot, MemorySnapshot};
use crate::session::{DecodeRequest, Position};
use crate::thumbnail;
use crate::workspace::PlaceId;

/// One active 2D decoder source buffer (also used by ZIP inflation).
pub const DECODE_SOURCE_BUFFER_BYTES: usize = dicom::MAX_FILE_BYTES as usize;

/// Worst-case decoded frame buffer: f64 HU plus the one-bit coverage mask.
pub const MAX_DECODED_FRAME_CPU_BYTES: usize = dicom::MAX_PIXELS * std::mem::size_of::<f64>()
    + ((dicom::MAX_PIXELS + 63) / 64) * std::mem::size_of::<u64>();

/// Exact CPU reserve for navigation thumbnails: bounded cache/results plus
/// the two active thumbnail workers' temporary full-size source and frame.
pub const THUMBNAIL_RESERVE_CPU_BYTES: usize = thumbnail::THUMBNAIL_CACHE_BYTES
    + thumbnail::THUMBNAIL_RESULT_CAPACITY
        * thumbnail::THUMBNAIL_MAX_SIDE
        * thumbnail::THUMBNAIL_MAX_SIDE
    + thumbnail::THUMBNAIL_WORKERS * (DECODE_SOURCE_BUFFER_BYTES + MAX_DECODED_FRAME_CPU_BYTES);

/// Worst-case temporary frame plus source buffer used by MPR preparation,
/// matching `mpr_load::plan_with_plane_pixels`'s temporary workspace.
pub const MPR_TEMP_RESERVE_CPU_BYTES: usize =
    dicom::MAX_PIXELS * std::mem::size_of::<f64>() + dicom::MAX_FILE_BYTES as usize;

/// GPU texture estimate for the bounded thumbnail cache (RGBA8).
pub const THUMBNAIL_TEXTURE_ESTIMATE_BYTES: usize = thumbnail::THUMBNAIL_CACHE_BYTES * 4;

/// Exact CPU bytes of one stored shown frame: image plus display copy.
pub fn displayed_frame_cpu_bytes(pixels: usize) -> Option<usize> {
    image_bytes_for_pixels(pixels)?.checked_add(display_gray_bytes_for_pixels(pixels)?)
}

/// Exact CPU reservation for one waiting/active/response frame: image, new
/// display copy and the temporary egui upload staging buffer.
pub fn in_flight_frame_cpu_bytes(pixels: usize) -> Option<usize> {
    image_bytes_for_pixels(pixels)?
        .checked_add(display_gray_bytes_for_pixels(pixels)?)?
        .checked_add(display_staging_bytes_for_pixels(pixels)?)
}

/// Checked pixel count for a request before any decode allocation.
pub fn checked_frame_pixels(columns: usize, rows: usize) -> Option<usize> {
    if columns == 0 || rows == 0 {
        return None;
    }
    let pixels = columns.checked_mul(rows)?;
    (pixels <= dicom::MAX_PIXELS).then_some(pixels)
}

/// Shared CPU limit and fixed session reserves, computed once at startup or
/// injected in tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodeLimits {
    pub total_bytes: usize,
    pub thumbnail_reserve_bytes: usize,
    pub mpr_reserve_bytes: usize,
}

impl DecodeLimits {
    pub fn with_reserves(
        total_bytes: usize,
        thumbnail_reserve_bytes: usize,
        mpr_reserve_bytes: usize,
    ) -> Self {
        Self {
            total_bytes,
            thumbnail_reserve_bytes,
            mpr_reserve_bytes,
        }
    }

    pub fn new(total_bytes: usize) -> Self {
        Self::with_reserves(
            total_bytes,
            THUMBNAIL_RESERVE_CPU_BYTES,
            MPR_TEMP_RESERVE_CPU_BYTES,
        )
    }

    pub fn from_snapshot(snapshot: MemorySnapshot) -> Self {
        Self::new(policy_budget_bytes(snapshot))
    }

    pub fn default_session() -> Self {
        Self::from_snapshot(system_memory_snapshot())
    }
}

/// Address copied from one submitted request into its response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestAddress {
    pub generation: u64,
    pub place: PlaceId,
    pub assignment_revision: u64,
    pub request_id: u64,
    pub position: Position,
}

/// Failure delivered with an address. A load error keeps the existing "do not
/// show old pixels as the new slice" behavior; a budget refusal is different
/// and is handled by the session without dropping the shown frame.
#[derive(Debug)]
pub enum DecodeFailure {
    Load(LoadError),
    Budget {
        required_bytes: usize,
        budget_bytes: usize,
    },
}

/// One addressed worker response.
#[derive(Debug)]
pub struct WorkerResponse {
    pub address: RequestAddress,
    pub result: Result<Image, DecodeFailure>,
}

/// Result of submitting a request without blocking the UI on the worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubmitOutcome {
    Queued(RequestAddress),
    StaleGeneration,
    Stopped,
    BudgetExceeded {
        /// Exact request address whose admission was refused.
        address: RequestAddress,
        required_bytes: usize,
        budget_bytes: usize,
    },
}

/// Injectable frame decoder. The default reads through `dicom::load_source`.
pub type FrameDecoder =
    Arc<dyn Fn(&crate::source::FrameSource, &CancelFlag) -> Result<Image, LoadError> + Send + Sync>;

/// Shared budget snapshot for diagnostics and tests. CPU accounting includes
/// only controlled allocations; GPU texture bytes are an explicit estimate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DecodeBudgetStats {
    pub limit_bytes: usize,
    pub thumbnail_reserve_bytes: usize,
    pub mpr_reserve_bytes: usize,
    pub source_reserve_bytes: usize,
    pub displayed_cpu_bytes: usize,
    pub in_flight_cpu_bytes: usize,
    pub used_cpu_bytes: usize,
    pub remaining_cpu_bytes: usize,
    pub shown_texture_estimate_bytes: usize,
    pub thumbnail_texture_estimate_bytes: usize,
    pub gpu_estimate_bytes: usize,
}

struct PendingTask {
    address: RequestAddress,
    source: crate::source::FrameSource,
    cancel: CancelFlag,
    reserved_bytes: usize,
}

struct ActiveMeta {
    place_index: usize,
    cancel: CancelFlag,
}

struct ResultSlot {
    response: WorkerResponse,
    reserved_bytes: usize,
}

struct DispatcherState {
    generation: u64,
    stop: bool,
    next_place: usize,
    current: [Option<RequestAddress>; 4],
    pending: [Option<PendingTask>; 4],
    active: Option<ActiveMeta>,
    results: [Option<ResultSlot>; 4],
    displayed_pixels: [Option<usize>; 4],
    limits: DecodeLimits,
    source_reserve_bytes: usize,
    pending_bytes: [usize; 4],
    active_bytes: usize,
    result_bytes: [usize; 4],
}

impl DispatcherState {
    fn new(limits: DecodeLimits) -> Self {
        Self {
            generation: 0,
            stop: false,
            next_place: 0,
            current: std::array::from_fn(|_| None),
            pending: std::array::from_fn(|_| None),
            active: None,
            results: std::array::from_fn(|_| None),
            displayed_pixels: [None; 4],
            limits,
            source_reserve_bytes: DECODE_SOURCE_BUFFER_BYTES,
            pending_bytes: [0; 4],
            active_bytes: 0,
            result_bytes: [0; 4],
        }
    }

    fn fixed_reserve_bytes(&self) -> Option<usize> {
        self.limits
            .thumbnail_reserve_bytes
            .checked_add(self.limits.mpr_reserve_bytes)?
            .checked_add(self.source_reserve_bytes)
    }

    fn displayed_cpu_bytes(&self) -> Option<usize> {
        self.displayed_pixels
            .iter()
            .flatten()
            .try_fold(0usize, |sum, &pixels| {
                sum.checked_add(displayed_frame_cpu_bytes(pixels)?)
            })
    }

    fn in_flight_cpu_bytes(&self) -> Option<usize> {
        let pending = self
            .pending_bytes
            .iter()
            .try_fold(0usize, |sum, &bytes| sum.checked_add(bytes))?;
        let results = self
            .result_bytes
            .iter()
            .try_fold(0usize, |sum, &bytes| sum.checked_add(bytes))?;
        pending.checked_add(self.active_bytes)?.checked_add(results)
    }

    fn used_cpu_bytes(&self) -> Option<usize> {
        self.fixed_reserve_bytes()?
            .checked_add(self.displayed_cpu_bytes()?)?
            .checked_add(self.in_flight_cpu_bytes()?)
    }

    fn stats(&self) -> DecodeBudgetStats {
        let displayed = self.displayed_cpu_bytes().unwrap_or(usize::MAX);
        let in_flight = self.in_flight_cpu_bytes().unwrap_or(usize::MAX);
        let used = self.used_cpu_bytes().unwrap_or(usize::MAX);
        let shown_gpu = self
            .displayed_pixels
            .iter()
            .flatten()
            .try_fold(0usize, |sum, &pixels| {
                sum.checked_add(texture_estimate_bytes_for_pixels(pixels)?)
            })
            .unwrap_or(usize::MAX);
        let gpu = shown_gpu
            .checked_add(THUMBNAIL_TEXTURE_ESTIMATE_BYTES)
            .unwrap_or(usize::MAX);
        DecodeBudgetStats {
            limit_bytes: self.limits.total_bytes,
            thumbnail_reserve_bytes: self.limits.thumbnail_reserve_bytes,
            mpr_reserve_bytes: self.limits.mpr_reserve_bytes,
            source_reserve_bytes: self.source_reserve_bytes,
            displayed_cpu_bytes: displayed,
            in_flight_cpu_bytes: in_flight,
            used_cpu_bytes: used,
            remaining_cpu_bytes: self.limits.total_bytes.saturating_sub(used),
            shown_texture_estimate_bytes: shown_gpu,
            thumbnail_texture_estimate_bytes: THUMBNAIL_TEXTURE_ESTIMATE_BYTES,
            gpu_estimate_bytes: gpu,
        }
    }
}

struct DispatcherShared {
    state: Mutex<DispatcherState>,
    condvar: Condvar,
}

/// One-worker bounded dispatcher shared by all four places.
pub struct DecodeDispatcher {
    shared: Arc<DispatcherShared>,
    wake: Arc<dyn Fn() + Send + Sync>,
    _worker: Option<JoinHandle<()>>,
}

impl DecodeDispatcher {
    pub fn spawn(wake: impl Fn() + Send + Sync + 'static) -> Option<Self> {
        Self::spawn_with(wake, default_decoder(), DecodeLimits::default_session())
    }

    pub fn spawn_with(
        wake: impl Fn() + Send + Sync + 'static,
        decoder: FrameDecoder,
        limits: DecodeLimits,
    ) -> Option<Self> {
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        let shared = Arc::new(DispatcherShared {
            state: Mutex::new(DispatcherState::new(limits)),
            condvar: Condvar::new(),
        });
        let worker_shared = Arc::clone(&shared);
        let worker_wake = Arc::clone(&wake);
        let handle = std::thread::Builder::new()
            .name("kddv-decode".to_string())
            .spawn(move || worker_loop(worker_shared, worker_wake, decoder))
            .ok()?;
        Some(Self {
            shared,
            wake,
            _worker: Some(handle),
        })
    }

    pub fn submit(&self, place: PlaceId, request: DecodeRequest) -> SubmitOutcome {
        let address = RequestAddress {
            generation: request.generation,
            place,
            assignment_revision: request.assignment_revision,
            request_id: request.id,
            position: request.position,
        };
        let index = place.index();
        let mut immediate_error = false;
        let outcome;
        {
            let mut state = self.shared.state.lock().expect("decode dispatcher lock");
            if state.stop {
                return SubmitOutcome::Stopped;
            }
            if request.generation != state.generation {
                return SubmitOutcome::StaleGeneration;
            }
            let pixels = match (request.columns, request.rows) {
                (0, 0) => dicom::MAX_PIXELS,
                (columns, rows) => checked_frame_pixels(columns, rows).unwrap_or(0),
            };
            if pixels == 0 {
                // Invalid/oversized dimensions are rejected before decode or
                // any allocation; the error still reaches the session by id.
                if let Some(old) = state.pending[index].take() {
                    old.cancel.cancel();
                }
                state.pending_bytes[index] = 0;
                if state
                    .active
                    .as_ref()
                    .is_some_and(|active| active.place_index == index)
                {
                    if let Some(active) = &state.active {
                        active.cancel.cancel();
                    }
                }
                state.current[index] = Some(address.clone());
                let _ = publish_result(
                    &mut state,
                    address.clone(),
                    Err(DecodeFailure::Load(LoadError::TooLarge)),
                    0,
                );
                immediate_error = true;
                outcome = SubmitOutcome::Queued(address.clone());
            } else {
                let Some(reserved) = in_flight_frame_cpu_bytes(pixels) else {
                    outcome = SubmitOutcome::BudgetExceeded {
                        address: address.clone(),
                        required_bytes: usize::MAX,
                        budget_bytes: state.limits.total_bytes,
                    };
                    return outcome;
                };
                let old_pending = state.pending_bytes[index];
                let used_without_pending = state
                    .used_cpu_bytes()
                    .and_then(|used| used.checked_sub(old_pending));
                let required = used_without_pending.and_then(|used| used.checked_add(reserved));
                let fits = required.is_some_and(|required| required <= state.limits.total_bytes);
                if !fits {
                    let required_bytes = required.unwrap_or(usize::MAX);
                    outcome = SubmitOutcome::BudgetExceeded {
                        address: address.clone(),
                        required_bytes,
                        budget_bytes: state.limits.total_bytes,
                    };
                    return outcome;
                }
                if let Some(old) = state.pending[index].take() {
                    old.cancel.cancel();
                }
                if state
                    .active
                    .as_ref()
                    .is_some_and(|active| active.place_index == index)
                {
                    if let Some(active) = &state.active {
                        active.cancel.cancel();
                    }
                }
                state.pending_bytes[index] = reserved;
                state.current[index] = Some(address.clone());
                state.pending[index] = Some(PendingTask {
                    address: address.clone(),
                    source: request.source,
                    cancel: CancelFlag::new(),
                    reserved_bytes: reserved,
                });
                self.shared.condvar.notify_one();
                outcome = SubmitOutcome::Queued(address.clone());
            }
        }
        if immediate_error {
            (self.wake)();
        }
        outcome
    }

    /// Cancel only this place: pending, finished responses and the active
    /// cancellation flag. Other places keep their requests and results.
    pub fn cancel_place(&self, place: PlaceId) -> usize {
        let index = place.index();
        let mut state = self.shared.state.lock().expect("decode dispatcher lock");
        let mut released = 0usize;
        state.current[index] = None;
        if let Some(pending) = state.pending[index].take() {
            pending.cancel.cancel();
            released = released.saturating_add(state.pending_bytes[index]);
            state.pending_bytes[index] = 0;
        }
        if let Some(slot) = state.results[index].take() {
            released = released.saturating_add(slot.reserved_bytes);
            state.result_bytes[index] = 0;
        }
        if state
            .active
            .as_ref()
            .is_some_and(|active| active.place_index == index)
        {
            state.current[index] = None;
            if let Some(active) = &state.active {
                active.cancel.cancel();
            }
        }
        released
    }

    /// New generation (F5 or another study): invalidate every pending request,
    /// finished response, displayed reservation and the active address.
    pub fn reset(&self, generation: u64) {
        let mut state = self.shared.state.lock().expect("decode dispatcher lock");
        state.generation = generation;
        state.next_place = 0;
        for index in 0..4 {
            state.current[index] = None;
            if let Some(pending) = state.pending[index].take() {
                pending.cancel.cancel();
            }
            state.pending_bytes[index] = 0;
            state.results[index] = None;
            state.result_bytes[index] = 0;
            state.displayed_pixels[index] = None;
        }
        if let Some(active) = &state.active {
            active.cancel.cancel();
        }
        self.shared.condvar.notify_all();
    }

    pub fn take_result(&self) -> Option<WorkerResponse> {
        let mut state = self.shared.state.lock().expect("decode dispatcher lock");
        for index in 0..4 {
            if state.results[index].is_some() {
                let slot = state.results[index].take()?;
                state.result_bytes[index] = 0;
                return Some(slot.response);
            }
        }
        None
    }

    /// Admit a replacement of the shown frame of `place`: the old shown
    /// frame remains counted while the new frame and its staging buffer fit.
    /// On refusal nothing changes and the old frame is preserved.
    pub fn replace_displayed(&self, place: PlaceId, pixels: usize) -> bool {
        let index = place.index();
        let Some(new_frame) = displayed_frame_cpu_bytes(pixels) else {
            return false;
        };
        let Some(staging) = display_staging_bytes_for_pixels(pixels) else {
            return false;
        };
        let mut state = self.shared.state.lock().expect("decode dispatcher lock");
        let Some(used) = state.used_cpu_bytes() else {
            return false;
        };
        let Some(peak) = used
            .checked_add(new_frame)
            .and_then(|v| v.checked_add(staging))
        else {
            return false;
        };
        if peak > state.limits.total_bytes {
            return false;
        }
        state.displayed_pixels[index] = Some(pixels);
        true
    }

    pub fn can_replace_displayed(&self, place: PlaceId, pixels: usize) -> bool {
        let _ = place;
        let Some(new_frame) = displayed_frame_cpu_bytes(pixels) else {
            return false;
        };
        let Some(staging) = display_staging_bytes_for_pixels(pixels) else {
            return false;
        };
        let state = self.shared.state.lock().expect("decode dispatcher lock");
        let Some(used) = state.used_cpu_bytes() else {
            return false;
        };
        used.checked_add(new_frame)
            .and_then(|v| v.checked_add(staging))
            .is_some_and(|peak| peak <= state.limits.total_bytes)
    }

    pub fn clear_displayed(&self, place: PlaceId) -> bool {
        let mut state = self.shared.state.lock().expect("decode dispatcher lock");
        state.displayed_pixels[place.index()].take().is_some()
    }

    pub fn clear_all_displayed(&self) {
        let mut state = self.shared.state.lock().expect("decode dispatcher lock");
        state.displayed_pixels = [None; 4];
    }

    pub fn stats(&self) -> DecodeBudgetStats {
        self.shared
            .state
            .lock()
            .expect("decode dispatcher lock")
            .stats()
    }

    pub fn pending_len(&self) -> usize {
        let state = self.shared.state.lock().expect("decode dispatcher lock");
        state.pending.iter().filter(|slot| slot.is_some()).count()
    }

    pub fn result_len(&self) -> usize {
        let state = self.shared.state.lock().expect("decode dispatcher lock");
        state.results.iter().filter(|slot| slot.is_some()).count()
    }
}

impl Drop for DecodeDispatcher {
    fn drop(&mut self) {
        let mut state = self.shared.state.lock().expect("decode dispatcher lock");
        state.stop = true;
        for index in 0..4 {
            if let Some(pending) = state.pending[index].take() {
                pending.cancel.cancel();
            }
            state.pending_bytes[index] = 0;
            state.results[index] = None;
            state.result_bytes[index] = 0;
            state.displayed_pixels[index] = None;
        }
        if let Some(active) = &state.active {
            active.cancel.cancel();
        }
        self.shared.condvar.notify_all();
    }
}

fn default_decoder() -> FrameDecoder {
    Arc::new(|source, _cancel| dicom::load_source(source))
}

fn worker_loop(
    shared: Arc<DispatcherShared>,
    wake: Arc<dyn Fn() + Send + Sync>,
    decoder: FrameDecoder,
) {
    loop {
        let task = {
            let mut state = shared.state.lock().expect("decode dispatcher lock");
            loop {
                if state.stop {
                    return;
                }
                let mut selected = None;
                for offset in 0..4 {
                    let index = (state.next_place + offset) % 4;
                    if state.pending[index].is_some() {
                        state.next_place = (index + 1) % 4;
                        selected = Some(index);
                        break;
                    }
                }
                if let Some(index) = selected {
                    let pending = state.pending[index].take().expect("selected pending");
                    state.pending_bytes[index] = 0;
                    state.active_bytes = pending.reserved_bytes;
                    state.active = Some(ActiveMeta {
                        place_index: index,
                        cancel: pending.cancel.clone(),
                    });
                    break Some(pending);
                }
                state = shared.condvar.wait(state).expect("decode dispatcher wait");
            }
        };
        let Some(task) = task else {
            return;
        };

        let result = if task.cancel.is_cancelled() {
            Err(LoadError::Io)
        } else {
            decoder(&task.source, &task.cancel)
        };
        let mut state = shared.state.lock().expect("decode dispatcher lock");
        let active_bytes = state.active_bytes;
        let budget_bytes = state.limits.total_bytes;
        state.active = None;
        if state.stop {
            return;
        }
        // Validate the complete address against the latest submitted request
        // for this place before publishing success or error.
        let current_ok = !task.cancel.is_cancelled()
            && task.address.generation == state.generation
            && state.current[task.address.place.index()].as_ref() == Some(&task.address);
        let mut published = false;
        if current_ok {
            match result {
                Ok(image) => {
                    let pixels = checked_frame_pixels(image.columns(), image.rows());
                    let needed = pixels.and_then(|pixels| {
                        let estimate = image_bytes_for_pixels(pixels)?;
                        let image_bytes = image.bytes_used().max(estimate);
                        image_bytes
                            .checked_add(display_gray_bytes_for_pixels(pixels)?)?
                            .checked_add(display_staging_bytes_for_pixels(pixels)?)
                    });
                    match (pixels, needed) {
                        (None, _) => {
                            state.active_bytes = 0;
                            published = publish_result(
                                &mut state,
                                task.address,
                                Err(DecodeFailure::Load(LoadError::TooLarge)),
                                0,
                            );
                        }
                        (Some(_), None) => {
                            state.active_bytes = 0;
                            published = publish_result(
                                &mut state,
                                task.address,
                                Err(DecodeFailure::Budget {
                                    required_bytes: usize::MAX,
                                    budget_bytes,
                                }),
                                0,
                            );
                        }
                        (Some(_), Some(needed)) => {
                            let used_without_active = state
                                .used_cpu_bytes()
                                .and_then(|used| used.checked_sub(active_bytes));
                            let required =
                                used_without_active.and_then(|used| used.checked_add(needed));
                            if required.is_some_and(|used| used <= budget_bytes) {
                                state.active_bytes = 0;
                                published =
                                    publish_result(&mut state, task.address, Ok(image), needed);
                            } else {
                                state.active_bytes = 0;
                                published = publish_result(
                                    &mut state,
                                    task.address,
                                    Err(DecodeFailure::Budget {
                                        required_bytes: required.unwrap_or(usize::MAX),
                                        budget_bytes,
                                    }),
                                    0,
                                );
                            }
                        }
                    }
                }
                Err(error) => {
                    state.active_bytes = 0;
                    published = publish_result(
                        &mut state,
                        task.address,
                        Err(DecodeFailure::Load(error)),
                        0,
                    );
                }
            }
        } else {
            state.active_bytes = 0;
        }
        drop(state);
        if published {
            wake();
        }
    }
}

fn publish_result(
    state: &mut DispatcherState,
    address: RequestAddress,
    result: Result<Image, DecodeFailure>,
    reserved_bytes: usize,
) -> bool {
    let index = address.place.index();
    if let Some(old) = state.results[index].take() {
        state.result_bytes[index] = 0;
        drop(old);
    }
    state.results[index] = Some(ResultSlot {
        response: WorkerResponse { address, result },
        reserved_bytes,
    });
    state.result_bytes[index] = reserved_bytes;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::series::{Catalog, FrameRef, Series};
    use crate::session::{DecodeResponse, ResponseOutcome, Session};
    use crate::source::FrameSource;
    use crate::workspace::Workspace;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::sync::Mutex;
    use std::time::Duration;

    enum Action {
        Ok(Image),
        Err(LoadError),
    }

    fn image(value: f64) -> Image {
        Image::new(2, 2, [1.0, 1.0], vec![value; 4]).expect("image")
    }

    fn frame(name: &str) -> FrameRef {
        let mut frame = FrameRef::file(PathBuf::from(format!("{name}.dcm")), name.to_string(), 0.0);
        frame.columns = 64;
        frame.rows = 64;
        frame
    }

    fn catalog() -> Catalog {
        Catalog {
            series: vec![
                Series {
                    study_instance_uid: "study.1".into(),
                    series_instance_uid: "series.1".into(),
                    series_number: Some(1),
                    frames: vec![frame("s0f0"), frame("s0f1"), frame("s0f2")],
                    ..Series::default()
                },
                Series {
                    study_instance_uid: "study.1".into(),
                    series_instance_uid: "series.2".into(),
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

    fn request(
        generation: u64,
        revision: u64,
        id: u64,
        position: Position,
        name: &str,
    ) -> DecodeRequest {
        DecodeRequest {
            generation,
            assignment_revision: revision,
            id,
            position,
            source: FrameSource::File(PathBuf::from(format!("{name}.dcm"))),
            sop_instance_uid: name.to_string(),
            columns: 4,
            rows: 4,
        }
    }

    fn generous_limits() -> DecodeLimits {
        DecodeLimits::with_reserves(1024 * 1024 * 1024, 0, 0)
    }

    fn controlled_decoder() -> (FrameDecoder, Receiver<String>, Sender<Action>) {
        let (started_tx, started_rx) = mpsc::channel::<String>();
        let (release_tx, release_rx) = mpsc::channel::<Action>();
        let started_tx = Arc::new(Mutex::new(started_tx));
        let release_rx = Arc::new(Mutex::new(release_rx));
        let decoder: FrameDecoder = Arc::new(move |source, _cancel| {
            let name = match source {
                FrameSource::File(path) => path.display().to_string(),
                FrameSource::Zip(entry) => entry.name.display().to_string(),
            };
            started_tx
                .lock()
                .expect("started lock")
                .send(name)
                .expect("started receiver");
            let action = release_rx
                .lock()
                .expect("release lock")
                .recv_timeout(Duration::from_secs(2))
                .expect("release action");
            match action {
                Action::Ok(image) => Ok(image),
                Action::Err(error) => Err(error),
            }
        });
        (decoder, started_rx, release_tx)
    }

    fn recv_started(rx: &Receiver<String>) -> String {
        rx.recv_timeout(Duration::from_secs(2))
            .expect("decoder call started")
    }

    fn wake_channel() -> (Arc<dyn Fn() + Send + Sync>, Receiver<()>) {
        let (tx, rx) = mpsc::channel::<()>();
        let tx = Arc::new(Mutex::new(tx));
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _ = tx.lock().expect("wake lock").send(());
        });
        (wake, rx)
    }

    fn spawn_with_wake(
        decoder: FrameDecoder,
        limits: DecodeLimits,
    ) -> (DecodeDispatcher, Receiver<()>) {
        let (wake, rx) = wake_channel();
        let wake_for_spawn = Arc::clone(&wake);
        let dispatcher =
            DecodeDispatcher::spawn_with(move || wake_for_spawn(), decoder, limits).expect("spawn");
        (dispatcher, rx)
    }

    fn wait_wake(rx: &Receiver<()>) {
        rx.recv_timeout(Duration::from_secs(2))
            .expect("worker published a response");
    }

    fn address(place: PlaceId, request: &DecodeRequest) -> RequestAddress {
        RequestAddress {
            generation: request.generation,
            place,
            assignment_revision: request.assignment_revision,
            request_id: request.id,
            position: request.position,
        }
    }

    #[test]
    fn round_robin_keeps_b_d_pending_while_a_streams() {
        let (decoder, started, release) = controlled_decoder();
        let (dispatcher, wake) = spawn_with_wake(decoder, generous_limits());
        let pos = Position {
            series: 0,
            slice: 0,
        };
        assert!(matches!(
            dispatcher.submit(PlaceId::ONE, request(0, 1, 1, pos, "A1")),
            SubmitOutcome::Queued(_)
        ));
        assert_eq!(recv_started(&started), "A1.dcm");
        // A stream of newer A requests replaces only A's waiting slot.
        for id in 2..=6 {
            assert!(matches!(
                dispatcher.submit(PlaceId::ONE, request(0, 1, id, pos, &format!("A{id}"))),
                SubmitOutcome::Queued(_)
            ));
        }
        for (place, name) in [
            (PlaceId::TWO, "B1"),
            (PlaceId::THREE, "C1"),
            (PlaceId::FOUR, "D1"),
        ] {
            assert!(matches!(
                dispatcher.submit(place, request(0, 1, 1, pos, name)),
                SubmitOutcome::Queued(_)
            ));
        }
        // Finish A1: it was superseded by A6 and must not be published. The
        // round-robin cursor serves B, C, D before returning to A.
        release.send(Action::Ok(image(1.0))).unwrap();
        assert_eq!(recv_started(&started), "B1.dcm");
        release.send(Action::Ok(image(2.0))).unwrap();
        assert_eq!(recv_started(&started), "C1.dcm");
        release.send(Action::Ok(image(3.0))).unwrap();
        assert_eq!(recv_started(&started), "D1.dcm");
        release.send(Action::Ok(image(4.0))).unwrap();
        assert_eq!(recv_started(&started), "A6.dcm");
        // B, C and D published before A6 started; drain their notifications.
        for _ in 0..3 {
            wait_wake(&wake);
        }
        release.send(Action::Ok(image(5.0))).unwrap();
        wait_wake(&wake);
        let mut got = Vec::new();
        while let Some(response) = dispatcher.take_result() {
            got.push((response.address.place, response.address.request_id));
        }
        got.sort();
        assert_eq!(
            got,
            vec![
                (PlaceId::ONE, 6),
                (PlaceId::TWO, 1),
                (PlaceId::THREE, 1),
                (PlaceId::FOUR, 1),
            ]
        );
        // The old results and the displayed reservations are released.
        let stats = dispatcher.stats();
        assert_eq!(stats.in_flight_cpu_bytes, 0);
    }

    #[test]
    fn cancel_and_clear_one_place_keep_neighbors_and_release_reservation() {
        let (decoder, started, release) = controlled_decoder();
        let (dispatcher, wake) = spawn_with_wake(decoder, generous_limits());
        let pos = Position {
            series: 0,
            slice: 0,
        };
        dispatcher.submit(PlaceId::ONE, request(0, 1, 1, pos, "A"));
        assert_eq!(recv_started(&started), "A.dcm");
        dispatcher.submit(PlaceId::TWO, request(0, 1, 1, pos, "B"));
        dispatcher.submit(PlaceId::THREE, request(0, 1, 1, pos, "C"));
        // A pending replacement and place clear do not touch B or C.
        dispatcher.submit(PlaceId::ONE, request(0, 2, 2, pos, "A2"));
        let before = dispatcher.stats().in_flight_cpu_bytes;
        let released = dispatcher.cancel_place(PlaceId::ONE);
        assert!(released > 0);
        assert!(dispatcher.stats().in_flight_cpu_bytes < before);
        // Active A is superseded but still decoding; its result is dropped.
        release.send(Action::Ok(image(1.0))).unwrap();
        assert_eq!(recv_started(&started), "B.dcm");
        release.send(Action::Ok(image(2.0))).unwrap();
        assert_eq!(recv_started(&started), "C.dcm");
        wait_wake(&wake);
        release.send(Action::Ok(image(3.0))).unwrap();
        wait_wake(&wake);
        let mut got = Vec::new();
        while let Some(response) = dispatcher.take_result() {
            got.push(response.address.place);
        }
        got.sort();
        assert_eq!(got, vec![PlaceId::TWO, PlaceId::THREE]);
        assert_eq!(dispatcher.stats().in_flight_cpu_bytes, 0);
    }

    #[test]
    fn reverse_responses_duplicate_local_ids_and_foreign_errors_route_by_address() {
        let mut workspace = Workspace::new(9, catalog());
        for place in PlaceId::ALL {
            assert!(workspace.assign_series(place, 0));
            let _ = workspace.place_mut(place).session_mut().sync();
        }
        // All four places have the same series, slice, revision and local id 1.
        let mut responses = Vec::new();
        for place in PlaceId::ALL {
            let session = workspace.place(place).session();
            assert_eq!(session.outstanding_id(), Some(1));
            let position = session.requested_position();
            let addr = RequestAddress {
                generation: 9,
                place,
                assignment_revision: session.assignment_revision(),
                request_id: 1,
                position,
            };
            responses.push((addr, image(place.index() as f64 + 1.0)));
        }
        // Apply in reverse order: every place keeps its own pixels.
        for (addr, img) in responses.into_iter().rev() {
            let place = addr.place;
            let expected = (place.index() as f64) + 1.0;
            let outcome =
                workspace
                    .place_mut(place)
                    .handle_address_response(&addr, Ok(img), 1024, false);
            match outcome {
                ResponseOutcome::Shown { image, .. } => {
                    assert!(image.hu().iter().all(|&v| v == expected));
                }
                other => panic!("expected shown, got {other:?}"),
            }
        }
        for place in PlaceId::ALL {
            assert_eq!(
                workspace.place(place).session().shown().unwrap().position,
                Position {
                    series: 0,
                    slice: 0
                }
            );
        }

        // Foreign response with the identical local id/slice does not clear
        // the current request, shown pixels or error of another place.
        let mut pair = Workspace::new(3, catalog());
        assert!(pair.assign_series(PlaceId::ONE, 0));
        assert!(pair.assign_series(PlaceId::TWO, 0));
        let one_req = pair
            .place_mut(PlaceId::ONE)
            .session_mut()
            .sync()
            .expect("one request");
        let two_req = pair
            .place_mut(PlaceId::TWO)
            .session_mut()
            .sync()
            .expect("two request");
        let one_addr = address(PlaceId::ONE, &one_req);
        assert_eq!(one_req.id, two_req.id);
        assert_eq!(one_req.position, two_req.position);
        let foreign = pair.place_mut(PlaceId::TWO).handle_address_response(
            &one_addr,
            Ok(image(7.0)),
            1024,
            false,
        );
        assert!(matches!(foreign, ResponseOutcome::Stale));
        assert_eq!(
            pair.place(PlaceId::TWO).session().outstanding_id(),
            Some(two_req.id)
        );
        assert!(pair.place(PlaceId::TWO).session().shown().is_none());

        let two_addr = address(PlaceId::TWO, &two_req);
        let own = pair.place_mut(PlaceId::TWO).handle_address_response(
            &two_addr,
            Ok(image(2.0)),
            1024,
            false,
        );
        assert!(matches!(own, ResponseOutcome::Shown { .. }));
        assert!(pair.place_mut(PlaceId::TWO).session_mut().navigate_slice(1));
        let two_next = pair
            .place_mut(PlaceId::TWO)
            .session_mut()
            .sync()
            .expect("next slice");
        // Same revision and local id but wrong place: stale and preserves the
        // pending request and the previous shown slice.
        let wrong_place = RequestAddress {
            place: PlaceId::ONE,
            ..address(PlaceId::TWO, &two_next)
        };
        let stale = pair.place_mut(PlaceId::TWO).handle_address_response(
            &wrong_place,
            Ok(image(9.0)),
            1024,
            false,
        );
        assert!(matches!(stale, ResponseOutcome::Stale));
        assert_eq!(
            pair.place(PlaceId::TWO).session().outstanding_id(),
            Some(two_next.id)
        );
        assert_eq!(
            pair.place(PlaceId::TWO)
                .session()
                .shown()
                .unwrap()
                .position
                .slice,
            0
        );
        // Late error from the old place/request must not clear that state.
        let late_error = pair.place_mut(PlaceId::TWO).handle_address_response(
            &two_addr,
            Err(LoadError::Corrupt),
            1024,
            false,
        );
        assert!(matches!(late_error, ResponseOutcome::Stale));
        assert_eq!(
            pair.place(PlaceId::TWO).session().outstanding_id(),
            Some(two_next.id)
        );
        assert!(pair.place(PlaceId::TWO).session().shown().is_some());
    }

    #[test]
    fn a_b_a_clear_and_refill_invalidate_old_addresses_before_and_after_submit() {
        let mut workspace = Workspace::new(4, catalog());
        assert!(workspace.assign_series(PlaceId::ONE, 0));
        let request_a1 = workspace
            .place_mut(PlaceId::ONE)
            .session_mut()
            .sync()
            .expect("A request");
        // A -> B -> A before B is submitted.
        assert!(workspace.assign_series(PlaceId::ONE, 1));
        assert!(workspace.assign_series(PlaceId::ONE, 0));
        let request_a2 = workspace
            .place_mut(PlaceId::ONE)
            .session_mut()
            .sync()
            .expect("A again");
        assert_ne!(request_a1.id, request_a2.id);
        let old_addr = address(PlaceId::ONE, &request_a1);
        let stale = workspace.place_mut(PlaceId::ONE).handle_address_response(
            &old_addr,
            Ok(image(1.0)),
            1024,
            false,
        );
        assert!(matches!(stale, ResponseOutcome::Stale));
        assert_eq!(
            workspace.place(PlaceId::ONE).session().outstanding_id(),
            Some(request_a2.id)
        );
        let shown = workspace.place_mut(PlaceId::ONE).handle_address_response(
            &address(PlaceId::ONE, &request_a2),
            Ok(image(2.0)),
            1024,
            false,
        );
        assert!(matches!(shown, ResponseOutcome::Shown { .. }));

        // Clear and refill the same place/series: old revision and id are stale.
        let shown_addr = address(PlaceId::ONE, &request_a2);
        assert!(workspace.clear_place(PlaceId::ONE));
        assert!(workspace.place(PlaceId::ONE).session().shown().is_none());
        assert!(workspace.assign_series(PlaceId::ONE, 0));
        let request_refill = workspace
            .place_mut(PlaceId::ONE)
            .session_mut()
            .sync()
            .expect("refilled request");
        let refilled_addr = address(PlaceId::ONE, &request_refill);
        let stale_clear = workspace.place_mut(PlaceId::ONE).handle_address_response(
            &shown_addr,
            Ok(image(3.0)),
            1024,
            false,
        );
        assert!(matches!(stale_clear, ResponseOutcome::Stale));
        assert_eq!(
            workspace.place(PlaceId::ONE).session().outstanding_id(),
            Some(request_refill.id)
        );
        assert!(matches!(
            workspace.place_mut(PlaceId::ONE).handle_address_response(
                &refilled_addr,
                Ok(image(4.0)),
                1024,
                false
            ),
            ResponseOutcome::Shown { .. }
        ));

        // After submitting B, older A and B responses are dropped by the
        // dispatcher before publication; only latest A is decoded.
        let (decoder, started, release) = controlled_decoder();
        let (dispatcher, wake) = spawn_with_wake(decoder, generous_limits());
        let mut ws = Workspace::new(0, catalog());
        assert!(ws.assign_series(PlaceId::ONE, 0));
        let req_a = ws.place_mut(PlaceId::ONE).session_mut().sync().unwrap();
        assert!(matches!(
            dispatcher.submit(PlaceId::ONE, req_a.clone()),
            SubmitOutcome::Queued(_)
        ));
        assert_eq!(recv_started(&started), "s0f0.dcm");
        assert!(ws.assign_series(PlaceId::ONE, 1));
        let req_b = ws.place_mut(PlaceId::ONE).session_mut().sync().unwrap();
        assert!(matches!(
            dispatcher.submit(PlaceId::ONE, req_b),
            SubmitOutcome::Queued(_)
        ));
        assert!(ws.assign_series(PlaceId::ONE, 0));
        let req_a3 = ws.place_mut(PlaceId::ONE).session_mut().sync().unwrap();
        assert!(matches!(
            dispatcher.submit(PlaceId::ONE, req_a3.clone()),
            SubmitOutcome::Queued(_)
        ));
        release.send(Action::Ok(image(1.0))).unwrap();
        assert_eq!(recv_started(&started), "s0f0.dcm");
        release.send(Action::Ok(image(5.0))).unwrap();
        wait_wake(&wake);
        let response = dispatcher.take_result().expect("latest response");
        assert_eq!(response.address.request_id, req_a3.id);
        assert_eq!(
            response.address.assignment_revision,
            req_a3.assignment_revision
        );
        // Late old A error does not touch the current shown frame.
        let outcome = ws.place_mut(PlaceId::ONE).handle_address_response(
            &response.address,
            response.result.map_err(|_| LoadError::Io),
            1024,
            false,
        );
        assert!(matches!(outcome, ResponseOutcome::Shown { .. }));
        let late = ws.place_mut(PlaceId::ONE).handle_address_response(
            &address(PlaceId::ONE, &req_a),
            Err(LoadError::Corrupt),
            1024,
            false,
        );
        assert!(matches!(late, ResponseOutcome::Stale));
        assert!(ws.place(PlaceId::ONE).session().shown().is_some());
    }

    #[test]
    fn budget_boundary_overflow_cancel_and_refusal_preserve_shown_frames() {
        let pixels = 16usize;
        let inflight = in_flight_frame_cpu_bytes(pixels).unwrap();
        let base =
            THUMBNAIL_RESERVE_CPU_BYTES + MPR_TEMP_RESERVE_CPU_BYTES + DECODE_SOURCE_BUFFER_BYTES;
        let exact = base + inflight;
        let limits = DecodeLimits::with_reserves(
            exact,
            THUMBNAIL_RESERVE_CPU_BYTES,
            MPR_TEMP_RESERVE_CPU_BYTES,
        );
        let (decoder, started, release) = controlled_decoder();
        let (dispatcher, wake) = spawn_with_wake(decoder, limits);
        let pos = Position {
            series: 0,
            slice: 0,
        };
        assert!(matches!(
            dispatcher.submit(PlaceId::ONE, request(0, 1, 1, pos, "A")),
            SubmitOutcome::Queued(_)
        ));
        assert_eq!(dispatcher.stats().used_cpu_bytes, exact);
        assert_eq!(recv_started(&started), "A.dcm");
        release.send(Action::Ok(image(1.0))).unwrap();
        wait_wake(&wake);
        let response = dispatcher.take_result().expect("published result");
        assert!(matches!(response.result, Ok(_)));
        assert_eq!(dispatcher.stats().in_flight_cpu_bytes, 0);

        // One byte below the exact peak refuses the new frame without
        // touching the pending slot; cancellation releases the reservation.
        let (decoder2, _started2, _release2) = controlled_decoder();
        let short = DecodeLimits::with_reserves(
            exact - 1,
            THUMBNAIL_RESERVE_CPU_BYTES,
            MPR_TEMP_RESERVE_CPU_BYTES,
        );
        let dispatcher2 = DecodeDispatcher::spawn_with(|| {}, decoder2, short).expect("spawn");
        assert!(matches!(
            dispatcher2.submit(PlaceId::ONE, request(0, 1, 1, pos, "A")),
            SubmitOutcome::BudgetExceeded {
                required_bytes,
                budget_bytes,
                ..
            } if required_bytes == exact && budget_bytes == exact - 1
        ));
        assert_eq!(dispatcher2.pending_len(), 0);
        assert_eq!(dispatcher2.stats().used_cpu_bytes, base);
        drop(dispatcher2);

        // Refusal at submit keeps an existing displayed frame and prior result.
        let base0 = DECODE_SOURCE_BUFFER_BYTES;
        let old_pixels = 16usize;
        let new_pixels = 16usize;
        let exact_replace = base0
            + displayed_frame_cpu_bytes(old_pixels).unwrap()
            + in_flight_frame_cpu_bytes(new_pixels).unwrap();
        let (decoder3, started3, release3) = controlled_decoder();
        let limits3 = DecodeLimits::with_reserves(exact_replace, 0, 0);
        let dispatcher3 = DecodeDispatcher::spawn_with(|| {}, decoder3, limits3).unwrap();
        assert!(dispatcher3.replace_displayed(PlaceId::TWO, old_pixels));
        assert!(matches!(
            dispatcher3.submit(PlaceId::ONE, request(0, 1, 1, pos, "A")),
            SubmitOutcome::Queued(_)
        ));
        assert_eq!(dispatcher3.stats().used_cpu_bytes, exact_replace);
        assert_eq!(recv_started(&started3), "A.dcm");
        let _ = release3.send(Action::Ok(image(1.0)));
        drop(dispatcher3);

        let shown_only = base0
            + displayed_frame_cpu_bytes(old_pixels).unwrap()
            + display_staging_bytes_for_pixels(old_pixels).unwrap();
        let limits4 = DecodeLimits::with_reserves(shown_only, 0, 0);
        let (decoder4, _started4, _release4) = controlled_decoder();
        let dispatcher4 = DecodeDispatcher::spawn_with(|| {}, decoder4, limits4).unwrap();
        assert!(dispatcher4.replace_displayed(PlaceId::ONE, old_pixels));
        let before = dispatcher4.stats();
        assert!(matches!(
            dispatcher4.submit(PlaceId::ONE, request(0, 1, 1, pos, "B")),
            SubmitOutcome::BudgetExceeded { .. }
        ));
        assert_eq!(dispatcher4.stats(), before);
        assert_eq!(
            before.displayed_cpu_bytes,
            displayed_frame_cpu_bytes(old_pixels).unwrap()
        );
        assert!(before.gpu_estimate_bytes >= shown_texture_estimate_bytes(old_pixels));

        // Replacement checks old + new + staging; -1 byte keeps old pixels.
        let staging = display_staging_bytes_for_pixels(new_pixels).unwrap();
        let peak_replace = base0
            + displayed_frame_cpu_bytes(old_pixels).unwrap()
            + displayed_frame_cpu_bytes(new_pixels).unwrap()
            + staging;
        let limits5 = DecodeLimits::with_reserves(peak_replace, 0, 0);
        let (decoder5, _s5, _r5) = controlled_decoder();
        let dispatcher5 = DecodeDispatcher::spawn_with(|| {}, decoder5, limits5).unwrap();
        assert!(dispatcher5.replace_displayed(PlaceId::ONE, old_pixels));
        assert!(dispatcher5.replace_displayed(PlaceId::ONE, new_pixels));
        let limits6 = DecodeLimits::with_reserves(peak_replace - 1, 0, 0);
        let (decoder6, _s6, _r6) = controlled_decoder();
        let dispatcher6 = DecodeDispatcher::spawn_with(|| {}, decoder6, limits6).unwrap();
        assert!(dispatcher6.replace_displayed(PlaceId::ONE, old_pixels));
        let before6 = dispatcher6.stats();
        assert!(!dispatcher6.replace_displayed(PlaceId::ONE, new_pixels));
        assert_eq!(dispatcher6.stats(), before6);

        // Checked arithmetic rejects overflowing dimensions/offets.
        assert_eq!(checked_frame_pixels(usize::MAX, 2), None);
        assert_eq!(checked_frame_pixels(0, 4), None);
        assert_eq!(checked_frame_pixels(dicom::MAX_PIXELS + 1, 1), None);
        assert_eq!(in_flight_frame_cpu_bytes(usize::MAX), None);
        assert_eq!(displayed_frame_cpu_bytes(usize::MAX), None);

        // A budget refusal in the session preserves shown pixels and position.
        let mut session = Session::new(catalog());
        let initial = session.sync().expect("initial");
        let shown = session.handle_response(
            DecodeResponse {
                generation: initial.generation,
                id: initial.id,
                result: Ok(image(1.0)),
            },
            1024,
        );
        assert!(matches!(shown, ResponseOutcome::Shown { .. }));
        assert!(session.navigate_slice(1));
        let next = session.sync().expect("next");
        assert!(session.note_budget_refusal("budget"));
        assert_eq!(
            session.shown().unwrap().position,
            Position {
                series: 0,
                slice: 0
            }
        );
        assert_eq!(session.error_message(), Some("budget"));
        assert_eq!(session.outstanding_id(), None);
        assert!(session.shown().is_some());
        let late = session.handle_response(
            DecodeResponse {
                generation: next.generation,
                id: next.id,
                result: Err(LoadError::Corrupt),
            },
            1024,
        );
        assert!(matches!(late, ResponseOutcome::Stale));
        assert!(session.shown().is_some());
    }

    fn shown_texture_estimate_bytes(pixels: usize) -> usize {
        texture_estimate_bytes_for_pixels(pixels).unwrap() + THUMBNAIL_TEXTURE_ESTIMATE_BYTES
    }

    #[test]
    fn oversized_dimensions_fail_before_decode_allocation() {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_decoder = Arc::clone(&calls);
        let decoder: FrameDecoder = Arc::new(move |_source, _cancel| {
            calls_decoder.fetch_add(1, Ordering::Relaxed);
            Ok(image(0.0))
        });
        let dispatcher =
            DecodeDispatcher::spawn_with(|| {}, decoder, generous_limits()).expect("spawn");
        let mut req = request(0, 1, 1, Position::default(), "bad");
        req.columns = usize::MAX;
        req.rows = 2;
        assert!(matches!(
            dispatcher.submit(PlaceId::ONE, req),
            SubmitOutcome::Queued(_)
        ));
        let response = dispatcher.take_result().expect("immediate error");
        assert!(matches!(
            response.result,
            Err(DecodeFailure::Load(LoadError::TooLarge))
        ));
        assert_eq!(calls.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn reset_generation_drops_late_old_result_and_stop_with_full_queue_does_not_block() {
        let (decoder, started, release) = controlled_decoder();
        let (dispatcher, wake) = spawn_with_wake(decoder, generous_limits());
        let pos = Position::default();
        dispatcher.submit(PlaceId::ONE, request(0, 1, 1, pos, "old"));
        assert_eq!(recv_started(&started), "old.dcm");
        dispatcher.reset(2);
        assert_eq!(dispatcher.pending_len(), 0);
        assert_eq!(dispatcher.result_len(), 0);
        dispatcher.submit(PlaceId::TWO, request(2, 1, 1, pos, "new"));
        // Old generation is still inside the decoder: release it; its result
        // must be discarded and the new generation is served next.
        // A late error from the old generation is discarded the same way.
        release.send(Action::Err(LoadError::Corrupt)).unwrap();
        assert_eq!(recv_started(&started), "new.dcm");
        release.send(Action::Ok(image(2.0))).unwrap();
        wait_wake(&wake);
        let response = dispatcher.take_result().expect("new generation result");
        assert_eq!(response.address.generation, 2);
        assert_eq!(response.address.place, PlaceId::TWO);
        assert!(matches!(response.result, Ok(_)));
        drop(dispatcher);

        // Fill all four result slots plus pending and active work, then stop
        // the UI dispatcher with a full queue: Drop must not wait for joining.
        let (decoder, started, release) = controlled_decoder();
        let dispatcher =
            DecodeDispatcher::spawn_with(|| {}, decoder, generous_limits()).expect("spawn");
        for place in PlaceId::ALL {
            assert!(matches!(
                dispatcher.submit(
                    place,
                    request(0, 1, 1, pos, &format!("p{}", place.number()))
                ),
                SubmitOutcome::Queued(_)
            ));
        }
        for _ in 0..4 {
            let name = recv_started(&started);
            assert!(name.starts_with('p'));
            release.send(Action::Ok(image(1.0))).unwrap();
        }
        // Wait until all four p results are published before submitting q.
        // Otherwise a fast submit can overwrite the current address of the
        // last p request and correctly discard its late result.
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while dispatcher.result_len() < 4 {
            assert!(
                std::time::Instant::now() < deadline,
                "four p results published"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        for place in PlaceId::ALL {
            assert!(matches!(
                dispatcher.submit(
                    place,
                    request(0, 2, 2, pos, &format!("q{}", place.number()))
                ),
                SubmitOutcome::Queued(_)
            ));
        }
        // Wait for the next decoder call so all four results are published
        // and another request is active with the rest waiting.
        let _ = recv_started(&started);
        assert_eq!(dispatcher.result_len(), 4);
        assert!(dispatcher.pending_len() >= 2);
        drop(dispatcher);
        // Release the blocked decoder after UI stop; the detached worker
        // exits without touching dropped state and without blocking the UI.
        let _ = release.send(Action::Ok(image(3.0)));
    }
}
