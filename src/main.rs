#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod adapters;
mod core;
mod ui;

use crate::core::model::Snapshot;
use crate::core::ports::{ModelServer, SettingsStore};
use adapters::files::{history::HistoryFiles, requests::RequestFile, settings::SettingsFile};
use adapters::{lm_studio, os};
use gpui::*;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Settings the UI changes and the background threads read.
pub struct Control {
    pub interval_ms: AtomicU64,
    pub paused: AtomicBool,
    pub token_stats: Arc<AtomicBool>,
    sampler: std::sync::OnceLock<std::thread::Thread>,
}

impl Control {
    /// Applies a changed setting now instead of after the current wait.
    pub fn wake(&self) {
        if let Some(t) = self.sampler.get() {
            t.unpark();
        }
    }
}

/// Where Vitals keeps its files. `VITALS_DATA_DIR` moves them, which also lets a second copy run.
fn data_dir() -> PathBuf {
    match std::env::var_os("VITALS_DATA_DIR").filter(|d| !d.is_empty()) {
        Some(dir) => dir.into(),
        None => os::data_dir(),
    }
}

fn main() {
    // First of all, so that nothing else of Vitals ever runs with admin rights.
    if let Some(code) = os::run_as_helper() {
        std::process::exit(code);
    }
    if std::env::args().any(|a| a == "--dump") {
        return dump();
    }
    let data_dir = data_dir();
    if !os::first_copy(&data_dir) {
        return;
    }
    let start_hidden = std::env::args().any(|a| a == "--tray");
    let store = Box::new(SettingsFile(data_dir.clone()));
    let settings = store.load();
    let control = Arc::new(Control {
        interval_ms: AtomicU64::new(settings.interval_ms),
        paused: AtomicBool::new(false),
        token_stats: Arc::new(AtomicBool::new(settings.token_stats)),
        sampler: Default::default(),
    });
    let models =
        Arc::new(lm_studio::start(control.token_stats.clone(), RequestFile(data_dir.clone())));
    let history = Box::new(HistoryFiles::new(data_dir.join("history")));
    let (tx, rx) = async_channel::bounded(4);
    let c = control.clone();
    let thread = std::thread::Builder::new()
        .name("sampler".into())
        .spawn(move || sample_loop(&c, &tx))
        .expect("start sampler thread");
    let _ = control.sampler.set(thread.thread().clone());

    // Vitals decides itself when to end, because it can run without any window.
    let app = gpui_platform::application().with_quit_mode(QuitMode::Explicit);
    app.run(move |cx: &mut App| {
        let setup = ui::Setup {
            os: os::os(),
            control,
            models,
            samples: rx,
            settings,
            store,
            history,
            tray: os::tray(&data_dir),
            start_hidden,
        };
        let vitals = cx.new(|cx| ui::Vitals::new(setup, cx));
        vitals.update(cx, |v, cx| v.begin(cx));
        // Kept alive here for as long as the program runs, whether or not a window shows it.
        cx.set_global(KeepAlive(vitals));
    });
}

struct KeepAlive(#[allow(dead_code)] Entity<ui::Vitals>);
impl Global for KeepAlive {}

fn sample_loop(control: &Control, tx: &async_channel::Sender<Snapshot>) {
    let mut monitor = os::monitor();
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
        if tx.send_blocking(monitor.sample()).is_err() {
            return;
        }
    }
}

/// `vitals --dump`: prints one reading as text and exits.
fn dump() {
    let models = lm_studio::start(Arc::new(AtomicBool::new(false)), RequestFile(data_dir()));
    let mut monitor = os::monitor();
    let mut s = Snapshot::default();
    for _ in 0..2 {
        std::thread::sleep(Duration::from_millis(1000));
        s = monitor.sample();
    }
    s.procs.sort_by_key(|p| std::cmp::Reverse(p.vram.max(p.mem)));
    let mut rank = 0;
    s.procs.retain(|p| {
        rank += 1;
        rank <= 12 || p.cpu >= 1.0
    });
    println!("{s:#?}\n{:#?}", models.state().lock().unwrap());
}
