//! What the windows need from the desktop beyond GPUI.
//!
//! A port like those in `vitals_core::ports`, but it speaks of GPUI windows, so it lives with the UI. The
//! core never learns that windows exist.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

use gpui::{Pixels, Size, Window, WindowBounds, WindowKind};
use std::rc::Rc;

/// The one for the system this was built for.
pub fn of_this_system() -> Rc<dyn Desktop> {
    #[cfg(target_os = "linux")]
    return Rc::new(linux::LinuxDesktop::new());
    #[cfg(windows)]
    return Rc::new(windows::WindowsDesktop);
}

/// Tells the user why Vitals is about to end. Returns once they had a chance to see it.
pub fn complain(text: &str) {
    eprintln!("{text}");
    #[cfg(windows)]
    windows::complain(text);
    // A notification was sent, by a thread that ends with the program.
    #[cfg(target_os = "linux")]
    std::thread::sleep(std::time::Duration::from_secs(1));
}

/// Who draws the main window's title bar and moves the window.
// No system uses all of them.
#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Frame {
    /// Vitals draws it. The system recognises the drag area and the buttons by where they are.
    Marked,
    /// Vitals draws it, and also handles moving, resizing and the buttons.
    Own,
    /// The system draws its own above the window.
    System,
}

pub trait Desktop {
    /// Whether a window can be hidden and shown again. Otherwise it is closed and opened anew.
    fn can_hide(&self) -> bool;
    /// Whether a program can keep its main window on top.
    fn can_pin(&self) -> bool;
    fn frame(&self, window: &Window) -> Frame;
    /// Font for all text.
    fn font(&self) -> &'static str;
    /// Position and size to open the main window with, where that has to be known beforehand.
    ///
    /// `screens` are the sizes of all screens.
    fn opening_bounds(
        &self,
        saved: Option<[i32; 4]>,
        maximized: bool,
        screens: &[Size<Pixels>],
    ) -> Option<WindowBounds>;
    /// The kinds of window to try for the compact strip, best first.
    fn strip_kinds(&self) -> Vec<WindowKind>;

    /// Called once for each main window, before it is shown.
    fn prepare(&self, window: &Window);
    fn set_topmost(&self, window: &Window, on: bool);
    fn hide(&self, window: &Window);
    /// Shows a hidden or minimized window and brings it to the front.
    fn reveal(&self, window: &Window, maximize: bool);
    /// Where the window sits when it isn't maximized, and whether it is maximized now.
    fn placement(&self, window: &Window) -> Option<([i32; 4], bool)>;
    fn restore_placement(&self, window: &Window, saved: Option<[i32; 4]>);
    /// Returns the job that puts the compact strip in place and shows it. The caller runs it once
    /// GPUI is not in the middle of an update.
    fn strip_placer(
        &self,
        window: &Window,
        saved: Option<[i32; 2]>,
        size: [f32; 2],
    ) -> Box<dyn FnOnce()>;
    /// The top left corner in screen pixels.
    fn corner(&self, window: &Window) -> Option<[i32; 2]>;
}
