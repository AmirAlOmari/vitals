//! Everything the core needs from outside, as traits.

use super::alerts::PastAlert;
use super::history::{Causes, Grain, NamedCauses, Pair, Row};
use super::lm;
use super::model::{Gpu, GpuUses, LinuxGuests, Snapshot, Temp};
use super::requests::Request;
use super::settings::Settings;
use std::io;
use std::rc::Rc;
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
    /// Saves what differs from `was`, which this copy of Vitals loaded or saved last. The rest may
    /// have been changed by another copy, and stays.
    fn save(&self, s: &Settings, was: &Settings) -> io::Result<()>;
}

/// The saved records of both kinds.
pub trait HistoryLog {
    /// The program names known so far, in order.
    fn names(&self) -> Vec<String>;
    /// Adds records and deletes those from before `keep_since`, or a bit less of them. `keys` says
    /// what the values are, and `names` holds all names that [`Row::causes`] counts through. Only
    /// new ones have to be written. Does nothing while another copy of Vitals records the same
    /// readings.
    fn append(
        &mut self,
        grain: Grain,
        rows: &[Row],
        keys: &[String],
        names: &[String],
        keep_since: u32,
    ) -> io::Result<()>;
    /// What was busy during the record at `t`.
    fn causes(&self, grain: Grain, t: u32) -> Option<NamedCauses>;
    /// Reads on any thread, and while more is added.
    fn reader(&self) -> Box<dyn HistoryReader>;
}

pub trait HistoryReader: Send {
    /// Hands over what was saved from one time to before another.
    ///
    /// PERF: a pure port would return whole records, in order. Instead each file's numbers are
    /// handed over as they lie there, so those of the same time may come in two parts, and the first
    /// part of a later record before the second of an earlier one. That saves copying a hundred
    /// thousand of them for a sum that doesn't care.
    fn read(&self, grain: Grain, from: u32, to: u32, f: &mut dyn FnMut(Item));
}

pub enum Item<'a> {
    /// What the values that follow are, until the next keys.
    Keys(&'a [String]),
    /// The time, one value per key, and with the main numbers what was busy. The programs are
    /// numbered as in [`HistoryLog::names`].
    Values(u32, &'a [Pair], Option<&'a Causes>),
}

pub trait RequestLog: Send {
    fn load(&self) -> Vec<Request>;
    fn append(&self, requests: &[Request]) -> io::Result<()>;
}

pub trait AlertLog {
    /// The most recent ones, oldest first.
    fn load(&self) -> Vec<PastAlert>;
    /// Does nothing while another copy of Vitals records, which sees the same.
    fn append(&self, alert: &PastAlert) -> io::Result<()>;
}

/// Where new versions of Vitals come from.
pub trait Releases: Send + Sync {
    /// The number of the latest one, like "0.1.38". Blocks while it asks. `None` if that failed.
    fn latest(&self) -> Option<String>;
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
    /// Reads repeatedly until the result is dropped, as long as someone keeps asking for the latest.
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

impl Extra {
    /// What the switch says about itself.
    pub fn note(self) -> &'static str {
        match self {
            Extra::Off(None) => {
                "Optional. Windows asks for admin rights once, to add the PawnIO driver and a small helper service. Vitals itself stays without them."
            }
            Extra::On(None) => {
                "Read by a helper service. Turning this off removes it, for which Windows asks again. The PawnIO driver stays, and can be uninstalled in Windows' settings."
            }
            Extra::Waiting => "Waiting for Windows…",
            Extra::Off(Some(problem)) | Extra::On(Some(problem)) => problem,
        }
    }
}

/// The parts of the operating system that a user interface deals with.
pub struct Os {
    pub time: Rc<dyn LocalTime>,
    pub autostart: Box<dyn Autostart>,
    /// `None` where there is no such thing as WSL.
    pub guests: Option<Box<dyn Guests>>,
    /// `None` where the CPU's temperature needs no admin rights, or can't be read at all.
    pub cpu_temp: Option<Box<dyn ExtraSensors>>,
    pub words: Words,
}

/// Texts that differ between systems.
#[derive(Clone, Copy)]
pub struct Words {
    pub start_at_login: &'static str,
    /// What [`Snapshot::commit`] measures: a short name, and a warning when it runs out.
    pub commit: &'static str,
    pub commit_full: &'static str,
    /// The same as the title of its alert.
    pub commit_over: &'static str,
}

/// Local time, written the way the user's system does.
pub trait LocalTime {
    fn clock(&self, unix: f64, seconds: bool) -> String;
    /// Like "Tue 22".
    fn weekday(&self, unix: f64) -> String;
    /// Like "22 Dec".
    fn date(&self, unix: f64) -> String;
}
