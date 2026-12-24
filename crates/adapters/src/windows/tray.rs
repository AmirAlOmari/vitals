//! The icon in the notification area, its menu, and notifications.
//!
//! It runs on its own thread with a hidden window, so it keeps working whatever the main window does.

use crate::icon;
use std::cell::RefCell;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::{Arc, Mutex};
use vitals_core::ports::{Tray, TrayCommand as Command, TrayHandle};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

#[derive(Default)]
struct Shared {
    tip: String,
    tip_changed: bool,
    paused: bool,
    compact: bool,
    notes: Vec<(String, String)>,
    visible: bool,
}

struct TrayIcon {
    hwnd: isize,
    shared: Arc<Mutex<Shared>>,
}

const ON_ICON: u32 = WM_APP + 1;
const ON_UPDATE: u32 = WM_APP + 2;
const ON_SHOW: u32 = WM_APP + 3;
/// For trying again to add the icon.
const RETRY: usize = 1;
const RETRY_MS: u32 = 2000;

struct Local {
    shared: Arc<Mutex<Shared>>,
    send: async_channel::Sender<Command>,
    icon: HICON,
    /// Sent by Explorer when it restarts and has lost all icons.
    taskbar_created: u32,
}

thread_local!(static LOCAL: RefCell<Option<Local>> = const { RefCell::new(None) });

/// A name shared by every Vitals that uses the same data folder.
pub fn instance_name(data_dir: &Path) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    data_dir.to_string_lossy().to_lowercase().hash(&mut h);
    format!("Vitals-{:016x}", h.finish())
}

/// Asks the copy that is already running to show its window.
pub fn show_existing(name: &str) {
    unsafe {
        if let Ok(h) = FindWindowW(&HSTRING::from(name), PCWSTR::null()) {
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            let _ = AllowSetForegroundWindow(pid);
            let _ = PostMessageW(Some(h), ON_SHOW, WPARAM(0), LPARAM(0));
        }
    }
}

/// `name` identifies this copy of Vitals. `None` when there is no notification area.
pub fn start(name: String) -> Option<TrayHandle> {
    let (send, commands) = async_channel::unbounded();
    let (ready, hwnd) = std::sync::mpsc::channel();
    let shared: Arc<Mutex<Shared>> = Arc::default();
    let s = shared.clone();
    std::thread::Builder::new()
        .name("tray".into())
        .spawn(move || run(&name, s, send, ready))
        .ok()?;
    let hwnd = hwnd.recv().ok()?;
    Some((Box::new(TrayIcon { hwnd, shared }), commands))
}

impl TrayIcon {
    fn update(&self, f: impl FnOnce(&mut Shared)) {
        f(&mut self.shared.lock().unwrap());
        let h = HWND(self.hwnd as *mut _);
        let _ = unsafe { PostMessageW(Some(h), ON_UPDATE, WPARAM(0), LPARAM(0)) };
    }
}

impl Tray for TrayIcon {
    fn visible(&self) -> bool {
        self.shared.lock().unwrap().visible
    }

    fn notify(&self, title: &str, body: &str) {
        self.update(|s| s.notes.push((title.into(), body.into())));
    }

    fn set_status(&self, tip: String, paused: bool, compact: bool) {
        let same = {
            let s = self.shared.lock().unwrap();
            s.tip == tip && s.paused == paused && s.compact == compact
        };
        if !same {
            self.update(|s| {
                s.tip = tip;
                s.tip_changed = true;
                s.paused = paused;
                s.compact = compact;
            });
        }
    }

    /// Takes the icon away at once instead of leaving a dead one until the pointer crosses it.
    fn remove(&self) {
        let h = HWND(self.hwnd as *mut _);
        unsafe { SendMessageW(h, WM_CLOSE, None, None) };
    }
}

fn run(
    name: &str,
    shared: Arc<Mutex<Shared>>,
    send: async_channel::Sender<Command>,
    ready: std::sync::mpsc::Sender<isize>,
) {
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else { return };
        let class = HSTRING::from(name);
        let wc = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: module.into(),
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        let icon = make_icon();
        LOCAL.set(Some(Local { shared, send, icon, taskbar_created }));
        // Not a message-only window: those don't get Explorer's restart broadcast.
        let Ok(h) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            &class,
            w!("Vitals"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        ) else {
            return;
        };
        add_icon(h);
        let _ = ready.send(h.0 as isize);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn data(h: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: h,
        uID: 1,
        ..Default::default()
    }
}

/// Copies text into a fixed field, always leaving room for the closing zero.
fn put(field: &mut [u16], text: &str) {
    let mut n = 0;
    for c in text.chars() {
        let mut buf = [0u16; 2];
        let units = c.encode_utf16(&mut buf);
        if n + units.len() >= field.len() {
            break;
        }
        field[n..n + units.len()].copy_from_slice(units);
        n += units.len();
    }
    field[n..].fill(0);
}

/// Right after signing in, Explorer may not be ready for icons, or too busy to answer in time. Then
/// it is tried again until it works.
unsafe fn add_icon(h: HWND) {
    let mut d = data(h);
    d.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE | NIF_SHOWTIP;
    d.uCallbackMessage = ON_ICON;
    LOCAL.with_borrow(|l| {
        if let Some(l) = l {
            d.hIcon = l.icon;
            let tip = l.shared.lock().unwrap().tip.clone();
            put(&mut d.szTip, if tip.is_empty() { "Vitals" } else { &tip });
        }
    });
    d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
    let visible = unsafe {
        // After a late answer the icon is there already, and only changing it works.
        let there = [NIM_ADD, NIM_MODIFY].into_iter().any(|m| Shell_NotifyIconW(m, &d).as_bool());
        there && Shell_NotifyIconW(NIM_SETVERSION, &d).as_bool()
    };
    LOCAL.with_borrow(|l| {
        if let Some(l) = l {
            l.shared.lock().unwrap().visible = visible;
        }
    });
    unsafe {
        if visible {
            let _ = KillTimer(Some(h), RETRY);
        } else {
            SetTimer(Some(h), RETRY, RETRY_MS, None);
        }
    }
}

unsafe fn apply_updates(h: HWND) {
    let (tip, notes, icon) = LOCAL.with_borrow(|l| {
        let l = l.as_ref().unwrap();
        let mut s = l.shared.lock().unwrap();
        let tip = std::mem::take(&mut s.tip_changed).then(|| s.tip.clone());
        (tip, std::mem::take(&mut s.notes), l.icon)
    });
    if let Some(tip) = tip {
        let mut d = data(h);
        d.uFlags = NIF_TIP | NIF_SHOWTIP;
        put(&mut d.szTip, &tip);
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) };
    }
    for (title, body) in notes {
        let mut d = data(h);
        d.uFlags = NIF_INFO;
        d.dwInfoFlags = NIIF_USER | NIIF_LARGE_ICON;
        d.hBalloonIcon = icon;
        put(&mut d.szInfoTitle, &title);
        put(&mut d.szInfo, &body);
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) };
    }
}

fn send(c: Command) {
    LOCAL.with_borrow(|l| {
        if let Some(l) = l {
            let _ = l.send.try_send(c);
        }
    });
}

unsafe fn menu(h: HWND, x: i32, y: i32) {
    let (paused, compact) = LOCAL.with_borrow(|l| {
        l.as_ref().map_or((false, false), |l| {
            let s = l.shared.lock().unwrap();
            (s.paused, s.compact)
        })
    });
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(m, MF_STRING, 1, w!("Open Vitals"));
        let _ = SetMenuDefaultItem(m, 1, 0);
        let check = if compact { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(m, MF_STRING | check, 4, w!("Compact strip"));
        let _ = AppendMenuW(m, MF_STRING, 2, if paused { w!("Resume") } else { w!("Pause") });
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(m, MF_STRING, 3, w!("Quit"));
        // Without this the menu stays open when the user clicks elsewhere.
        let _ = SetForegroundWindow(h);
        let picked =
            TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, x, y, None, h, None);
        let _ = DestroyMenu(m);
        match picked.0 {
            1 => send(Command::Show),
            2 => send(Command::Pause),
            3 => send(Command::Quit),
            4 => send(Command::Compact),
            _ => {}
        }
    }
}

unsafe extern "system" fn window_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            ON_UPDATE => apply_updates(h),
            ON_SHOW => send(Command::Show),
            WM_TIMER if w.0 == RETRY => add_icon(h),
            ON_ICON => match l.0 as u32 & 0xffff {
                NIN_SELECT | NIN_BALLOONUSERCLICK => send(Command::Show),
                WM_CONTEXTMENU => {
                    let (x, y) = (w.0 as u16 as i16, (w.0 >> 16) as u16 as i16);
                    menu(h, x.into(), y.into());
                }
                // Enter or Space on the focused icon.
                n if n == NIN_SELECT | NINF_KEY => send(Command::Show),
                _ => {}
            },
            WM_CLOSE => {
                let _ = Shell_NotifyIconW(NIM_DELETE, &data(h));
                let _ = DestroyWindow(h);
            }
            WM_DESTROY => PostQuitMessage(0),
            _ => {
                let restarted = LOCAL.with(|l| {
                    l.try_borrow()
                        .is_ok_and(|l| l.as_ref().is_some_and(|l| l.taskbar_created == msg))
                });
                if restarted {
                    add_icon(h);
                }
                return DefWindowProcW(h, msg, w, l);
            }
        }
        LRESULT(0)
    }
}

unsafe fn make_icon() -> HICON {
    unsafe {
        let bgra: Vec<[u8; 4]> = icon::pixels().iter().map(|&[r, g, b, a]| [b, g, r, a]).collect();
        let color = CreateBitmap(32, 32, 1, 32, Some(bgra.as_ptr() as *const _));
        let mask = CreateBitmap(32, 32, 1, 1, Some([0u8; 128].as_ptr() as *const _));
        let info =
            ICONINFO { fIcon: true.into(), hbmColor: color, hbmMask: mask, ..Default::default() };
        let icon = CreateIconIndirect(&info).unwrap_or_default();
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

/// Gives a window the same icon as the tray.
pub fn set_window_icon(h: HWND) {
    unsafe {
        let icon = Some(LPARAM(make_icon().0 as isize));
        SendMessageW(h, WM_SETICON, Some(WPARAM(ICON_BIG as usize)), icon);
        SendMessageW(h, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), icon);
    }
}

#[cfg(test)]
mod tests {
    use super::put;

    #[test]
    fn long_text_is_cut_between_characters() {
        let mut f = [7u16; 6];
        put(&mut f, "abc😀def");
        assert_eq!(String::from_utf16(&f[..5]).unwrap(), "abc😀");
        assert_eq!(f[5], 0);
        put(&mut f, "abcd😀");
        assert_eq!(f, [97, 98, 99, 100, 0, 0]);
    }
}
