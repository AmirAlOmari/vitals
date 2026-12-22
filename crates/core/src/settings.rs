//! Choices that survive a restart.

use super::alerts::Limits;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sort {
    Cpu,
    Mem,
    Gpu,
    Vram,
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
        }
    }
}
