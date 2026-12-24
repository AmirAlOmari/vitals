//! NVIDIA cards, through the library that comes with their driver. Works on Windows and Linux.
//!
//! Laptops switch an unused card off, which only works while no program holds on to it, and any
//! question wakes it again. So there, a card that has nothing to do is let go of for a while, and one
//! that is off isn't asked at all. The system knows which it is without touching the card.

use crate::os::card_power::CardPower;
use nvml_wrapper::Nvml;
use nvml_wrapper::bitmasks::device::ThrottleReasons;
use nvml_wrapper::enum_wrappers::device::{Clock, TemperatureSensor};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};
use vitals_core::model::Gpu;
use vitals_core::ports::GpuProbe;
#[cfg(target_os = "linux")]
use vitals_core::{model::GpuUses, ports::GpuUseProbe};

/// Whether a card can switch itself off, and has.
// Not every system tells all of them apart.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Power {
    AlwaysOn,
    On,
    Off,
}

/// How long the card has to be idle before it is let go of.
const IDLE: Duration = Duration::from_secs(10);
/// How long it is then left alone. The driver needs a few seconds of that to switch it off, and new
/// work shows up this much later at worst.
const LEFT_ALONE: Duration = Duration::from_secs(20);

/// Decides when to ask the card.
#[derive(Default)]
struct Manners {
    idle_since: Option<Instant>,
    /// Until when to leave it alone.
    until: Option<Instant>,
}

#[derive(PartialEq, Debug)]
enum Next {
    Ask,
    /// It is probably about to switch itself off.
    Leave,
    /// It has.
    Asleep,
}

impl Manners {
    fn next(&mut self, power: Power, now: Instant) -> Next {
        match power {
            Power::On if self.until.is_some_and(|t| now < t) => return Next::Leave,
            // Asked only once if it still has nothing to do.
            Power::On => self.until = None,
            Power::Off | Power::AlwaysOn => *self = Self::default(),
        }
        if power == Power::Off { Next::Asleep } else { Next::Ask }
    }

    /// Takes in how busy the card was. Returns whether to let go of it.
    fn answered(&mut self, busy: bool, power: Power, now: Instant) -> bool {
        if busy || power == Power::AlwaysOn {
            *self = Self::default();
        } else if now.duration_since(*self.idle_since.get_or_insert(now)) >= IDLE {
            self.until = Some(now + LEFT_ALONE);
        }
        self.until.is_some()
    }
}

/// The first card. Both probes below share it, so that they let go of it together.
struct Card {
    /// `None` while the card is left alone.
    nvml: Option<Nvml>,
    power: CardPower,
    manners: Manners,
    last: Gpu,
    asleep: bool,
}

impl Card {
    fn read(&mut self) -> Option<Gpu> {
        let (power, now) = (self.power.now(), Instant::now());
        let next = self.manners.next(power, now);
        self.asleep = next == Next::Asleep;
        if next != Next::Ask {
            self.nvml = None;
            if self.asleep {
                let (name, vram_total) = (self.last.name.clone(), self.last.vram_total);
                self.last = Gpu { name, vram_total, ..Default::default() };
            }
            return Some(self.last.clone());
        }
        if self.nvml.is_none() {
            self.nvml = library();
        }
        self.last = read(self.nvml.as_ref()?)?;
        if self.manners.answered(self.last.util > 0.0, power, now) {
            self.nvml = None;
        }
        Some(self.last.clone())
    }
}

pub struct Nvidia(Rc<RefCell<Card>>);

impl Nvidia {
    /// `None` without an NVIDIA driver.
    pub fn new() -> Option<Self> {
        let nvml = library()?;
        let place = nvml.device_by_index(0).and_then(|d| d.pci_info()).ok();
        let place = place.map(|p| (p.domain, p.bus, p.device)).unwrap_or_default();
        Some(Self(Rc::new(RefCell::new(Card {
            nvml: Some(nvml),
            power: CardPower::new(place),
            manners: Manners::default(),
            last: Gpu::default(),
            asleep: false,
        }))))
    }
}

fn library() -> Option<Nvml> {
    // Outside development packages, Linux only has the file with the version number.
    #[cfg(target_os = "linux")]
    if let Ok(n) = Nvml::builder().lib_path("libnvidia-ml.so.1".as_ref()).init() {
        return Some(n);
    }
    Nvml::init().ok()
}

/// GPU use per process from the driver. On Windows the system's own counters cover every maker.
#[cfg(target_os = "linux")]
pub struct NvidiaUse {
    card: Rc<RefCell<Card>>,
    /// When the newest sample so far was taken, as the driver counts time.
    seen: u64,
}

#[cfg(target_os = "linux")]
impl NvidiaUse {
    pub fn new(of: &Nvidia) -> Self {
        Self { card: of.0.clone(), seen: 0 }
    }
}

#[cfg(target_os = "linux")]
impl GpuUseProbe for NvidiaUse {
    fn read(&mut self, out: &mut GpuUses) {
        use nvml_wrapper::enums::device::UsedGpuMemory;
        let card = self.card.borrow();
        let Some(nvml) = &card.nvml else {
            // Programs that merely hold memory still do. The card would be on otherwise.
            if card.asleep {
                out.clear();
            }
            return;
        };
        out.clear();
        let Ok(d) = nvml.device_by_index(0) else { return };
        let lists = [d.running_graphics_processes(), d.running_compute_processes()];
        for p in lists.into_iter().flatten().flatten() {
            if let UsedGpuMemory::Used(bytes) = p.used_gpu_memory {
                // One that draws and computes is in both lists with the same amount.
                let e = out.entry(p.pid as usize).or_default();
                e.dedicated = e.dedicated.max(bytes);
            }
        }
        // Fails when nothing used the GPU since the last sample.
        let samples = d.process_utilization_stats(self.seen).unwrap_or_default();
        for s in &samples {
            let busiest = s.sm_util.max(s.enc_util).max(s.dec_util).min(100);
            let e = out.entry(s.pid as usize).or_default();
            e.util = e.util.max(busiest as f32);
            self.seen = self.seen.max(s.timestamp);
        }
    }
}

impl GpuProbe for Nvidia {
    fn read(&mut self) -> Option<Gpu> {
        self.0.borrow_mut().read()
    }
}

fn read(nvml: &Nvml) -> Option<Gpu> {
    let d = nvml.device_by_index(0).ok()?;
    let mem = d.memory_info().ok()?;
    let util = d.utilization_rates().ok();
    let limited_by = d.current_throttle_reasons().ok().and_then(|t| {
        if t.intersects(ThrottleReasons::HW_THERMAL_SLOWDOWN | ThrottleReasons::SW_THERMAL_SLOWDOWN)
        {
            Some("Thermal limit")
        } else if t
            .intersects(ThrottleReasons::SW_POWER_CAP | ThrottleReasons::HW_POWER_BRAKE_SLOWDOWN)
        {
            Some("Power limit")
        } else {
            None
        }
    });
    Some(Gpu {
        name: d.name().unwrap_or_default().replace("NVIDIA GeForce ", ""),
        util: util.map(|u| u.gpu as f32).unwrap_or(0.0),
        vram_used: mem.used,
        vram_total: mem.total,
        temp: d.temperature(TemperatureSensor::Gpu).unwrap_or(0),
        watts: d.power_usage().unwrap_or(0) as f32 / 1000.0,
        watts_limit: d.enforced_power_limit().unwrap_or(0) as f32 / 1000.0,
        core_mhz: d.clock_info(Clock::Graphics).unwrap_or(0),
        fan: d.fan_speed(0).ok(),
        reserved: None,
        limited_by,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaves_an_idle_card_alone_where_it_can_sleep() {
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        // One reading a second. Returns when the card was asked.
        let run = |power: &dyn Fn(u64) -> Power, busy: &dyn Fn(u64) -> bool, seconds| {
            let mut m = Manners::default();
            let mut asked = Vec::new();
            for s in 0..seconds {
                if m.next(power(s), at(s)) == Next::Ask {
                    asked.push(s);
                    m.answered(busy(s), power(s), at(s));
                }
            }
            asked
        };
        let all = |r: std::ops::Range<u64>| r.collect::<Vec<_>>();
        assert_eq!(run(&|_| Power::AlwaysOn, &|_| false, 100), all(0..100));
        assert_eq!(run(&|_| Power::On, &|_| true, 100), all(0..100));
        // It stays on for another reason, so there is one look now and then.
        assert_eq!(run(&|_| Power::On, &|_| false, 60), [all(0..11), vec![30, 50]].concat());
        // It switches off soon after, until someone needs it at 40.
        let power = |s| if (15..40).contains(&s) { Power::Off } else { Power::On };
        assert_eq!(run(&power, &|s| s >= 45, 60), [all(0..11), all(40..60)].concat());
        // New work is noticed at the next look.
        assert_eq!(run(&|_| Power::On, &|s| s >= 20, 60), [all(0..11), all(30..60)].concat());
    }
}
