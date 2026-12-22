//! NVIDIA cards, through the library that comes with their driver. Works on Windows and Linux.

use crate::core::model::Gpu;
use crate::core::ports::GpuProbe;
#[cfg(target_os = "linux")]
use crate::core::{model::GpuUses, ports::GpuUseProbe};
use nvml_wrapper::Nvml;
use nvml_wrapper::bitmasks::device::ThrottleReasons;
use nvml_wrapper::enum_wrappers::device::{Clock, TemperatureSensor};

pub struct Nvidia(Nvml);

impl Nvidia {
    /// `None` without an NVIDIA driver.
    pub fn new() -> Option<Self> {
        library().map(Self)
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
    nvml: Nvml,
    /// When the newest sample so far was taken, as the driver counts time.
    seen: u64,
}

#[cfg(target_os = "linux")]
impl NvidiaUse {
    pub fn new() -> Option<Self> {
        library().map(|nvml| Self { nvml, seen: 0 })
    }
}

#[cfg(target_os = "linux")]
impl GpuUseProbe for NvidiaUse {
    fn read(&mut self, out: &mut GpuUses) {
        use nvml_wrapper::enums::device::UsedGpuMemory;
        out.clear();
        let Ok(d) = self.nvml.device_by_index(0) else { return };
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
        reserved: None,
        limited_by,
    })
}
