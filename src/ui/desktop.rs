//! What the windows need from the desktop beyond GPUI.
//!
//! A port like those in `core::ports`, but it speaks of GPUI windows, so it lives with the UI. The
//! core never learns that windows exist.

use gpui::Window;

pub trait Desktop {
    /// Called once for the main window, before it is shown.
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
