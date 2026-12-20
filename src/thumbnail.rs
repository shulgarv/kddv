//! On-demand navigation thumbnails for the temporary series list (N13e).
//!
//! A thumbnail is a small grayscale copy of the middle frame in its ordered
//! series. It is navigation-only and never a source for measurements, HU,
//! the main frame texture, MPR or settings. The worker drops the decoded
//! full-size frame and the cache keeps only bounded small copies.

use std::collections::{BTreeSet, HashMap};

use crate::cancel::CancelFlag;
use crate::dicom::{self, LoadError};
use crate::frame::{Image, WindowLevels, WindowSlot};
use crate::pool::{BoundedPool, JobFn};
use crate::series_list::SeriesKey;
use crate::source::FrameSource;
use crate::LinearWindow;

/// Longest side of a generated navigation thumbnail, in pixels.
pub const THUMBNAIL_MAX_SIDE: usize = 64;
/// Maximum concurrent thumbnail decoders; separate from the main frame worker.
pub const THUMBNAIL_WORKERS: usize = 2;
/// Maximum requests waiting in the thumbnail FIFO queue (active jobs are
/// additional, at most THUMBNAIL_WORKERS).
pub const THUMBNAIL_QUEUE_CAPACITY: usize = 16;
/// Maximum finished results buffered for the UI.
pub const THUMBNAIL_RESULT_CAPACITY: usize = THUMBNAIL_QUEUE_CAPACITY + THUMBNAIL_WORKERS;
/// Maximum thumbnails kept in memory and therefore textures kept by the UI.
pub const THUMBNAIL_CACHE_ENTRIES: usize = 64;
/// Maximum logical pixel bytes in the thumbnail cache. A 64x64 thumbnail is
/// 4096 bytes, so 64 largest thumbnails fit exactly in 256 KiB.
pub const THUMBNAIL_CACHE_BYTES: usize = 256 * 1024;

/// Small grayscale copy rendered only for list navigation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thumbnail {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

impl Thumbnail {
    /// Build a thumbnail from validated grayscale pixels. Used by tests and
    /// future non-DICOM sources; dimensions must match the pixel count.
    pub fn from_gray(width: usize, height: usize, pixels: Vec<u8>) -> Option<Self> {
        if width == 0 || height == 0 || width.checked_mul(height) != Some(pixels.len()) {
            return None;
        }
        Some(Self {
            width,
            height,
            pixels,
        })
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    pub fn bytes_used(&self) -> usize {
        self.pixels.len()
    }
}

/// Index of the middle frame in the ordered series. Even counts use the
/// lower middle frame, so the choice is deterministic and never depends on
/// display order or InstanceNumber.
pub fn middle_frame_index(frame_count: usize) -> Option<usize> {
    (frame_count > 0).then(|| (frame_count - 1) / 2)
}

/// Fit thumbnail pixels inside a square of THUMBNAIL_MAX_SIDE, without
/// upscaling and keeping the physical aspect ratio from PixelSpacing.
pub fn fit_dimensions_with_spacing(
    columns: usize,
    rows: usize,
    spacing: [f64; 2],
) -> Option<(usize, usize)> {
    if columns == 0 || rows == 0 {
        return None;
    }
    if !spacing[0].is_finite() || !spacing[1].is_finite() || spacing[0] <= 0.0 || spacing[1] <= 0.0
    {
        return None;
    }
    let physical_width = columns as f64 * spacing[1];
    let physical_height = rows as f64 * spacing[0];
    let aspect = physical_width / physical_height;
    if !aspect.is_finite() || aspect <= 0.0 {
        return None;
    }
    let max_width = columns.min(THUMBNAIL_MAX_SIDE);
    let max_height = rows.min(THUMBNAIL_MAX_SIDE);
    let width_from_height = max_height as f64 * aspect;
    let (width, height) = if width_from_height <= max_width as f64 {
        (
            width_from_height.round().clamp(1.0, max_width as f64) as usize,
            max_height,
        )
    } else {
        (
            max_width,
            ((max_width as f64) / aspect)
                .round()
                .clamp(1.0, max_height as f64) as usize,
        )
    };
    Some((width.max(1), height.max(1)))
}

/// Square-pixel helper kept for callers and tests.
pub fn fit_dimensions(columns: usize, rows: usize) -> Option<(usize, usize)> {
    fit_dimensions_with_spacing(columns, rows, [1.0, 1.0])
}

/// Fit an image rectangle into a screen box preserving its aspect ratio.
pub fn fit_rect_size(
    image_width: f32,
    image_height: f32,
    box_width: f32,
    box_height: f32,
) -> [f32; 2] {
    if !image_width.is_finite()
        || !image_height.is_finite()
        || !box_width.is_finite()
        || !box_height.is_finite()
        || image_width <= 0.0
        || image_height <= 0.0
        || box_width <= 0.0
        || box_height <= 0.0
    {
        return [0.0, 0.0];
    }
    let scale = (box_width / image_width).min(box_height / image_height);
    [image_width * scale, image_height * scale]
}

/// Navigation thumbnails use the default preset, never the main view's manual
/// or active W/C.
pub fn thumbnail_window() -> LinearWindow {
    WindowLevels::default()
        .level(WindowSlot::default())
        .values()
        .window()
}

/// Render a bounded navigation copy from HU without touching any main frame
/// or measurement state. Uncovered samples are ignored; an empty region is
/// painted as black. The returned image keeps the physical aspect ratio.
pub fn make_thumbnail(image: &Image, window: LinearWindow) -> Option<Thumbnail> {
    let columns = image.columns();
    let rows = image.rows();
    let (width, height) = fit_dimensions_with_spacing(columns, rows, image.pixel_spacing())?;
    let mut pixels = Vec::with_capacity(width * height);
    for dst_y in 0..height {
        let y0 = dst_y.saturating_mul(rows) / height;
        let y1 = (dst_y + 1).saturating_mul(rows).saturating_add(height - 1) / height;
        let y1 = y1.max(y0 + 1).min(rows);
        for dst_x in 0..width {
            let x0 = dst_x.saturating_mul(columns) / width;
            let x1 = (dst_x + 1)
                .saturating_mul(columns)
                .saturating_add(width - 1)
                / width;
            let x1 = x1.max(x0 + 1).min(columns);
            let mut sum = 0.0;
            let mut count = 0usize;
            for y in y0..y1 {
                for x in x0..x1 {
                    if let Some(value) = image.hu_at(x, y) {
                        sum += value;
                        count += 1;
                    }
                }
            }
            let gray = if count > 0 {
                window.gray(sum / count as f64)
            } else {
                0
            };
            pixels.push(gray);
        }
    }
    Some(Thumbnail {
        width,
        height,
        pixels,
    })
}

/// One thumbnail request for a stable series key and catalog generation.
#[derive(Clone, Debug, PartialEq)]
pub struct ThumbnailJob {
    pub generation: u64,
    pub key: SeriesKey,
    pub frame_index: usize,
    pub source: FrameSource,
}

/// Worker result carrying the original generation and key for publication
/// checks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThumbnailOutcome {
    pub generation: u64,
    pub key: SeriesKey,
    pub result: Result<Thumbnail, LoadError>,
}

/// Decode one frame, render its navigation copy and drop the full-size image
/// before returning. Honours cooperative cancellation before and after the
/// read so cancelled work publishes nothing.
pub fn decode_thumbnail_job(job: &ThumbnailJob, cancel: &CancelFlag) -> Option<ThumbnailOutcome> {
    if cancel.is_cancelled() {
        return None;
    }
    let result = dicom::load_source(&job.source)
        .and_then(|image| make_thumbnail(&image, thumbnail_window()).ok_or(LoadError::Corrupt));
    if cancel.is_cancelled() {
        return None;
    }
    Some(ThumbnailOutcome {
        generation: job.generation,
        key: job.key.clone(),
        result,
    })
}

struct CacheRecord {
    thumbnail: Thumbnail,
    stamp: u64,
}

/// Bounded LRU cache of small thumbnails. Evicted keys are returned so the
/// UI can drop their textures in the same update.
pub struct ThumbnailCache {
    entries: HashMap<SeriesKey, CacheRecord>,
    max_entries: usize,
    max_bytes: usize,
    used_bytes: usize,
    clock: u64,
}

impl ThumbnailCache {
    pub fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            max_entries,
            max_bytes,
            used_bytes: 0,
            clock: 0,
        }
    }

    pub fn contains(&self, key: &SeriesKey) -> bool {
        self.entries.contains_key(key)
    }

    pub fn peek(&self, key: &SeriesKey) -> Option<&Thumbnail> {
        self.entries.get(key).map(|record| &record.thumbnail)
    }

    pub fn touch(&mut self, key: &SeriesKey) {
        if let Some(record) = self.entries.get_mut(key) {
            self.clock = self.clock.saturating_add(1);
            record.stamp = self.clock;
        }
    }

    /// Insert or replace a thumbnail and evict least-recently-used entries
    /// until both limits hold. Returns the keys removed from the cache.
    pub fn insert(&mut self, key: SeriesKey, thumbnail: Thumbnail) -> Vec<SeriesKey> {
        let bytes = thumbnail.bytes_used();
        if self.max_entries == 0 || bytes > self.max_bytes {
            return Vec::new();
        }
        let mut evicted = Vec::new();
        if let Some(old) = self.entries.remove(&key) {
            self.used_bytes = self.used_bytes.saturating_sub(old.thumbnail.bytes_used());
        }
        self.clock = self.clock.saturating_add(1);
        self.entries.insert(
            key,
            CacheRecord {
                thumbnail,
                stamp: self.clock,
            },
        );
        self.used_bytes = self.used_bytes.saturating_add(bytes);
        while self.entries.len() > self.max_entries || self.used_bytes > self.max_bytes {
            let victim = self
                .entries
                .iter()
                .min_by_key(|(_, record)| record.stamp)
                .map(|(key, _)| key.clone());
            let Some(victim) = victim else {
                break;
            };
            if let Some(old) = self.entries.remove(&victim) {
                self.used_bytes = self.used_bytes.saturating_sub(old.thumbnail.bytes_used());
                evicted.push(victim);
            } else {
                break;
            }
        }
        evicted
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.used_bytes = 0;
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn bytes_used(&self) -> usize {
        self.used_bytes
    }

    pub fn entries(&self) -> impl Iterator<Item = (&SeriesKey, &Thumbnail)> {
        self.entries
            .iter()
            .map(|(key, record)| (key, &record.thumbnail))
    }
}

/// Series-list thumbnail state: independent worker pool, bounded queue,
/// bounded LRU cache, in-flight deduplication and failed placeholders.
///
/// Closing the list cancels pending/active work and clears failed marks while
/// keeping already available thumbnails for a repeated open. A new generation
/// (F5 or another open) clears the cache and queue completely. Publication
/// requires the exact generation and an in-flight stable series key.
pub struct Thumbnails {
    pool: Option<BoundedPool<ThumbnailJob, ThumbnailOutcome>>,
    cache: ThumbnailCache,
    inflight: BTreeSet<SeriesKey>,
    failed: BTreeSet<SeriesKey>,
    generation: u64,
}

impl Thumbnails {
    pub fn spawn(generation: u64, wake: impl Fn() + Send + Sync + 'static) -> Self {
        let job: JobFn<ThumbnailJob, ThumbnailOutcome> = std::sync::Arc::new(decode_thumbnail_job);
        Self::spawn_with(
            generation,
            wake,
            THUMBNAIL_WORKERS,
            THUMBNAIL_QUEUE_CAPACITY,
            job,
        )
    }

    /// Testable constructor with explicit worker count, queue capacity and job
    /// function. Results can be counted or blocked without touching real files.
    pub fn spawn_with(
        generation: u64,
        wake: impl Fn() + Send + Sync + 'static,
        workers: usize,
        queue_capacity: usize,
        job: JobFn<ThumbnailJob, ThumbnailOutcome>,
    ) -> Self {
        let pool = BoundedPool::spawn(
            "kddv-thumb",
            workers,
            queue_capacity,
            queue_capacity.saturating_add(workers.max(1)),
            wake,
            job,
        );
        Self {
            pool,
            cache: ThumbnailCache::new(THUMBNAIL_CACHE_ENTRIES, THUMBNAIL_CACHE_BYTES),
            inflight: BTreeSet::new(),
            failed: BTreeSet::new(),
            generation,
        }
    }

    pub fn disabled(generation: u64) -> Self {
        Self {
            pool: None,
            cache: ThumbnailCache::new(THUMBNAIL_CACHE_ENTRIES, THUMBNAIL_CACHE_BYTES),
            inflight: BTreeSet::new(),
            failed: BTreeSet::new(),
            generation,
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Clear all cached thumbnails and cancel every old request for a new
    /// session generation.
    pub fn reset(&mut self, generation: u64) {
        self.generation = generation;
        self.cache.clear();
        self.inflight.clear();
        self.failed.clear();
        if let Some(pool) = &self.pool {
            pool.cancel_all();
        }
    }

    /// Cancel work for a closed list but keep available thumbnails so the
    /// next open can reuse them. Failed rows may be retried on that open.
    pub fn cancel_work(&mut self) {
        self.inflight.clear();
        self.failed.clear();
        if let Some(pool) = &self.pool {
            pool.cancel_all();
        }
    }

    /// Request only visible rows, in display order. Offscreen pending rows are
    /// removed from the bounded queue first, cached/failed/in-flight rows are
    /// skipped and new requests stop at the queue limit.
    pub fn request_visible(&mut self, jobs: &[ThumbnailJob]) {
        let generation = self.generation;
        let visible_keys: BTreeSet<SeriesKey> = jobs
            .iter()
            .filter(|job| job.generation == generation)
            .map(|job| job.key.clone())
            .collect();
        if let Some(pool) = &self.pool {
            let removed = pool.cancel_pending_except(|pending| {
                pending.generation == generation && visible_keys.contains(&pending.key)
            });
            for job in removed {
                self.inflight.remove(&job.key);
            }
        }
        for job in jobs.iter().filter(|job| job.generation == generation) {
            let key = &job.key;
            if self.cache.contains(key) {
                self.cache.touch(key);
                continue;
            }
            if self.failed.contains(key) || self.inflight.contains(key) {
                continue;
            }
            let accepted = self
                .pool
                .as_ref()
                .is_some_and(|pool| pool.submit(job.clone()));
            if !accepted {
                break;
            }
            self.inflight.insert(key.clone());
        }
    }

    pub fn poll(&mut self) {
        let outcomes = self
            .pool
            .as_ref()
            .map(BoundedPool::take_results)
            .unwrap_or_default();
        for outcome in outcomes {
            self.publish(outcome);
        }
    }

    /// Publication gate: another generation or a different/unknown series key
    /// is dropped before it can touch the cache.
    pub fn publish(&mut self, outcome: ThumbnailOutcome) {
        if outcome.generation != self.generation {
            return;
        }
        if !self.inflight.remove(&outcome.key) {
            return;
        }
        match outcome.result {
            Ok(thumbnail) => {
                self.cache.insert(outcome.key, thumbnail);
            }
            Err(_) => {
                self.failed.insert(outcome.key);
            }
        }
    }

    pub fn peek(&self, key: &SeriesKey) -> Option<&Thumbnail> {
        self.cache.peek(key)
    }

    pub fn is_failed(&self, key: &SeriesKey) -> bool {
        self.failed.contains(key)
    }

    pub fn entries(&self) -> impl Iterator<Item = (&SeriesKey, &Thumbnail)> {
        self.cache.entries()
    }

    pub fn cache_contains(&self, key: &SeriesKey) -> bool {
        self.cache.contains(key)
    }

    pub fn cache_len(&self) -> usize {
        self.cache.len()
    }

    pub fn cache_bytes(&self) -> usize {
        self.cache.bytes_used()
    }

    pub fn inflight_len(&self) -> usize {
        self.inflight.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(series: usize) -> SeriesKey {
        SeriesKey {
            study_instance_uid: "study.test".into(),
            series_instance_uid: format!("series.{series}"),
        }
    }

    fn thumb(value: u8) -> Thumbnail {
        Thumbnail {
            width: 2,
            height: 2,
            pixels: vec![value; 4],
        }
    }

    #[test]
    fn middle_frame_index_is_deterministic_for_odd_and_even_counts() {
        assert_eq!(middle_frame_index(0), None);
        assert_eq!(middle_frame_index(1), Some(0));
        assert_eq!(middle_frame_index(2), Some(0));
        assert_eq!(middle_frame_index(3), Some(1));
        assert_eq!(middle_frame_index(4), Some(1));
    }

    #[test]
    fn thumbnail_fit_preserves_aspect_and_limits_longest_side() {
        assert_eq!(fit_dimensions(0, 4), None);
        assert_eq!(fit_dimensions(512, 512), Some((64, 64)));
        assert_eq!(fit_dimensions(512, 256), Some((64, 32)));
        assert_eq!(fit_dimensions(256, 512), Some((32, 64)));
        assert_eq!(fit_dimensions(8, 4), Some((8, 4)));
        assert_eq!(fit_dimensions_with_spacing(4, 2, [1.0, 2.0]), Some((4, 1)));
        assert_eq!(fit_rect_size(64.0, 32.0, 30.0, 28.0), [30.0, 15.0]);
        assert_eq!(fit_rect_size(32.0, 64.0, 30.0, 28.0), [14.0, 28.0]);
        assert_eq!(fit_rect_size(0.0, 4.0, 30.0, 28.0), [0.0, 0.0]);
    }

    #[test]
    fn thumbnail_uses_bounded_dimensions_and_own_default_window() {
        let image = Image::new(8, 4, [1.0, 1.0], vec![40.0; 32]).unwrap();
        let thumbnail = make_thumbnail(&image, thumbnail_window()).expect("thumbnail");
        assert_eq!((thumbnail.width(), thumbnail.height()), (8, 4));
        assert_eq!(thumbnail.pixels().len(), 32);
        let expected = thumbnail_window().gray(40.0);
        assert!(thumbnail.pixels().iter().all(|&value| value == expected));
        assert!(thumbnail.bytes_used() <= THUMBNAIL_MAX_SIDE * THUMBNAIL_MAX_SIDE);
    }

    #[test]
    fn cache_evicts_least_recently_used_and_respects_both_limits() {
        let mut cache = ThumbnailCache::new(2, 1024);
        assert!(cache.insert(key(0), thumb(1)).is_empty());
        assert!(cache.insert(key(1), thumb(2)).is_empty());
        cache.touch(&key(0));
        let evicted = cache.insert(key(2), thumb(3));
        assert_eq!(evicted, vec![key(1)]);
        assert!(cache.contains(&key(0)));
        assert!(cache.contains(&key(2)));
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.bytes_used(), 8);

        let mut small = ThumbnailCache::new(8, 6);
        assert!(small.insert(key(0), thumb(1)).is_empty());
        let evicted = small.insert(key(1), thumb(2));
        assert_eq!(evicted, vec![key(0)]);
        assert!(small.bytes_used() <= 6);
    }
}
