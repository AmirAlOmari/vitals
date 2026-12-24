//! A folder and a history for the tests of the files.

use super::history::HistoryFiles;
use super::recorder::Recorder;
use std::path::PathBuf;
use vitals_core::history::*;

/// Deleted at the end of the test.
pub struct Dir(pub PathBuf);

impl Dir {
    pub fn new(name: &str) -> Self {
        let d = std::env::temp_dir().join(format!("vitals-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        Self(d)
    }

    pub fn files(&self) -> HistoryFiles {
        HistoryFiles::new(self.0.clone(), Recorder::new(self.0.clone()))
    }

    /// Like a Vitals that starts at `now`.
    pub fn open(&self, now: u32) -> Store {
        Store::new(Box::new(self.files()), now, &[HOUR, YEAR])
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub const HOUR: (Grain, u32) = (Grain::Fine, 15);
pub const YEAR: (Grain, u32) = (Grain::Coarse, 365 * DAY_S / SLOTS as u32);

/// The start of an hour, two hours into a day.
pub const NOW: u32 = 20_000 * DAY_S + 7200;

pub const fn window((grain, slot_s): (Grain, u32), end: u32) -> Window {
    Window {
        from: end.div_ceil(slot_s) * slot_s - slot_s * SLOTS as u32,
        slot_s,
        slots: SLOTS,
        grain,
    }
}

/// Averages and peaks of a number.
pub fn line(s: &mut Store, key: &str, w: &Window) -> Vec<(f32, f32)> {
    s.load(true);
    let id = s.find_key(key).unwrap();
    let l = s.line(id, w);
    l.values.into_iter().zip(l.peaks).collect()
}

/// The slots of a line that have readings.
pub fn known(l: &[(f32, f32)]) -> Vec<(f32, f32)> {
    l.iter().copied().filter(|v| v.0.is_finite()).collect()
}
