//! Window handling that GPUI doesn't cover.

use super::{Desktop, Frame};
use ::windows::Win32::Foundation::*;
use ::windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromRect};
use ::windows::Win32::UI::WindowsAndMessaging::*;
use ::windows::core::{HSTRING, w};
use gpui::{Pixels, Size, Window, WindowBounds, WindowKind};

/// Shows a message on top of everything, and waits until it is closed.
pub fn complain(text: &str) {
    let style = MB_ICONERROR | MB_SETFOREGROUND | MB_TOPMOST;
    unsafe { MessageBoxW(None, &HSTRING::from(text), w!("Vitals"), style) };
}

pub struct WindowsDesktop;

impl Desktop for WindowsDesktop {
    fn can_hide(&self) -> bool {
        true
    }

    fn can_pin(&self) -> bool {
        true
    }

    fn frame(&self, _: &Window) -> Frame {
        Frame::Marked
    }

    fn font(&self) -> &'static str {
        "Segoe UI"
    }

    /// The window opens hidden and `restore_placement` moves it.
    fn opening_bounds(
        &self,
        _: Option<[i32; 4]>,
        _: bool,
        _: &[Size<Pixels>],
    ) -> Option<WindowBounds> {
        None
    }

    fn strip_kinds(&self) -> Vec<WindowKind> {
        vec![WindowKind::PopUp]
    }

    fn prepare(&self, window: &Window) {
        if let Some(h) = hwnd(window) {
            vitals_adapters::os::set_window_icon(h);
        }
    }

    fn set_topmost(&self, window: &Window, on: bool) {
        set_topmost(window, on)
    }

    fn hide(&self, window: &Window) {
        hide(window)
    }

    fn reveal(&self, window: &Window, maximize: bool) {
        reveal(window, maximize)
    }

    fn placement(&self, window: &Window) -> Option<([i32; 4], bool)> {
        placement(window)
    }

    fn restore_placement(&self, window: &Window, saved: Option<[i32; 4]>) {
        restore_placement(window, saved)
    }

    fn strip_placer(
        &self,
        window: &Window,
        saved: Option<[i32; 2]>,
        size: [f32; 2],
    ) -> Box<dyn FnOnce()> {
        let (h, scale) = (hwnd(window), window.scale_factor());
        Box::new(move || {
            if let Some(h) = h {
                place_strip(h, scale, saved, size)
            }
        })
    }

    fn corner(&self, window: &Window) -> Option<[i32; 2]> {
        corner(window)
    }
}

fn hwnd(window: &Window) -> Option<HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let RawWindowHandle::Win32(h) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
        return None;
    };
    Some(HWND(h.hwnd.get() as *mut _))
}

fn set_topmost(window: &Window, on: bool) {
    let Some(h) = hwnd(window) else { return };
    let after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
    let _ = unsafe { SetWindowPos(h, Some(after), 0, 0, 0, 0, flags) };
}

fn hide(window: &Window) {
    if let Some(h) = hwnd(window) {
        let _ = unsafe { ShowWindowAsync(h, SW_HIDE) };
    }
}

/// Where the window sits when it isn't maximized, and whether it is maximized now.
fn placement(window: &Window) -> Option<([i32; 4], bool)> {
    let mut p = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    unsafe { GetWindowPlacement(hwnd(window)?, &mut p) }.ok()?;
    let r = p.rcNormalPosition;
    // A minimized window that will come back maximized still counts as maximized.
    let zoomed = p.showCmd == SW_SHOWMAXIMIZED.0 as u32
        || (p.showCmd == SW_SHOWMINIMIZED.0 as u32 && p.flags.contains(WPF_RESTORETOMAXIMIZED));
    Some(([r.left, r.top, r.right, r.bottom], zoomed))
}

/// Moves a still hidden window to where it was last time. The first time, or if no screen covers
/// that spot any more, it goes to the middle of the main screen.
fn restore_placement(window: &Window, saved: Option<[i32; 4]>) {
    unsafe {
        let rect = saved
            .map(|[left, top, right, bottom]| RECT { left, top, right, bottom })
            .filter(|r| !MonitorFromRect(r, MONITOR_DEFAULTTONULL).is_invalid())
            .unwrap_or_else(|| {
                let mut area = RECT { left: 0, top: 0, right: 1280, bottom: 900 };
                let out = Some(&mut area as *mut _ as *mut _);
                let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, out, Default::default());
                let scale = window.scale_factor();
                let w = ((1256.0 * scale) as i32).min(area.right - area.left);
                let h = ((930.0 * scale) as i32).min(area.bottom - area.top);
                let left = (area.left + area.right - w) / 2;
                let top = (area.top + area.bottom - h) / 2;
                RECT { left, top, right: left + w, bottom: top + h }
            });
        let p = WINDOWPLACEMENT {
            length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
            showCmd: SW_HIDE.0 as u32,
            rcNormalPosition: rect,
            ..Default::default()
        };
        if let Some(h) = hwnd(window) {
            let _ = SetWindowPlacement(h, &p);
        }
    }
}

/// Puts the strip where it was, or at the bottom right of the main screen, and shows it without
/// taking the keyboard from another program.
///
/// `size` is in logical pixels. It is set here because GPUI only applies a hidden window's own size
/// when the window is activated, which the strip never is. Run this outside GPUI's updates, or it
/// misses the change of size.
fn place_strip(h: HWND, scale: f32, saved: Option<[i32; 2]>, size: [f32; 2]) {
    unsafe {
        let (mut r, mut c) = (RECT::default(), RECT::default());
        let _ = GetWindowRect(h, &mut r);
        let _ = GetClientRect(h, &mut c);
        let [w, t] = size.map(|v| (v * scale).round() as i32);
        // The invisible frame around the content.
        let (w, t) = (w + (r.right - r.left) - c.right, t + (r.bottom - r.top) - c.bottom);
        let on_screen = |[x, y]: &[i32; 2]| {
            let r = RECT { left: *x, top: *y, right: x + w, bottom: y + t };
            !MonitorFromRect(&r, MONITOR_DEFAULTTONULL).is_invalid()
        };
        let [x, y] = saved.filter(on_screen).unwrap_or_else(|| {
            let mut area = RECT { left: 0, top: 0, right: 1280, bottom: 900 };
            let out = Some(&mut area as *mut _ as *mut _);
            let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, out, Default::default());
            [area.right - w - 12, area.bottom - t - 12]
        });
        let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
        let _ = SetWindowPos(h, Some(HWND_TOPMOST), x, y, w, t, flags);
    }
}

/// The window's top left corner in screen pixels.
fn corner(window: &Window) -> Option<[i32; 2]> {
    let mut r = RECT::default();
    unsafe { GetWindowRect(hwnd(window)?, &mut r) }.ok()?;
    Some([r.left, r.top])
}

/// Shows a hidden or minimized window and brings it to the front.
fn reveal(window: &Window, maximize: bool) {
    let Some(h) = hwnd(window) else { return };
    unsafe {
        let how = if maximize {
            SW_SHOWMAXIMIZED
        } else if IsIconic(h).as_bool() {
            SW_RESTORE
        } else {
            SW_SHOW
        };
        let _ = ShowWindowAsync(h, how);
        let _ = SetForegroundWindow(h);
    }
}
