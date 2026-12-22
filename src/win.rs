//! Small Windows helpers that GPUI doesn't cover.

use gpui::Window;
use std::path::Path;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromRect};
use windows::Win32::Globalization::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

pub fn hwnd(window: &Window) -> Option<HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let RawWindowHandle::Win32(h) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
        return None;
    };
    Some(HWND(h.hwnd.get() as *mut _))
}

pub fn set_topmost(window: &Window, on: bool) {
    let Some(h) = hwnd(window) else { return };
    let after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
    let _ = unsafe { SetWindowPos(h, Some(after), 0, 0, 0, 0, flags) };
}

pub fn hide(window: &Window) {
    if let Some(h) = hwnd(window) {
        let _ = unsafe { ShowWindowAsync(h, SW_HIDE) };
    }
}

/// Where the window sits when it isn't maximized, and whether it is maximized now.
pub fn placement(window: &Window) -> Option<([i32; 4], bool)> {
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
pub fn restore_placement(window: &Window, saved: Option<[i32; 4]>) {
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
/// when the window is activated, which the strip never is. Call this outside GPUI's updates, or it
/// misses the change of size.
pub fn place_strip(h: HWND, scale: f32, saved: Option<[i32; 2]>, size: [f32; 2]) {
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
pub fn corner(window: &Window) -> Option<[i32; 2]> {
    let mut r = RECT::default();
    unsafe { GetWindowRect(hwnd(window)?, &mut r) }.ok()?;
    Some([r.left, r.top])
}

/// Shows a hidden or minimized window and brings it to the front.
pub fn reveal(window: &Window, maximize: bool) {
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

/// Claims `name` for this process. `false` means another copy already holds it.
pub fn claim(name: &str) -> bool {
    unsafe {
        // The handle is kept open on purpose: Windows releases it when the process ends.
        match CreateMutexW(None, false, &HSTRING::from(name)) {
            Ok(_) => GetLastError() != ERROR_ALREADY_EXISTS,
            Err(_) => false,
        }
    }
}

// ---- local time, written the way the user's Windows does ----

fn local(unix: f64) -> SYSTEMTIME {
    // Windows counts 100 ns steps from 1601.
    let ticks = (unix.max(0.0) * 1e7) as u64 + 116_444_736_000_000_000;
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut out) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        let _ = FileTimeToSystemTime(&ft, &mut utc);
        let _ = SystemTimeToTzSpecificLocalTime(None, &utc, &mut out);
    }
    out
}

pub fn clock(unix: f64, seconds: bool) -> String {
    let flags = if seconds { TIME_FORMAT_FLAGS(0) } else { TIME_NOSECONDS };
    let mut buf = [0u16; 40];
    let n = unsafe { GetTimeFormatEx(None, flags, Some(&local(unix)), None, Some(&mut buf)) };
    String::from_utf16_lossy(&buf[..(n as usize).saturating_sub(1)])
}

/// Like "Tue 22".
pub fn weekday(unix: f64) -> String {
    let mut buf = [0u16; 40];
    let (time, format) = (local(unix), w!("ddd d"));
    let n = unsafe {
        GetDateFormatEx(None, ENUM_DATE_FORMATS_FLAGS(0), Some(&time), format, Some(&mut buf), None)
    };
    String::from_utf16_lossy(&buf[..(n as usize).saturating_sub(1)])
}

// ---- starting with Windows ----

const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const RUN_VALUE: PCWSTR = w!("Vitals");

fn startup_command(exe: &Path) -> String {
    format!("\"{}\" --tray", exe.display())
}

/// The command Windows runs at sign-in, if starting with Windows is on.
fn startup_entry() -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut bytes = std::mem::size_of_val(&buf) as u32;
    let rc = unsafe {
        let out = Some(buf.as_mut_ptr() as *mut _);
        RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, RRF_RT_REG_SZ, None, out, Some(&mut bytes))
    };
    let len = (bytes as usize / 2).saturating_sub(1).min(buf.len());
    rc.is_ok().then(|| String::from_utf16_lossy(&buf[..len]))
}

pub fn starts_with_windows() -> bool {
    startup_entry().is_some()
}

pub fn set_starts_with_windows(on: bool) -> bool {
    unsafe {
        if !on {
            let rc = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE);
            return rc.is_ok() || rc == ERROR_FILE_NOT_FOUND;
        }
        let Ok(exe) = std::env::current_exe() else { return false };
        let command: Vec<u16> = startup_command(&exe).encode_utf16().chain([0]).collect();
        let bytes = (command.len() * 2) as u32;
        let data = Some(command.as_ptr() as *const _);
        RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, REG_SZ.0, data, bytes).is_ok()
    }
}

/// Points the sign-in entry at this copy if Vitals has been moved since it was made.
pub fn refresh_startup_entry() {
    let Ok(exe) = std::env::current_exe() else { return };
    if startup_entry().is_some_and(|c| c != startup_command(&exe)) {
        set_starts_with_windows(true);
    }
}
