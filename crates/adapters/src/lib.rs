//! The outside of the onion: each module makes one outside thing fit a port from
//! `vitals_core::ports`.

pub mod export;
pub mod files;
mod icon;
#[cfg(target_os = "linux")]
pub mod linux;
pub mod lm_studio;
pub mod nvidia;
pub mod releases;
#[cfg(windows)]
pub mod windows;

/// The adapters for the operating system this was built for.
#[cfg(target_os = "linux")]
pub use linux as os;
#[cfg(windows)]
pub use windows as os;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use vitals_core::model::Snapshot;
use vitals_core::ports::ModelServer;

/// Where Vitals keeps its files. `VITALS_DATA_DIR` moves them, which also lets a second copy run.
pub fn data_dir() -> PathBuf {
    match std::env::var_os("VITALS_DATA_DIR").filter(|d| !d.is_empty()) {
        Some(dir) => dir.into(),
        None => os::data_dir(),
    }
}

/// One reading as text, for `--dump`.
pub fn dump() -> String {
    let dir = data_dir();
    let log = files::requests::RequestFile::new(dir.clone(), files::recorder::Recorder::new(dir));
    let models = lm_studio::start(Arc::new(AtomicBool::new(false)), log);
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
    format!("{s:#?}\n{:#?}", models.state().lock().unwrap())
}
