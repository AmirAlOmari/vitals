//! Linux.

mod amd;
mod autostart;
pub mod card_power;
mod hwmon;
mod instance;
pub mod process;
mod system;
mod time;
mod tray;

use crate::nvidia::{Nvidia, NvidiaUse};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use vitals_core::monitor::Monitor;
use vitals_core::ports::{GpuProbe, GpuUseProbe, Os, TrayHandle, Words};

/// The user's home folder, or the current one if the system doesn't say.
fn home() -> PathBuf {
    std::env::var_os("HOME").unwrap_or_default().into()
}

/// A folder from an `XDG_…` variable, or its usual place under the home folder.
fn xdg(variable: &str, usual: &str) -> PathBuf {
    // Relative paths are invalid here and have to be ignored.
    let set = std::env::var_os(variable).map(PathBuf::from).filter(|p| p.is_absolute());
    set.unwrap_or_else(|| home().join(usual))
}

/// Nothing here needs admin rights.
pub fn run_as_helper() -> Option<i32> {
    None
}

/// Where Vitals keeps its files unless told otherwise.
pub fn data_dir() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share").join("vitals")
}

/// A separate NVIDIA card is shown before anything from AMD, which beside one is usually the small
/// GPU inside the processor. Among several from AMD, the one with the most memory of its own wins.
pub fn monitor() -> Monitor {
    let mut gpus: Vec<Box<dyn GpuProbe>> = Vec::new();
    let mut usage: Option<Box<dyn GpuUseProbe>> = None;
    if let Some(card) = Nvidia::new() {
        usage = Some(Box::new(NvidiaUse::new(&card)));
        gpus.push(Box::new(card));
    }
    let cards = amd::Amd::all(Path::new("/sys"));
    // Its temperature comes with its other readings.
    let shown = cards.first().filter(|_| gpus.is_empty()).map(|c| c.address().to_string());
    for card in cards {
        usage.get_or_insert_with(|| Box::new(amd::AmdUse::new(&card)));
        gpus.push(Box::new(card));
    }
    Monitor::new(
        Box::new(system::System::new()),
        gpus,
        usage.unwrap_or(Box::new(NoGpu)),
        vec![Box::new(hwmon::Hwmon::new(Path::new("/sys"), shown))],
    )
}

struct NoGpu;

impl GpuUseProbe for NoGpu {
    fn read(&mut self, _: &mut vitals_core::model::GpuUses) {}
}

/// `false` when another copy already uses this data folder. That one is asked to show itself.
pub fn first_copy(data_dir: &Path) -> bool {
    instance::claim(data_dir)
}

pub fn tray(_: &Path) -> Option<TrayHandle> {
    let (send, commands) = async_channel::unbounded();
    instance::listen(send.clone());
    Some((Box::new(tray::DbusTray::start(send)), commands))
}

/// Corrects the path in the startup entry, in case this program was moved. Only for the program that
/// is meant to start at login.
pub fn refresh_autostart() {
    autostart::refresh();
}

pub fn os() -> Os {
    Os {
        time: Rc::new(time::LinuxTime::new()),
        autostart: Box::new(autostart::DesktopEntry),
        guests: None,
        cpu_temp: None,
        words: Words {
            start_at_login: "Start at login",
            commit: "RAM + swap",
            commit_full: "RAM and swap nearly full",
            commit_over: "RAM and swap over",
        },
    }
}
