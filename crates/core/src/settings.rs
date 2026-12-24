//! Choices that survive a restart.

use super::alerts::Limits;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sort {
    Cpu,
    Mem,
    Gpu,
    Vram,
    /// Bytes read and written.
    Io,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Settings {
    /// Left, top, right and bottom of the window when it isn't maximized, in screen pixels.
    pub window: Option<[i32; 4]>,
    pub maximized: bool,
    /// Whether the compact strip is open, and its top left corner in screen pixels.
    pub compact: bool,
    pub strip_at: Option<[i32; 2]>,
    pub interval_ms: u64,
    pub sort: Sort,
    pub pinned: bool,
    pub token_stats: bool,
    pub alerts: bool,
    pub limits: Limits,
    pub close_to_tray: bool,
    /// Whether the user has been told that closing keeps Vitals in the tray.
    pub tray_hint_shown: bool,
    /// Whether the terminal version draws with a Nerd Font. Depends on the system unless chosen.
    pub icons: Option<bool>,
    /// Whether to ask GitHub for new versions.
    pub updates: bool,
}

impl Settings {
    /// What to save when another running Vitals may have saved as well: what changed here since
    /// `was`, and everything else as in `theirs`.
    pub fn onto(&self, was: &Self, theirs: &Self) -> Self {
        fn pick<T: Copy + PartialEq>(mine: T, was: T, theirs: T) -> T {
            if mine == was { theirs } else { mine }
        }
        macro_rules! pick {
            ($field:ident) => {
                pick(self.$field, was.$field, theirs.$field)
            };
        }
        let limit = |i: usize| pick(self.limits.0[i], was.limits.0[i], theirs.limits.0[i]);
        // Every field by name, so that a new one can't be forgotten.
        Self {
            window: pick!(window),
            maximized: pick!(maximized),
            compact: pick!(compact),
            strip_at: pick!(strip_at),
            interval_ms: pick!(interval_ms),
            sort: pick!(sort),
            pinned: pick!(pinned),
            token_stats: pick!(token_stats),
            alerts: pick!(alerts),
            limits: Limits(std::array::from_fn(limit)),
            close_to_tray: pick!(close_to_tray),
            tray_hint_shown: pick!(tray_hint_shown),
            icons: pick!(icons),
            updates: pick!(updates),
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            window: None,
            maximized: false,
            compact: false,
            strip_at: None,
            interval_ms: 1000,
            sort: Sort::Cpu,
            pinned: false,
            token_stats: true,
            alerts: true,
            limits: Limits::default(),
            close_to_tray: true,
            tray_hint_shown: false,
            icons: None,
            updates: false,
        }
    }
}
