//! Background study opening: classification, directory indexing and single
//! file decoding, with generation-based staleness checks.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::cancel::CancelFlag;
use crate::dicom::{self, HeaderMeta, LoadError};
use crate::frame::Image;
use crate::loader::lit_count;
use crate::pool::{JobFn, LatestPool};
use crate::series::{self, Catalog};
use crate::source::{FrameSource, SourceBudget, ZipEntryRef, MAX_BATCH_SOURCES};

/// Result of opening a CLI/picker path, classified outside the UI thread.
#[derive(Debug)]
pub enum LoadedTarget {
    File(Result<Image, LoadError>),
    Directory(Result<Catalog, LoadError>),
    Failed(LoadError),
}

/// One generation-tagged open result.
#[derive(Debug)]
pub struct OpenOutcome {
    pub generation: u64,
    pub target: LoadedTarget,
}

pub enum OpenResult {
    Ready(LoadedTarget),
    Cancelled,
}

/// Compact progress of the current open attempt. Generations prevent late
/// updates from an older open (A) from touching a newer one (B).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OpenProgressSnapshot {
    pub generation: u64,
    pub total: Option<usize>,
    pub done: usize,
}

pub struct OpenProgress {
    state: Mutex<OpenProgressSnapshot>,
}

impl OpenProgress {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(OpenProgressSnapshot::default()),
        }
    }

    pub fn reset(&self, generation: u64) {
        *self.state.lock().expect("progress lock") = OpenProgressSnapshot {
            generation,
            total: None,
            done: 0,
        };
    }

    /// Publish a known file count. Returns true when the indicator should
    /// leave the wave for the counted progress state.
    pub fn set_total(&self, generation: u64, total: usize) -> bool {
        let mut state = self.state.lock().expect("progress lock");
        if state.generation != generation {
            return false;
        }
        state.total = Some(total);
        state.done = 0;
        total > 0
    }

    /// Wake at key boundaries and once at completion. Rounding can light
    /// the last key before all headers (including skipped files) are read.
    pub fn advance(&self, generation: u64) -> bool {
        let mut state = self.state.lock().expect("progress lock");
        if state.generation != generation {
            return false;
        }
        let Some(total) = state.total else {
            return false;
        };
        if state.done >= total {
            return false;
        }
        let before = lit_count(Some(total), state.done);
        state.done += 1;
        state.done == total || lit_count(Some(total), state.done) != before
    }

    pub fn snapshot(&self) -> OpenProgressSnapshot {
        *self.state.lock().expect("progress lock")
    }
}

impl Default for OpenProgress {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) fn is_zip_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"))
}

/// Classify and open a path, checking cancellation before publication.
pub fn open_path(path: &Path, cancel: &CancelFlag) -> OpenResult {
    let progress = OpenProgress::new();
    progress.reset(0);
    open_path_with_progress(path, 0, &progress, &|| {}, cancel)
}

fn open_path_with_progress(
    path: &Path,
    generation: u64,
    progress: &OpenProgress,
    notify: &dyn Fn(),
    cancel: &CancelFlag,
) -> OpenResult {
    if cancel.is_cancelled() {
        return OpenResult::Cancelled;
    }
    let result = match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => {
            if cancel.is_cancelled() {
                return OpenResult::Cancelled;
            }
            if is_zip_path(path) {
                match crate::zip::index_archive_with_progress(
                    path,
                    cancel,
                    |total| {
                        if progress.set_total(generation, total) {
                            notify();
                        }
                    },
                    || {
                        if progress.advance(generation) {
                            notify();
                        }
                    },
                ) {
                    Ok(Some(catalog)) => LoadedTarget::Directory(Ok(catalog)),
                    Ok(None) => return OpenResult::Cancelled,
                    Err(error) => LoadedTarget::Directory(Err(error)),
                }
            } else {
                let image = dicom::load_path(path);
                if cancel.is_cancelled() {
                    return OpenResult::Cancelled;
                }
                LoadedTarget::File(image)
            }
        }
        Ok(metadata) if metadata.is_dir() => match series::index_directory_with_progress(
            path,
            cancel,
            |total| {
                if progress.set_total(generation, total) {
                    notify();
                }
            },
            || {
                if progress.advance(generation) {
                    notify();
                }
            },
        ) {
            Ok(Some(catalog)) => LoadedTarget::Directory(Ok(catalog)),
            Ok(None) => return OpenResult::Cancelled,
            Err(error) => LoadedTarget::Directory(Err(error)),
        },
        _ => LoadedTarget::Failed(LoadError::Io),
    };
    if cancel.is_cancelled() {
        return OpenResult::Cancelled;
    }
    OpenResult::Ready(result)
}

enum BatchItem {
    File {
        path: PathBuf,
        /// A source that is one ordinary file: if its header fails, the source
        /// itself counts as failed rather than just a skipped frame.
        single_file: bool,
    },
    Zip(ZipEntryRef),
}

impl BatchItem {
    fn read_header(&self) -> Result<(PathBuf, FrameSource, HeaderMeta), LoadError> {
        match self {
            BatchItem::File { path, .. } => dicom::load_header(path)
                .map(|header| (path.clone(), FrameSource::File(path.clone()), header)),
            BatchItem::Zip(entry) => crate::zip::read_header_entry(entry)
                .map(|header| (entry.name.clone(), FrameSource::Zip(entry.clone()), header)),
        }
    }

    fn is_single_file(&self) -> bool {
        matches!(
            self,
            BatchItem::File {
                single_file: true,
                ..
            }
        )
    }
}

fn record_source_error(
    failed_sources: &mut usize,
    first_error: &mut Option<LoadError>,
    error: LoadError,
) {
    *failed_sources += 1;
    if first_error.is_none() {
        *first_error = Some(error);
    }
}

/// Open several files, folders or ZIP archives into one catalog. Sources are
/// sorted and deduplicated first, all headers are merged before one grouping
/// and sorting pass, and aggregate work is bounded by a shared budget.
pub fn open_sources(paths: &[PathBuf], cancel: &CancelFlag) -> OpenResult {
    let progress = OpenProgress::new();
    progress.reset(0);
    open_sources_with_progress(paths, 0, &progress, &|| {}, cancel)
}

pub(crate) fn open_sources_with_progress(
    paths: &[PathBuf],
    generation: u64,
    progress: &OpenProgress,
    notify: &dyn Fn(),
    cancel: &CancelFlag,
) -> OpenResult {
    if cancel.is_cancelled() {
        return OpenResult::Cancelled;
    }
    let mut sources: Vec<PathBuf> = paths.to_vec();
    sources.sort();
    sources.dedup();
    if sources.len() > MAX_BATCH_SOURCES {
        return OpenResult::Ready(LoadedTarget::Directory(Err(LoadError::TooLarge)));
    }
    let source_count = sources.len();
    let mut budget = SourceBudget::new();
    let mut items: Vec<BatchItem> = Vec::new();
    let mut failed_sources = 0usize;
    let mut first_error: Option<LoadError> = None;

    for source in &sources {
        if cancel.is_cancelled() {
            return OpenResult::Cancelled;
        }
        let metadata = match std::fs::metadata(source) {
            Ok(metadata) => metadata,
            Err(_) => {
                record_source_error(&mut failed_sources, &mut first_error, LoadError::Io);
                continue;
            }
        };
        if metadata.is_file() {
            if is_zip_path(source) {
                let snapshot = budget.state();
                match crate::zip::collect_archive_entries_with_budget(source, cancel, &mut budget) {
                    Ok(Some(entries)) => {
                        for entry in entries {
                            items.push(BatchItem::Zip(entry));
                        }
                    }
                    Ok(None) => return OpenResult::Cancelled,
                    Err(error) => {
                        budget.restore(snapshot);
                        record_source_error(&mut failed_sources, &mut first_error, error);
                    }
                }
            } else {
                if !budget.try_reserve(1, metadata.len()) {
                    record_source_error(&mut failed_sources, &mut first_error, LoadError::TooLarge);
                    continue;
                }
                items.push(BatchItem::File {
                    path: source.clone(),
                    single_file: true,
                });
            }
        } else if metadata.is_dir() {
            match series::collect_files_with(source, &|| cancel.is_cancelled()) {
                Ok(Some(files)) => {
                    let total_bytes = files.iter().try_fold(0u64, |total, file| {
                        let len = std::fs::metadata(file).map(|meta| meta.len()).unwrap_or(0);
                        total.checked_add(len)
                    });
                    let Some(total_bytes) = total_bytes else {
                        record_source_error(
                            &mut failed_sources,
                            &mut first_error,
                            LoadError::TooLarge,
                        );
                        continue;
                    };
                    if !budget.try_reserve(files.len(), total_bytes) {
                        record_source_error(
                            &mut failed_sources,
                            &mut first_error,
                            LoadError::TooLarge,
                        );
                        continue;
                    }
                    for file in files {
                        items.push(BatchItem::File {
                            path: file,
                            single_file: false,
                        });
                    }
                }
                Ok(None) => return OpenResult::Cancelled,
                Err(error) => record_source_error(&mut failed_sources, &mut first_error, error),
            }
        } else {
            record_source_error(&mut failed_sources, &mut first_error, LoadError::Io);
        }
    }

    if cancel.is_cancelled() {
        return OpenResult::Cancelled;
    }
    if progress.set_total(generation, items.len()) {
        notify();
    }
    let mut candidates = Vec::new();
    let mut skipped = 0usize;
    for item in &items {
        if cancel.is_cancelled() {
            return OpenResult::Cancelled;
        }
        let result = item.read_header();
        if progress.advance(generation) {
            notify();
        }
        match result {
            Ok(candidate) => candidates.push(candidate),
            Err(error) => {
                skipped += 1;
                if item.is_single_file() {
                    record_source_error(&mut failed_sources, &mut first_error, error);
                }
            }
        }
    }
    if cancel.is_cancelled() {
        return OpenResult::Cancelled;
    }
    let mut catalog = series::build_catalog_with_sources(candidates, skipped);
    catalog.sources_total = source_count;
    catalog.sources_failed = failed_sources;
    if catalog.is_empty() && source_count > 0 && failed_sources == source_count {
        return OpenResult::Ready(LoadedTarget::Directory(Err(
            first_error.unwrap_or(LoadError::Io)
        )));
    }
    OpenResult::Ready(LoadedTarget::Directory(Ok(catalog)))
}

struct OpenRequest {
    generation: u64,
    paths: Vec<PathBuf>,
    batch: bool,
}

/// Persistent bounded pool for opening studies. Repeated F5/open requests
/// cancel older work instead of spawning new threads.
pub struct OpenPool {
    pool: LatestPool<OpenRequest, LoadedTarget>,
    progress: Arc<OpenProgress>,
}

impl OpenPool {
    pub fn spawn(wake: impl Fn() + Send + Sync + 'static) -> Option<Self> {
        Self::spawn_with_prefix(
            "kddv-open",
            wake,
            |paths, batch, generation, progress, notify, cancel| {
                if batch {
                    open_sources_with_progress(paths, generation, progress, notify, cancel)
                } else {
                    let Some(path) = paths.first() else {
                        return OpenResult::Ready(LoadedTarget::Failed(LoadError::Io));
                    };
                    open_path_with_progress(path, generation, progress, notify, cancel)
                }
            },
        )
    }

    fn spawn_with_prefix(
        prefix: &str,
        wake: impl Fn() + Send + Sync + 'static,
        opener: impl Fn(&[PathBuf], bool, u64, &OpenProgress, &dyn Fn(), &CancelFlag) -> OpenResult
            + Send
            + Sync
            + 'static,
    ) -> Option<Self> {
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        let job_wake = Arc::clone(&wake);
        let progress = Arc::new(OpenProgress::new());
        let job_progress = Arc::clone(&progress);
        let job: JobFn<OpenRequest, LoadedTarget> = Arc::new(move |request, cancel| {
            let notify = || job_wake();
            match opener(
                &request.paths,
                request.batch,
                request.generation,
                &job_progress,
                &notify,
                cancel,
            ) {
                OpenResult::Ready(target) => Some(target),
                OpenResult::Cancelled => None,
            }
        });
        let pool_wake = Arc::clone(&wake);
        LatestPool::spawn(prefix, 2, move || pool_wake(), job).map(|pool| Self { pool, progress })
    }

    pub fn submit(&self, generation: u64, path: PathBuf) {
        self.progress.reset(generation);
        self.pool.submit(
            generation,
            OpenRequest {
                generation,
                paths: vec![path],
                batch: false,
            },
        );
    }

    /// Submit a whole source set in one job and one generation.
    pub fn submit_many(&self, generation: u64, paths: Vec<PathBuf>) {
        self.progress.reset(generation);
        self.pool.submit(
            generation,
            OpenRequest {
                generation,
                paths,
                batch: true,
            },
        );
    }

    pub fn reset(&self, generation: u64) {
        self.progress.reset(generation);
        self.pool.reset(generation);
    }

    pub fn progress(&self) -> OpenProgressSnapshot {
        self.progress.snapshot()
    }

    pub fn take_result(&self) -> Option<OpenOutcome> {
        self.pool
            .take_result()
            .map(|(generation, target)| OpenOutcome { generation, target })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Condvar, Mutex};
    use std::time::Duration;

    fn wait_for<F: FnMut() -> bool>(mut condition: F) {
        for _ in 0..400 {
            if condition() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("condition was not reached in time");
    }

    fn one_pixel_image() -> Image {
        Image::new(1, 1, [1.0, 1.0], vec![0.0]).expect("valid image")
    }

    #[test]
    fn blocked_open_a_cannot_replace_result_of_open_b() {
        for old_returns_error in [false, true] {
            struct Gate {
                started: Mutex<Option<std::sync::mpsc::Sender<()>>>,
                release: Mutex<bool>,
                condvar: Condvar,
            }
            let gate = Arc::new(Gate {
                started: Mutex::new(None),
                release: Mutex::new(false),
                condvar: Condvar::new(),
            });
            let opened = Arc::clone(&gate);
            let pool = OpenPool::spawn_with_prefix(
                "kddv-stub-open",
                || {},
                move |paths, _batch, _generation, _progress, _notify, cancel| {
                    let path = paths.first().map(PathBuf::as_path).unwrap_or(Path::new(""));
                    if path == Path::new("A") {
                        if let Some(sender) = opened.started.lock().unwrap().as_ref() {
                            let _ = sender.send(());
                        }
                        let mut release = opened.release.lock().unwrap();
                        while !*release && !cancel.is_cancelled() {
                            release = opened.condvar.wait(release).unwrap();
                        }
                        drop(release);
                        OpenResult::Ready(if old_returns_error {
                            LoadedTarget::Failed(LoadError::Io)
                        } else {
                            LoadedTarget::File(Ok(one_pixel_image()))
                        })
                    } else {
                        OpenResult::Ready(LoadedTarget::File(Ok(one_pixel_image())))
                    }
                },
            )
            .expect("spawn open pool");

            let (started_tx, started_rx) = std::sync::mpsc::channel();
            *gate.started.lock().unwrap() = Some(started_tx);
            pool.submit(1, PathBuf::from("A"));
            assert_eq!(started_rx.recv_timeout(Duration::from_secs(2)), Ok(()));

            pool.submit(2, PathBuf::from("B"));
            let mut result = None;
            wait_for(|| {
                if let Some(outcome) = pool.take_result() {
                    result = Some(outcome);
                    true
                } else {
                    false
                }
            });
            let result = result.unwrap();
            assert_eq!(result.generation, 2);
            assert!(matches!(result.target, LoadedTarget::File(Ok(_))));

            *gate.release.lock().unwrap() = true;
            gate.condvar.notify_all();
            std::thread::sleep(Duration::from_millis(80));
            assert!(
                pool.take_result().is_none(),
                "late A ({old_returns_error}) must not publish over B"
            );
        }
    }

    #[cfg(target_os = "linux")]
    fn count_open_threads() -> usize {
        let mut count = 0;
        if let Ok(tasks) = std::fs::read_dir("/proc/self/task") {
            for task in tasks.flatten() {
                let comm = task.path().join("comm");
                if let Ok(name) = std::fs::read_to_string(comm) {
                    if name.trim_start().starts_with("kddv-open-") {
                        count += 1;
                    }
                }
            }
        }
        count
    }

    #[test]
    fn late_progress_from_cancelled_open_does_not_affect_new_open() {
        struct Gate {
            started: Mutex<Option<std::sync::mpsc::Sender<()>>>,
            release: Mutex<bool>,
            condvar: Condvar,
        }
        let gate = Arc::new(Gate {
            started: Mutex::new(None),
            release: Mutex::new(false),
            condvar: Condvar::new(),
        });
        let opened = Arc::clone(&gate);
        let pool = OpenPool::spawn_with_prefix(
            "kddv-stub-progress",
            || {},
            move |paths, _batch, generation, progress, _notify, cancel| {
                let path = paths.first().map(PathBuf::as_path).unwrap_or(Path::new(""));
                if path == Path::new("A") {
                    progress.set_total(generation, 10);
                    progress.advance(generation);
                    if let Some(sender) = opened.started.lock().unwrap().as_ref() {
                        let _ = sender.send(());
                    }
                    let mut release = opened.release.lock().unwrap();
                    while !*release && !cancel.is_cancelled() {
                        release = opened.condvar.wait(release).unwrap();
                    }
                    drop(release);
                    progress.set_total(generation, 99);
                    progress.advance(generation);
                    OpenResult::Ready(LoadedTarget::Failed(LoadError::Io))
                } else {
                    progress.set_total(generation, 2);
                    progress.advance(generation);
                    OpenResult::Ready(LoadedTarget::File(Ok(one_pixel_image())))
                }
            },
        )
        .expect("spawn open pool");

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        *gate.started.lock().unwrap() = Some(started_tx);
        pool.submit(1, PathBuf::from("A"));
        assert_eq!(started_rx.recv_timeout(Duration::from_secs(2)), Ok(()));
        assert_eq!(
            pool.progress(),
            OpenProgressSnapshot {
                generation: 1,
                total: Some(10),
                done: 1,
            }
        );

        pool.submit(2, PathBuf::from("B"));
        let mut result = None;
        wait_for(|| {
            if let Some(outcome) = pool.take_result() {
                result = Some(outcome);
                true
            } else {
                false
            }
        });
        assert_eq!(result.unwrap().generation, 2);
        let after_b = pool.progress();
        assert_eq!(after_b.generation, 2);
        assert_eq!(after_b.total, Some(2));
        assert_eq!(after_b.done, 1);

        *gate.release.lock().unwrap() = true;
        gate.condvar.notify_all();
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(pool.progress(), after_b);
        assert!(pool.take_result().is_none());
    }

    #[test]
    fn progress_reset_ignores_late_updates_from_older_generation() {
        let progress = OpenProgress::new();
        progress.reset(1);
        assert!(progress.set_total(1, 4));
        for _ in 0..3 {
            progress.advance(1);
        }
        assert_eq!(
            progress.snapshot(),
            OpenProgressSnapshot {
                generation: 1,
                total: Some(4),
                done: 3,
            }
        );

        progress.reset(2);
        assert_eq!(
            progress.snapshot(),
            OpenProgressSnapshot {
                generation: 2,
                total: None,
                done: 0,
            }
        );
        assert!(!progress.set_total(1, 10));
        assert!(!progress.advance(1));
        assert_eq!(
            progress.snapshot(),
            OpenProgressSnapshot {
                generation: 2,
                total: None,
                done: 0,
            }
        );
    }

    #[test]
    fn progress_notifies_only_at_key_boundaries_and_completion() {
        let progress = OpenProgress::new();
        progress.reset(1);
        progress.set_total(1, 100);
        // 42 * 1 / 100 rounds to 0; the first key lights at 2/100.
        assert!(!progress.advance(1));
        assert!(progress.advance(1));
        assert_eq!(progress.snapshot().done, 2);
        assert_eq!((3..=99).filter(|_| progress.advance(1)).count(), 41);
        // Both 99 and 100 round to 42, but the final header ends animation.
        assert!(progress.advance(1));
        assert_eq!(progress.snapshot().done, 100);
        assert!(!progress.advance(1));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn repeated_f5_keeps_open_worker_count_bounded() {
        let pool = OpenPool::spawn(|| {}).expect("spawn open pool");
        for generation in 1..=100 {
            pool.submit(generation, PathBuf::from("/definitely/not/here"));
        }
        std::thread::sleep(Duration::from_millis(80));
        assert!(count_open_threads() <= 2);
    }

    fn empty_zip_bytes() -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        bytes.extend_from_slice(&[0u8; 18]);
        bytes
    }

    #[test]
    fn zip_extension_is_case_insensitive_and_classified_before_single_file() {
        assert!(is_zip_path(Path::new("study.zip")));
        assert!(is_zip_path(Path::new("study.ZIP")));
        assert!(is_zip_path(Path::new("study.ZiP")));
        assert!(!is_zip_path(Path::new("study.zip.txt")));
        assert!(!is_zip_path(Path::new("study.dcm")));
        assert!(!is_zip_path(Path::new("study")));
    }

    #[test]
    fn empty_and_invalid_zip_paths_open_as_catalog_or_archive_error() {
        let dir = std::env::temp_dir().join(format!("kddv-native-open-zip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let empty = dir.join("empty.ZIP");
        std::fs::write(&empty, empty_zip_bytes()).unwrap();
        let cancel = CancelFlag::new();
        match open_path(&empty, &cancel) {
            OpenResult::Ready(LoadedTarget::Directory(Ok(catalog))) => {
                assert!(catalog.is_empty());
                assert_eq!(catalog.skipped, 0);
            }
            _ => panic!("unexpected empty zip result"),
        }

        let invalid = dir.join("invalid.zip");
        std::fs::write(&invalid, b"not ZIP").unwrap();
        match open_path(&invalid, &cancel) {
            OpenResult::Ready(LoadedTarget::Directory(Err(error))) => {
                assert_eq!(error, LoadError::Corrupt);
            }
            _ => panic!("unexpected invalid zip result"),
        }

        let not_zip = dir.join("single.dcm");
        std::fs::write(&not_zip, b"not DICOM").unwrap();
        match open_path(&not_zip, &cancel) {
            OpenResult::Ready(LoadedTarget::File(Err(error))) => {
                assert_eq!(error, LoadError::Unsupported);
            }
            _ => panic!("unexpected single file result"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn late_batch_result_and_progress_cannot_replace_new_generation() {
        struct Gate {
            started: Mutex<Option<std::sync::mpsc::Sender<()>>>,
            release: Mutex<bool>,
            condvar: Condvar,
        }
        let gate = Arc::new(Gate {
            started: Mutex::new(None),
            release: Mutex::new(false),
            condvar: Condvar::new(),
        });
        let opened = Arc::clone(&gate);
        let pool = OpenPool::spawn_with_prefix(
            "kddv-stub-batch",
            || {},
            move |paths, batch, generation, progress, _notify, cancel| {
                assert!(batch, "submit_many must use the batch path");
                if paths.iter().any(|path| path == Path::new("old")) {
                    progress.set_total(generation, 7);
                    progress.advance(generation);
                    if let Some(sender) = opened.started.lock().unwrap().as_ref() {
                        let _ = sender.send(());
                    }
                    let mut release = opened.release.lock().unwrap();
                    while !*release && !cancel.is_cancelled() {
                        release = opened.condvar.wait(release).unwrap();
                    }
                    drop(release);
                    progress.set_total(generation, 99);
                    progress.advance(generation);
                    OpenResult::Ready(LoadedTarget::Directory(Ok(Catalog::default())))
                } else {
                    progress.set_total(generation, 2);
                    progress.advance(generation);
                    OpenResult::Ready(LoadedTarget::Directory(Ok(Catalog::default())))
                }
            },
        )
        .expect("spawn open pool");

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        *gate.started.lock().unwrap() = Some(started_tx);
        pool.submit_many(1, vec![PathBuf::from("old"), PathBuf::from("old2")]);
        assert_eq!(started_rx.recv_timeout(Duration::from_secs(2)), Ok(()));

        pool.submit_many(2, vec![PathBuf::from("new")]);
        let mut result = None;
        wait_for(|| {
            if let Some(outcome) = pool.take_result() {
                result = Some(outcome);
                true
            } else {
                false
            }
        });
        let result = result.unwrap();
        assert_eq!(result.generation, 2);
        assert!(matches!(result.target, LoadedTarget::Directory(Ok(_))));
        let after_new = pool.progress();
        assert_eq!(after_new.generation, 2);
        assert_eq!(after_new.total, Some(2));
        assert_eq!(after_new.done, 1);

        *gate.release.lock().unwrap() = true;
        gate.condvar.notify_all();
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(pool.progress(), after_new);
        assert!(pool.take_result().is_none());
    }
}
