//! Windows.

mod autostart;
pub mod card_power;
mod cpu_temp;
mod drive_temps;
mod pdh;
pub mod process;
mod system;
mod time;
mod tray;
mod wsl;

use crate::nvidia::Nvidia;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use vitals_core::monitor::Monitor;
use vitals_core::ports::{GpuProbe, Os, TrayHandle, Words};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::HSTRING;

pub use cpu_temp::run_as_helper;
pub use tray::set_window_icon;

/// Where Vitals keeps its files unless told otherwise.
pub fn data_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Vitals")
}

pub fn monitor() -> Monitor {
    let gpus = Nvidia::new().map(|g| Box::new(g) as Box<dyn GpuProbe>).into_iter().collect();
    Monitor::new(
        Box::new(system::System::new()),
        gpus,
        Box::new(system::ProcessGpu::new()),
        vec![Box::new(cpu_temp::Reader::default()), Box::new(drive_temps::DriveTemps::default())],
    )
}

/// `false` when another copy already uses this data folder. That one is asked to show itself.
pub fn first_copy(data_dir: &Path) -> bool {
    let name = tray::instance_name(data_dir);
    let first = claim(&name);
    if !first {
        tray::show_existing(&name);
    }
    first
}

fn claim(name: &str) -> bool {
    unsafe {
        // The handle is kept open on purpose: Windows releases it when the process ends.
        match CreateMutexW(None, false, &HSTRING::from(name)) {
            Ok(_) => GetLastError() != ERROR_ALREADY_EXISTS,
            Err(_) => false,
        }
    }
}

pub fn tray(data_dir: &Path) -> Option<TrayHandle> {
    tray::start(tray::instance_name(data_dir))
}

/// Corrects the path in the startup entry, in case this program was moved. Only for the program that
/// is meant to start at login.
pub fn refresh_autostart() {
    autostart::refresh_startup_entry();
}

pub fn os() -> Os {
    Os {
        time: Rc::new(time::WindowsTime),
        autostart: Box::new(autostart::RunKey),
        guests: Some(Box::new(wsl::Wsl)),
        cpu_temp: cpu_temp::Helper::new().map(|h| Box::new(h) as _),
        words: Words {
            start_at_login: "Start with Windows",
            commit: "Committed",
            commit_full: "Commit nearly full",
            commit_over: "Reserved memory over",
        },
    }
}
