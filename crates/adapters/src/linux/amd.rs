//! AMD graphics, both separate cards and the ones inside processors (APUs), through the files the
//! `amdgpu` driver provides.
//!
//! An APU has next to no memory of its own. The firmware sets a slice of the RAM aside, which the
//! driver calls VRAM, and beyond it the GPU borrows ordinary RAM (GTT). A model can sit in either at
//! the same speed. So for an APU both are counted as one, while on a separate card the borrowed part
//! means that something didn't fit.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;
use vitals_core::model::{Gpu, GpuUses};
use vitals_core::ports::{GpuProbe, GpuUseProbe};

pub struct Amd {
    /// Like `/sys/class/drm/card1/device`.
    device: PathBuf,
    /// Sensors. Missing on some virtual machines.
    hwmon: Option<PathBuf>,
    /// Its place on the PCI bus, like `0000:03:00.0`.
    address: String,
    name: String,
    apu: bool,
    vram: u64,
    borrowable: u64,
}

fn text(path: PathBuf) -> Option<String> {
    Some(fs::read_to_string(path).ok()?.trim().to_string())
}

fn number(path: PathBuf) -> Option<u64> {
    text(path)?.parse().ok()
}

impl Amd {
    /// All of them, the one with the most memory of its own first. `sys` is `/sys`, except in tests.
    pub fn all(sys: &Path) -> Vec<Self> {
        let entries = fs::read_dir(sys.join("class/drm")).into_iter().flatten().flatten();
        let cards = entries.filter(|e| {
            // Not the outputs, which are called "card1-DP-1".
            let name = e.file_name().to_string_lossy().into_owned();
            name.strip_prefix("card").is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
        });
        let mut found: Vec<Self> =
            cards.filter_map(|e| Self::open(e.path().join("device"))).collect();
        found.sort_by_key(|c| (c.apu, std::cmp::Reverse(c.vram)));
        found
    }

    fn open(device: PathBuf) -> Option<Self> {
        if text(device.join("vendor"))? != "0x1002" {
            return None;
        }
        // The old `radeon` driver has no such file.
        let vram = number(device.join("mem_info_vram_total"))?;
        let borrowable = number(device.join("mem_info_gtt_total")).unwrap_or(0);
        let hwmon = fs::read_dir(device.join("hwmon")).ok().and_then(|mut d| d.next()?.ok());
        let events = text(device.join("uevent")).unwrap_or_default();
        let address = events.lines().find_map(|l| l.strip_prefix("PCI_SLOT_NAME="));
        Some(Self {
            hwmon: hwmon.map(|e| e.path()),
            address: address.unwrap_or_default().into(),
            name: name(&device),
            apu: is_apu(&device),
            vram,
            borrowable,
            device,
        })
    }

    /// Where it sits on the PCI bus, like "0000:03:00.0".
    pub fn address(&self) -> &str {
        &self.address
    }

    fn sensor(&self, name: &str) -> Option<u64> {
        number(self.hwmon.as_ref()?.join(name))
    }
}

/// The driver's table of measurements comes in one layout for cards and others for APUs.
fn is_apu(device: &Path) -> bool {
    use std::io::Read;
    // Two bytes of size, then the layout's version.
    let mut head = [0u8; 4];
    let file = fs::File::open(device.join("gpu_metrics"));
    file.and_then(|mut f| f.read_exact(&mut head)).is_ok() && matches!(head[2], 2 | 3)
}

fn name(device: &Path) -> String {
    let id = |file| {
        let v = text(device.join(file)).unwrap_or_default();
        v.trim_start_matches("0x").to_uppercase()
    };
    let (chip, revision) = (id("device"), id("revision"));
    let known = fs::read_to_string("/usr/share/libdrm/amdgpu.ids").unwrap_or_default();
    let full = marketing_name(&known, &chip, &revision)
        .or_else(|| {
            let ids = fs::read_to_string("/usr/share/hwdata/pci.ids").ok()?;
            pci_name(&ids, &chip.to_lowercase())
        })
        .unwrap_or_else(|| "Radeon".into());
    short(&full).into()
}

/// "Radeon Vega Series / Radeon Vega Mobile Series" says no more than "Radeon Vega".
fn short(full: &str) -> &str {
    let first = full.split(" / ").next().unwrap_or(full);
    let first = first.trim_start_matches("AMD ");
    first.trim_end_matches(" Graphics").trim_end_matches(" Series")
}

/// From lines like `744C, C8, AMD Radeon RX 7900 XTX`, with tabs after the commas.
fn marketing_name(list: &str, chip: &str, revision: &str) -> Option<String> {
    list.lines().find_map(|l| {
        let mut f = l.splitn(3, ',').map(str::trim);
        (f.next()? == chip && f.next()? == revision).then(|| f.next().map(String::from))?
    })
}

/// The name in square brackets, from the section of the vendor 1002.
fn pci_name(list: &str, chip: &str) -> Option<String> {
    let devices = list.lines().skip_while(|l| !l.starts_with("1002 ")).skip(1);
    let mut devices = devices.take_while(|l| l.starts_with(['\t', '#']));
    let line =
        devices.find_map(|l| l.strip_prefix('\t')?.strip_prefix(chip)?.strip_prefix("  "))?;
    let inside = line.split_once('[').and_then(|(_, r)| r.split_once(']'));
    Some(inside.map_or(line, |i| i.0).trim().into())
}

impl GpuProbe for Amd {
    fn read(&mut self) -> Option<Gpu> {
        let file = |name: &str| self.device.join(name);
        let mut gpu = Gpu {
            name: self.name.clone(),
            vram_total: self.vram + if self.apu { self.borrowable } else { 0 },
            reserved: self.apu.then_some(self.vram),
            ..Default::default()
        };
        // Laptops switch an unused card off. Asking it anything would wake it, and keep it awake.
        if text(file("power/runtime_status")).as_deref() == Some("suspended") {
            return Some(gpu);
        }
        gpu.vram_used = number(file("mem_info_vram_used"))?;
        if self.apu {
            gpu.vram_used += number(file("mem_info_gtt_used")).unwrap_or(0);
        }
        gpu.util = number(file("gpu_busy_percent")).unwrap_or(0).min(100) as f32;
        gpu.temp = self.sensor("temp1_input").unwrap_or(0) as u32 / 1000;
        // Newer chips only have the momentary value.
        let power = self.sensor("power1_average").or_else(|| self.sensor("power1_input"));
        gpu.watts = power.unwrap_or(0) as f32 / 1e6;
        gpu.watts_limit = self.sensor("power1_cap").unwrap_or(0) as f32 / 1e6;
        gpu.core_mhz = (self.sensor("freq1_input").unwrap_or(0) / 1_000_000) as u32;
        gpu.fan = self.sensor("pwm1").map(|v| (v * 100 / 255) as u32);
        Some(gpu)
    }
}

/// How long a process goes without being searched for new GPU connections, at most.
const SEARCH_EVERY: u64 = 16;

/// GPU use per process, from what the driver reports about each open connection to the card. Only
/// covers the user's own processes, since the system hides the connections of others.
pub struct AmdUse {
    proc: PathBuf,
    /// Where the compute driver (ROCm) lists its processes, and its number for this card.
    compute: Option<(PathBuf, String)>,
    address: String,
    apu: bool,
    procs: HashMap<usize, Watched>,
    /// Time each engine has spent on each connection.
    engines: HashMap<u64, HashMap<String, u64>>,
    last: Instant,
    round: u64,
}

struct Watched {
    /// Its connections, as files under `/proc/<pid>/fdinfo`.
    connections: Vec<PathBuf>,
    /// Rounds until the next search, and the one after that.
    wait: u64,
    pause: u64,
    seen: u64,
}

impl AmdUse {
    pub fn new(card: &Amd) -> Self {
        let kfd = Path::new("/sys/class/kfd/kfd");
        Self {
            proc: "/proc".into(),
            compute: compute_id(kfd, &card.address).map(|id| (kfd.join("proc"), id)),
            address: card.address.clone(),
            apu: card.apu,
            procs: HashMap::new(),
            engines: HashMap::new(),
            last: Instant::now(),
            round: 0,
        }
    }

    /// PERF: a pure version would look through all open files of all processes every time, which
    /// can be tens of thousands. Few processes ever use the GPU, and those open it early on. So each
    /// is searched when it appears, then less and less often, and only known connections are read
    /// every time. A program that starts using the GPU late can take half a minute to show up.
    fn search(&mut self) {
        let Ok(dir) = fs::read_dir(&self.proc) else { return };
        for entry in dir.flatten() {
            let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse().ok()) else {
                continue;
            };
            let w = self.procs.entry(pid).or_insert_with(|| Watched {
                connections: Vec::new(),
                wait: 0,
                pause: 1,
                seen: 0,
            });
            w.seen = self.round;
            if w.wait > 0 {
                w.wait -= 1;
                continue;
            }
            w.pause = (w.pause * 2).min(SEARCH_EVERY);
            w.wait = w.pause;
            w.connections.clear();
            let files = fs::read_dir(entry.path().join("fd")).into_iter().flatten().flatten();
            for f in files {
                if fs::read_link(f.path()).is_ok_and(|to| to.starts_with("/dev/dri")) {
                    w.connections.push(entry.path().join("fdinfo").join(f.file_name()));
                }
            }
        }
        self.procs.retain(|_, w| w.seen == self.round);
    }
}

impl GpuUseProbe for AmdUse {
    fn every(&self) -> u64 {
        2
    }

    fn read(&mut self, out: &mut GpuUses) {
        out.clear();
        self.round += 1;
        let elapsed_ns = self.last.elapsed().as_nanos().max(1) as f64;
        self.last = Instant::now();
        self.search();
        let mut clients = HashSet::new();
        for (&pid, w) in &self.procs {
            for path in &w.connections {
                let Some(c) = fs::read_to_string(path).ok().and_then(|t| Connection::parse(&t))
                else {
                    continue;
                };
                // Copies of a connection share its number and would count twice.
                if c.address != self.address || !clients.insert(c.client) {
                    continue;
                }
                let e = out.entry(pid).or_default();
                if self.apu {
                    e.dedicated += c.vram + c.borrowed;
                } else {
                    e.dedicated += c.vram;
                    e.shared += c.borrowed;
                }
                if let Some(before) = self.engines.get(&c.client) {
                    for (engine, &ns) in &c.engines {
                        let used = ns.saturating_sub(before.get(engine).copied().unwrap_or(0));
                        e.util = e.util.max((used as f64 / elapsed_ns * 100.0).min(100.0) as f32);
                    }
                }
                self.engines.insert(c.client, c.engines);
            }
        }
        self.engines.retain(|c, _| clients.contains(c));
        // Memory taken through ROCm doesn't always belong to a connection.
        if let Some((list, id)) = &self.compute {
            for entry in fs::read_dir(list).into_iter().flatten().flatten() {
                let pid = entry.file_name().to_str().and_then(|n| n.parse().ok());
                let vram = number(entry.path().join(format!("vram_{id}")));
                if let (Some(pid), Some(vram)) = (pid, vram) {
                    let e = out.entry(pid).or_default();
                    e.dedicated = e.dedicated.max(vram);
                }
            }
        }
    }
}

/// The compute driver's number for the card at `address`.
fn compute_id(kfd: &Path, address: &str) -> Option<String> {
    // "0000:03:00.0" is bus 3, device 0, function 0, which it packs into one number.
    let (bus, rest) = address.split_once(':')?.1.split_once(':')?;
    let (device, function) = rest.split_once('.')?;
    let hex = |s| u64::from_str_radix(s, 16).ok();
    let location = (hex(bus)? << 8 | hex(device)? << 3 | hex(function)?).to_string();
    for node in fs::read_dir(kfd.join("topology/nodes")).ok()?.flatten() {
        let properties = fs::read_to_string(node.path().join("properties")).unwrap_or_default();
        let here = properties.lines().find_map(|l| l.strip_prefix("location_id "));
        let id = text(node.path().join("gpu_id")).filter(|id| id != "0");
        if let (Some(id), true) = (id, here == Some(&*location)) {
            return Some(id);
        }
    }
    None
}

#[derive(Debug, Default, PartialEq)]
struct Connection {
    client: u64,
    address: String,
    vram: u64,
    borrowed: u64,
    /// Nanoseconds each engine worked for it.
    engines: HashMap<String, u64>,
}

impl Connection {
    fn parse(fdinfo: &str) -> Option<Self> {
        let mut c = Self::default();
        let mut amd = false;
        // Newer kernels report the memory twice, under an old and a new name.
        let (mut vram, mut borrowed) = ([None; 2], [None; 2]);
        for line in fdinfo.lines() {
            let Some((key, v)) = line.split_once(':') else { continue };
            let v = v.trim();
            let mut parts = v.split_ascii_whitespace();
            let n = parts.next().and_then(|n| n.parse::<u64>().ok());
            let bytes = n.map(|n| match parts.next() {
                Some("KiB") => n << 10,
                Some("MiB") => n << 20,
                Some("GiB") => n << 30,
                _ => n,
            });
            match key {
                "drm-driver" => amd = v == "amdgpu",
                "drm-pdev" => c.address = v.into(),
                "drm-client-id" => c.client = n?,
                "drm-resident-vram" => vram[0] = bytes,
                "drm-memory-vram" => vram[1] = bytes,
                "drm-resident-gtt" => borrowed[0] = bytes,
                "drm-memory-gtt" => borrowed[1] = bytes,
                _ => {
                    if let (Some(engine), Some(ns)) = (key.strip_prefix("drm-engine-"), n)
                        && !engine.starts_with("capacity-")
                    {
                        c.engines.insert(engine.into(), ns);
                    }
                }
            }
        }
        c.vram = vram[0].or(vram[1]).unwrap_or(0);
        c.borrowed = borrowed[0].or(borrowed[1]).unwrap_or(0);
        amd.then_some(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1 << 30;

    /// A made-up `/sys` or `/proc`, removed at the end.
    struct Tree(PathBuf);
    impl Tree {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("vitals-{name}-{}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn put(&self, path: &str, content: impl AsRef<[u8]>) {
            let p = self.0.join(path);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, content).unwrap();
        }
        fn card(&self, n: u32, layout: u8, vram: u64, gtt: u64) {
            let d = format!("class/drm/card{n}/device");
            self.put(&format!("{d}/vendor"), "0x1002\n");
            self.put(
                &format!("{d}/uevent"),
                format!("DRIVER=amdgpu\nPCI_SLOT_NAME=0000:0{n}:00.0\n"),
            );
            self.put(&format!("{d}/gpu_metrics"), [120, 0, layout, 1, 9, 9]);
            self.put(&format!("{d}/gpu_busy_percent"), "37\n");
            self.put(&format!("{d}/mem_info_vram_total"), vram.to_string());
            self.put(&format!("{d}/mem_info_vram_used"), (vram / 4).to_string());
            self.put(&format!("{d}/mem_info_gtt_total"), gtt.to_string());
            self.put(&format!("{d}/mem_info_gtt_used"), (gtt / 8).to_string());
            self.put(&format!("{d}/hwmon/hwmon3/temp1_input"), "54000\n");
            self.put(&format!("{d}/hwmon/hwmon3/power1_average"), "31000000\n");
            self.put(&format!("{d}/hwmon/hwmon3/freq1_input"), "2100000000\n");
        }
    }
    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn card_and_apu() {
        let t = Tree::new("cards");
        t.card(0, 3, GB, 16 * GB);
        t.card(1, 1, 16 * GB, 32 * GB);
        t.put("class/drm/card2/device/vendor", "0x8086");
        t.put("class/drm/card1-DP-1/status", "connected");
        let mut all = Amd::all(&t.0);
        assert_eq!(all.len(), 2);

        let card = all[0].read().unwrap();
        assert_eq!((card.vram_used, card.vram_total, card.reserved), (4 * GB, 16 * GB, None));
        assert_eq!((card.util, card.temp, card.watts, card.core_mhz), (37.0, 54, 31.0, 2100));
        assert_eq!((card.fan, card.watts_limit), (None, 0.0));

        let apu = all[1].read().unwrap();
        assert_eq!((apu.vram_used, apu.vram_total), (GB / 4 + 2 * GB, 17 * GB));
        assert_eq!(apu.reserved, Some(GB));

        t.put("class/drm/card1/device/power/runtime_status", "suspended\n");
        let asleep = all[0].read().unwrap();
        assert_eq!((asleep.util, asleep.temp, asleep.vram_total), (0.0, 0, 16 * GB));
    }

    #[test]
    fn use_per_process() {
        let t = Tree::new("use");
        let info = |client: u32, compute_ns: u64| {
            format!(
                "pos:\t0\nflags:\t02100002\ndrm-driver:\tamdgpu\ndrm-client-id:\t{client}\ndrm-pdev:\t0000:03:00.0\ndrm-memory-vram:\t2097152 KiB\ndrm-memory-gtt: \t1024 KiB\ndrm-total-vram:\t9 GiB\ndrm-resident-vram:\t2097152 KiB\ndrm-engine-gfx:\t5 ns\ndrm-engine-compute:\t{compute_ns} ns\n"
            )
        };
        for (fd, client) in [(4, 1), (5, 1), (6, 2)] {
            t.put(&format!("100/fdinfo/{fd}"), info(client, 0));
            fs::create_dir_all(t.0.join("100/fd")).unwrap();
            std::os::unix::fs::symlink("/dev/dri/renderD128", t.0.join(format!("100/fd/{fd}")))
                .unwrap();
        }
        let mut probe = AmdUse {
            proc: t.0.clone(),
            compute: None,
            address: "0000:03:00.0".into(),
            apu: false,
            procs: HashMap::new(),
            engines: HashMap::new(),
            last: Instant::now(),
            round: 0,
        };
        let mut out = GpuUses::new();
        probe.read(&mut out);
        let u = out[&100];
        assert_eq!((u.dedicated, u.shared), (4 * GB, 2 << 20), "a copied connection counts once");
        assert_eq!(u.util, 0.0);

        probe.last = Instant::now() - std::time::Duration::from_secs(2);
        t.put("100/fdinfo/6", info(2, 1_000_000_000));
        probe.read(&mut out);
        assert!((out[&100].util - 50.0).abs() < 2.0, "{}", out[&100].util);

        probe.apu = true;
        probe.read(&mut out);
        assert_eq!((out[&100].dedicated, out[&100].shared), (4 * GB + (2 << 20), 0));

        fs::remove_dir_all(t.0.join("100")).unwrap();
        probe.read(&mut out);
        assert!(out.is_empty() && probe.procs.is_empty() && probe.engines.is_empty());
    }

    #[test]
    fn names() {
        assert_eq!(short("Radeon Vega Series / Radeon Vega Mobile Series"), "Radeon Vega");
        assert_eq!(short("AMD Radeon RX 7900 XTX"), "Radeon RX 7900 XTX");
        assert_eq!(short("AMD Radeon 780M Graphics"), "Radeon 780M");
        let ids = "# comment\n1.0.0\n744C,\tC8,\tAMD Radeon RX 7900 XTX\n15BF,\tC1,\tAMD Radeon 780M Graphics\n";
        assert_eq!(marketing_name(ids, "15BF", "C1").unwrap(), "AMD Radeon 780M Graphics");
        assert_eq!(marketing_name(ids, "15BF", "FF"), None);
        let pci = "1001  Other\n\t15bf  Wrong\n1002  AMD/ATI\n\t15bf  Phoenix1 [Radeon 780M]\n\t\t1 2  Sub\n\t1638  Cezanne\n1003  Next\n";
        assert_eq!(pci_name(pci, "15bf").unwrap(), "Radeon 780M");
        assert_eq!(pci_name(pci, "1638").unwrap(), "Cezanne");
        assert_eq!(pci_name(pci, "9999"), None);
    }

    #[test]
    fn finds_the_card_in_the_compute_driver() {
        let t = Tree::new("kfd");
        t.put("topology/nodes/0/gpu_id", "0\n");
        t.put("topology/nodes/0/properties", "location_id 0\n");
        t.put("topology/nodes/1/gpu_id", "51234\n");
        t.put("topology/nodes/1/properties", "simd_count 64\nlocation_id 768\n");
        assert_eq!(compute_id(&t.0, "0000:03:00.0").as_deref(), Some("51234"));
        assert_eq!(compute_id(&t.0, "0000:04:00.0"), None);
    }
}
