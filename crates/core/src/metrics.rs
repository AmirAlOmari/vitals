//! Every number that is shown beyond the eight main ones: what it is called, its unit, and where it
//! belongs. How many there are depends on the computer, so each has a key like "core/3".

use crate::format::*;
use crate::lm;
use crate::model::{Part, Proc, Snapshot};
use crate::timeline::Chart;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Unit {
    Percent,
    /// Bytes per second, on a scale that reaches at least this far.
    Rate(f32),
    Bytes,
    Celsius,
    Ghz,
    Mhz,
    Watts,
    Millis,
    Count,
    Tokens,
}

impl Unit {
    pub fn format(self) -> fn(f32) -> String {
        match self {
            Unit::Percent => percent,
            Unit::Rate(_) => rate,
            Unit::Bytes => |v| bytes(v as f64),
            Unit::Celsius => degrees,
            Unit::Ghz => |v| format!("{v:.2} GHz"),
            Unit::Mhz => |v| format!("{} MHz", thousands(v as u64)),
            Unit::Watts => |v| format!("{v:.0} W"),
            Unit::Millis => |v| format!("{v:.1} ms"),
            Unit::Count => |v| thousands(v as u64),
            Unit::Tokens => |v| format!("{v:.1} tok/s"),
        }
    }

    /// For the head of a column whose values are written without [`Unit::format`].
    pub fn name(self) -> &'static str {
        match self {
            Unit::Percent => "%",
            Unit::Rate(_) => "bytes/s",
            Unit::Bytes => "bytes",
            Unit::Celsius => "C",
            Unit::Ghz => "GHz",
            Unit::Mhz => "MHz",
            Unit::Watts => "W",
            Unit::Millis => "ms",
            Unit::Count => "",
            Unit::Tokens => "tok/s",
        }
    }

    /// A scale that `highest` fits on.
    pub fn scale(self, highest: f32) -> Scale {
        match self {
            Unit::Percent => Scale::percent(),
            Unit::Rate(floor) => Scale::rate(highest, floor),
            Unit::Bytes => Scale::bytes(highest),
            Unit::Celsius => Scale::with_unit(highest.max(100.0), " °C", 6),
            Unit::Ghz => Scale::with_unit(highest.max(1.0), " GHz", 7),
            Unit::Mhz => Scale::with_unit(highest.max(100.0), " MHz", 8),
            Unit::Watts => Scale::with_unit(highest.max(10.0), " W", 5),
            Unit::Millis => Scale::with_unit(highest.max(1.0), " ms", 6),
            Unit::Count => Scale::with_unit(highest.max(10.0), "", 5),
            Unit::Tokens => Scale::with_unit(highest.max(10.0), " tok/s", 9),
        }
    }
}

/// What is known about a number from its key alone.
#[derive(Clone, Debug)]
pub struct Metric {
    pub key: String,
    pub label: String,
    pub unit: Unit,
    /// The card that shows it.
    pub chart: Chart,
    /// The programs that explain it, as a position in [`crate::history::Causes`].
    pub group: Option<usize>,
}

const CPU: Option<usize> = Some(0);
const MEM: Option<usize> = Some(1);
const GPU: Option<usize> = Some(2);
const VRAM: Option<usize> = Some(3);
const IO: Option<usize> = Some(4);

impl Metric {
    /// `commit` is the system's own word for reserved memory.
    pub fn of(key: &str, commit: &str) -> Self {
        let (kind, name) = key.split_once('/').unwrap_or((key, ""));
        let (label, unit, chart, group): (String, _, _, _) = match (kind, name) {
            ("clock", _) => ("Clock".into(), Unit::Ghz, Chart::Cpu, CPU),
            ("processes", _) => ("Processes".into(), Unit::Count, Chart::Cpu, CPU),
            ("threads", _) => ("Threads".into(), Unit::Count, Chart::Cpu, CPU),
            ("core", n) => (format!("Core {n}"), Unit::Percent, Chart::Cpu, CPU),
            ("commit", _) => (commit.into(), Unit::Bytes, Chart::Mem, MEM),
            ("cached", _) => ("Cached".into(), Unit::Bytes, Chart::Mem, MEM),
            ("gpu", "power") => ("Power".into(), Unit::Watts, Chart::Gpu, GPU),
            ("gpu", "fan") => ("Fan".into(), Unit::Percent, Chart::Gpu, GPU),
            ("gpu", _) => ("Clock".into(), Unit::Mhz, Chart::Gpu, GPU),
            ("vram", "lm") => ("LM Studio".into(), Unit::Bytes, Chart::Vram, VRAM),
            ("vram", _) => ("Other".into(), Unit::Bytes, Chart::Vram, VRAM),
            ("busy", n) => (format!("{n} activity"), Unit::Percent, Chart::Disk, IO),
            ("delay", n) => (format!("{n} delay"), Unit::Millis, Chart::Disk, IO),
            ("free", n) => (format!("{n} free"), Unit::Bytes, Chart::Disk, IO),
            ("lm", "speed") => ("Speed".into(), Unit::Tokens, Chart::Lm, GPU),
            ("lm", "prompt") => ("Prompt speed".into(), Unit::Tokens, Chart::Lm, GPU),
            ("lm", "context") => ("Context".into(), Unit::Percent, Chart::Lm, GPU),
            ("lm", "ram") => ("System RAM".into(), Unit::Bytes, Chart::Lm, MEM),
            ("lm", _) => ("CPU".into(), Unit::Percent, Chart::Lm, CPU),
            (_, n) => (format!("{n} temperature"), Unit::Celsius, Chart::Temps, None),
        };
        Self { key: key.into(), label, unit, chart, group }
    }
}

pub fn temp_key(name: &str) -> String {
    format!("temp/{name}")
}

fn group_of(part: Part) -> Option<usize> {
    match part {
        Part::Cpu => CPU,
        Part::Gpu | Part::GpuSpot => GPU,
        Part::Drive => IO,
        Part::Ram => MEM,
        Part::Other => None,
    }
}

/// Calls `f` with the key and value of every number there is right now, in the order they should be
/// offered. Temperatures come with the programs that explain them, which their key doesn't tell.
/// `usage` is LM Studio's, if it runs.
pub fn each(
    s: &Snapshot,
    lm: &lm::State,
    usage: Option<&Proc>,
    mut f: impl FnMut(&str, f32, Option<usize>),
) {
    // Temperatures first, since most cards have one and it's what people look for.
    for t in &s.temps {
        f(&temp_key(&t.name), t.celsius, group_of(t.part));
    }
    let mut put = |key: &str, v: f32| f(key, v, None);
    if s.ghz > 0.0 {
        put("clock", s.ghz);
    }
    put("processes", s.processes as f32);
    put("threads", s.threads as f32);
    put("commit", s.commit as f32);
    put("cached", s.mem_cached as f32);
    if let Some(g) = &s.gpu {
        put("gpu/power", g.watts);
        put("gpu/clock", g.core_mhz as f32);
        if let Some(fan) = g.fan {
            put("gpu/fan", fan as f32);
        }
        let ours = usage.map_or(0, |u| u.vram).min(g.vram_used);
        put("vram/lm", ours as f32);
        put("vram/other", (g.vram_used - ours) as f32);
    }
    for d in &s.disks {
        put(&format!("busy/{}", d.name), d.active);
        put(&format!("delay/{}", d.name), d.latency_ms);
    }
    for v in &s.volumes {
        put(&format!("free/{}", v.name), v.free as f32);
    }
    // Speeds are only known while a model works, and leave gaps otherwise.
    if let Some(v) = lm.live.tps {
        put("lm/speed", v);
    }
    if let Some(v) = lm.live.prompt_tps {
        put("lm/prompt", v);
    }
    if let Some(m) = lm.main_model().filter(|m| lm.context_used.contains_key(&m.id)) {
        put("lm/context", lm.context(m).0 * 100.0);
    }
    if let Some(u) = usage {
        put("lm/ram", u.working_set as f32);
        put("lm/cpu", u.cpu);
    }
    // Last, because there are many.
    for (i, c) in s.cores.iter().enumerate() {
        put(&format!("core/{}", i + 1), *c);
    }
}
