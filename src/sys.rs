//! CPU, memory, disk, network, GPU and process sampling.

use crate::pdh::{Counter, Query};
use nvml_wrapper::Nvml;
use nvml_wrapper::bitmasks::device::ThrottleReasons;
use nvml_wrapper::enum_wrappers::device::{Clock, TemperatureSensor};
use std::collections::HashMap;
use std::time::Instant;
use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives};
use windows::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::core::HSTRING;

#[derive(Clone, Default, Debug)]
pub struct Snapshot {
    pub cpu: f32,
    pub cores: Vec<f32>,
    pub ghz: f32,
    pub uptime_s: u64,
    pub processes: u32,
    pub threads: u32,
    pub mem_used: u64,
    pub mem_total: u64,
    pub mem_cached: u64,
    pub commit: u64,
    pub commit_limit: u64,
    pub disks: Vec<Disk>,
    pub volumes: Vec<Volume>,
    pub nets: Vec<Net>,
    pub gpu: Option<Gpu>,
    pub procs: Vec<Proc>,
    /// Time spent collecting, for the footer.
    pub cost_ms: f32,
}

#[derive(Clone, Default, Debug)]
pub struct Disk {
    pub name: String,
    pub read: f64,
    pub write: f64,
    pub active: f32,
    pub latency_ms: f32,
}

#[derive(Clone, Default, Debug)]
pub struct Volume {
    pub letter: char,
    pub total: u64,
    pub free: u64,
}

#[derive(Clone, Default, Debug)]
pub struct Net {
    pub name: String,
    pub down: f64,
    pub up: f64,
    pub link_bps: u64,
}

#[derive(Clone, Default, Debug)]
pub struct Gpu {
    pub name: String,
    pub util: f32,
    pub vram_used: u64,
    pub vram_total: u64,
    pub temp: u32,
    pub watts: f32,
    pub watts_limit: f32,
    pub core_mhz: u32,
    pub fan: Option<u32>,
    pub limited_by: Option<&'static str>,
}

/// All processes that share an image name, summed.
#[derive(Clone, Default, Debug)]
pub struct Proc {
    pub name: String,
    pub count: u32,
    pub cpu: f32,
    pub mem: u64,
    pub vram: u64,
    pub gpu: f32,
    /// Full working set, which unlike `mem` includes memory-mapped model files.
    pub working_set: u64,
    /// GPU allocations that live in system RAM.
    pub shared_gpu: u64,
    /// Bytes read and written per second. Mostly files, but Windows counts other transfers too.
    pub io: f32,
}

#[repr(C)]
struct RawProcess {
    next: u32,
    threads: u32,
    private_ws: i64,
    _faults: [u32; 2],
    _cycles: u64,
    created: i64,
    user: i64,
    kernel: i64,
    name_len: u16,
    _name_cap: u16,
    name_ptr: *const u16,
    _priority: i32,
    pid: usize,
    _parent: usize,
    _handles: u32,
    _session: u32,
    _key: usize,
    _peak_virtual: usize,
    _virtual: usize,
    _page_faults: u32,
    _peak_ws: usize,
    ws: usize,
    _quotas: [usize; 7],
    _ops: [i64; 3],
    read: i64,
    written: i64,
    _other: i64,
}

const _: () = assert!(std::mem::offset_of!(RawProcess, pid) == 0x50);
const _: () = assert!(std::mem::offset_of!(RawProcess, ws) == 0x90);
const _: () = assert!(std::mem::offset_of!(RawProcess, read) == 0xE8);
const _: () = assert!(std::mem::size_of::<RawProcess>() == 0x100);

#[derive(Default, Clone, Copy)]
struct GpuUse {
    dedicated: u64,
    shared: u64,
    /// Busiest engine, which is how Task Manager reports per-process GPU.
    util: f32,
}

pub struct Sampler {
    main: Option<Query>,
    core_util: Counter,
    perf: Counter,
    base_mhz: Counter,
    d_read: Counter,
    d_write: Counter,
    d_idle: Counter,
    d_lat: Counter,

    gpu_q: Option<Query>,
    g_ded: Counter,
    g_shared: Counter,
    g_engine: Counter,
    gpu_use: HashMap<usize, GpuUse>,

    nvml: Option<Nvml>,
    proc_buf: Vec<u64>,
    /// CPU time and bytes transferred per process at the last reading.
    proc_times: HashMap<(usize, i64), (i64, i64)>,
    net_prev: HashMap<u32, (u64, u64)>,
    volumes: Vec<Volume>,
    last: Instant,
    tick: u64,
}

impl Sampler {
    pub fn new() -> Self {
        let mut main = Query::new();
        let mut gpu_q = Query::new();
        let mut m = |p: &str| main.as_mut().map(|q| q.add(p)).unwrap_or(Counter::NONE);
        let core_util = m(r"\Processor Information(*)\% Processor Utility");
        let perf = m(r"\Processor Information(_Total)\% Processor Performance");
        let base_mhz = m(r"\Processor Information(_Total)\Processor Frequency");
        let d_read = m(r"\PhysicalDisk(*)\Disk Read Bytes/sec");
        let d_write = m(r"\PhysicalDisk(*)\Disk Write Bytes/sec");
        let d_idle = m(r"\PhysicalDisk(*)\% Idle Time");
        let d_lat = m(r"\PhysicalDisk(*)\Avg. Disk sec/Transfer");
        let mut g = |p: &str| gpu_q.as_mut().map(|q| q.add(p)).unwrap_or(Counter::NONE);
        let g_ded = g(r"\GPU Process Memory(*)\Dedicated Usage");
        let g_shared = g(r"\GPU Process Memory(*)\Shared Usage");
        let g_engine = g(r"\GPU Engine(*)\Utilization Percentage");
        let mut s = Self {
            main,
            core_util,
            perf,
            base_mhz,
            d_read,
            d_write,
            d_idle,
            d_lat,
            gpu_q,
            g_ded,
            g_shared,
            g_engine,
            gpu_use: HashMap::new(),
            nvml: Nvml::init().ok(),
            proc_buf: vec![0; 128 * 1024],
            proc_times: HashMap::new(),
            net_prev: HashMap::new(),
            volumes: Vec::new(),
            last: Instant::now(),
            tick: 0,
        };
        // Rates need two readings, so take the first one now and discard it.
        s.sample();
        s
    }

    pub fn sample(&mut self) -> Snapshot {
        let start = Instant::now();
        let dt = start.duration_since(self.last).as_secs_f64().max(1e-3);
        self.last = start;
        let mut s = Snapshot { uptime_s: unsafe { GetTickCount64() } / 1000, ..Default::default() };
        self.cpu_and_disk(&mut s);
        memory(&mut s);
        self.network(&mut s, dt);
        // Per-process GPU counters have thousands of instances, so read them every other tick.
        if self.tick % 2 == 0 {
            self.gpu_processes();
        }
        if self.tick % 15 == 0 {
            self.volumes = volumes();
        }
        s.volumes = self.volumes.clone();
        self.processes(&mut s, dt);
        s.gpu = self.nvml.as_ref().and_then(gpu);
        self.tick += 1;
        s.cost_ms = start.elapsed().as_secs_f32() * 1000.0;
        s
    }

    fn cpu_and_disk(&mut self, s: &mut Snapshot) {
        let Some(q) = self.main.as_mut() else { return };
        q.collect();
        let mut cores: Vec<((u32, u32), f32)> = Vec::new();
        q.each(self.core_util, |name, v| {
            let v = v.clamp(0.0, 100.0) as f32;
            if name == "_Total" {
                s.cpu = v;
            } else if let Some((a, b)) = name.split_once(',') {
                if let (Ok(a), Ok(b)) = (a.parse(), b.parse()) {
                    cores.push(((a, b), v));
                }
            }
        });
        cores.sort_by_key(|c| c.0);
        s.cores = cores.into_iter().map(|c| c.1).collect();
        s.ghz = (q.one(self.base_mhz) * q.one(self.perf) / 100_000.0) as f32;

        let mut disks: Vec<Disk> = Vec::new();
        q.each(self.d_read, |n, v| {
            if n != "_Total" {
                disks.push(Disk { name: n.into(), read: v, ..Default::default() });
            }
        });
        let mut fill = |c, set: fn(&mut Disk, f64)| {
            q.each(c, |n, v| {
                if let Some(d) = disks.iter_mut().find(|d| d.name == n) {
                    set(d, v)
                }
            })
        };
        fill(self.d_write, |d, v| d.write = v);
        fill(self.d_idle, |d, v| d.active = (100.0 - v).clamp(0.0, 100.0) as f32);
        fill(self.d_lat, |d, v| d.latency_ms = (v * 1000.0) as f32);
        disks.sort_by(|a, b| a.name.cmp(&b.name));
        s.disks = disks;
    }

    fn network(&mut self, s: &mut Snapshot, dt: f64) {
        let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        unsafe {
            if GetIfTable2(&mut table).0 != 0 || table.is_null() {
                return;
            }
            let rows =
                std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
            for r in rows {
                // Bit 0: real hardware, bit 1: filter driver, bit 2: has a connector. Virtual
                // adapters and VPNs are skipped because their traffic also crosses the real one.
                let flags = r.InterfaceAndOperStatusFlags._bitfield;
                if flags & 0b111 != 0b101 || r.OperStatus.0 != 1 {
                    continue;
                }
                let now = (r.InOctets, r.OutOctets);
                let prev = self.net_prev.insert(r.InterfaceIndex, now).unwrap_or(now);
                s.nets.push(Net {
                    name: wide(&r.Alias),
                    down: now.0.saturating_sub(prev.0) as f64 / dt,
                    up: now.1.saturating_sub(prev.1) as f64 / dt,
                    link_bps: r.ReceiveLinkSpeed,
                });
            }
            FreeMibTable(table as *const _);
        }
    }

    fn gpu_processes(&mut self) {
        let Some(q) = self.gpu_q.as_mut() else { return };
        q.collect();
        let mut out: HashMap<usize, GpuUse> = HashMap::new();
        q.each(self.g_ded, |n, v| {
            if let Some(p) = pid(n) {
                out.entry(p).or_default().dedicated += v as u64;
            }
        });
        q.each(self.g_shared, |n, v| {
            if let Some(p) = pid(n) {
                out.entry(p).or_default().shared += v as u64;
            }
        });
        q.each(self.g_engine, |n, v| {
            if v > 0.05 {
                if let Some(p) = pid(n) {
                    let e = out.entry(p).or_default();
                    e.util = e.util.max(v.min(100.0) as f32);
                }
            }
        });
        self.gpu_use = out;
    }

    fn processes(&mut self, s: &mut Snapshot, dt: f64) {
        loop {
            let len = (self.proc_buf.len() * 8) as u32;
            let mut need = 0u32;
            let st = unsafe {
                NtQuerySystemInformation(
                    SystemProcessInformation,
                    self.proc_buf.as_mut_ptr() as *mut _,
                    len,
                    &mut need,
                )
            };
            if st.0 == 0 {
                break;
            }
            // STATUS_INFO_LENGTH_MISMATCH: grow and retry.
            if st.0 as u32 != 0xC000_0004 || need < len / 2 {
                return;
            }
            self.proc_buf.resize(need as usize / 8 + 8192, 0);
        }
        let scale = 100.0 / (dt * 1e7 * s.cores.len().max(1) as f64);
        let mut times = HashMap::with_capacity(self.proc_times.len() + 16);
        let mut groups: HashMap<String, Proc> = HashMap::new();
        let base = self.proc_buf.as_ptr() as *const u8;
        let mut off = 0usize;
        loop {
            let p = unsafe { &*(base.add(off) as *const RawProcess) };
            if p.pid != 0 {
                let name = if p.name_ptr.is_null() {
                    "System".to_string()
                } else {
                    let w = unsafe {
                        std::slice::from_raw_parts(p.name_ptr, p.name_len as usize / 2)
                    };
                    String::from_utf16_lossy(w)
                };
                let total = (p.user + p.kernel, p.read.saturating_add(p.written));
                // A process missing from the last reading started since then, so all of its time
                // counts. On the very first reading there is nothing to compare against.
                let unseen = if self.proc_times.is_empty() { total } else { (0, 0) };
                let prev = self.proc_times.get(&(p.pid, p.created)).copied().unwrap_or(unseen);
                times.insert((p.pid, p.created), total);
                let g = self.gpu_use.get(&p.pid).copied().unwrap_or_default();
                let short = name.strip_suffix(".exe").unwrap_or(&name);
                if !groups.contains_key(short) {
                    groups.insert(short.into(), Proc { name: short.into(), ..Default::default() });
                }
                let e = groups.get_mut(short).unwrap();
                e.count += 1;
                e.cpu += ((total.0 - prev.0).max(0) as f64 * scale) as f32;
                e.io += ((total.1 - prev.1).max(0) as f64 / dt) as f32;
                e.mem += p.private_ws.max(0) as u64;
                e.working_set += p.ws as u64;
                e.vram += g.dedicated;
                e.shared_gpu += g.shared;
                e.gpu = (e.gpu + g.util).min(100.0);
                s.processes += 1;
                s.threads += p.threads;
            }
            if p.next == 0 {
                break;
            }
            off += p.next as usize;
        }
        self.proc_times = times;
        s.procs = groups.into_values().collect();
    }
}

impl Counter {
    const NONE: Counter = Counter::missing();
}

/// `pid_1234_luid_...` -> 1234
fn pid(instance: &str) -> Option<usize> {
    instance.strip_prefix("pid_")?.split('_').next()?.parse().ok()
}

fn wide(w: &[u16]) -> String {
    String::from_utf16_lossy(&w[..w.iter().position(|&c| c == 0).unwrap_or(w.len())])
}

fn memory(s: &mut Snapshot) {
    let mut pi = PERFORMANCE_INFORMATION::default();
    let cb = std::mem::size_of_val(&pi) as u32;
    if unsafe { GetPerformanceInfo(&mut pi, cb) }.is_err() {
        return;
    }
    let page = pi.PageSize as u64;
    s.mem_total = pi.PhysicalTotal as u64 * page;
    s.mem_used = s.mem_total - pi.PhysicalAvailable as u64 * page;
    s.mem_cached = pi.SystemCache as u64 * page;
    s.commit = pi.CommitTotal as u64 * page;
    s.commit_limit = pi.CommitLimit as u64 * page;
}

fn volumes() -> Vec<Volume> {
    const DRIVE_FIXED: u32 = 3;
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .filter_map(|i| {
            let letter = (b'A' + i) as char;
            let root = HSTRING::from(format!("{letter}:\\"));
            if unsafe { GetDriveTypeW(&root) } != DRIVE_FIXED {
                return None;
            }
            let (mut total, mut free) = (0u64, 0u64);
            unsafe { GetDiskFreeSpaceExW(&root, None, Some(&mut total), Some(&mut free)) }.ok()?;
            Some(Volume { letter, total, free })
        })
        .collect()
}

fn gpu(nvml: &Nvml) -> Option<Gpu> {
    let d = nvml.device_by_index(0).ok()?;
    let mem = d.memory_info().ok()?;
    let util = d.utilization_rates().ok();
    let limited_by = d.current_throttle_reasons().ok().and_then(|t| {
        if t.intersects(ThrottleReasons::HW_THERMAL_SLOWDOWN | ThrottleReasons::SW_THERMAL_SLOWDOWN)
        {
            Some("Thermal limit")
        } else if t.intersects(
            ThrottleReasons::SW_POWER_CAP | ThrottleReasons::HW_POWER_BRAKE_SLOWDOWN,
        ) {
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
