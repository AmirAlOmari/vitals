//! Colours. The terminal's own are kept for text and background, so that light ones work too.

use ratatui::style::{Color, Modifier, Style};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use vitals_core::insight::Tone;

/// From Nerd Fonts. The names are those of the Material Design icons.
pub mod icon {
    pub const HEART_PULSE: char = '\u{f05f6}';
    pub const CPU_64_BIT: char = '\u{f0ee0}';
    pub const MEMORY: char = '\u{f035b}';
    pub const EXPANSION_CARD: char = '\u{f08ae}';
    pub const CHIP: char = '\u{f061a}';
    pub const HARDDISK: char = '\u{f02ca}';
    pub const ETHERNET: char = '\u{f0200}';
    pub const ROBOT: char = '\u{f06a9}';
    pub const VIEW_LIST: char = '\u{f0572}';
    pub const THERMOMETER: char = '\u{f050f}';
    pub const HISTORY: char = '\u{f02da}';
    pub const BRAIN: char = '\u{f09d1}';
    pub const SPEEDOMETER: char = '\u{f04c5}';
    pub const ALERT: char = '\u{f0026}';
    pub const PAUSE: char = '\u{f03e4}';
    pub const COG: char = '\u{f0493}';
    pub const KEYBOARD: char = '\u{f030c}';
    pub const SWITCH_ON: char = '\u{f0521}';
    pub const SWITCH_OFF: char = '\u{f0522}';
}

static RICH: AtomicBool = AtomicBool::new(false);

/// Whether the font has icons and partial blocks. A program can't find that out by itself.
pub fn rich() -> bool {
    RICH.load(Ordering::Relaxed)
}

pub fn set_rich(chosen: Option<bool>) {
    // Linux's text console, outside of any desktop, has a small font of its own.
    let usual = || cfg!(target_os = "linux") && std::env::var("TERM").is_ok_and(|t| t != "linux");
    RICH.store(chosen.unwrap_or_else(usual), Ordering::Relaxed);
}

/// An icon to put before a word, or nothing. The space also makes room for fonts with wide icons.
pub fn icon(c: char) -> String {
    if rich() { format!("{c} ") } else { String::new() }
}

/// Exact where the terminal says that it can, which is rarely passed on over SSH. Otherwise the
/// closest of the 256 that nearly every one has.
fn pick(exact: u32, close: u8) -> Color {
    static EXACT: OnceLock<bool> = OnceLock::new();
    let can = EXACT.get_or_init(|| {
        let says = std::env::var("COLORTERM").unwrap_or_default();
        cfg!(windows) || says == "truecolor" || says == "24bit"
    });
    if *can { Color::from_u32(exact) } else { Color::Indexed(close) }
}

pub fn blue() -> Color {
    pick(0x3987e5, 68)
}

/// The filling of a chart, brighter towards the top. `share` is the height, from 0 to 1.
pub fn shade(share: f32) -> Color {
    let mix = |low: u32, high: u32| (low as f32 + (high as f32 - low as f32) * share) as u32;
    pick(mix(0x25, 0x4f) << 16 | mix(0x58, 0x9c) << 8 | mix(0x9b, 0xf5), 68)
}

/// For peaks behind an average.
pub fn deep_blue() -> Color {
    pick(0x2a527f, 24)
}

pub fn orange() -> Color {
    pick(0xd95926, 166)
}

pub fn deep_orange() -> Color {
    pick(0x7d3a20, 94)
}

/// The marked moment, where the chart is filled, and where only its peaks reach.
pub fn marked() -> Color {
    pick(0xc5dcfa, 153)
}

pub fn marked_peak() -> Color {
    pick(0x7d94b3, 110)
}

/// Borders and empty parts of bars.
pub fn faint() -> Color {
    pick(0x4a505c, 240)
}

pub fn tone(t: Tone) -> Color {
    match t {
        Tone::Quiet => pick(0x868d99, 245),
        Tone::Busy => blue(),
        Tone::Good => pick(0x0aac23, 34),
        Tone::Warn => pick(0xfbb315, 214),
        Tone::Bad => pick(0xdc3c3d, 160),
    }
}

/// Labels and side notes.
pub fn dim() -> Style {
    Style::new().fg(tone(Tone::Quiet))
}

pub fn bold() -> Style {
    Style::new().add_modifier(Modifier::BOLD)
}

/// The chosen one of several.
pub fn chosen() -> Style {
    Style::new().fg(Color::White).bg(pick(0x2f5f9e, 25))
}
