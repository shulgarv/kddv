//! Opt-in, session-local counters. No identifiers, images, logging or repaint requests.
use eframe::egui;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Worker {
    started: u64,
    stopped: u64,
    done: u64,
    fast: u64,
    general: u64,
    gpu: u64,
    fallback: Option<&'static str>,
    finished: Option<Instant>,
    compute: Duration,
    running: Option<Instant>,
}

#[derive(Default)]
pub(super) struct Probe {
    worker: Arc<Mutex<Worker>>,
    pub submitted: u64,
    pub revoked: u64,
    pub taken: u64,
    pub published: u64,
    pub uploads: u64,
    pub direct: u64,
    pub flushes: u64,
    pub flush_time: Duration,
    wait: Duration,
    pub texture: Duration,
}

#[derive(Clone)]
pub(super) struct JobProbe(Arc<Mutex<Worker>>);

// A failed worker must not take down the UI over best-effort counters.
fn counters(worker: &Mutex<Worker>) -> std::sync::MutexGuard<'_, Worker> {
    worker
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl JobProbe {
    pub fn start(&self) {
        let mut w = counters(&self.0);
        w.started += 1;
        w.running = Some(Instant::now());
    }

    pub fn gpu(&self, fallback: Option<&'static str>) {
        let mut w = counters(&self.0);
        w.fallback = fallback;
        w.gpu += u64::from(fallback.is_none());
    }

    pub fn path(&self, aligned: bool) {
        let mut w = counters(&self.0);
        if aligned {
            w.fast += 1;
        } else {
            w.general += 1;
        }
    }

    pub fn finish(&self, success: Option<bool>) {
        let now = Instant::now();
        let mut w = counters(&self.0);
        let start = w.running.take();
        match success {
            None => w.stopped += 1,
            Some(true) => {
                w.done += 1;
                w.finished = Some(now);
                w.compute = now - start.unwrap_or(now);
            }
            Some(false) => {}
        }
    }
}

#[test]
fn poisoned_counters_do_not_interrupt_viewing() {
    let mut probe = Probe::default();
    let job = probe.job();
    let failed = std::panic::catch_unwind(|| {
        let _guard = counters(&job.0);
        panic!("synthetic worker failure");
    });
    assert!(failed.is_err());
    job.start();
    job.finish(Some(true));
    probe.received();
    assert!(probe.summary().contains("done 1  take 1"));
}

impl Probe {
    pub fn requested() -> bool {
        static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ENABLED.get_or_init(|| {
            std::env::var_os("KDDV_SLAB_STATS").as_deref() == Some(std::ffi::OsStr::new("1"))
        })
    }

    pub fn enabled() -> Option<Self> {
        Self::requested().then(Self::default)
    }

    pub fn job(&self) -> JobProbe {
        JobProbe(self.worker.clone())
    }

    // One worker; no newer job can be submitted between take_result and this call.
    pub fn received(&mut self) {
        self.taken += 1;
        if let Some(end) = counters(&self.worker).finished {
            self.wait = end.elapsed();
        }
    }

    pub fn summary(&self) -> String {
        let profile = if cfg!(debug_assertions) {
            "debug assertions ON"
        } else {
            "debug assertions OFF"
        };
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let w = counters(&self.worker);
        let path = match w.fallback {
            Some(reason) => format!("CPU ({reason})"),
            None if w.gpu > 0 => "GPU".to_owned(),
            None => "CPU".to_owned(),
        };
        format!("SLAB {path} | GPU {} direct {} | {profile}\nFAST {}  GENERAL {}  running {:.1} ms\nflush {} ({:.1} ms total)  submit {}  revoke {}\nstart {}  stop {}  done {}  take {}  publish {}  upload {}\nlast ms: work {:.1}  wait UI {:.1}  texture {:.1}",
            w.gpu, self.direct, w.fast, w.general, ms(w.running.map_or(Duration::ZERO, |t| t.elapsed())),
            self.flushes, ms(self.flush_time), self.submitted, self.revoked,
            w.started, w.stopped, w.done, self.taken, self.published, self.uploads,
            ms(w.compute), ms(self.wait), ms(self.texture))
    }

    // Draw after CentralPanel on the root layer without adding a hit region.
    pub fn draw(ui: &egui::Ui, mpr: Option<&super::MprUi>) {
        let text = match mpr.and_then(|m| m.stats.as_ref().map(|stats| (m, stats))) {
            Some((m, stats)) => {
                let basis = if m.view.is_oblique() {
                    "OBLIQUE"
                } else {
                    "BASE"
                };
                format!(
                    "{:?} {:?} {basis}\n{}",
                    m.layout,
                    m.active_projection(),
                    stats.summary()
                )
            }
            None => "SLAB STATS ON | waiting for single MPR".to_owned(),
        };
        let painter = ui.painter();
        let screen = ui.clip_rect().shrink(8.0);
        let galley = painter.layout(
            text,
            egui::FontId::monospace(13.0),
            egui::Color32::WHITE,
            screen.width().max(1.0),
        );
        let pos = screen.left_bottom() - egui::vec2(0.0, galley.size().y);
        painter.rect_filled(
            egui::Rect::from_min_size(pos, galley.size()).expand(4.0),
            3.0,
            egui::Color32::from_black_alpha(210),
        );
        painter.galley(pos, galley, egui::Color32::WHITE);
    }
}
