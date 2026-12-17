//! Background preparation of one dense CPU volume for MPR.
//!
//! Only an explicit request starts reading; the first 2D frame and ordinary
//! scrolling never touch this module. One bounded worker (`LatestPool`) builds
//! at most one full volume at a time, reads frames through the existing
//! decoder (`dicom::load_source`) without extracting ZIPs to disk, and stores
//! each source slice independently in `hu_store::HuStore` (`i16`/`f32`/`f64`
//! selected per slice with bitwise roundtrip; no full `f64` volume first, no
//! per-frame `Image` collection, no 3D texture). Results, errors and progress
//! carry the study generation, series and request id so late work cannot
//! replace a newer state. The byte budget is computed by the testable policy
//! in `memory.rs` once per explicit request, including compact storage,
//! metadata, read/decode/ZIP workspace, visible planes and one replacement
//! plane; process RSS and GPU textures are outside that controlled estimate.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::cancel::CancelFlag;
use crate::dicom::{self, LoadError};
use crate::frame::{CoverageMask, Image};
use crate::hu_store::{
    classify_frame, metadata_bytes as hu_metadata_bytes, HuFormat, HuStoreBuilder, HuStoreError,
};
use crate::memory::{default_memory_source, policy_budget_bytes, MemorySource};
use crate::mpr::{MprError, MprVolume, PlaneKind, VolumeGeometry};
use crate::pool::{JobFn, LatestPool};
use crate::series::{FrameRef, Series};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BudgetStage {
    /// Lower-bound check before any frame is read.
    Planning,
    /// Check before reading the next frame buffer.
    BeforeRead { slice: usize, slices: usize },
    /// Check before allocating compact storage for the next frame.
    Allocation { slice: usize, slices: usize },
}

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
        }
    }
}

impl From<MprError> for MprLoadError {
    fn from(error: MprError) -> Self {
        Self::Geometry(error)
    }
}

/// Checked memory and plane plan calculated before any allocation or read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VolumePlan {
    pub voxels: usize,
    pub frame_pixels: usize,
    /// Lower bound for compact HU data (i16) plus per-slice metadata.
    pub min_volume_bytes: usize,
    /// Per-slice metadata reserved up front for the whole volume.
    pub metadata_bytes: usize,
    /// Sum of all three visible plane HU buffers (`f64`) plus one-bit
    /// coverage masks (triptych worst case).
    pub plane_bytes: usize,
    /// One extra replacement plane while a panel is synchronized, including
    /// its coverage mask.
    pub replacement_bytes: usize,
    /// `plane_bytes + replacement_bytes`.
    pub plane_peak_bytes: usize,
    /// Temporary source/decoded frame workspace for one frame.
    pub temporary_bytes: usize,
    /// Lower bound for controlled peak allocation before reading any frame.
    pub min_peak_bytes: usize,
    /// Pixels in axial, sagittal and coronal planes.
    pub plane_pixels: [usize; 3],
}

/// Validate dimensions, plane sizes, checked arithmetic and the named budget.
/// `dicom::MAX_FILE_BYTES` bounds the temporary source/ZIP buffer of one frame;
/// `frame_bytes` bounds the decoded slice. Visible planes and one replacement
/// plane are included as controlled CPU allocations; process RSS and GPU
/// textures are not. The estimate is a lower bound: actual compact storage is
/// checked per frame during build.
/// Nothing is allocated here.
pub fn plan_volume(
    geometry: &VolumeGeometry,
    budget_bytes: usize,
) -> Result<VolumePlan, MprLoadError> {
    let [columns, rows, slices] = geometry.dimensions;
    if columns == 0 || rows == 0 || slices == 0 {
        return Err(MprLoadError::Geometry(MprError::IncompatibleGeometry));
    }
    let frame_pixels = columns.checked_mul(rows).ok_or(MprLoadError::Overflow)?;
    let voxels = frame_pixels
        .checked_mul(slices)
        .ok_or(MprLoadError::Overflow)?;
    let frame_bytes = frame_pixels
        .checked_mul(std::mem::size_of::<f64>())
        .ok_or(MprLoadError::Overflow)?;
    let min_data_bytes = voxels
        .checked_mul(HuFormat::I16.bytes_per_value())
        .ok_or(MprLoadError::Overflow)?;
    let metadata_bytes = hu_metadata_bytes(slices).ok_or(MprLoadError::Overflow)?;
    let min_volume_bytes = min_data_bytes
        .checked_add(metadata_bytes)
        .ok_or(MprLoadError::Overflow)?;
    let source_buffer =
        usize::try_from(dicom::MAX_FILE_BYTES).map_err(|_| MprLoadError::Overflow)?;
    let temporary_bytes = frame_bytes
        .checked_add(source_buffer)
        .ok_or(MprLoadError::Overflow)?;
    let mut plane_pixels = [0usize; 3];
    for (slot, kind) in [PlaneKind::Axial, PlaneKind::Sagittal, PlaneKind::Coronal]
        .into_iter()
        .enumerate()
    {
        let plane = geometry
            .plane_geometry(kind, 0)
            .ok_or(MprLoadError::Geometry(MprError::OutOfRange))?;
        let pixels = plane
            .columns
            .checked_mul(plane.rows)
            .ok_or(MprLoadError::Overflow)?;
        if pixels == 0 || pixels > MPR_MAX_PLANE_PIXELS {
            return Err(MprLoadError::PlaneTooLarge);
        }
        plane_sizes(&plane); // checked 2D sizes stay valid
        plane_pixels[slot] = pixels;
    }
    let max_plane_pixels = plane_pixels.iter().copied().max().unwrap_or(0);
    let plane_bytes = plane_pixels.iter().try_fold(0usize, |sum, &pixels| {
        plane_storage_bytes(pixels)
            .and_then(|bytes| sum.checked_add(bytes))
            .ok_or(MprLoadError::Overflow)
    })?;
    let replacement_bytes = plane_storage_bytes(max_plane_pixels).ok_or(MprLoadError::Overflow)?;
    let plane_peak_bytes = plane_bytes
        .checked_add(replacement_bytes)
        .ok_or(MprLoadError::Overflow)?;
    let peak_working_bytes = temporary_bytes.max(plane_peak_bytes);
    let min_peak_bytes = min_volume_bytes
        .checked_add(peak_working_bytes)
        .ok_or(MprLoadError::Overflow)?;
    if min_peak_bytes > budget_bytes {
        return Err(MprLoadError::BudgetExceeded {
            stage: BudgetStage::Planning,
            required_bytes: min_peak_bytes,
            budget_bytes,
        });
    }
    Ok(VolumePlan {
        voxels,
        frame_pixels,
        min_volume_bytes,
        metadata_bytes,
        plane_bytes,
        replacement_bytes,
        plane_peak_bytes,
        temporary_bytes,
        min_peak_bytes,
        plane_pixels,
    })
}

fn plane_sizes(plane: &crate::mpr::PlaneGeometry) -> (usize, usize) {
    (plane.columns, plane.rows)
}

/// One visible plane's controlled storage: `f64` HU slots plus its one-bit
/// coverage mask, matching `frame::Image::bytes_used` worst case.
fn plane_storage_bytes(pixels: usize) -> Option<usize> {
    let hu_bytes = pixels.checked_mul(std::mem::size_of::<f64>())?;
    let mask_bytes = CoverageMask::bytes_for(pixels)?;
    hu_bytes.checked_add(mask_bytes)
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

struct MprProgress {
    state: Mutex<MprProgressSnapshot>,
}

impl MprProgress {
    fn new() -> Self {
        Self {
            state: Mutex::new(MprProgressSnapshot::default()),
        }
    }

    fn begin(&self, key: MprSeriesKey, request_id: u64, total: usize) {
        *self.state.lock().expect("mpr progress lock") = MprProgressSnapshot {
            generation: key.generation,
            series: key.series,
            request_id,
            total,
            done: 0,
            phase: MprLoadPhase::Loading,
        };
    }

    fn matches(&self, key: MprSeriesKey, request_id: u64) -> bool {
        let state = self.state.lock().expect("mpr progress lock");
        state.generation == key.generation
            && state.series == key.series
            && state.request_id == request_id
    }

    fn advance(&self, key: MprSeriesKey, request_id: u64, done: usize) -> bool {
        let mut state = self.state.lock().expect("mpr progress lock");
        if state.generation != key.generation
            || state.series != key.series
            || state.request_id != request_id
            || state.phase != MprLoadPhase::Loading
            || done > state.total
            || done <= state.done
        {
            return false;
        }
        state.done = done;
        true
    }

    fn finish(&self, key: MprSeriesKey, request_id: u64, phase: MprLoadPhase) {
        let mut state = self.state.lock().expect("mpr progress lock");
        if state.generation != key.generation
            || state.series != key.series
            || state.request_id != request_id
            || state.phase != MprLoadPhase::Loading
        {
            return;
        }
        state.phase = phase;
        if phase == MprLoadPhase::Ready {
            state.done = state.total;
        }
    }

    fn reset_idle(&self) {
        let mut state = self.state.lock().expect("mpr progress lock");
        *state = MprProgressSnapshot {
            phase: MprLoadPhase::Idle,
            ..MprProgressSnapshot::default()
        };
    }

    fn snapshot(&self) -> MprProgressSnapshot {
        *self.state.lock().expect("mpr progress lock")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MprOutcome {
    pub key: MprSeriesKey,
    pub request_id: u64,
    pub result: Result<Arc<MprVolume>, MprLoadError>,
}

#[derive(Clone, Debug)]
struct MprRequest {
    key: MprSeriesKey,
    request_id: u64,
    series: Series,
    budget_bytes: usize,
}

#[derive(Clone, Debug)]
struct MprBuildResult {
    key: MprSeriesKey,
    request_id: u64,
    result: Result<Arc<MprVolume>, MprLoadError>,
}

struct CachedVolume {
    key: MprSeriesKey,
    volume: Arc<MprVolume>,
}

/// Injectable frame reader. The default reads through `dicom::load_source`,
/// which handles both ordinary files and ZIP entries without extraction.
pub type FrameReader =
    Arc<dyn Fn(&FrameRef, &CancelFlag) -> Result<Image, LoadError> + Send + Sync>;

fn default_reader() -> FrameReader {
    Arc::new(|frame: &FrameRef, _cancel: &CancelFlag| dicom::load_source(&frame.source))
}

/// Bounded background loader for one MPR volume per requested series.
pub struct MprLoader {
    pool: LatestPool<MprRequest, MprBuildResult>,
    progress: Arc<MprProgress>,
    cache: Arc<Mutex<Option<CachedVolume>>>,
    memory: MemorySource,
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
    /// The memory source is queried only on an explicit `submit`, never on
    /// motion or progress polling.
    pub fn spawn_with_resources(
        prefix: &str,
        wake: impl Fn() + Send + Sync + 'static,
        reader: FrameReader,
        memory: MemorySource,
    ) -> Option<Self> {
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        let progress = Arc::new(MprProgress::new());
        let cache = Arc::new(Mutex::new(None));
        let job_progress = Arc::clone(&progress);
        let job_cache = Arc::clone(&cache);
        let job_wake = Arc::clone(&wake);
        let job: JobFn<MprRequest, MprBuildResult> = Arc::new(move |request, cancel| {
            let key = request.key;
            let request_id = request.request_id;
            if cancel.is_cancelled() {
                return None;
            }
            // A ready volume for the same generation and series is reused
            // without reading any frame again.
            let cached = {
                let guard = job_cache.lock().expect("mpr cache lock");
                guard
                    .as_ref()
                    .filter(|cached: &&CachedVolume| cached.key == key)
                    .map(|cached| Arc::clone(&cached.volume))
            };
            if let Some(volume) = cached {
                job_progress.finish(key, request_id, MprLoadPhase::Ready);
                (job_wake)();
                return Some(MprBuildResult {
                    key,
                    request_id,
                    result: Ok(volume),
                });
            }
            if !job_progress.matches(key, request_id) {
                return None;
            }
            let result = build_volume(
                &request,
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
                *guard = Some(CachedVolume {
                    key,
                    volume: Arc::clone(volume),
                });
            }
            let phase = if result.is_ok() {
                MprLoadPhase::Ready
            } else {
                MprLoadPhase::Failed
            };
            job_progress.finish(key, request_id, phase);
            (job_wake)();
            Some(MprBuildResult {
                key,
                request_id,
                result,
            })
        });
        let pool_wake = Arc::clone(&wake);
        LatestPool::spawn(prefix, 1, move || pool_wake(), job).map(|pool| Self {
            pool,
            progress,
            cache,
            memory,
            next_id: AtomicU64::new(0),
        })
    }

    /// Request preparation for an explicit series in the active generation.
    /// The resource snapshot and policy budget are evaluated once here.
    /// A cached volume is kept only for the same key; a changed series or study
    /// drops the previous volume before the new request is queued.
    pub fn submit(&self, key: MprSeriesKey, series: Series) -> u64 {
        let snapshot = self.memory.as_ref()();
        let budget_bytes = policy_budget_bytes(snapshot);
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
            if guard.as_ref().is_some_and(|cached| cached.key != key) {
                *guard = None;
            }
        }
        self.progress.begin(key, request_id, series.frames.len());
        self.pool.submit(
            request_id,
            MprRequest {
                key,
                request_id,
                series,
                budget_bytes,
            },
        );
        request_id
    }

    /// Cancel active/pending work and clear the current progress. A cancelled
    /// build publishes neither a partial volume nor an error.
    pub fn cancel(&self) {
        let reset_id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        self.pool.reset(reset_id);
        self.progress.reset_idle();
    }

    pub fn progress(&self) -> MprProgressSnapshot {
        self.progress.snapshot()
    }

    pub fn take_result(&self) -> Option<MprOutcome> {
        let (request_id, result) = self.pool.take_result()?;
        if result.request_id != request_id {
            return None;
        }
        Some(MprOutcome {
            key: result.key,
            request_id: result.request_id,
            result: result.result,
        })
    }

    /// Free the cached volume explicitly (study/series change or shutdown).
    pub fn clear_cache(&self) {
        *self.cache.lock().expect("mpr cache lock") = None;
    }

    /// True when the cache currently holds a volume for this exact key.
    pub fn has_cached_volume(&self, key: MprSeriesKey) -> bool {
        self.cache
            .lock()
            .expect("mpr cache lock")
            .as_ref()
            .is_some_and(|cached| cached.key == key)
    }

    #[cfg(test)]
    fn cached_volume_for_test(&self, key: MprSeriesKey) -> Option<Arc<MprVolume>> {
        self.cache
            .lock()
            .expect("mpr cache lock")
            .as_ref()
            .filter(|cached| cached.key == key)
            .map(|cached| Arc::clone(&cached.volume))
    }
}

/// Build one dense volume without publishing anything. `None` means
/// cancellation between frames or before publication.
fn build_volume(
    request: &MprRequest,
    reader: &(dyn Fn(&FrameRef, &CancelFlag) -> Result<Image, LoadError> + Send + Sync),
    progress: &MprProgress,
    wake: &(dyn Fn() + Send + Sync),
    cancel: &CancelFlag,
) -> Option<Result<Arc<MprVolume>, MprLoadError>> {
    let geometry = match VolumeGeometry::from_series(&request.series) {
        Ok(geometry) => geometry,
        Err(error) => return Some(Err(MprLoadError::Geometry(error))),
    };
    let plan = match plan_volume(&geometry, request.budget_bytes) {
        Ok(plan) => plan,
        Err(error) => return Some(Err(error)),
    };
    if cancel.is_cancelled() {
        return None;
    }
    let mut store = match HuStoreBuilder::new(geometry.dimensions) {
        Ok(store) => store,
        Err(HuStoreError::AllocationFailed) => return Some(Err(MprLoadError::AllocationFailed)),
        Err(HuStoreError::Geometry) => return Some(Err(MprLoadError::FrameGeometry)),
    };
    if cancel.is_cancelled() {
        return None;
    }
    let [columns, rows, slices] = geometry.dimensions;
    let temporary_bytes = plan.temporary_bytes;
    let peak_working_bytes = temporary_bytes.max(plan.plane_peak_bytes);
    for (index, frame) in request.series.frames.iter().enumerate() {
        if cancel.is_cancelled() {
            return None;
        }
        let pre_read = match store.bytes_used().checked_add(temporary_bytes) {
            Some(bytes) => bytes,
            None => return Some(Err(MprLoadError::Overflow)),
        };
        if pre_read > request.budget_bytes {
            return Some(Err(MprLoadError::BudgetExceeded {
                stage: BudgetStage::BeforeRead {
                    slice: index + 1,
                    slices,
                },
                required_bytes: pre_read,
                budget_bytes: request.budget_bytes,
            }));
        }
        let image = match reader(frame, cancel) {
            Ok(image) => image,
            Err(error) => return Some(Err(MprLoadError::Frame(error))),
        };
        if cancel.is_cancelled() {
            return None;
        }
        if image.columns() != columns
            || image.rows() != rows
            || image.hu().len() != plan.frame_pixels
            || (image.pixel_spacing()[0] - frame.pixel_spacing[0]).abs() > 1e-4
            || (image.pixel_spacing()[1] - frame.pixel_spacing[1]).abs() > 1e-4
        {
            return Some(Err(MprLoadError::FrameGeometry));
        }
        let format = classify_frame(image.hu());
        let frame_storage_bytes = match format.encoded_bytes(image.hu().len()) {
            Some(bytes) => bytes,
            None => return Some(Err(MprLoadError::Overflow)),
        };
        let allocation_peak = match store
            .bytes_used()
            .checked_add(frame_storage_bytes)
            .and_then(|bytes| bytes.checked_add(peak_working_bytes))
        {
            Some(bytes) => bytes,
            None => return Some(Err(MprLoadError::Overflow)),
        };
        if allocation_peak > request.budget_bytes {
            return Some(Err(MprLoadError::BudgetExceeded {
                stage: BudgetStage::Allocation {
                    slice: index + 1,
                    slices,
                },
                required_bytes: allocation_peak,
                budget_bytes: request.budget_bytes,
            }));
        }
        match store.push_frame(image.hu()) {
            Ok(pushed) => debug_assert_eq!(pushed, format),
            Err(HuStoreError::AllocationFailed) => {
                return Some(Err(MprLoadError::AllocationFailed))
            }
            Err(HuStoreError::Geometry) => return Some(Err(MprLoadError::FrameGeometry)),
        }
        if progress.advance(request.key, request.request_id, index + 1) {
            wake();
        }
    }
    if cancel.is_cancelled() {
        return None;
    }
    if store.frame_count() != slices {
        return Some(Err(MprLoadError::FrameGeometry));
    }
    let volume = match MprVolume::from_store(geometry, store.finish()) {
        Some(volume) => volume,
        None => return Some(Err(MprLoadError::FrameGeometry)),
    };
    Some(Ok(Arc::new(volume)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::Image;
    use crate::memory::{MemorySnapshot, MemorySource, FALLBACK_BUDGET_BYTES};
    use crate::source::FrameSource;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering as AtomicOrdering};
    use std::sync::Condvar;
    use std::time::{Duration, Instant};

    fn fallback_budget() -> usize {
        usize::try_from(FALLBACK_BUDGET_BYTES).unwrap_or(usize::MAX)
    }

    fn wait_for<F: FnMut() -> bool>(mut condition: F) {
        for _ in 0..1000 {
            if condition() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("condition was not reached in time");
    }

    fn test_series(prefix: &str, dimensions: [usize; 3]) -> Series {
        let [columns, rows, slices] = dimensions;
        let orientation = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let frames = (0..slices)
            .map(|z| FrameRef {
                path: PathBuf::from(format!("{prefix}-{z}.dcm")),
                source: FrameSource::File(PathBuf::from(format!("{prefix}-{z}.dcm"))),
                sop_instance_uid: format!("{prefix}.{z}"),
                instance_number: Some(z as i64 + 1),
                projection_mm: z as f64,
                position: [0.0, 0.0, z as f64],
                orientation,
                pixel_spacing: [1.0, 1.0],
                rows,
                columns,
            })
            .collect();
        Series {
            study_instance_uid: "study".to_string(),
            series_instance_uid: format!("series-{prefix}"),
            series_number: Some(1),
            frames,
        }
    }

    fn synthetic_image(dimensions: [usize; 3], frame_index: usize) -> Image {
        let [columns, rows, _] = dimensions;
        let mut hu = Vec::with_capacity(columns * rows);
        for y in 0..rows {
            for x in 0..columns {
                hu.push(100.0 * frame_index as f64 + 10.0 * y as f64 + x as f64 + 0.25);
            }
        }
        Image::new(columns, rows, [1.0, 1.0], hu).expect("valid image")
    }

    fn counting_reader(
        dimensions: [usize; 3],
        counter: Arc<AtomicUsize>,
        fail_on: usize,
    ) -> FrameReader {
        Arc::new(move |frame, _cancel| {
            let index = counter.fetch_add(1, AtomicOrdering::SeqCst);
            // Frame index derived from the file name suffix in the stub.
            let z = frame
                .path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .and_then(|stem| stem.rsplit('-').next())
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(index);
            if z == fail_on {
                return Err(LoadError::Corrupt);
            }
            Ok(synthetic_image(dimensions, z))
        })
    }

    fn outcome_timeout(loader: &MprLoader) -> MprOutcome {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(outcome) = loader.take_result() {
                return outcome;
            }
            assert!(Instant::now() < deadline, "no MPR outcome in time");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn fixed_memory_snapshot(bytes: u64, calls: Arc<AtomicUsize>) -> MemorySource {
        Arc::new(move || {
            calls.fetch_add(1, AtomicOrdering::SeqCst);
            MemorySnapshot {
                available_bytes: Some(bytes),
                cgroup_headroom_bytes: None,
                process_headroom_bytes: None,
            }
        })
    }

    fn volume_fingerprint(volume: &MprVolume) -> (Vec<Option<HuFormat>>, usize, Vec<u64>) {
        let [columns, rows, slices] = volume.geometry.dimensions;
        let mut bits = Vec::with_capacity(columns * rows * slices);
        for z in 0..slices {
            for y in 0..rows {
                for x in 0..columns {
                    bits.push(volume.hu_at_index([x, y, z]).unwrap().to_bits());
                }
            }
        }
        (
            (0..slices).map(|z| volume.frame_format(z)).collect(),
            volume.bytes_used(),
            bits,
        )
    }

    #[test]
    fn no_build_without_request_and_success_progress_cache_reuse() {
        let reads = Arc::new(AtomicUsize::new(0));
        let wake = Arc::new(AtomicUsize::new(0));
        let wake_counter = Arc::clone(&wake);
        let loader = MprLoader::spawn_with_reader(
            "kddv-test-mpr-idle",
            move || {
                wake_counter.fetch_add(1, AtomicOrdering::SeqCst);
            },
            counting_reader([4, 3, 2], Arc::clone(&reads), usize::MAX),
        )
        .expect("spawn loader");
        assert_eq!(reads.load(AtomicOrdering::SeqCst), 0);
        assert_eq!(loader.progress().phase, MprLoadPhase::Idle);
        assert!(loader.take_result().is_none());

        let key = MprSeriesKey {
            generation: 7,
            series: 0,
        };
        loader.submit(key, test_series("s", [4, 3, 2]));
        let outcome = outcome_timeout(&loader);
        assert_eq!(outcome.key, key);
        assert_eq!(outcome.request_id, 1);
        let volume = outcome.result.expect("volume");
        assert_eq!(volume.geometry.dimensions, [4, 3, 2]);
        assert_eq!(volume.voxel_count(), Some(4 * 3 * 2));
        assert_eq!(volume.frame_format(0), Some(HuFormat::F32));
        assert_eq!(volume.frame_format(1), Some(HuFormat::F32));
        let bits = |x: usize, y: usize, z: usize| volume.hu_at_index([x, y, z]).unwrap().to_bits();
        assert_eq!(bits(0, 0, 0), 0.25_f64.to_bits());
        assert_eq!(bits(1, 0, 0), 1.25_f64.to_bits());
        assert_eq!(bits(1, 0, 1), 101.25_f64.to_bits());
        assert_eq!(volume.data_bytes(), 4 * 3 * 2 * 4);
        assert_eq!(
            volume.metadata_bytes(),
            crate::hu_store::metadata_bytes(2).unwrap()
        );
        assert_eq!(reads.load(AtomicOrdering::SeqCst), 2);
        let progress = loader.progress();
        assert_eq!(progress.phase, MprLoadPhase::Ready);
        assert_eq!((progress.total, progress.done), (2, 2));
        assert_eq!(
            (progress.generation, progress.series, progress.request_id),
            (7, 0, 1)
        );
        assert!(wake.load(AtomicOrdering::SeqCst) >= 2);
        assert!(loader.has_cached_volume(key));

        // Repeating the same request after warmup reuses the volume and does
        // not read any frame again.
        loader.submit(key, test_series("s", [4, 3, 2]));
        let outcome = outcome_timeout(&loader);
        assert_eq!(outcome.request_id, 2);
        assert!(outcome.result.is_ok());
        assert_eq!(reads.load(AtomicOrdering::SeqCst), 2);
        assert_eq!(loader.progress().phase, MprLoadPhase::Ready);
        assert_eq!(loader.progress().done, 2);
        assert_eq!(loader.progress().request_id, 2);
    }

    #[test]
    fn budget_overflow_plane_limit_and_allocation_happen_before_any_read() {
        let reads = Arc::new(AtomicUsize::new(0));
        let loader = MprLoader::spawn_with_reader(
            "kddv-test-mpr-budget",
            || {},
            counting_reader([4, 3, 2], Arc::clone(&reads), usize::MAX),
        )
        .unwrap();
        let key = MprSeriesKey {
            generation: 1,
            series: 0,
        };
        // Tiny budget rejects before reading a frame.
        loader.submit_with_budget(key, test_series("b", [4, 3, 2]), 1024);
        let outcome = outcome_timeout(&loader);
        match outcome.result.unwrap_err() {
            MprLoadError::BudgetExceeded {
                stage,
                required_bytes,
                budget_bytes,
            } => {
                assert_eq!(stage, BudgetStage::Planning);
                assert_eq!(budget_bytes, 1024);
                assert!(required_bytes > budget_bytes);
                let message = MprLoadError::BudgetExceeded {
                    stage,
                    required_bytes,
                    budget_bytes,
                }
                .message();
                assert!(message.contains("нужно не менее"));
                assert!(message.contains("бюджет 0 МиБ"));
            }
            other => panic!("unexpected error: {other:?}"),
        }
        assert_eq!(reads.load(AtomicOrdering::SeqCst), 0);
        assert_eq!(loader.progress().phase, MprLoadPhase::Failed);

        // Dimension multiplication overflow is rejected without allocation or
        // reading, even with a huge budget.
        let huge = Series {
            study_instance_uid: "study".to_string(),
            series_instance_uid: "huge".to_string(),
            series_number: Some(1),
            frames: (0..2)
                .map(|z| FrameRef {
                    path: PathBuf::from(format!("h-{z}.dcm")),
                    source: FrameSource::File(PathBuf::from(format!("h-{z}.dcm"))),
                    sop_instance_uid: format!("h.{z}"),
                    instance_number: None,
                    projection_mm: z as f64,
                    position: [0.0, 0.0, z as f64],
                    orientation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
                    pixel_spacing: [1.0, 1.0],
                    rows: 2,
                    columns: usize::MAX / 2,
                })
                .collect(),
        };
        loader.submit_with_budget(
            MprSeriesKey {
                generation: 2,
                series: 0,
            },
            huge,
            usize::MAX,
        );
        let outcome = outcome_timeout(&loader);
        assert_eq!(outcome.result.unwrap_err(), MprLoadError::Overflow);
        assert_eq!(reads.load(AtomicOrdering::SeqCst), 0);

        // Plane pixel limit uses checked sizes before reading as well.
        let plane_geometry = VolumeGeometry {
            origin: [0.0; 3],
            axis_x: [1.0, 0.0, 0.0],
            axis_y: [0.0, 1.0, 0.0],
            axis_z: [0.0, 0.0, 1.0],
            spacing_mm: [1.0, 1.0, 1.0],
            dimensions: [1, 1, MPR_MAX_PLANE_PIXELS + 1],
            source_orientation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            source_positions: Vec::new(),
            oblique: false,
            tilt_deg: 0.0,
        };
        assert_eq!(
            plan_volume(&plane_geometry, usize::MAX).unwrap_err(),
            MprLoadError::PlaneTooLarge
        );

        // 512x512x341 example fits the named 1 GiB estimate.
        let example = VolumeGeometry {
            origin: [0.0; 3],
            axis_x: [1.0, 0.0, 0.0],
            axis_y: [0.0, 1.0, 0.0],
            axis_z: [0.0, 0.0, 1.0],
            spacing_mm: [1.0, 1.0, 1.0],
            dimensions: [512, 512, 341],
            source_orientation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            source_positions: Vec::new(),
            oblique: false,
            tilt_deg: 0.0,
        };
        let plan = plan_volume(&example, fallback_budget()).unwrap();
        assert_eq!(plan.voxels, 89_391_104);
        let metadata = crate::hu_store::metadata_bytes(341).unwrap();
        assert_eq!(plan.metadata_bytes, metadata);
        assert_eq!(plan.min_volume_bytes, 89_391_104 * 2 + metadata);
        assert_eq!(
            plan.temporary_bytes,
            512 * 512 * 8 + usize::try_from(dicom::MAX_FILE_BYTES).unwrap()
        );
        assert_eq!(plan.plane_pixels, [262_144, 174_592, 174_592]);
        let plane_sum: usize = plan.plane_pixels.iter().sum();
        let max_plane = *plan.plane_pixels.iter().max().unwrap();
        let mask_sum: usize = plan
            .plane_pixels
            .iter()
            .map(|&pixels| CoverageMask::bytes_for(pixels).unwrap())
            .sum();
        let max_mask = CoverageMask::bytes_for(max_plane).unwrap();
        assert!(max_mask > 0);
        assert_eq!(plan.plane_bytes, plane_sum * 8 + mask_sum);
        assert_eq!(plan.replacement_bytes, max_plane * 8 + max_mask);
        assert_eq!(
            plan.plane_peak_bytes,
            plan.plane_bytes + plan.replacement_bytes
        );
        assert_eq!(
            plan.min_peak_bytes,
            plan.min_volume_bytes + plan.temporary_bytes.max(plan.plane_peak_bytes)
        );
        assert_eq!(
            plan.min_peak_bytes,
            plan.min_volume_bytes + plan.temporary_bytes
        );
        assert!(plan.min_volume_bytes < 89_391_104 * 8);
        assert!(plan.min_peak_bytes <= fallback_budget());
        match plan_volume(&example, plan.min_peak_bytes - 1).unwrap_err() {
            MprLoadError::BudgetExceeded {
                stage,
                required_bytes,
                budget_bytes,
            } => {
                assert_eq!(stage, BudgetStage::Planning);
                assert_eq!(required_bytes, plan.min_peak_bytes);
                assert_eq!(budget_bytes, plan.min_peak_bytes - 1);
            }
            other => panic!("unexpected error: {other:?}"),
        }

        // A large axial plane makes the display/replacement stage dominate
        // the per-frame workspace; planning must use the larger value.
        let large_plane = VolumeGeometry {
            dimensions: [3906, 3906, 1],
            ..example
        };
        let large_plan = plan_volume(&large_plane, usize::MAX).unwrap();
        assert!(large_plan.plane_peak_bytes > large_plan.temporary_bytes);
        assert_eq!(
            large_plan.min_peak_bytes,
            large_plan.min_volume_bytes + large_plan.plane_peak_bytes
        );
    }

    #[test]
    fn n11e_compact_mixed_frames_refine_budget_before_each_allocation() {
        let frames = Arc::new(vec![
            vec![-32768.0, 32767.0, -1000.0, 40.0],
            vec![-0.0, 0.5, 32768.0, -1.5],
            vec![0.1, 1.0, f64::from_bits(1.0_f64.to_bits() + 1), -0.0],
        ]);
        let reads = Arc::new(AtomicUsize::new(0));
        let reader_frames = Arc::clone(&frames);
        let reader_reads = Arc::clone(&reads);
        let reader: FrameReader = Arc::new(move |frame, _cancel| {
            reader_reads.fetch_add(1, AtomicOrdering::SeqCst);
            let z = frame
                .path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .and_then(|stem| stem.rsplit('-').next())
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(0);
            Ok(Image::new(2, 2, [1.0, 1.0], reader_frames[z].clone()).unwrap())
        });
        let loader = MprLoader::spawn_with_reader("kddv-test-n11e-budget", || {}, reader).unwrap();
        let key = MprSeriesKey {
            generation: 1,
            series: 0,
        };
        let series = test_series("mix", [2, 2, 3]);
        let geometry = VolumeGeometry::from_series(&series).unwrap();
        let plan = plan_volume(&geometry, fallback_budget()).unwrap();
        let metadata = crate::hu_store::metadata_bytes(3).unwrap();
        assert_eq!(plan.metadata_bytes, metadata);
        let before_last = metadata + 4 * 2 + 4 * 4;
        let peak_working = plan.temporary_bytes.max(plan.plane_peak_bytes);
        let required_peak = before_last + 4 * 8 + peak_working;
        assert!(required_peak > plan.min_peak_bytes);

        loader.submit_with_budget(key, series.clone(), required_peak - 1);
        let outcome = outcome_timeout(&loader);
        match outcome.result.unwrap_err() {
            MprLoadError::BudgetExceeded {
                stage,
                required_bytes,
                budget_bytes,
            } => {
                assert_eq!(
                    stage,
                    BudgetStage::Allocation {
                        slice: 3,
                        slices: 3
                    }
                );
                assert_eq!(required_bytes, required_peak);
                assert_eq!(budget_bytes, required_peak - 1);
            }
            other => panic!("unexpected error: {other:?}"),
        }
        assert_eq!(reads.load(AtomicOrdering::SeqCst), 3);
        assert!(!loader.has_cached_volume(key));
        assert_eq!(loader.progress().phase, MprLoadPhase::Failed);

        loader.submit_with_budget(key, series, required_peak);
        let outcome = outcome_timeout(&loader);
        let volume = outcome.result.expect("volume");
        assert_eq!(reads.load(AtomicOrdering::SeqCst), 6);
        assert_eq!(volume.frame_format(0), Some(HuFormat::I16));
        assert_eq!(volume.frame_format(1), Some(HuFormat::F32));
        assert_eq!(volume.frame_format(2), Some(HuFormat::F64));
        assert_eq!(volume.data_bytes(), 4 * 2 + 4 * 4 + 4 * 8);
        assert_eq!(volume.metadata_bytes(), metadata);
        for (z, frame) in frames.iter().enumerate() {
            for (local, expected) in frame.iter().enumerate() {
                let x = local % 2;
                let y = local / 2;
                assert_eq!(
                    volume.hu_at_index([x, y, z]).unwrap().to_bits(),
                    expected.to_bits(),
                    "z={z} local={local}"
                );
            }
        }
    }

    #[test]
    fn n11f_budget_and_allocation_messages_differ_and_name_stage() {
        let planning = MprLoadError::BudgetExceeded {
            stage: BudgetStage::Planning,
            required_bytes: 2 * 1024 * 1024,
            budget_bytes: 1024 * 1024,
        };
        assert_eq!(
            planning.message(),
            "Бюджет MPR (планирование, нижняя оценка): нужно не менее 2 МиБ, бюджет 1 МиБ."
        );
        let before = MprLoadError::BudgetExceeded {
            stage: BudgetStage::BeforeRead {
                slice: 2,
                slices: 4,
            },
            required_bytes: 1,
            budget_bytes: 0,
        }
        .message();
        assert!(before.contains("чтение среза 2 из 4"));
        assert!(before.contains("нужно не менее 1 МиБ, бюджет 0 МиБ"));
        let allocation = MprLoadError::AllocationFailed.message();
        assert!(allocation.contains("выделить"));
        assert_ne!(allocation, planning.message());
    }

    #[test]
    fn n11f_policy_sequence_a_b_a_releases_old_and_reopens_after_b_error() {
        let fail_b = Arc::new(AtomicBool::new(true));
        let reader_fail_b = Arc::clone(&fail_b);
        let reader: FrameReader = Arc::new(move |frame, _cancel| {
            let name = frame
                .path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            let z = name
                .rsplit('-')
                .next()
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0);
            if name.starts_with('B') && z == 1 && reader_fail_b.load(AtomicOrdering::SeqCst) {
                return Err(LoadError::Corrupt);
            }
            Ok(synthetic_image([4, 3, 2], z))
        });
        let memory_calls = Arc::new(AtomicUsize::new(0));
        let memory = fixed_memory_snapshot(2 * 1024 * 1024 * 1024, Arc::clone(&memory_calls));
        let loader =
            MprLoader::spawn_with_resources("kddv-test-n11f-policy", || {}, reader, memory)
                .unwrap();

        let key_a1 = MprSeriesKey {
            generation: 1,
            series: 0,
        };
        loader.submit(key_a1, test_series("A", [4, 3, 2]));
        let outcome = outcome_timeout(&loader);
        let volume_a = outcome.result.expect("A volume");
        let weak_a = Arc::downgrade(&volume_a);
        let fingerprint_a = volume_fingerprint(&volume_a);
        drop(volume_a);
        assert!(
            weak_a.upgrade().is_some(),
            "cache must own A until replaced"
        );
        assert_eq!(memory_calls.load(AtomicOrdering::SeqCst), 1);

        // B fails mid-way; A's cached volume must be released before B starts.
        let key_b = MprSeriesKey {
            generation: 2,
            series: 0,
        };
        loader.submit(key_b, test_series("B", [4, 3, 2]));
        let outcome = outcome_timeout(&loader);
        assert_eq!(
            outcome.result.unwrap_err(),
            MprLoadError::Frame(LoadError::Corrupt)
        );
        assert!(!loader.has_cached_volume(key_b));
        assert!(weak_a.upgrade().is_none());

        // Error B does not prevent reopening A with the same available budget.
        let key_a2 = MprSeriesKey {
            generation: 3,
            series: 0,
        };
        loader.submit(key_a2, test_series("A", [4, 3, 2]));
        let outcome = outcome_timeout(&loader);
        let volume_a2 = outcome.result.expect("A reopened");
        let weak_a2 = Arc::downgrade(&volume_a2);
        assert_eq!(volume_fingerprint(&volume_a2), fingerprint_a);
        drop(volume_a2);
        assert_eq!(memory_calls.load(AtomicOrdering::SeqCst), 3);

        // Successful A -> B -> A keeps the same result and releases each old
        // cached volume when the key changes.
        fail_b.store(false, AtomicOrdering::SeqCst);
        let key_b2 = MprSeriesKey {
            generation: 4,
            series: 0,
        };
        loader.submit(key_b2, test_series("B", [4, 3, 2]));
        let outcome = outcome_timeout(&loader);
        let volume_b = outcome.result.expect("B volume");
        let weak_b = Arc::downgrade(&volume_b);
        drop(volume_b);
        assert!(weak_a2.upgrade().is_none());
        let key_a3 = MprSeriesKey {
            generation: 5,
            series: 0,
        };
        loader.submit(key_a3, test_series("A", [4, 3, 2]));
        let outcome = outcome_timeout(&loader);
        let volume_a3 = outcome.result.expect("A again");
        assert_eq!(volume_fingerprint(&volume_a3), fingerprint_a);
        assert!(weak_b.upgrade().is_none());
        assert_eq!(memory_calls.load(AtomicOrdering::SeqCst), 5);
    }

    #[test]
    fn n11f_unread_result_is_dropped_on_new_series_without_poll() {
        let reads = Arc::new(AtomicUsize::new(0));
        let loader = MprLoader::spawn_with_resources(
            "kddv-test-n11f-unread",
            || {},
            counting_reader([3, 2, 2], Arc::clone(&reads), usize::MAX),
            Arc::new(|| MemorySnapshot::default()),
        )
        .unwrap();
        let key_a = MprSeriesKey {
            generation: 1,
            series: 0,
        };
        loader.submit(key_a, test_series("A", [3, 2, 2]));
        wait_for(|| loader.has_cached_volume(key_a));
        let volume = loader
            .cached_volume_for_test(key_a)
            .expect("cached A volume");
        let weak_a = Arc::downgrade(&volume);
        drop(volume);
        assert!(weak_a.upgrade().is_some());

        // Do not take_result: B must clear both the cache and the unread
        // result slot holding A's Arc.
        let key_b = MprSeriesKey {
            generation: 2,
            series: 0,
        };
        loader.submit(key_b, test_series("B", [3, 2, 2]));
        wait_for(|| weak_a.upgrade().is_none());
        let outcome = outcome_timeout(&loader);
        assert_eq!(outcome.key, key_b);
        assert!(outcome.result.is_ok());
        assert!(!loader.has_cached_volume(key_a));
        assert!(loader.has_cached_volume(key_b));
    }

    #[test]
    fn frame_error_midway_returns_failure_without_partial_volume_or_cache() {
        let reads = Arc::new(AtomicUsize::new(0));
        let loader = MprLoader::spawn_with_reader(
            "kddv-test-mpr-mid",
            || {},
            counting_reader([3, 2, 3], Arc::clone(&reads), 1),
        )
        .unwrap();
        let key = MprSeriesKey {
            generation: 3,
            series: 4,
        };
        loader.submit(key, test_series("mid", [3, 2, 3]));
        let outcome = outcome_timeout(&loader);
        assert_eq!(outcome.key, key);
        assert_eq!(
            outcome.result.unwrap_err(),
            MprLoadError::Frame(LoadError::Corrupt)
        );
        assert_eq!(reads.load(AtomicOrdering::SeqCst), 2);
        let progress = loader.progress();
        assert_eq!(progress.phase, MprLoadPhase::Failed);
        assert_eq!(progress.done, 1);
        assert_eq!(progress.total, 3);
        assert!(!loader.has_cached_volume(key));
        assert!(loader.take_result().is_none());

        // Retrying after the error reads the series again, not a partial cache.
        loader.submit(key, test_series("mid", [3, 2, 3]));
        let outcome = outcome_timeout(&loader);
        assert!(outcome.result.is_err());
        assert_eq!(reads.load(AtomicOrdering::SeqCst), 4);
    }

    #[test]
    fn frame_geometry_mismatch_is_rejected_without_publishing_volume() {
        let reader: FrameReader = Arc::new(|frame, _cancel| {
            let z = frame
                .path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| s.rsplit('-').next())
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0);
            // Wrong spacing in the decoded image.
            Ok(Image::new(4, 3, [2.0, 1.0], vec![0.0; 12 * (z + 1)]).unwrap())
        });
        let loader = MprLoader::spawn_with_reader("kddv-test-mpr-geom", || {}, reader).unwrap();
        loader.submit(
            MprSeriesKey {
                generation: 1,
                series: 0,
            },
            test_series("g", [4, 3, 2]),
        );
        let outcome = outcome_timeout(&loader);
        assert_eq!(outcome.result.unwrap_err(), MprLoadError::FrameGeometry);
        assert_eq!(loader.progress().phase, MprLoadPhase::Failed);
    }

    #[test]
    fn cancel_between_frames_and_before_publication_returns_none() {
        // Block on the second frame until cancel is observed; a cancelled
        // build must publish no result and no error.
        struct Gate {
            reached: (Mutex<bool>, Condvar),
            release: (Mutex<bool>, Condvar),
            cancelled_seen: AtomicUsize,
        }
        let gate = Arc::new(Gate {
            reached: (Mutex::new(false), Condvar::new()),
            release: (Mutex::new(false), Condvar::new()),
            cancelled_seen: AtomicUsize::new(0),
        });
        let gate_reader = Arc::clone(&gate);
        let reader: FrameReader = Arc::new(move |frame, cancel| {
            let z = frame
                .path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| s.rsplit('-').next())
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0);
            if z == 1 {
                {
                    let mut reached = gate_reader.reached.0.lock().unwrap();
                    *reached = true;
                    gate_reader.reached.1.notify_all();
                }
                let mut release = gate_reader.release.0.lock().unwrap();
                while !*release && !cancel.is_cancelled() {
                    release = gate_reader.release.1.wait(release).unwrap();
                }
                if cancel.is_cancelled() {
                    gate_reader
                        .cancelled_seen
                        .fetch_add(1, AtomicOrdering::SeqCst);
                    return Err(LoadError::Io);
                }
            }
            Ok(synthetic_image([4, 3, 2], z))
        });
        let loader = MprLoader::spawn_with_reader("kddv-test-mpr-cancel", || {}, reader).unwrap();
        let key = MprSeriesKey {
            generation: 1,
            series: 0,
        };
        loader.submit(key, test_series("c", [4, 3, 2]));
        wait_for(|| *gate.reached.0.lock().unwrap());
        loader.cancel();
        *gate.release.0.lock().unwrap() = true;
        gate.release.1.notify_all();
        wait_for(|| gate.cancelled_seen.load(AtomicOrdering::SeqCst) == 1);
        std::thread::sleep(Duration::from_millis(50));
        assert!(loader.take_result().is_none());
        assert_eq!(loader.progress().phase, MprLoadPhase::Idle);
        assert!(!loader.has_cached_volume(key));
    }

    #[test]
    fn late_success_or_error_from_old_request_cannot_replace_new_request() {
        for late_error in [false, true] {
            struct Gate {
                started: (Mutex<bool>, Condvar),
                release: (Mutex<bool>, Condvar),
            }
            let gate = Arc::new(Gate {
                started: (Mutex::new(false), Condvar::new()),
                release: (Mutex::new(false), Condvar::new()),
            });
            let gate_reader = Arc::clone(&gate);
            let reader: FrameReader = Arc::new(move |frame, _cancel| {
                let name = frame
                    .path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("");
                if name.starts_with("A-") {
                    {
                        let mut started = gate_reader.started.0.lock().unwrap();
                        *started = true;
                        gate_reader.started.1.notify_all();
                    }
                    let mut release = gate_reader.release.0.lock().unwrap();
                    while !*release {
                        release = gate_reader.release.1.wait(release).unwrap();
                    }
                    if late_error {
                        return Err(LoadError::Corrupt);
                    }
                }
                let z = name
                    .rsplit('-')
                    .next()
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(0);
                Ok(synthetic_image([4, 3, 2], z))
            });
            let loader = MprLoader::spawn_with_reader("kddv-test-mpr-late", || {}, reader).unwrap();
            let key_a = MprSeriesKey {
                generation: 1,
                series: 0,
            };
            let key_b = MprSeriesKey {
                generation: 1,
                series: 1,
            };
            loader.submit(key_a, test_series("A", [4, 3, 2]));
            wait_for(|| *gate.started.0.lock().unwrap());
            let request_b = loader.submit(key_b, test_series("B", [4, 3, 2]));
            assert_eq!(loader.progress().generation, key_b.generation);
            assert_eq!(loader.progress().series, key_b.series);
            assert_eq!(loader.progress().request_id, request_b);
            *gate.release.0.lock().unwrap() = true;
            gate.release.1.notify_all();
            let outcome = outcome_timeout(&loader);
            assert_eq!(outcome.key, key_b);
            assert_eq!(outcome.request_id, request_b);
            assert!(outcome.result.is_ok(), "late error={late_error}");
            std::thread::sleep(Duration::from_millis(80));
            assert!(loader.take_result().is_none());
            assert!(loader.has_cached_volume(key_b));
            assert!(!loader.has_cached_volume(key_a));
            assert_eq!(loader.progress().series, key_b.series);
            assert_eq!(loader.progress().phase, MprLoadPhase::Ready);
        }
    }

    #[test]
    fn cancel_a_then_b_uses_latest_bounded_request_and_ignores_a() {
        let reads_a = Arc::new(AtomicUsize::new(0));
        let reads_b = Arc::new(AtomicUsize::new(0));
        let started_a = Arc::clone(&reads_a);
        let read_next = counting_reader([3, 3, 2], Arc::clone(&reads_b), usize::MAX);
        let reader: FrameReader = Arc::new(move |frame, cancel| {
            // Hold A in flight: two consecutive submits alone can let A finish first.
            if frame.sop_instance_uid.starts_with("A.") {
                started_a.fetch_add(1, AtomicOrdering::SeqCst);
                wait_for(|| cancel.is_cancelled());
                return Ok(synthetic_image([3, 3, 2], 0));
            }
            read_next(frame, cancel)
        });
        let loader = MprLoader::spawn_with_reader("kddv-test-mpr-ab", || {}, reader).unwrap();
        let key_a = MprSeriesKey {
            generation: 1,
            series: 0,
        };
        let key_b = MprSeriesKey {
            generation: 1,
            series: 1,
        };
        loader.submit(key_a, test_series("A", [3, 3, 2]));
        wait_for(|| reads_a.load(AtomicOrdering::SeqCst) == 1);
        let request_b = loader.submit(key_b, test_series("B", [3, 3, 2]));
        let outcome = outcome_timeout(&loader);
        assert_eq!(outcome.key, key_b);
        assert_eq!(outcome.request_id, request_b);
        assert!(outcome.result.is_ok());
        assert_eq!(reads_a.load(AtomicOrdering::SeqCst), 1);
        assert_eq!(reads_b.load(AtomicOrdering::SeqCst), 2);
        assert!(loader.take_result().is_none());
        assert!(!loader.has_cached_volume(key_a));
        assert!(loader.has_cached_volume(key_b));
        // Changing the study generation frees the old cached volume.
        let key_new = MprSeriesKey {
            generation: 2,
            series: 1,
        };
        loader.submit(key_new, test_series("N", [3, 3, 2]));
        let outcome = outcome_timeout(&loader);
        assert!(outcome.result.is_ok());
        assert!(!loader.has_cached_volume(key_b));
        assert!(loader.has_cached_volume(key_new));
    }

    #[test]
    #[ignore = "needs synthetic fixtures: set KDDV_N04_FIXTURES to the fixture root"]
    fn external_folder_and_zip_give_the_same_volume_for_both_series() {
        use crate::series::index_directory;
        let root = std::env::var_os("KDDV_N04_FIXTURES").expect("KDDV_N04_FIXTURES is not set");
        let root = PathBuf::from(root);
        let loader = MprLoader::spawn(|| {}).expect("spawn loader");
        let mut request = 0u64;
        for (name, archive) in [
            ("mpr-superior", "superior.zip"),
            ("mpr-inferior", "inferior.zip"),
        ] {
            let folder_catalog = index_directory(&root.join(name)).expect("index folder");
            let zip_catalog = crate::zip::index_archive(&root.join(archive)).expect("index zip");
            assert_eq!(folder_catalog.skipped, 0);
            assert_eq!(zip_catalog.skipped, 0);
            let folder_series = folder_catalog.series[0].clone();
            let zip_series = zip_catalog.series[0].clone();
            request += 1;
            let folder_key = MprSeriesKey {
                generation: request,
                series: 0,
            };
            loader.submit(folder_key, folder_series);
            let folder_volume = outcome_timeout(&loader).result.expect("folder volume");
            request += 1;
            let zip_key = MprSeriesKey {
                generation: request,
                series: 0,
            };
            loader.submit(zip_key, zip_series);
            let zip_volume = outcome_timeout(&loader).result.expect("zip volume");
            assert_eq!(folder_volume.geometry, zip_volume.geometry);
            assert_eq!(folder_volume.geometry.dimensions, [64, 64, 64]);
            assert!((folder_volume.geometry.spacing_mm[2] - 1.25).abs() < 1e-9);
            assert_eq!(folder_volume.data_bytes(), zip_volume.data_bytes());
            assert_eq!(folder_volume.bytes_used(), zip_volume.bytes_used());
            let mut has_216 = false;
            let mut has_neg99 = false;
            for z in 0..64 {
                assert_eq!(folder_volume.frame_format(z), zip_volume.frame_format(z));
                assert_eq!(folder_volume.frame_format(z), Some(HuFormat::I16));
                for y in 0..64 {
                    for x in 0..64 {
                        let folder = folder_volume.hu_at_index([x, y, z]).unwrap();
                        let zip = zip_volume.hu_at_index([x, y, z]).unwrap();
                        assert_eq!(folder.to_bits(), zip.to_bits(), "{name} {x}/{y}/{z}");
                        has_216 |= folder == 216.0;
                        has_neg99 |= folder == -99.0;
                    }
                }
            }
            assert!(has_216);
            assert!(has_neg99);
        }
    }
}
