//! Takes the readings, on a thread of its own.

use crate::model::Snapshot;
use crate::monitor::Monitor;
use crate::settings::Settings;
use async_channel::{Receiver, Sender};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::Thread;
use std::time::{Duration, Instant};

/// Settings that a user interface changes and the background threads read.
pub struct Control {
    pub interval_ms: AtomicU64,
    pub paused: AtomicBool,
    pub token_stats: Arc<AtomicBool>,
    sampler: OnceLock<Thread>,
}

impl Control {
    pub fn new(s: &Settings) -> Arc<Self> {
        Arc::new(Self {
            interval_ms: AtomicU64::new(s.interval_ms),
            paused: AtomicBool::new(false),
            token_stats: Arc::new(AtomicBool::new(s.token_stats)),
            sampler: OnceLock::new(),
        })
    }

    /// Applies a changed setting now instead of after the current wait.
    pub fn wake(&self) {
        if let Some(t) = self.sampler.get() {
            t.unpark();
        }
    }
}

/// Starts reading. `monitor` makes the monitor on the new thread, because its probes stay there.
pub fn start(
    control: &Arc<Control>,
    monitor: impl FnOnce() -> Monitor + Send + 'static,
) -> Receiver<Snapshot> {
    let (send, samples) = async_channel::bounded(4);
    let c = control.clone();
    let thread = std::thread::Builder::new()
        .name("sampler".into())
        .spawn(move || run(monitor(), &c, &send))
        .expect("start sampler thread");
    let _ = control.sampler.set(thread.thread().clone());
    samples
}

fn run(mut monitor: Monitor, control: &Control, send: &Sender<Snapshot>) {
    let mut next = Instant::now() + Duration::from_millis(500);
    loop {
        // `park_timeout` may return early, so wait against a deadline.
        let mut interval = Duration::from_millis(control.interval_ms.load(Ordering::Relaxed));
        while Instant::now() < next {
            std::thread::park_timeout(next - Instant::now());
            interval = Duration::from_millis(control.interval_ms.load(Ordering::Relaxed));
            next = next.min(Instant::now() + interval);
        }
        next = Instant::now() + interval;
        if control.paused.load(Ordering::Relaxed) {
            continue;
        }
        if send.send_blocking(monitor.sample()).is_err() {
            return;
        }
    }
}
