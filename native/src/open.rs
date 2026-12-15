//! Background study opening: classification, directory indexing and single
//! file decoding, with generation-based staleness checks.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::cancel::CancelFlag;
use crate::dicom::{self, LoadError};
use crate::frame::Image;
use crate::pool::{JobFn, LatestPool};
use crate::series::{self, Catalog};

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

/// Classify and open a path, checking cancellation before publication.
pub fn open_path(path: &Path, cancel: &CancelFlag) -> OpenResult {
    if cancel.is_cancelled() {
        return OpenResult::Cancelled;
    }
    let result = match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => {
            if cancel.is_cancelled() {
                return OpenResult::Cancelled;
            }
            let image = dicom::load_path(path);
            if cancel.is_cancelled() {
                return OpenResult::Cancelled;
            }
            LoadedTarget::File(image)
        }
        Ok(metadata) if metadata.is_dir() => match series::index_directory_with(path, cancel) {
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

/// Persistent bounded pool for opening studies. Repeated F5/open requests
/// cancel older work instead of spawning new threads.
pub struct OpenPool {
    pool: LatestPool<PathBuf, LoadedTarget>,
}

impl OpenPool {
    pub fn spawn(wake: impl Fn() + Send + Sync + 'static) -> Option<Self> {
        Self::spawn_with_prefix("kddv-open", wake, |path, cancel| open_path(path, cancel))
    }

    fn spawn_with_prefix(
        prefix: &str,
        wake: impl Fn() + Send + Sync + 'static,
        opener: impl Fn(&Path, &CancelFlag) -> OpenResult + Send + Sync + 'static,
    ) -> Option<Self> {
        let job: JobFn<PathBuf, LoadedTarget> =
            Arc::new(move |path, cancel| match opener(path, cancel) {
                OpenResult::Ready(target) => Some(target),
                OpenResult::Cancelled => None,
            });
        LatestPool::spawn(prefix, 2, wake, job).map(|pool| Self { pool })
    }

    pub fn submit(&self, generation: u64, path: PathBuf) {
        self.pool.submit(generation, path);
    }

    pub fn reset(&self, generation: u64) {
        self.pool.reset(generation);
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
                move |path, cancel| {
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
}
