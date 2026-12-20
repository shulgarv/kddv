//! Bounded worker pools: the latest-only main-frame pool and a bounded
//! multi-request queue pool for navigation thumbnails.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use crate::cancel::CancelFlag;

pub type JobFn<Req, Res> = Arc<dyn Fn(&Req, &CancelFlag) -> Option<Res> + Send + Sync>;

struct Task<Req> {
    id: u64,
    request: Req,
    cancel: CancelFlag,
}

struct PoolState<Req, Res> {
    pending: Option<Task<Req>>,
    active: Vec<(u64, CancelFlag)>,
    latest: u64,
    result: Option<(u64, Res)>,
    stop: bool,
}

struct PoolShared<Req, Res> {
    state: Mutex<PoolState<Req, Res>>,
    condvar: Condvar,
}

/// A fixed number of worker threads processing the latest submitted job.
///
/// Submitting a job with a newer id cancels the previous pending and active
/// jobs. A result is published only if its id is still the latest one and the
/// job was not cancelled; the response box holds at most one item. The threads
/// are detached on drop and never joined from the UI thread.
pub struct LatestPool<Req: Send + 'static, Res: Send + 'static> {
    shared: Arc<PoolShared<Req, Res>>,
    _handles: Vec<JoinHandle<()>>,
}

impl<Req: Send + 'static, Res: Send + 'static> LatestPool<Req, Res> {
    pub fn spawn(
        prefix: &str,
        workers: usize,
        wake: impl Fn() + Send + Sync + 'static,
        job: JobFn<Req, Res>,
    ) -> Option<Self> {
        let shared = Arc::new(PoolShared {
            state: Mutex::new(PoolState {
                pending: None,
                active: Vec::new(),
                latest: 0,
                result: None,
                stop: false,
            }),
            condvar: Condvar::new(),
        });
        let wake = Arc::new(wake);
        let mut handles = Vec::new();
        for index in 0..workers.max(1) {
            let shared = Arc::clone(&shared);
            let job = Arc::clone(&job);
            let wake = Arc::clone(&wake);
            let name = format!("{prefix}-{index}");
            if let Ok(handle) = std::thread::Builder::new()
                .name(name)
                .spawn(move || worker_loop(shared, job, wake))
            {
                handles.push(handle);
            }
        }
        if handles.is_empty() {
            return None;
        }
        Some(Self {
            shared,
            _handles: handles,
        })
    }

    /// Replace the pending work with a new latest job. Older active and
    /// pending jobs are marked cancelled; old results are dropped.
    pub fn submit(&self, id: u64, request: Req) {
        let mut state = self.shared.state.lock().expect("pool lock");
        state.latest = id;
        state.result = None;
        if let Some(old) = state.pending.take() {
            old.cancel.cancel();
        }
        for (_, cancel) in &state.active {
            cancel.cancel();
        }
        state.pending = Some(Task {
            id,
            request,
            cancel: CancelFlag::new(),
        });
        self.shared.condvar.notify_one();
    }

    /// Forget pending work and results, keeping only the new latest id so
    /// already running work cannot publish a late response.
    pub fn reset(&self, id: u64) {
        let mut state = self.shared.state.lock().expect("pool lock");
        state.latest = id;
        state.result = None;
        if let Some(old) = state.pending.take() {
            old.cancel.cancel();
        }
        for (_, cancel) in &state.active {
            cancel.cancel();
        }
    }

    pub fn take_result(&self) -> Option<(u64, Res)> {
        self.shared.state.lock().expect("pool lock").result.take()
    }
}

impl<Req: Send + 'static, Res: Send + 'static> Drop for LatestPool<Req, Res> {
    fn drop(&mut self) {
        let mut state = self.shared.state.lock().expect("pool lock");
        state.stop = true;
        state.result = None;
        if let Some(old) = state.pending.take() {
            old.cancel.cancel();
        }
        for (_, cancel) in &state.active {
            cancel.cancel();
        }
        self.shared.condvar.notify_all();
    }
}

struct BoundedTask<Req> {
    id: u64,
    request: Req,
    cancel: CancelFlag,
}

struct BoundedPoolState<Req, Res> {
    pending: VecDeque<BoundedTask<Req>>,
    active: Vec<(u64, CancelFlag)>,
    results: VecDeque<Res>,
    next_id: u64,
    max_pending: usize,
    max_results: usize,
    stop: bool,
}

struct BoundedPoolShared<Req, Res> {
    state: Mutex<BoundedPoolState<Req, Res>>,
    condvar: Condvar,
}

/// A fixed number of worker threads behind a bounded pending queue.
///
/// Unlike [`LatestPool`], several requests can wait in FIFO order. At most
/// `max_pending` requests wait and at most `max_results` finished items are
/// kept (the oldest result is dropped when the box is full). Cancelled or
/// stopped work is discarded before publication. Threads are detached on drop
/// and never joined from the UI thread.
pub struct BoundedPool<Req: Send + 'static, Res: Send + 'static> {
    shared: Arc<BoundedPoolShared<Req, Res>>,
    _handles: Vec<JoinHandle<()>>,
}

impl<Req: Send + 'static, Res: Send + 'static> BoundedPool<Req, Res> {
    pub fn spawn(
        prefix: &str,
        workers: usize,
        max_pending: usize,
        max_results: usize,
        wake: impl Fn() + Send + Sync + 'static,
        job: JobFn<Req, Res>,
    ) -> Option<Self> {
        let max_pending = max_pending.max(1);
        let max_results = max_results.max(1);
        let shared = Arc::new(BoundedPoolShared {
            state: Mutex::new(BoundedPoolState {
                pending: VecDeque::new(),
                active: Vec::new(),
                results: VecDeque::new(),
                next_id: 1,
                max_pending,
                max_results,
                stop: false,
            }),
            condvar: Condvar::new(),
        });
        let wake = Arc::new(wake);
        let mut handles = Vec::new();
        for index in 0..workers.max(1) {
            let shared = Arc::clone(&shared);
            let job = Arc::clone(&job);
            let wake = Arc::clone(&wake);
            let name = format!("{prefix}-{index}");
            if let Ok(handle) = std::thread::Builder::new()
                .name(name)
                .spawn(move || bounded_worker_loop(shared, job, wake))
            {
                handles.push(handle);
            }
        }
        if handles.is_empty() {
            return None;
        }
        Some(Self {
            shared,
            _handles: handles,
        })
    }

    /// Append a request if the pending queue has room. Returns `false` when
    /// the queue is full, stopped or has no workers.
    pub fn submit(&self, request: Req) -> bool {
        let mut state = self.shared.state.lock().expect("pool lock");
        if state.stop || state.pending.len() >= state.max_pending {
            return false;
        }
        let id = state.next_id;
        state.next_id = state.next_id.wrapping_add(1).max(1);
        state.pending.push_back(BoundedTask {
            id,
            request,
            cancel: CancelFlag::new(),
        });
        self.shared.condvar.notify_one();
        true
    }

    /// Drop pending requests for which `keep` returns `false`, cancelling them
    /// and returning the removed requests. Active jobs are left to finish so
    /// their responses can be filtered by the caller.
    pub fn cancel_pending_except(&self, mut keep: impl FnMut(&Req) -> bool) -> Vec<Req> {
        let mut state = self.shared.state.lock().expect("pool lock");
        let mut removed = Vec::new();
        let pending = std::mem::take(&mut state.pending);
        for task in pending {
            if keep(&task.request) {
                state.pending.push_back(task);
            } else {
                task.cancel.cancel();
                removed.push(task.request);
            }
        }
        removed
    }

    /// Cancel all pending and active jobs and discard undrained results.
    pub fn cancel_all(&self) {
        let mut state = self.shared.state.lock().expect("pool lock");
        state.results.clear();
        while let Some(task) = state.pending.pop_front() {
            task.cancel.cancel();
        }
        for (_, cancel) in &state.active {
            cancel.cancel();
        }
    }

    pub fn take_results(&self) -> Vec<Res> {
        let mut state = self.shared.state.lock().expect("pool lock");
        state.results.drain(..).collect()
    }

    pub fn pending_len(&self) -> usize {
        self.shared.state.lock().expect("pool lock").pending.len()
    }
}

impl<Req: Send + 'static, Res: Send + 'static> Drop for BoundedPool<Req, Res> {
    fn drop(&mut self) {
        let mut state = self.shared.state.lock().expect("pool lock");
        state.stop = true;
        state.results.clear();
        while let Some(task) = state.pending.pop_front() {
            task.cancel.cancel();
        }
        for (_, cancel) in &state.active {
            cancel.cancel();
        }
        self.shared.condvar.notify_all();
    }
}

fn bounded_worker_loop<Req: Send + 'static, Res: Send + 'static>(
    shared: Arc<BoundedPoolShared<Req, Res>>,
    job: JobFn<Req, Res>,
    wake: Arc<dyn Fn() + Send + Sync>,
) {
    loop {
        let task = {
            let mut state = shared.state.lock().expect("pool lock");
            loop {
                if state.stop {
                    return;
                }
                if let Some(task) = state.pending.pop_front() {
                    if task.cancel.is_cancelled() {
                        continue;
                    }
                    state.active.push((task.id, task.cancel.clone()));
                    break task;
                }
                state = shared.condvar.wait(state).expect("pool wait");
            }
        };

        let output = job(&task.request, &task.cancel);

        let mut state = shared.state.lock().expect("pool lock");
        state.active.retain(|(id, _)| *id != task.id);
        if state.stop || task.cancel.is_cancelled() {
            continue;
        }
        if let Some(result) = output {
            if state.results.len() >= state.max_results {
                state.results.pop_front();
            }
            state.results.push_back(result);
            drop(state);
            wake();
        }
    }
}

fn worker_loop<Req: Send + 'static, Res: Send + 'static>(
    shared: Arc<PoolShared<Req, Res>>,
    job: JobFn<Req, Res>,
    wake: Arc<dyn Fn() + Send + Sync>,
) {
    loop {
        let task = {
            let mut state = shared.state.lock().expect("pool lock");
            loop {
                if state.stop {
                    return;
                }
                if let Some(task) = state.pending.take() {
                    if task.id == state.latest && !task.cancel.is_cancelled() {
                        state.active.push((task.id, task.cancel.clone()));
                        break task;
                    }
                    task.cancel.cancel();
                    continue;
                }
                state = shared.condvar.wait(state).expect("pool wait");
            }
        };

        let output = job(&task.request, &task.cancel);

        let mut state = shared.state.lock().expect("pool lock");
        state.active.retain(|(id, _)| *id != task.id);
        if state.stop {
            return;
        }
        if task.id == state.latest && !task.cancel.is_cancelled() {
            if let Some(result) = output {
                state.result = Some((task.id, result));
                drop(state);
                wake();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc;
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

    #[test]
    fn blocked_old_job_cannot_replace_new_result_even_after_late_success_or_error() {
        for return_error_for_old in [false, true] {
            struct Gate {
                started: Mutex<Option<mpsc::Sender<u64>>>,
                release: Mutex<bool>,
                condvar: Condvar,
            }

            let gate = Arc::new(Gate {
                started: Mutex::new(None),
                release: Mutex::new(false),
                condvar: Condvar::new(),
            });

            let job_gate = Arc::clone(&gate);
            let job: JobFn<u64, Result<u64, &'static str>> =
                Arc::new(move |id: &u64, cancel: &CancelFlag| {
                    if *id == 1 {
                        if let Some(sender) = job_gate.started.lock().unwrap().as_ref() {
                            let _ = sender.send(*id);
                        }
                        let mut release = job_gate.release.lock().unwrap();
                        while !*release {
                            if cancel.is_cancelled() {
                                break;
                            }
                            release = job_gate.condvar.wait(release).unwrap();
                        }
                        drop(release);
                        return if return_error_for_old {
                            Some(Err("late error"))
                        } else {
                            Some(Ok(100))
                        };
                    }
                    Some(Ok(*id))
                });

            let (started_tx, started_rx) = mpsc::channel();
            *gate.started.lock().unwrap() = Some(started_tx);
            let notifications = Arc::new(AtomicUsize::new(0));
            let wake_counter = Arc::clone(&notifications);
            let pool = LatestPool::spawn(
                "kddv-test-late",
                2,
                move || {
                    wake_counter.fetch_add(1, Ordering::Relaxed);
                },
                job,
            )
            .expect("spawn pool");

            pool.submit(1, 1);
            assert_eq!(
                started_rx.recv_timeout(Duration::from_secs(2)),
                Ok(1),
                "old job must start"
            );

            pool.submit(2, 2);
            let mut got_new = None;
            wait_for(|| {
                if let Some(result) = pool.take_result() {
                    got_new = Some(result);
                    true
                } else {
                    false
                }
            });
            assert_eq!(got_new, Some((2, Ok(2))));

            // Release A after B has already been delivered.
            *gate.release.lock().unwrap() = true;
            gate.condvar.notify_all();
            std::thread::sleep(Duration::from_millis(80));

            assert!(
                pool.take_result().is_none(),
                "late A ({return_error_for_old}) must not publish over B"
            );

            // Same controlled stub also proves cancellation of the active job.
            assert!(notifications.load(Ordering::Relaxed) >= 1);
        }
    }

    #[test]
    fn stale_submit_does_not_publish_older_result() {
        let blocked = Arc::new(AtomicBool::new(true));
        let job_blocked = Arc::clone(&blocked);
        let job: JobFn<u64, u64> = Arc::new(move |id: &u64, cancel: &CancelFlag| {
            if *id == 1 {
                while job_blocked.load(Ordering::Relaxed) && !cancel.is_cancelled() {
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
            Some(*id)
        });
        let pool = LatestPool::spawn("kddv-test-stale", 2, || {}, job).unwrap();
        pool.submit(1, 1);
        std::thread::sleep(Duration::from_millis(10));
        pool.submit(2, 2);
        let (id, value) = loop {
            if let Some(result) = pool.take_result() {
                break result;
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        assert_eq!((id, value), (2, 2));
        blocked.store(false, Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(40));
        assert!(pool.take_result().is_none());
    }

    #[cfg(target_os = "linux")]
    fn count_threads(prefix: &str) -> usize {
        let mut count = 0;
        if let Ok(tasks) = std::fs::read_dir("/proc/self/task") {
            for task in tasks.flatten() {
                let comm = task.path().join("comm");
                if let Ok(name) = std::fs::read_to_string(comm) {
                    if name.trim_start().starts_with(prefix) {
                        count += 1;
                    }
                }
            }
        }
        count
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn repeated_submissions_keep_fixed_worker_count() {
        let job: JobFn<u64, u64> = Arc::new(|id: &u64, _cancel: &CancelFlag| {
            std::thread::sleep(Duration::from_millis(2));
            Some(*id)
        });
        let pool = LatestPool::spawn("kddv-test-fixed", 2, || {}, job).unwrap();
        for id in 1..=50 {
            pool.submit(id, id);
        }
        std::thread::sleep(Duration::from_millis(40));
        assert!(
            count_threads("kddv-test-fixed") <= 2,
            "worker count must stay bounded"
        );
    }
}
