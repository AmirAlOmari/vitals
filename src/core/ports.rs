//! Everything the core needs from outside, as traits.

use super::history::{Causes, Entry, Record};
use super::lm;
use super::model::{Gpu, GpuUses, LinuxGuests, Snapshot, Temp};
use super::requests::Request;
use super::settings::Settings;
use std::io;
use std::sync::Mutex;

/// CPU, memory, disks, network and processes.
pub trait SystemProbe {
    /// Fills in everything except the GPU. `gpu` holds what each process uses on the GPU.
    ///
    /// PERF: a pure port would return separate CPU, memory, disk, network and process readings, and
    /// the core would join GPU use to the processes. Instead the adapter writes into the snapshot
    /// and joins while it walks the kernel's process list. That list has hundreds of entries every
    /// second, and this way it is walked once with no list of single processes in between.
    fn read(&mut self, out: &mut Snapshot, gpu: &GpuUses);
}

/// One graphics card's totals.
pub trait GpuProbe {
    fn read(&mut self) -> Option<Gpu>;
}

/// GPU use per process.
pub trait GpuUseProbe {
    /// Replaces the contents of `out`.
    ///
    /// PERF: takes the caller's map instead of returning a new one, so its memory is reused.
    fn read(&mut self, out: &mut GpuUses);

    /// How many readings to skip between calls. For sources that are slow to ask.
    fn every(&self) -> u64 {
        1
    }
}

/// Temperatures of anything but the shown GPU, which reports its own.
pub trait TemperatureProbe {
    /// Adds what it finds. Names may repeat, for two drives of the same model.
    fn read(&mut self, out: &mut Vec<Temp>);
}

pub trait SettingsStore {
    /// Never fails: anything missing or damaged gives the default.
    fn load(&self) -> Settings;
    fn save(&self, s: &Settings) -> io::Result<()>;
}

/// The saved ten-second records.
pub trait HistoryLog {
    /// Deletes what is older than the day of `since`, and returns the rest, oldest first.
    fn load(&mut self, since: u32) -> Vec<Record>;
    /// The program names used in [`Causes`], in order.
    fn names(&self) -> Vec<String>;
    /// `names` holds all names. Only new ones have to be written.
    fn append(&mut self, entries: &[Entry], names: &[String], keep_since: u32) -> io::Result<()>;
    /// What was busy during the record at `t`.
    ///
    /// PERF: a pure model would make the causes part of [`Record`]. They would take most of its
    /// memory, all week long, and are only looked at after a click. So they stay in the file and
    /// the core knows that this one call reads from disk.
    fn causes(&self, t: u32) -> Option<Causes>;
}

pub trait RequestLog: Send {
    fn load(&self) -> Vec<Request>;
    fn append(&self, requests: &[Request]) -> io::Result<()>;
}

/// A local program that runs language models.
pub trait ModelServer: Send + Sync {
    /// PERF: the UI gets the live, locked state instead of messages. Token speeds change many
    /// times a second while the screen shows them once, so nothing is sent that nobody looks at.
    fn state(&self) -> &Mutex<lm::State>;
    /// Loads the model `target`, or unloads the copy `target`. Blocks until done. The outcome is
    /// kept in the state.
    fn change(&self, model: String, target: &str, load: bool);
}

/// Linux systems running inside this one.
pub trait Guests {
    /// Whether this process stands for all of them.
    fn is_host_process(&self, name: &str) -> bool;
    /// Reads repeatedly until the result is dropped.
    fn watch(&self, cores: usize) -> Box<dyn GuestWatch>;
}

pub type GuestReading = Option<Result<LinuxGuests, String>>;

pub trait GuestWatch {
    fn latest(&self) -> GuestReading;
}

/// The icon in the notification area, and notifications.
pub trait Tray {
    /// Whether the icon is really there. Some desktops have no place for one.
    fn visible(&self) -> bool;
    fn notify(&self, title: &str, body: &str);
    /// `tip` is the text shown when the pointer rests on the icon.
    fn set_status(&self, tip: String, paused: bool, compact: bool);
    /// Takes the icon away.
    fn remove(&self);
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TrayCommand {
    Show,
    Compact,
    Pause,
    Quit,
}

pub type TrayHandle = (Box<dyn Tray>, async_channel::Receiver<TrayCommand>);

/// Starting when the user signs in.
pub trait Autostart {
    fn enabled(&self) -> bool;
    fn set(&self, on: bool);
}

/// Readings that the system only gives to a helper with admin rights. The user decides.
pub trait ExtraSensors {
    fn state(&self) -> Extra;
    /// Returns at once. The system then asks the user for admin rights.
    fn set(&self, on: bool);
}

#[derive(Clone, Copy, PartialEq, Debug)]
// Linux has nothing to ask for.
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Extra {
    /// With what went wrong or remains to be done, if anything.
    Off(Option<&'static str>),
    On(Option<&'static str>),
    /// For the user's answer, or for the setup after it.
    Waiting,
}

/// Local time, written the way the user's system does.
pub trait LocalTime {
    fn clock(&self, unix: f64, seconds: bool) -> String;
    /// Like "Tue 22".
    fn weekday(&self, unix: f64) -> String;
}
