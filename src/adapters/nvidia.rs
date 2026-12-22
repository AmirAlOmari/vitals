//! NVIDIA cards, through the library that comes with their driver. Works on Windows and Linux.

use crate::core::model::Gpu;
use crate::core::ports::GpuProbe;
use nvml_wrapper::Nvml;
use nvml_wrapper::bitmasks::device::ThrottleReasons;
use nvml_wrapper::enum_wrappers::device::{Clock, TemperatureSensor};

pub struct Nvidia(Nvml);

impl Nvidia {
    /// `None` without an NVIDIA driver.
    pub fn new() -> Option<Self> {
        Nvml::init().ok().map(Self)
    }
}

impl GpuProbe for Nvidia {
    fn read(&mut self) -> Option<Gpu> {
        read(&self.0)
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
        limited_by,
    })
}
