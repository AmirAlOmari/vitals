//! CPU, memory, disk, network and process readings, and GPU use per process.

use super::pdh::{Counter, Query};
use std::collections::HashMap;
use std::time::Instant;
use vitals_core::model::*;
use vitals_core::ports::{GpuUseProbe, SystemProbe};
use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives};
use windows::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::core::HSTRING;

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

pub struct System {
    main: Option<Query>,
    core_util: Counter,
    perf: Counter,
    base_mhz: Counter,
    d_read: Counter,
    d_write: Counter,
    d_idle: Counter,
    d_lat: Counter,

    proc_buf: Vec<u64>,
    /// CPU time and bytes transferred per process at the last reading.
    proc_times: HashMap<(usize, i64), (i64, i64)>,
    net_prev: HashMap<u32, (u64, u64)>,
    volumes: Vec<Volume>,
    last: Instant,
    tick: u64,
}

impl System {
    pub fn new() -> Self {
        let mut main = Query::new();
        let mut m = |p: &str| main.as_mut().map(|q| q.add(p)).unwrap_or(Counter::NONE);
        let core_util = m(r"\Processor Information(*)\% Processor Utility");
        let perf = m(r"\Processor Information(_Total)\% Processor Performance");
        let base_mhz = m(r"\Processor Information(_Total)\Processor Frequency");
        let d_read = m(r"\PhysicalDisk(*)\Disk Read Bytes/sec");
        let d_write = m(r"\PhysicalDisk(*)\Disk Write Bytes/sec");
        let d_idle = m(r"\PhysicalDisk(*)\% Idle Time");
        let d_lat = m(r"\PhysicalDisk(*)\Avg. Disk sec/Transfer");
        Self {
            main,
            core_util,
            perf,
            base_mhz,
            d_read,
            d_write,
            d_idle,
            d_lat,
            proc_buf: vec![0; 128 * 1024],
            proc_times: HashMap::new(),
            net_prev: HashMap::new(),
            volumes: Vec::new(),
            last: Instant::now(),
            tick: 0,
        }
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
        for d in &mut disks {
            // Windows calls them "0 C:", or just "1" without a drive letter.
            let (n, letters) = d.name.split_once(' ').unwrap_or((&d.name, ""));
            d.name = if letters.is_empty() { format!("Disk {n}") } else { letters.into() };
        }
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

    fn processes(&mut self, s: &mut Snapshot, gpu: &GpuUses, dt: f64) {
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
                    let w =
                        unsafe { std::slice::from_raw_parts(p.name_ptr, p.name_len as usize / 2) };
                    String::from_utf16_lossy(w)
                };
                let total = (p.user + p.kernel, p.read.saturating_add(p.written));
                // A process missing from the last reading started since then, so all of its time
                // counts. On the very first reading there is nothing to compare against.
                let unseen = if self.proc_times.is_empty() { total } else { (0, 0) };
                let prev = self.proc_times.get(&(p.pid, p.created)).copied().unwrap_or(unseen);
                times.insert((p.pid, p.created), total);
                let g = gpu.get(&p.pid).copied().unwrap_or_default();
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

impl SystemProbe for System {
    fn read(&mut self, s: &mut Snapshot, gpu: &GpuUses) {
        let start = Instant::now();
        let dt = start.duration_since(self.last).as_secs_f64().max(1e-3);
        self.last = start;
        s.uptime_s = unsafe { GetTickCount64() } / 1000;
        self.cpu_and_disk(s);
        memory(s);
        self.network(s, dt);
        if self.tick % 15 == 0 {
            self.volumes = volumes();
        }
        s.volumes = self.volumes.clone();
        self.processes(s, gpu, dt);
        self.tick += 1;
    }
}

/// GPU use per process as Windows counts it, whatever the maker of the card.
pub struct ProcessGpu {
    query: Option<Query>,
    dedicated: Counter,
    shared: Counter,
    engine: Counter,
}

impl ProcessGpu {
    pub fn new() -> Self {
        let mut query = Query::new();
        let mut add = |p: &str| query.as_mut().map(|q| q.add(p)).unwrap_or(Counter::NONE);
        let dedicated = add(r"\GPU Process Memory(*)\Dedicated Usage");
        let shared = add(r"\GPU Process Memory(*)\Shared Usage");
        let engine = add(r"\GPU Engine(*)\Utilization Percentage");
        Self { query, dedicated, shared, engine }
    }
}

impl GpuUseProbe for ProcessGpu {
    /// These counters have thousands of instances.
    fn every(&self) -> u64 {
        2
    }

    fn read(&mut self, out: &mut GpuUses) {
        out.clear();
        let Some(q) = self.query.as_mut() else { return };
        q.collect();
        q.each(self.dedicated, |n, v| {
            if let Some(p) = pid(n) {
                out.entry(p).or_default().dedicated += v as u64;
            }
        });
        q.each(self.shared, |n, v| {
            if let Some(p) = pid(n) {
                out.entry(p).or_default().shared += v as u64;
            }
        });
        q.each(self.engine, |n, v| {
            if v > 0.05 {
                if let Some(p) = pid(n) {
                    let e = out.entry(p).or_default();
                    e.util = e.util.max(v.min(100.0) as f32);
                }
            }
        });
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
            Some(Volume { name: format!("{letter}:"), total, free })
        })
        .collect()
}
