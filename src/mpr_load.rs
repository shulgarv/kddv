//! Background preparation of one dense CPU volume for MPR.
//!
//! An explicit request or idle 2D warmup starts reading. One coordinator
//! (`LatestPool`) with bounded parallel decoding builds
//! at most one full volume at a time, reads frames through the existing
//! decoder (`dicom::load_source`) without extracting ZIPs to disk, and stores
//! each source slice independently in `hu_store::HuStore` (`i16`/`f32`/`f64`
//! selected per slice with bitwise roundtrip; no full `f64` volume first, no
//! per-frame `Image` collection, no 3D texture). Results, errors and progress
//! carry the study generation, series and request id so late work cannot
//! replace a newer state. The byte budget is computed by the testable policy
//! in `memory.rs` and `mpr_budget.rs` once per submitted request, including
//! compact storage, metadata, read/decode/ZIP workspace, visible planes and
//! one replacement plane; process RSS and GPU textures are outside that
//! controlled estimate.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::cancel::CancelFlag;
use crate::dicom::{self, LoadError};
use crate::frame::Image;
#[cfg(test)]
use crate::hu_store::HuFormat;
use crate::hu_store::{classify_frame, HuStoreBuilder, HuStoreError};
use crate::memory::{default_memory_source, policy_budget_bytes, MemorySource, PairBudgetInputs};
#[cfg(test)]
use crate::mpr::PlaneKind;
use crate::mpr::{MprError, MprVolume, SampledGeometry, VolumeGeometry};
use crate::mpr_budget::evaluate_pair_budget;
use crate::pool::{JobFn, LatestPool};
use crate::series::{FrameRef, Series};
use crate::session::{PairMprAddress, PairMprPlace};
use crate::slice_geometry::{SliceStack, SliceStackClass};
use crate::workspace::PlaceId;

/// Upper bound for pixels in any resulting 2D MPR plane. The planes are
/// displayed one at a time and must remain practical 2D textures/buffers.
pub use crate::mpr::MPR_MAX_PLANE_PIXELS;

const MIB_BYTES: usize = 1024 * 1024;

/// Identity of the requested series in the active study generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MprSeriesKey {
    pub generation: u64,
    pub series: usize,
}

pub use crate::mpr_budget::{plan_sampled_volume, plan_volume, BudgetStage, VolumePlan};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MprLoadError {
    Geometry(MprError),
    BudgetExceeded {
        stage: BudgetStage,
        required_bytes: usize,
        budget_bytes: usize,
    },
    Overflow,
    PlaneTooLarge,
    AllocationFailed,
    Frame(LoadError),
    FrameGeometry,
    PairInput,
}

fn mib_ceil(bytes: usize) -> usize {
    bytes / MIB_BYTES + usize::from(bytes % MIB_BYTES != 0)
}

fn mib_floor(bytes: usize) -> usize {
    bytes / MIB_BYTES
}

impl MprLoadError {
    pub fn message(self) -> String {
        match self {
            Self::Geometry(error) => error.message().to_string(),
            Self::BudgetExceeded {
                stage,
                required_bytes,
                budget_bytes,
            } => {
                let stage = match stage {
                    BudgetStage::PlaneUpdate => "обновление плоскостей".to_string(),
                    BudgetStage::Planning => "планирование, нижняя оценка".to_string(),
                    BudgetStage::BeforeRead { slice, slices } => {
                        format!("чтение среза {slice} из {slices}")
                    }
                    BudgetStage::Allocation { slice, slices } => {
                        format!("выделение под срез {slice} из {slices}")
                    }
                };
                format!(
                    "Бюджет MPR ({stage}): нужно не менее {} МиБ, бюджет {} МиБ.",
                    mib_ceil(required_bytes),
                    mib_floor(budget_bytes)
                )
            }
            Self::Overflow => "Слишком большой объём MPR.".to_string(),
            Self::PlaneTooLarge => "Слишком большой размер плоскости MPR.".to_string(),
            Self::AllocationFailed => "Не удалось выделить память для MPR.".to_string(),
            Self::Frame(error) => error.message().to_string(),
            Self::FrameGeometry => "Кадр не совпадает с геометрией серии.".to_string(),
            Self::PairInput => "Для парного MPR нужны два разных места и разные серии.".to_string(),
        }
    }
}

impl From<MprError> for MprLoadError {
    fn from(error: MprError) -> Self {
        Self::Geometry(error)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MprLoadPhase {
    Idle,
    Loading,
    Ready,
    Failed,
}

impl Default for MprLoadPhase {
    fn default() -> Self {
        Self::Idle
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MprProgressSnapshot {
    pub generation: u64,
    pub series: usize,
    pub request_id: u64,
    pub total: usize,
    pub done: usize,
    pub phase: MprLoadPhase,
}

#[derive(Clone, Copy, Debug)]
struct PairProgressInternal {
    address: PairMprAddress,
    totals: [usize; 2],
}

struct MprProgressState {
    snapshot: MprProgressSnapshot,
    pair: Option<PairProgressInternal>,
}

struct MprProgress {
    state: Mutex<MprProgressState>,
}

impl MprProgress {
    fn new() -> Self {
        Self {
            state: Mutex::new(MprProgressState {
                snapshot: MprProgressSnapshot::default(),
                pair: None,
            }),
        }
    }

    fn begin(&self, key: MprSeriesKey, request_id: u64, total: usize) {
        let mut state = self.state.lock().expect("mpr progress lock");
        state.snapshot = MprProgressSnapshot {
            generation: key.generation,
            series: key.series,
            request_id,
            total,
            done: 0,
            phase: MprLoadPhase::Loading,
        };
        state.pair = None;
    }

    fn begin_pair(&self, address: PairMprAddress, totals: [usize; 2]) {
        let mut state = self.state.lock().expect("mpr progress lock");
        let Some(total) = totals[0].checked_add(totals[1]) else {
            return;
        };
        state.snapshot = MprProgressSnapshot {
            generation: address.places[0].generation,
            series: address.places[0].series,
            request_id: address.request_id,
            total,
            done: 0,
            phase: MprLoadPhase::Loading,
        };
        state.pair = Some(PairProgressInternal { address, totals });
    }

    fn matches(&self, key: MprSeriesKey, request_id: u64) -> bool {
        let state = self.state.lock().expect("mpr progress lock");
        state.pair.is_none()
            && state.snapshot.generation == key.generation
            && state.snapshot.series == key.series
            && state.snapshot.request_id == request_id
    }

    fn matches_pair(&self, address: &PairMprAddress) -> bool {
        let state = self.state.lock().expect("mpr progress lock");
        state.snapshot.request_id == address.request_id
            && state.pair.is_some_and(|pair| pair.address == *address)
    }

    fn advance(&self, key: MprSeriesKey, request_id: u64, done: usize) -> bool {
        let mut state = self.state.lock().expect("mpr progress lock");
        if state.pair.is_some() {
            return false;
        }
        let snapshot = &mut state.snapshot;
        if snapshot.generation != key.generation
            || snapshot.series != key.series
            || snapshot.request_id != request_id
            || snapshot.phase != MprLoadPhase::Loading
            || done > snapshot.total
            || done <= snapshot.done
        {
            return false;
        }
        snapshot.done = done;
        true
    }

    fn advance_pair(&self, address: &PairMprAddress, done: [usize; 2]) -> bool {
        let mut state = self.state.lock().expect("mpr progress lock");
        let Some(pair) = state.pair else {
            return false;
        };
        if pair.address != *address
            || state.snapshot.request_id != address.request_id
            || state.snapshot.phase != MprLoadPhase::Loading
            || done[0] > pair.totals[0]
            || done[1] > pair.totals[1]
        {
            return false;
        }
        let Some(total_done) = done[0].checked_add(done[1]) else {
            return false;
        };
        if total_done > state.snapshot.total || total_done <= state.snapshot.done {
            return false;
        }
        state.snapshot.done = total_done;
        true
    }

    fn finish(&self, key: MprSeriesKey, request_id: u64, phase: MprLoadPhase) {
        let mut state = self.state.lock().expect("mpr progress lock");
        if state.pair.is_some() {
            return;
        }
        let snapshot = &mut state.snapshot;
        if snapshot.generation != key.generation
            || snapshot.series != key.series
            || snapshot.request_id != request_id
            || snapshot.phase != MprLoadPhase::Loading
        {
            return;
        }
        snapshot.phase = phase;
        if phase == MprLoadPhase::Ready {
            snapshot.done = snapshot.total;
        }
    }

    fn finish_pair(&self, address: &PairMprAddress, phase: MprLoadPhase) {
        let mut state = self.state.lock().expect("mpr progress lock");
        if !state.pair.is_some_and(|pair| pair.address == *address)
            || state.snapshot.request_id != address.request_id
            || state.snapshot.phase != MprLoadPhase::Loading
        {
            return;
        }
        state.snapshot.phase = phase;
        if phase == MprLoadPhase::Ready {
            state.snapshot.done = state.snapshot.total;
        }
    }

    fn reset_idle(&self) {
        let mut state = self.state.lock().expect("mpr progress lock");
        state.snapshot = MprProgressSnapshot {
            phase: MprLoadPhase::Idle,
            ..MprProgressSnapshot::default()
        };
        state.pair = None;
    }

    fn snapshot(&self) -> MprProgressSnapshot {
        self.state.lock().expect("mpr progress lock").snapshot
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MprOutcome {
    pub budget_bytes: usize,
    pub key: MprSeriesKey,
    pub request_id: u64,
    pub result: Result<Arc<MprVolume>, MprLoadError>,
}

/// One place and series of a linked pair MPR load request.
#[derive(Clone, Debug)]
pub struct PairMprSeries {
    pub place: PlaceId,
    pub key: MprSeriesKey,
    pub series: Series,
}

/// Shared session reservations supplied with an explicit pair request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PairMprReservation {
    /// Bytes already held outside the pair: hidden places, shown frames,
    /// thumbnail caches/workers, in-flight decodes and other MPR caches.
    pub occupied_bytes: usize,
    /// Old MPR panes retained while both dates are prepared (zero on entry).
    pub retained_panel_bytes: usize,
}

/// A pair failure always names the place that failed and its MPR reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PairMprError {
    pub place: PlaceId,
    pub error: MprLoadError,
}

impl PairMprError {
    pub fn message(self) -> String {
        format!(
            "Пара MPR, место {}: {}",
            self.place.number(),
            self.error.message()
        )
    }
}

/// Both volumes of a linked pair published together; there is no half-pair
/// success value.
#[derive(Clone, Debug, PartialEq)]
pub struct PairMprOutcome {
    pub address: PairMprAddress,
    pub budget_bytes: usize,
    pub result: Result<[Arc<MprVolume>; 2], PairMprError>,
}

/// Result of either a single-series or a linked-pair MPR request.
#[derive(Clone, Debug, PartialEq)]
pub enum MprLoaderOutcome {
    Single(MprOutcome),
    Pair(PairMprOutcome),
}

#[derive(Clone, Debug)]
struct MprRequest {
    key: MprSeriesKey,
    request_id: u64,
    series: Series,
    budget_bytes: usize,
    defer_until: Arc<Mutex<Option<std::time::Instant>>>,
}

#[derive(Clone, Debug)]
struct PairMprRequest {
    address: PairMprAddress,
    places: [PairMprSeries; 2],
    /// Total policy/test budget before subtracting `occupied_bytes`.
    budget_bytes: usize,
    occupied_bytes: usize,
    retained_panel_bytes: usize,
}

impl PairMprRequest {
    fn available_budget(&self) -> usize {
        self.budget_bytes.saturating_sub(self.occupied_bytes)
    }
}

#[derive(Clone, Debug)]
struct MprBuildResult {
    budget_bytes: usize,
    key: MprSeriesKey,
    request_id: u64,
    result: Result<Arc<MprVolume>, MprLoadError>,
}

#[derive(Clone, Debug)]
struct PairMprBuildResult {
    address: PairMprAddress,
    budget_bytes: usize,
    result: Result<[Arc<MprVolume>; 2], PairMprError>,
}

#[derive(Clone, Debug)]
enum MprJobRequest {
    Single(MprRequest),
    Pair(PairMprRequest),
}

#[derive(Clone, Debug)]
enum MprJobResult {
    Single(MprBuildResult),
    Pair(PairMprBuildResult),
}

struct CachedVolume {
    key: MprSeriesKey,
    volume: Arc<MprVolume>,
}

#[derive(Default)]
struct MprCache {
    volumes: Vec<CachedVolume>,
}

impl MprCache {
    fn clear(&mut self) {
        self.volumes.clear();
    }

    fn find(&self, key: MprSeriesKey) -> Option<Arc<MprVolume>> {
        self.volumes
            .iter()
            .find(|cached| cached.key == key)
            .map(|cached| Arc::clone(&cached.volume))
    }

    fn exact_pair(&self, keys: [MprSeriesKey; 2]) -> Option<[Arc<MprVolume>; 2]> {
        if self.volumes.len() != 2 {
            return None;
        }
        Some([self.find(keys[0])?, self.find(keys[1])?])
    }

    fn has_exact_pair(&self, keys: [MprSeriesKey; 2]) -> bool {
        self.volumes.len() == 2
            && self.volumes.iter().any(|cached| cached.key == keys[0])
            && self.volumes.iter().any(|cached| cached.key == keys[1])
    }

    fn store_single(&mut self, key: MprSeriesKey, volume: Arc<MprVolume>) {
        self.volumes.clear();
        self.volumes.push(CachedVolume { key, volume });
    }

    fn store_pair(&mut self, keys: [MprSeriesKey; 2], volumes: &[Arc<MprVolume>; 2]) {
        self.volumes.clear();
        for (key, volume) in keys.into_iter().zip(volumes.iter()) {
            self.volumes.push(CachedVolume {
                key,
                volume: Arc::clone(volume),
            });
        }
    }
}

fn series_key(place: PairMprPlace) -> MprSeriesKey {
    MprSeriesKey {
        generation: place.generation,
        series: place.series,
    }
}

/// Injectable frame reader. The default reads through `dicom::load_source`,
/// which handles both ordinary files and ZIP entries without extraction.
pub type FrameReader =
    Arc<dyn Fn(&FrameRef, &CancelFlag) -> Result<Image, LoadError> + Send + Sync>;

fn default_reader() -> FrameReader {
    Arc::new(|frame: &FrameRef, _cancel: &CancelFlag| dicom::load_source(&frame.source))
}

/// Bounded background loader for single-series or linked-pair MPR volumes.
/// One worker and one cache; a newer request cancels the previous one.
pub struct MprLoader {
    pool: LatestPool<MprJobRequest, MprJobResult>,
    progress: Arc<MprProgress>,
    cache: Arc<Mutex<MprCache>>,
    pending: Mutex<Option<MprLoaderOutcome>>,
    memory: MemorySource,
    defer_until: Arc<Mutex<Option<std::time::Instant>>>,
    next_id: AtomicU64,
}

impl MprLoader {
    pub fn spawn(wake: impl Fn() + Send + Sync + 'static) -> Option<Self> {
        Self::spawn_with_resources("kddv-mpr", wake, default_reader(), default_memory_source())
    }

    pub fn spawn_with_reader(
        prefix: &str,
        wake: impl Fn() + Send + Sync + 'static,
        reader: FrameReader,
    ) -> Option<Self> {
        Self::spawn_with_resources(prefix, wake, reader, default_memory_source())
    }

    /// Spawn with injectable frame decoding and memory resource estimates.
    /// The memory source is queried only on an explicit submit, never on
    /// motion or progress polling.
    pub fn spawn_with_resources(
        prefix: &str,
        wake: impl Fn() + Send + Sync + 'static,
        reader: FrameReader,
        memory: MemorySource,
    ) -> Option<Self> {
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        let progress = Arc::new(MprProgress::new());
        let cache = Arc::new(Mutex::new(MprCache::default()));
        let job_progress = Arc::clone(&progress);
        let job_cache = Arc::clone(&cache);
        let job_wake = Arc::clone(&wake);
        let job: JobFn<MprJobRequest, MprJobResult> =
            Arc::new(move |request, cancel| match request {
                MprJobRequest::Single(request) => {
                    let key = request.key;
                    let request_id = request.request_id;
                    if cancel.is_cancelled() {
                        return None;
                    }
                    // A ready volume for the same generation and series is
                    // reused without reading any frame again.
                    let cached = {
                        let guard = job_cache.lock().expect("mpr cache lock");
                        guard.find(key)
                    };
                    if let Some(volume) = cached {
                        job_progress.finish(key, request_id, MprLoadPhase::Ready);
                        (job_wake)();
                        return Some(MprJobResult::Single(MprBuildResult {
                            key,
                            request_id,
                            budget_bytes: request.budget_bytes,
                            result: Ok(volume),
                        }));
                    }
                    if !job_progress.matches(key, request_id) {
                        return None;
                    }
                    let result = build_volume(
                        request,
                        reader.as_ref(),
                        job_progress.as_ref(),
                        job_wake.as_ref(),
                        cancel,
                    );
                    let Some(result) = result else {
                        return None;
                    };
                    if cancel.is_cancelled() {
                        return None;
                    }
                    if let Ok(volume) = &result {
                        let mut guard = job_cache.lock().expect("mpr cache lock");
                        if cancel.is_cancelled() {
                            return None;
                        }
                        guard.store_single(key, Arc::clone(volume));
                    }
                    let phase = if result.is_ok() {
                        MprLoadPhase::Ready
                    } else {
                        MprLoadPhase::Failed
                    };
                    job_progress.finish(key, request_id, phase);
                    (job_wake)();
                    Some(MprJobResult::Single(MprBuildResult {
                        budget_bytes: request.budget_bytes,
                        key,
                        request_id,
                        result,
                    }))
                }
                MprJobRequest::Pair(request) => {
                    let address = request.address;
                    let keys = [series_key(address.places[0]), series_key(address.places[1])];
                    if cancel.is_cancelled() {
                        return None;
                    }
                    let cached = job_cache.lock().expect("mpr cache lock").exact_pair(keys);
                    if let Some(volumes) = cached {
                        job_progress.finish_pair(&address, MprLoadPhase::Ready);
                        (job_wake)();
                        return Some(MprJobResult::Pair(PairMprBuildResult {
                            address,
                            budget_bytes: request.available_budget(),
                            result: Ok(volumes),
                        }));
                    }
                    if !job_progress.matches_pair(&address) {
                        return None;
                    }
                    let result = build_pair(
                        request,
                        reader.as_ref(),
                        job_progress.as_ref(),
                        job_wake.as_ref(),
                        cancel,
                    );
                    let Some(result) = result else {
                        return None;
                    };
                    if cancel.is_cancelled() {
                        return None;
                    }
                    match &result {
                        Ok(volumes) => {
                            let mut guard = job_cache.lock().expect("mpr cache lock");
                            guard.store_pair(keys, volumes);
                        }
                        Err(_) => {
                            job_cache.lock().expect("mpr cache lock").clear();
                        }
                    }
                    let phase = if result.is_ok() {
                        MprLoadPhase::Ready
                    } else {
                        MprLoadPhase::Failed
                    };
                    job_progress.finish_pair(&address, phase);
                    (job_wake)();
                    Some(MprJobResult::Pair(PairMprBuildResult {
                        address,
                        budget_bytes: request.available_budget(),
                        result,
                    }))
                }
            });
        let pool_wake = Arc::clone(&wake);
        LatestPool::spawn(prefix, 1, move || pool_wake(), job).map(|pool| Self {
            pool,
            progress,
            cache,
            pending: Mutex::new(None),
            memory,
            defer_until: Arc::default(),
            next_id: AtomicU64::new(0),
        })
    }

    /// Request preparation for an explicit series in the active generation.
    /// The resource snapshot and policy budget are evaluated once here.
    /// A cached volume is kept only for the same key; a changed series or study
    /// drops the previous volume before the new request is queued.
    pub fn submit(&self, key: MprSeriesKey, series: Series) -> u64 {
        self.submit_with_reserve(key, series, 0)
    }

    /// Request preparation while already-reserved shared CPU allocations
    /// (hidden 2D places, shown frames, thumbnails and in-flight decodes) keep
    /// their bytes. The resource snapshot is still taken once per request.
    pub fn submit_with_reserve(
        &self,
        key: MprSeriesKey,
        series: Series,
        reserved_bytes: usize,
    ) -> u64 {
        let snapshot = self.memory.as_ref()();
        let budget_bytes = policy_budget_bytes(snapshot).saturating_sub(reserved_bytes);
        self.submit_with_budget(key, series, budget_bytes)
    }

    pub fn submit_with_budget(
        &self,
        key: MprSeriesKey,
        series: Series,
        budget_bytes: usize,
    ) -> u64 {
        let request_id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        {
            let mut guard = self.cache.lock().expect("mpr cache lock");
            guard.volumes.retain(|cached| cached.key == key);
        }
        *self.pending.lock().expect("mpr pending lock") = None;
        self.defer_warmup(false);
        self.progress.begin(key, request_id, series.frames.len());
        self.pool.submit(
            request_id,
            MprJobRequest::Single(MprRequest {
                key,
                request_id,
                series,
                budget_bytes,
                defer_until: Arc::clone(&self.defer_until),
            }),
        );
        request_id
    }

    /// Paired request with shared session reservations; the resource snapshot
    /// is taken once per explicit request.
    pub fn submit_pair_with_reservation(
        &self,
        places: [PairMprSeries; 2],
        reservation: PairMprReservation,
    ) -> Result<PairMprAddress, MprLoadError> {
        let snapshot = self.memory.as_ref()();
        let budget_bytes = policy_budget_bytes(snapshot);
        self.submit_pair_with_budget_and_reservation(places, budget_bytes, reservation)
    }

    pub fn submit_pair_with_budget(
        &self,
        places: [PairMprSeries; 2],
        budget_bytes: usize,
    ) -> Result<PairMprAddress, MprLoadError> {
        self.submit_pair_with_budget_and_reservation(
            places,
            budget_bytes,
            PairMprReservation::default(),
        )
    }

    pub fn submit_pair_with_budget_and_reservation(
        &self,
        mut places: [PairMprSeries; 2],
        budget_bytes: usize,
        reservation: PairMprReservation,
    ) -> Result<PairMprAddress, MprLoadError> {
        if places[0].place == places[1].place || places[0].key == places[1].key {
            return Err(MprLoadError::PairInput);
        }
        if places[0].place > places[1].place {
            places.swap(0, 1);
        }
        let request_id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let address = PairMprAddress::new(
            request_id,
            [
                PairMprPlace {
                    place: places[0].place,
                    generation: places[0].key.generation,
                    series: places[0].key.series,
                },
                PairMprPlace {
                    place: places[1].place,
                    generation: places[1].key.generation,
                    series: places[1].key.series,
                },
            ],
        )
        .ok_or(MprLoadError::PairInput)?;
        let keys = [places[0].key, places[1].key];
        {
            let mut guard = self.cache.lock().expect("mpr cache lock");
            if !guard.has_exact_pair(keys) {
                guard.clear();
            }
        }
        *self.pending.lock().expect("mpr pending lock") = None;
        let totals = [places[0].series.frames.len(), places[1].series.frames.len()];
        self.progress.begin_pair(address, totals);
        self.pool.submit(
            request_id,
            MprJobRequest::Pair(PairMprRequest {
                address,
                places,
                budget_bytes,
                occupied_bytes: reservation.occupied_bytes,
                retained_panel_bytes: reservation.retained_panel_bytes,
            }),
        );
        Ok(address)
    }

    /// Cancel active/pending work and clear the current progress. A cancelled
    /// build publishes neither a partial volume nor an error.
    pub fn cancel(&self) {
        let reset_id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        self.pool.reset(reset_id);
        *self.pending.lock().expect("mpr pending lock") = None;
        self.progress.reset_idle();
    }

    /// Yield to active 2D interaction between slices. A short lease avoids
    /// blocking a worker indefinitely if no further UI frame arrives.
    pub fn defer_warmup(&self, busy: bool) {
        *self.defer_until.lock().expect("warmup deadline") =
            busy.then(|| std::time::Instant::now() + std::time::Duration::from_millis(250));
    }

    pub fn progress(&self) -> MprProgressSnapshot {
        self.progress.snapshot()
    }

    fn take_any_outcome(&self) -> Option<MprLoaderOutcome> {
        let mut pending = self.pending.lock().expect("mpr pending lock");
        if let Some(outcome) = pending.take() {
            return Some(outcome);
        }
        let (request_id, result) = self.pool.take_result()?;
        match result {
            MprJobResult::Single(result) => {
                if result.request_id != request_id {
                    return None;
                }
                Some(MprLoaderOutcome::Single(MprOutcome {
                    budget_bytes: result.budget_bytes,
                    key: result.key,
                    request_id: result.request_id,
                    result: result.result,
                }))
            }
            MprJobResult::Pair(result) => {
                if result.address.request_id != request_id {
                    return None;
                }
                Some(MprLoaderOutcome::Pair(PairMprOutcome {
                    address: result.address,
                    budget_bytes: result.budget_bytes,
                    result: result.result,
                }))
            }
        }
    }

    pub fn take_outcome(&self) -> Option<MprLoaderOutcome> {
        self.take_any_outcome()
    }

    pub fn take_result(&self) -> Option<MprOutcome> {
        let outcome = self.take_any_outcome()?;
        match outcome {
            MprLoaderOutcome::Single(outcome) => Some(outcome),
            MprLoaderOutcome::Pair(outcome) => {
                *self.pending.lock().expect("mpr pending lock") =
                    Some(MprLoaderOutcome::Pair(outcome));
                None
            }
        }
    }

    pub fn take_pair_result(&self) -> Option<PairMprOutcome> {
        let outcome = self.take_any_outcome()?;
        match outcome {
            MprLoaderOutcome::Pair(outcome) => Some(outcome),
            MprLoaderOutcome::Single(outcome) => {
                *self.pending.lock().expect("mpr pending lock") =
                    Some(MprLoaderOutcome::Single(outcome));
                None
            }
        }
    }

    /// Free cached volumes explicitly (study/series change or shutdown).
    pub fn clear_cache(&self) {
        self.cache.lock().expect("mpr cache lock").clear();
    }

    /// True when the cache currently holds a volume for this exact key.
    pub fn has_cached_volume(&self, key: MprSeriesKey) -> bool {
        self.cache
            .lock()
            .expect("mpr cache lock")
            .volumes
            .iter()
            .any(|cached| cached.key == key)
    }

    #[cfg(test)]
    fn cached_volume_for_test(&self, key: MprSeriesKey) -> Option<Arc<MprVolume>> {
        self.cache.lock().expect("mpr cache lock").find(key)
    }
}

mod build;

pub use build::validate_mpr_series;
use build::{build_pair, build_volume};

#[cfg(test)]
mod tests;
