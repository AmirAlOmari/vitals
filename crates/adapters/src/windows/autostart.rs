//! The registry entry that starts Vitals when the user signs in.

use std::path::Path;
use vitals_core::ports::Autostart;
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::*;
use windows::core::{PCWSTR, w};

pub struct RunKey;

impl Autostart for RunKey {
    fn enabled(&self) -> bool {
        startup_entry().is_some()
    }

    fn set(&self, on: bool) {
        set_starts_with_windows(on);
    }
}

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
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            RUN_VALUE,
            RRF_RT_REG_SZ,
            None,
            out,
            Some(&mut bytes),
        )
    };
    let len = (bytes as usize / 2).saturating_sub(1).min(buf.len());
    rc.is_ok().then(|| String::from_utf16_lossy(&buf[..len]))
}

fn set_starts_with_windows(on: bool) -> bool {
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
