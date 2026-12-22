#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod chart;
mod lm;
mod pdh;
mod sys;
mod ui;

use gpui::*;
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

fn main() {
    if std::env::args().any(|a| a == "--dump") {
        return dump();
    }
    let control = Arc::new(Control {
        interval_ms: AtomicU64::new(1000),
        paused: AtomicBool::new(false),
        token_stats: Arc::new(AtomicBool::new(true)),
        sampler: Default::default(),
    });
    let lm = lm::start(control.token_stats.clone());
    let (tx, rx) = async_channel::bounded(4);
    let c = control.clone();
    let thread = std::thread::Builder::new()
        .name("sampler".into())
        .spawn(move || sample_loop(&c, &tx))
        .expect("start sampler thread");
    let _ = control.sampler.set(thread.thread().clone());

    gpui_platform::application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1240.), px(860.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(420.), px(360.))),
            titlebar: Some(TitlebarOptions {
                title: Some("Vitals".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            ..Default::default()
        };
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let window = cx.open_window(options, |window, cx| {
            cx.new(|cx| ui::Vitals::new(control, lm, rx, window, cx))
        });
        cx.spawn(async move |cx| {
            window.await.expect("open window");
            cx.update(|cx| cx.activate(true));
        })
        .detach();
    });
}

fn sample_loop(control: &Control, tx: &async_channel::Sender<sys::Snapshot>) {
    let mut sampler = sys::Sampler::new();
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
        if tx.send_blocking(sampler.sample()).is_err() {
            return;
        }
    }
}

/// `vitals --dump`: prints one reading as text and exits.
fn dump() {
    let lm = lm::start(Arc::new(AtomicBool::new(false)));
    let mut sampler = sys::Sampler::new();
    let mut s = sys::Snapshot::default();
    for _ in 0..2 {
        std::thread::sleep(Duration::from_millis(1000));
        s = sampler.sample();
    }
    s.procs.sort_by_key(|p| std::cmp::Reverse(p.vram.max(p.mem)));
    let mut rank = 0;
    s.procs.retain(|p| {
        rank += 1;
        rank <= 12 || p.cpu >= 1.0
    });
    println!("{s:#?}\n{:#?}", lm.lock().unwrap());
}
