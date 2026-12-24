//! CPU, memory, disk, network and process readings from `/proc` and `/sys`.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::time::Instant;
use vitals_core::model::*;
use vitals_core::ports::SystemProbe;

/// How often things that rarely change are looked at again: disks, adapters and free space.
const SLOW_TICKS: u64 = 15;

/// Reads whole files into one buffer that is used again and again.
///
/// PERF: a pure version would return a fresh `String` from each read. A reading opens over a
/// thousand small files, so that would be a thousand allocations a second for nothing.
#[derive(Default)]
struct Files {
    path: String,
    text: Vec<u8>,
}

impl Files {
    fn read(&mut self, path: std::fmt::Arguments) -> Option<&str> {
        self.path.clear();
        self.path.write_fmt(path).ok()?;
        self.text.clear();
        fs::File::open(&self.path).ok()?.read_to_end(&mut self.text).ok()?;
        // Program names may hold any bytes. Such a program is skipped.
        std::str::from_utf8(&self.text).ok()
    }

    fn number(&mut self, path: std::fmt::Arguments) -> Option<u64> {
        self.read(path)?.trim().parse().ok()
    }
}

/// What is remembered about a process between readings.
struct Known {
    started: u64,
    /// The short name the kernel keeps, to notice when a process turns into another program.
    comm: String,
    name: String,
    exe: Option<std::path::PathBuf>,
    ticks: u64,
    faults: u64,
    io: u64,
    /// Someone else's process, whose transfers are secret.
    io_denied: bool,
    private: u64,
    /// The reading it was last seen in.
    seen: u64,
}

#[derive(Default)]
struct DiskCounters {
    read: u64,
    written: u64,
    transfers: u64,
    waited_ms: u64,
    busy_ms: u64,
}

pub struct System {
    files: Files,
    page: u64,
    /// Clock ticks per second, the unit of all CPU times.
    hz: f64,
    cores: Vec<(u64, u64)>,
    all_cores: (u64, u64),
    disks: HashMap<String, DiskCounters>,
    disk_names: HashSet<String>,
    nets: HashMap<String, (u64, u64)>,
    /// Real adapters that are connected, and their speed.
    adapters: HashMap<String, u64>,
    volumes: Vec<Volume>,
    procs: HashMap<u32, Known>,
    last: Instant,
    tick: u64,
}

impl System {
    pub fn new() -> Self {
        let conf = |name| unsafe { libc::sysconf(name) };
        Self {
            files: Files::default(),
            page: conf(libc::_SC_PAGESIZE).max(1) as u64,
            hz: conf(libc::_SC_CLK_TCK).max(1) as f64,
            cores: Vec::new(),
            all_cores: (0, 0),
            disks: HashMap::new(),
            disk_names: HashSet::new(),
            nets: HashMap::new(),
            adapters: HashMap::new(),
            volumes: Vec::new(),
            procs: HashMap::new(),
            last: Instant::now(),
            tick: 0,
        }
    }

    fn cpu(&mut self, s: &mut Snapshot) {
        let Some(text) = self.files.read(format_args!("/proc/stat")) else { return };
        let mut core = 0;
        for line in text.lines().take_while(|l| l.starts_with("cpu")) {
            let (name, times) = line.split_once(' ').unwrap_or((line, ""));
            let now = cpu_times(times);
            let last = if name == "cpu" {
                &mut self.all_cores
            } else {
                if core == self.cores.len() {
                    self.cores.push((0, 0));
                }
                core += 1;
                &mut self.cores[core - 1]
            };
            let (busy, total) = (now.0.saturating_sub(last.0), now.1.saturating_sub(last.1));
            *last = now;
            let used = if total == 0 { 0.0 } else { 100.0 * busy as f32 / total as f32 };
            if name == "cpu" { s.cpu = used } else { s.cores.push(used) }
        }
        self.cores.truncate(core);
        s.ghz = self.clock(&s.cores);
    }

    /// The average speed of the cores, weighted by how busy each is. Idle cores sleep at speeds that
    /// say nothing about how fast the work gets done.
    fn clock(&mut self, cores: &[f32]) -> f32 {
        let (mut sum, mut weight) = (0.0, 0.0);
        for (i, used) in cores.iter().enumerate() {
            let path = format_args!("/sys/devices/system/cpu/cpu{i}/cpufreq/scaling_cur_freq");
            // Without a first core there is none for the others either, as in virtual machines.
            let Some(khz) = self.files.number(path) else { break };
            sum += khz as f32 * (used + 0.1);
            weight += used + 0.1;
        }
        if weight > 0.0 {
            return sum / weight / 1e6;
        }
        let text = self.files.read(format_args!("/proc/cpuinfo")).unwrap_or_default();
        let mhz = text.lines().find(|l| l.starts_with("cpu MHz")).and_then(|l| l.split(':').nth(1));
        mhz.and_then(|v| v.trim().parse::<f32>().ok()).unwrap_or(0.0) / 1000.0
    }

    fn disks(&mut self, s: &mut Snapshot, dt: f64) {
        if self.tick.is_multiple_of(SLOW_TICKS) {
            self.disk_names = real_disks(Path::new("/sys/block"));
        }
        let Some(text) = self.files.read(format_args!("/proc/diskstats")) else { return };
        for line in text.lines() {
            let f: Vec<&str> = line.split_ascii_whitespace().collect();
            if f.len() < 13 || !self.disk_names.contains(f[2]) {
                continue;
            }
            let n = |i: usize| f[i].parse::<u64>().unwrap_or(0);
            // Sectors here are 512 bytes whatever the disk uses itself.
            let now = DiskCounters {
                read: n(5) * 512,
                written: n(9) * 512,
                transfers: n(3) + n(7),
                waited_ms: n(6) + n(10),
                busy_ms: n(12),
            };
            let mut disk = Disk { name: f[2].into(), ..Default::default() };
            if let Some(last) = self.disks.get(f[2]) {
                let transfers = now.transfers.saturating_sub(last.transfers).max(1) as f32;
                let busy = now.busy_ms.saturating_sub(last.busy_ms) as f64;
                disk.read = now.read.saturating_sub(last.read) as f64 / dt;
                disk.write = now.written.saturating_sub(last.written) as f64 / dt;
                disk.active = (busy / dt / 10.0).min(100.0) as f32;
                disk.latency_ms = now.waited_ms.saturating_sub(last.waited_ms) as f32 / transfers;
            }
            self.disks.insert(f[2].into(), now);
            s.disks.push(disk);
        }
    }

    fn network(&mut self, s: &mut Snapshot, dt: f64) {
        if self.tick.is_multiple_of(SLOW_TICKS) {
            self.adapters = real_adapters(Path::new("/sys/class/net"));
        }
        let Some(text) = self.files.read(format_args!("/proc/net/dev")) else { return };
        for line in text.lines() {
            let Some((name, counters)) = line.split_once(':') else { continue };
            let name = name.trim();
            let Some(&link_bps) = self.adapters.get(name) else { continue };
            let n = |i| counters.split_ascii_whitespace().nth(i).and_then(|v| v.parse().ok());
            let now: (u64, u64) = (n(0).unwrap_or(0), n(8).unwrap_or(0));
            let last = self.nets.insert(name.into(), now).unwrap_or(now);
            s.nets.push(Net {
                name: name.into(),
                down: now.0.saturating_sub(last.0) as f64 / dt,
                up: now.1.saturating_sub(last.1) as f64 / dt,
                link_bps,
            });
        }
    }

    fn processes(&mut self, s: &mut Snapshot, gpu: &GpuUses, dt: f64) {
        let Ok(dir) = fs::read_dir("/proc") else { return };
        let scale = 100.0 / (dt * self.hz * s.cores.len().max(1) as f64);
        let first = self.procs.is_empty();
        let mut groups: HashMap<String, Proc> = HashMap::new();
        for entry in dir.flatten() {
            let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else {
                continue;
            };
            let Some(text) = self.files.read(format_args!("/proc/{pid}/stat")) else { continue };
            let Some(now) = Stat::parse(text) else { continue };
            s.processes += 1;
            s.threads += now.threads;

            let old = self.procs.remove(&pid).filter(|k| k.started == now.started);
            let (mut known, last_ticks, last_io) = match old {
                Some(k) if k.comm == now.comm => {
                    let last = (k.ticks, k.io);
                    (k, last.0, Some(last.1))
                }
                old => {
                    let k = self.identify(pid, &now);
                    // One missing from the last reading started since then, so all of its time
                    // counts. On the very first reading there is nothing to compare against.
                    let ticks = old.map_or(if first { now.ticks } else { 0 }, |k| k.ticks);
                    (k, ticks, None)
                }
            };
            // PERF: a pure version would read all three files of every process each time. But one
            // that used no CPU time and touched no new memory since the last reading has nothing new
            // in the other two, and that is most of them. CPU time only shows in steps of 10 ms, so
            // each still gets a full look every eighth time.
            let active = now.ticks != known.ticks || now.faults != known.faults;
            if last_io.is_none() || active || (self.tick + pid as u64).is_multiple_of(8) {
                known.private = self.private_memory(pid, now.kernel);
                if !known.io_denied && !now.kernel {
                    match self.transferred(pid) {
                        Some(io) => known.io = io,
                        None => known.io_denied = true,
                    }
                }
            }
            (known.ticks, known.faults, known.seen) = (now.ticks, now.faults, self.tick);

            let g = gpu.get(&(pid as usize)).copied().unwrap_or_default();
            if !groups.contains_key(&known.name) {
                let new = Proc { name: known.name.clone(), ..Default::default() };
                groups.insert(known.name.clone(), new);
            }
            let e = groups.get_mut(&known.name).unwrap();
            e.count += 1;
            e.cpu += (now.ticks.saturating_sub(last_ticks) as f64 * scale) as f32;
            e.io += (known.io.saturating_sub(last_io.unwrap_or(known.io)) as f64 / dt) as f32;
            e.mem += known.private;
            e.working_set += now.resident_pages * self.page;
            e.vram += g.dedicated;
            e.shared_gpu += g.shared;
            e.gpu = (e.gpu + g.util).min(100.0);
            self.procs.insert(pid, known);
        }
        self.procs.retain(|_, k| k.seen == self.tick);
        s.procs = groups.into_values().collect();
    }

    /// Finds out what to call a process.
    fn identify(&mut self, pid: u32, stat: &Stat) -> Known {
        let mut known = Known {
            started: stat.started,
            comm: stat.comm.clone(),
            name: stat.comm.clone(),
            exe: None,
            ticks: stat.ticks,
            faults: stat.faults,
            io: 0,
            io_denied: false,
            private: 0,
            seen: self.tick,
        };
        if stat.kernel {
            known.name = "kernel".into();
            return known;
        }
        known.exe = fs::read_link(format!("/proc/{pid}/exe")).ok();
        // Browsers and the like name each helper after its job. One that runs the same program as
        // its parent goes under the parent's name. Windows programs all run the same one.
        let parent = self.procs.get(&stat.parent).filter(|p| {
            p.exe.is_some() && p.exe == known.exe && !is_windows(&p.comm) && !is_windows(&stat.comm)
        });
        if let Some(p) = parent {
            known.name = p.name.clone();
        } else if stat.comm.len() == 15 {
            // The kernel cuts names off here. The command line has the rest.
            let args = self.files.read(format_args!("/proc/{pid}/cmdline")).unwrap_or_default();
            let full = |path: &str| {
                // Some replace it with a status, like "postgres: writer".
                let path = path.split(": ").next().unwrap_or(path);
                let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
                name.starts_with(&stat.comm).then(|| name.to_string())
            };
            let from_exe = || full(&known.exe.as_ref()?.to_string_lossy());
            if let Some(n) = args.split('\0').take(3).find_map(full).or_else(from_exe) {
                known.name = n;
            }
        }
        if let Some(short) = known.name.strip_suffix(".exe") {
            known.name = short.into();
        }
        known
    }

    /// Memory that would be freed if the process ended: without files and shared parts.
    fn private_memory(&mut self, pid: u32, kernel: bool) -> u64 {
        if kernel {
            return 0;
        }
        let text = self.files.read(format_args!("/proc/{pid}/statm")).unwrap_or_default();
        let n = |i| text.split(' ').nth(i).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        n(1).saturating_sub(n(2)) * self.page
    }

    /// Bytes read from and written to disks so far.
    fn transferred(&mut self, pid: u32) -> Option<u64> {
        let text = self.files.read(format_args!("/proc/{pid}/io"))?;
        let n = |key| {
            let line = text.lines().find_map(|l| l.strip_prefix(key));
            line.and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(0)
        };
        Some(n("read_bytes:") + n("write_bytes:"))
    }
}

impl SystemProbe for System {
    fn read(&mut self, s: &mut Snapshot, gpu: &GpuUses) {
        let start = Instant::now();
        let dt = start.duration_since(self.last).as_secs_f64().max(1e-3);
        self.last = start;
        let up = self.files.read(format_args!("/proc/uptime")).unwrap_or_default();
        s.uptime_s = up.split('.').next().and_then(|v| v.parse().ok()).unwrap_or(0);
        self.cpu(s);
        if let Some(text) = self.files.read(format_args!("/proc/meminfo")) {
            memory(text, s);
        }
        self.disks(s, dt);
        self.network(s, dt);
        if self.tick.is_multiple_of(SLOW_TICKS) {
            let mounts = self.files.read(format_args!("/proc/self/mountinfo")).unwrap_or_default();
            self.volumes = mounted(mounts).iter().filter_map(|m| space(m)).collect();
        }
        s.volumes = self.volumes.clone();
        self.processes(s, gpu, dt);
        self.tick += 1;
    }
}

/// The parts of `/proc/<pid>/stat` that matter here.
struct Stat {
    comm: String,
    parent: u32,
    faults: u64,
    ticks: u64,
    threads: u32,
    started: u64,
    resident_pages: u64,
    /// Part of the kernel rather than a program.
    kernel: bool,
}

impl Stat {
    fn parse(text: &str) -> Option<Self> {
        // The name may contain spaces and brackets itself, so look for the last one.
        let (head, rest) = text.rsplit_once(") ")?;
        let (_, comm) = head.split_once(" (")?;
        let mut f = [0u64; 22];
        for (slot, v) in f.iter_mut().zip(rest.split_ascii_whitespace()) {
            *slot = v.parse().unwrap_or(0);
        }
        const PF_KTHREAD: u64 = 0x0020_0000;
        Some(Self {
            comm: comm.into(),
            parent: f[1] as u32,
            faults: f[7] + f[9],
            ticks: f[11] + f[12],
            threads: f[17] as u32,
            started: f[19],
            resident_pages: f[21],
            kernel: f[6] & PF_KTHREAD != 0,
        })
    }
}

fn is_windows(comm: &str) -> bool {
    comm.to_ascii_lowercase().ends_with(".exe")
}

/// Busy and total time from a line of `/proc/stat`.
fn cpu_times(line: &str) -> (u64, u64) {
    // user, nice, system, idle, waiting for disks, interrupts (two kinds), stolen. What follows is
    // already part of the first two.
    let mut t = [0u64; 8];
    for (slot, v) in t.iter_mut().zip(line.split_ascii_whitespace()) {
        *slot = v.parse().unwrap_or(0);
    }
    let total: u64 = t.iter().sum();
    (total - t[3] - t[4], total)
}

fn memory(text: &str, s: &mut Snapshot) {
    let (mut free, mut swap, mut swap_free, mut cached, mut shared) = (0, 0, 0, 0, 0);
    for line in text.lines() {
        let Some((key, v)) = line.split_once(':') else { continue };
        let bytes =
            v.split_ascii_whitespace().next().and_then(|n| n.parse::<u64>().ok()).unwrap_or(0)
                * 1024;
        match key {
            "MemTotal" => s.mem_total = bytes,
            "MemAvailable" => free = bytes,
            "Buffers" | "Cached" | "SReclaimable" => cached += bytes,
            // Counted under Cached, but it can't be dropped.
            "Shmem" => shared = bytes,
            "SwapTotal" => swap = bytes,
            "SwapFree" => swap_free = bytes,
            _ => {}
        }
    }
    s.mem_used = s.mem_total.saturating_sub(free);
    s.mem_cached = cached.saturating_sub(shared);
    s.commit = s.mem_used + swap.saturating_sub(swap_free);
    s.commit_limit = s.mem_total + swap;
}

/// Whole disks, without loop devices, compressed swap and the layers on top of other disks.
fn real_disks(sys_block: &Path) -> HashSet<String> {
    let entries = fs::read_dir(sys_block).into_iter().flatten().flatten();
    let is_disk = |e: &fs::DirEntry| {
        // An empty card reader has a size of 0.
        let size = fs::read_to_string(e.path().join("size")).unwrap_or_default();
        e.path().join("device").exists() && !matches!(size.trim(), "" | "0")
    };
    entries
        .filter(is_disk)
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.starts_with("sr"))
        .collect()
}

/// Connected adapters backed by hardware, and their speed. Bridges and VPNs are skipped because
/// their traffic also crosses a real one.
fn real_adapters(sys_net: &Path) -> HashMap<String, u64> {
    let entries = fs::read_dir(sys_net).into_iter().flatten().flatten();
    entries
        .filter(|e| e.path().join("device").exists())
        .filter(|e| {
            let state = fs::read_to_string(e.path().join("operstate")).unwrap_or_default();
            matches!(state.trim(), "up" | "unknown")
        })
        .filter_map(|e| {
            // Wi-Fi doesn't say, and some drivers answer -1.
            let mbps = fs::read_to_string(e.path().join("speed")).ok();
            let mbps = mbps.and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(0);
            Some((e.file_name().into_string().ok()?, mbps * 1_000_000))
        })
        .collect()
}

/// The folders where real, writable drives appear, one for each.
fn mounted(mountinfo: &str) -> Vec<String> {
    let mut found: Vec<(&str, String)> = Vec::new();
    for line in mountinfo.lines() {
        let Some((left, right)) = line.split_once(" - ") else { continue };
        let (left, right): (Vec<&str>, Vec<&str>) =
            (left.split(' ').collect(), right.split(' ').collect());
        let (&[_, _, _, _, at, options, ..], &[kind, source, ..]) = (&left[..], &right[..]) else {
            continue;
        };
        let real = source.starts_with("/dev/") || matches!(kind, "zfs" | "bcachefs");
        let system = ["/boot", "/efi"].iter().any(|p| at.starts_with(p));
        let read_only = options.split(',').any(|o| o == "ro");
        if !real || system || read_only || source.starts_with("/dev/loop") {
            continue;
        }
        // Each dataset of a ZFS pool is mounted by itself, but they share the space.
        let source =
            if kind == "zfs" { source.split('/').next().unwrap_or(source) } else { source };
        let at = unescape(at);
        // A drive can appear in many places, such as Btrfs subvolumes. The shortest one stands
        // for it.
        match found.iter_mut().find(|(s, _)| *s == source) {
            Some((_, best)) if best.len() <= at.len() => {}
            Some((_, best)) => *best = at,
            None => found.push((source, at)),
        }
    }
    let mut out: Vec<String> = found.into_iter().map(|f| f.1).collect();
    out.sort();
    out
}

/// Spaces and the like are written as octal numbers there.
fn unescape(s: &str) -> String {
    ["\\040 ", "\\011\t", "\\012\n", "\\134\\"]
        .iter()
        .fold(s.to_string(), |s, code| s.replace(&code[..4], &code[4..]))
}

fn space(at: &str) -> Option<Volume> {
    let path = std::ffi::CString::new(at).ok()?;
    let mut v = unsafe { std::mem::zeroed::<libc::statvfs>() };
    if unsafe { libc::statvfs(path.as_ptr(), &mut v) } != 0 || v.f_blocks == 0 {
        return None;
    }
    let block = v.f_frsize as u64;
    Some(Volume {
        name: at.into(),
        total: v.f_blocks as u64 * block,
        free: v.f_bavail as u64 * block,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_names_with_brackets() {
        let line = "42 (a) (b c) S 7 1 1 0 -1 4194304 10 0 3 0 50 25 0 0 20 0 9 0 777 1000 123 0";
        let s = Stat::parse(line).unwrap();
        assert_eq!((s.comm.as_str(), s.parent, s.faults), ("a) (b c", 7, 13));
        assert_eq!((s.ticks, s.threads, s.started, s.resident_pages), (75, 9, 777, 123));
        assert!(!s.kernel);
    }

    #[test]
    fn cpu_waiting_for_disks_is_idle() {
        assert_eq!(cpu_times(" 10 0 5 80 5 0 0 0 3 0"), (15, 100));
    }

    #[test]
    fn memory_without_what_can_be_dropped() {
        let mut s = Snapshot::default();
        memory(
            "MemTotal: 1000 kB\nMemFree: 100 kB\nMemAvailable: 600 kB\nBuffers: 50 kB\nCached: 500 kB\nSwapCached: 9 kB\nShmem: 30 kB\nSwapTotal: 200 kB\nSwapFree: 150 kB\nSReclaimable: 20 kB\n",
            &mut s,
        );
        let k = |v: u64| v / 1024;
        assert_eq!((k(s.mem_used), k(s.mem_cached)), (400, 540));
        assert_eq!((k(s.commit), k(s.commit_limit)), (450, 1200));
    }

    #[test]
    fn each_drive_once() {
        let mounts = "\
22 1 0:20 /@ / rw,noatime shared:1 - btrfs /dev/nvme0n1p2 rw,subvol=/@
23 22 0:20 /@home /home rw shared:2 - btrfs /dev/nvme0n1p2 rw,subvol=/@home
24 22 259:1 / /boot rw - vfat /dev/nvme0n1p1 rw
25 22 8:1 / /run/media/me/My\\040Disk rw - ext4 /dev/sda1 rw
26 22 7:0 / /snap/x ro - squashfs /dev/loop0 ro
27 22 0:5 / /proc rw - proc proc rw
28 22 0:40 / /tank/a rw - zfs tank/a rw
29 22 0:41 / /tank rw - zfs tank rw";
        assert_eq!(mounted(mounts), ["/", "/run/media/me/My Disk", "/tank"]);
    }

    #[test]
    fn reads_this_computer() {
        let mut p = System::new();
        p.read(&mut Snapshot::default(), &GpuUses::new());
        std::thread::sleep(std::time::Duration::from_millis(300));
        let mut s = Snapshot::default();
        p.read(&mut s, &GpuUses::new());
        assert!(s.mem_total > s.mem_used && s.mem_used > 0);
        assert!(!s.cores.is_empty() && s.cpu <= 100.0);
        assert!(s.processes > 0 && s.procs.iter().any(|p| p.mem > 0));
        assert_eq!(s.procs.iter().map(|p| p.count).sum::<u32>(), s.processes);
    }
}
