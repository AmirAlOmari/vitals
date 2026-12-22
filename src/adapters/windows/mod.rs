//! Windows.

mod autostart;
mod cpu_temp;
mod desktop;
mod drive_temps;
mod pdh;
pub mod process;
mod system;
mod time;
mod tray;
mod wsl;

use crate::adapters::nvidia::Nvidia;
use crate::core::monitor::Monitor;
use crate::core::ports::{GpuProbe, TrayHandle};
use crate::ui::{Os, Words};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::HSTRING;

pub use cpu_temp::run_as_helper;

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

pub fn os() -> Os {
    autostart::refresh_startup_entry();
    Os {
        desktop: Rc::new(desktop::WindowsDesktop),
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
