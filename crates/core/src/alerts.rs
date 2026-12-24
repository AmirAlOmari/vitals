//! Decides when something is worth a notification.
//!
//! A condition must hold for a while before it alerts, and must clearly end before it can alert
//! again, so a value hovering around its limit doesn't nag.

use super::metrics::temp_key;
use super::model::{Part, Temp};
use super::timeline::Chart;

const GB: u64 = 1 << 30;

/// The readings the rules look at.
#[derive(Clone, Default, Debug)]
pub struct Readings {
    pub cpu: f32,
    /// The program using the most CPU, and its percentage.
    pub top_cpu: (String, f32),
    pub mem_used: u64,
    pub mem_total: u64,
    pub commit: u64,
    pub commit_limit: u64,
    /// The program using the most memory, and how much.
    pub top_memory: (String, u64),
    pub vram_used: u64,
    pub vram_total: u64,
    /// LM Studio's GPU memory that lives in system RAM.
    pub spilled: u64,
    pub temps: Vec<Temp>,
    /// Name, free bytes and total bytes.
    pub volumes: Vec<(String, u64, u64)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Alert {
    pub title: String,
    pub body: String,
    /// The chart that shows what it is about, if one does.
    pub chart: Option<Chart>,
    /// The number to put into that chart, instead of its usual lines.
    pub key: Option<String>,
}

/// An alert, and when it came up in Unix seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct PastAlert {
    pub at: f64,
    pub alert: Alert,
}

/// How many past alerts are kept.
pub const KEEP: usize = 300;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Rule {
    Commit,
    Ram,
    Cpu,
    Vram,
    Spill,
    /// Too hot, by the kind of part.
    Heat(Part),
    Disk,
}

/// How a rule is shown, stored and limited.
pub struct Info {
    pub rule: Rule,
    /// Its name in the settings file.
    pub key: &'static str,
    pub title: &'static str,
    pub unit: &'static str,
    pub min: f64,
    pub max: f64,
    pub step: f64,
    default: Limit,
}

const fn info(
    rule: Rule,
    key: &'static str,
    title: &'static str,
    unit: &'static str,
    [min, max, step]: [f64; 3],
    on: bool,
    at: f64,
) -> Info {
    Info { rule, key, title, unit, min, max, step, default: Limit { on, at } }
}

/// The range and step for temperatures.
const HEAT: [f64; 3] = [30.0, 120.0, 1.0];

pub const RULES: [Info; 12] = [
    info(Rule::Commit, "commit", "Reserved memory over", "%", [10.0, 99.0, 1.0], true, 95.0),
    info(Rule::Ram, "ram", "RAM in use over", "%", [10.0, 99.0, 1.0], false, 90.0),
    info(Rule::Cpu, "cpu", "CPU over, for a minute", "%", [10.0, 99.0, 1.0], false, 95.0),
    info(Rule::Vram, "vram", "VRAM in use over", "%", [10.0, 99.0, 1.0], false, 95.0),
    info(Rule::Spill, "spill", "Model spills out of VRAM by", " GB", [0.5, 64.0, 0.5], true, 1.0),
    // Processors run at up to 95 or 100 °C by design, so only what lies beyond is news.
    info(Rule::Heat(Part::Cpu), "cpu_temp", "CPU hotter than", " °C", HEAT, true, 97.0),
    info(Rule::Heat(Part::Gpu), "gpu_temp", "GPU hotter than", " °C", HEAT, true, 85.0),
    info(Rule::Heat(Part::GpuSpot), "gpu_spot_temp", GPU_SPOT, " °C", HEAT, true, 105.0),
    info(Rule::Heat(Part::Drive), "drive_temp", "Drive hotter than", " °C", HEAT, true, 75.0),
    info(Rule::Heat(Part::Ram), "ram_temp", "RAM hotter than", " °C", HEAT, true, 80.0),
    info(Rule::Heat(Part::Other), "other_temp", "Other parts hotter than", " °C", HEAT, true, 95.0),
    info(Rule::Disk, "disk_free", "Drive space under", " GB", [1.0, 2000.0, 5.0], true, 20.0),
];

const GPU_SPOT: &str = "GPU hot spot or memory hotter than";

impl Info {
    /// The closest allowed limit, to one decimal.
    pub fn clamp(&self, at: f64) -> f64 {
        (at.clamp(self.min, self.max) * 10.0).round() / 10.0
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Limit {
    pub on: bool,
    pub at: f64,
}

/// One limit per entry in [`RULES`].
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Limits(pub [Limit; RULES.len()]);

impl Default for Limits {
    fn default() -> Self {
        Self(std::array::from_fn(|i| RULES[i].default))
    }
}

/// A rule, and for drives and temperatures which one.
type Kind = (Rule, String);

#[derive(Clone, Copy)]
enum Level {
    /// Bad enough to alert.
    Bad,
    /// Between the two limits: keeps whatever state it is in.
    Between,
    Fine,
}

#[derive(Default)]
pub struct Watcher {
    limits: Limits,
    states: Vec<(Kind, State)>,
}

#[derive(Default, Clone, Copy)]
struct State {
    /// Seconds at which the condition began.
    since: Option<f64>,
    alerted: bool,
    last_alert: Option<f64>,
}

/// Even a condition that ends and returns stays quiet for this long.
const COOLDOWN_S: f64 = 30.0 * 60.0;

impl Watcher {
    /// `now` is in seconds and only has to increase.
    pub fn check(&mut self, now: f64, r: &Readings, limits: &Limits) -> Vec<Alert> {
        // A changed limit starts afresh, so it can alert right away.
        for (i, info) in RULES.iter().enumerate() {
            if limits.0[i] != self.limits.0[i] {
                self.states.retain(|s| s.0.0 != info.rule);
            }
        }
        self.limits = *limits;

        let mut out = Vec::new();
        for (info, limit) in RULES.iter().zip(limits.0).filter(|(_, l)| l.on) {
            let at = limit.at;
            let percent = |a, b| ratio(a, b) * 100.0;
            // The reading, where it counts as over, and how long it must last.
            let (value, fine, hold_s) = match info.rule {
                Rule::Commit => (percent(r.commit, r.commit_limit), at - 5.0, 10.0),
                Rule::Ram => (percent(r.mem_used, r.mem_total), at - 5.0, 10.0),
                Rule::Cpu => (r.cpu as f64, at - 10.0, 60.0),
                Rule::Vram => (percent(r.vram_used, r.vram_total), at - 5.0, 10.0),
                // Some shared memory is normal, so VRAM has to be nearly full as well.
                Rule::Spill if ratio(r.vram_used, r.vram_total) < 0.85 => (0.0, at / 2.0, 10.0),
                Rule::Spill => (r.spilled as f64 / GB as f64, at / 2.0, 10.0),
                Rule::Heat(part) => {
                    for t in r.temps.iter().filter(|t| t.part == part) {
                        let state = level(t.celsius as f64, at, at - 5.0);
                        if self.fires(now, (info.rule, t.name.clone()), 15.0, state) {
                            out.push(too_hot(t, at));
                        }
                    }
                    continue;
                }
                Rule::Disk => {
                    for (name, free, total) in &r.volumes {
                        let (free, total) = (*free, *total);
                        let total_gb = total as f64 / GB as f64;
                        // A drive smaller than the limit would never be fine.
                        let at = if total_gb <= at { total_gb / 10.0 } else { at };
                        let state = level(-(free as f64 / GB as f64), -at, -at * 1.25);
                        if total > 0 && self.fires(now, (info.rule, name.clone()), 5.0, state) {
                            out.push(Alert {
                                title: format!("{name} is running out of space"),
                                body: format!("{} free of {}.", gb(free), gb(total)),
                                chart: Some(Chart::Disk),
                                key: Some(format!("free/{name}")),
                            });
                        }
                    }
                    continue;
                }
            };
            if self.fires(now, (info.rule, String::new()), hold_s, level(value, at, fine)) {
                out.push(describe(info.rule, at, r));
            }
        }
        out
    }

    fn fires(&mut self, now: f64, kind: Kind, hold_s: f64, level: Level) -> bool {
        let i = self.states.iter().position(|s| s.0 == kind).unwrap_or_else(|| {
            self.states.push((kind, State::default()));
            self.states.len() - 1
        });
        let s = &mut self.states[i].1;
        match level {
            Level::Fine => {
                s.since = None;
                s.alerted = false;
                false
            }
            Level::Between => false,
            Level::Bad => {
                let since = *s.since.get_or_insert(now);
                let quiet = s.last_alert.is_none_or(|t| now - t >= COOLDOWN_S);
                if s.alerted || now - since < hold_s || !quiet {
                    return false;
                }
                s.alerted = true;
                s.last_alert = Some(now);
                true
            }
        }
    }
}

fn describe(rule: Rule, at: f64, r: &Readings) -> Alert {
    let (name, size) = &r.top_memory;
    let most = format!("{name} uses the most: {}.", gb(*size));
    let (title, body) = match rule {
        Rule::Commit => (
            "Memory is almost used up",
            format!(
                "{} of {} is taken. Programs may fail or crash. {most}",
                gb(r.commit),
                gb(r.commit_limit)
            ),
        ),
        Rule::Ram => (
            "RAM is filling up",
            format!("{} of {} is in use. {most}", gb(r.mem_used), gb(r.mem_total)),
        ),
        Rule::Cpu => (
            "The CPU has been busy for a minute",
            format!("It stayed over {at:.0}%. {} uses the most: {:.0}%.", r.top_cpu.0, r.top_cpu.1),
        ),
        Rule::Vram => (
            "VRAM is filling up",
            format!("{} of {} is in use.", gb(r.vram_used), gb(r.vram_total)),
        ),
        Rule::Spill => (
            "The model doesn't fit in VRAM",
            format!(
                "{} of LM Studio's GPU memory is in system RAM, which slows replies. A shorter context or smaller quant would help.",
                gb(r.spilled)
            ),
        ),
        // Built where the drive or part is known.
        Rule::Disk | Rule::Heat(_) => ("", String::new()),
    };
    let (chart, key) = match rule {
        Rule::Commit => (Chart::Mem, Some("commit")),
        Rule::Ram => (Chart::Mem, None),
        Rule::Cpu => (Chart::Cpu, None),
        _ => (Chart::Vram, None),
    };
    Alert { title: title.into(), body, chart: Some(chart), key: key.map(String::from) }
}

fn too_hot(t: &Temp, at: f64) -> Alert {
    let (what, chart) = match t.part {
        Part::Cpu => ("The CPU", Chart::Cpu),
        Part::Gpu => ("The GPU", Chart::Gpu),
        Part::GpuSpot => ("Part of the GPU", Chart::Gpu),
        Part::Drive => ("A drive", Chart::Disk),
        Part::Ram => ("The RAM", Chart::Mem),
        Part::Other => ("Part of the computer", Chart::Temps),
    };
    let body =
        format!("{} is at {:.0} °C and has been over {at:.0} °C for a while.", t.name, t.celsius);
    let key = Some(temp_key(&t.name));
    Alert { title: format!("{what} is hot"), body, chart: Some(chart), key }
}

fn gb(b: u64) -> String {
    format!("{:.1} GB", b as f64 / GB as f64)
}

fn level(v: f64, bad: f64, fine: f64) -> Level {
    if v >= bad {
        Level::Bad
    } else if v < fine {
        Level::Fine
    } else {
        Level::Between
    }
}

fn ratio(a: u64, b: u64) -> f64 {
    if b == 0 { 0.0 } else { a as f64 / b as f64 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn warm(part: Part, celsius: f32) -> Readings {
        let temp = Temp { name: "X".into(), part, celsius, limit: None };
        Readings { temps: vec![temp], ..Default::default() }
    }

    fn heat(t: u32) -> Readings {
        warm(Part::Gpu, t as f32)
    }

    /// The default limits with one rule changed.
    fn with(rule: Rule, on: bool, at: f64) -> Limits {
        let mut l = Limits::default();
        l.0[RULES.iter().position(|i| i.rule == rule).unwrap()] = Limit { on, at };
        l
    }

    /// Titles of all alerts within 90 seconds of steady readings.
    fn alerts(r: &Readings, limits: &Limits) -> Vec<String> {
        let mut w = Watcher::default();
        (0..90).flat_map(|t| w.check(t as f64, r, limits)).map(|a| a.title).collect()
    }

    #[test]
    fn waits_then_alerts_once_until_it_clearly_ends() {
        let mut w = Watcher::default();
        let mut count = |from: u32, to: u32, temp: u32| {
            let l = Limits::default();
            (from..to).map(|t| w.check(t as f64, &heat(temp), &l).len()).sum::<usize>()
        };
        assert_eq!(count(0, 15, 90), 0, "too early");
        assert_eq!(count(15, 600, 90), 1, "once, not every second");
        assert_eq!(count(600, 700, 82), 0);
        assert_eq!(count(700, 800, 90), 0, "never clearly ended");
        assert_eq!(count(800, 810, 60), 0);
        assert_eq!(count(810, 1700, 90), 0, "still inside the quiet period");
        assert_eq!(count(1700, 1900, 90), 1);
    }

    #[test]
    fn a_short_spike_is_ignored() {
        let mut w = Watcher::default();
        for t in 0..200 {
            let r = heat(if t % 12 == 0 { 60 } else { 95 });
            assert!(w.check(t as f64, &r, &Limits::default()).is_empty());
        }
    }

    #[test]
    fn each_condition_has_its_own_limits() {
        let d = Limits::default();
        assert!(alerts(&Readings::default(), &d).is_empty(), "missing sensors must stay quiet");
        let commit = Readings { commit: 73 * GB, commit_limit: 76 * GB, ..Default::default() };
        assert_eq!(alerts(&commit, &d), ["Memory is almost used up"]);
        let mut spill = Readings {
            vram_used: 15 * GB,
            vram_total: 16 * GB,
            spilled: 4 * GB,
            ..Default::default()
        };
        assert_eq!(alerts(&spill, &d), ["The model doesn't fit in VRAM"]);
        spill.vram_used = 5 * GB;
        assert!(alerts(&spill, &d).is_empty());
        let disks = |free| Readings {
            volumes: vec![("C:".into(), free * GB, 1900 * GB), ("D:".into(), 3 * GB, 18 * GB)],
            ..Default::default()
        };
        assert!(alerts(&disks(28), &d).is_empty());
        assert_eq!(alerts(&disks(17), &d), ["C: is running out of space"]);
        assert_eq!(alerts(&disks(17), &with(Rule::Disk, true, 10.0)).len(), 1, "now D is over");
    }

    #[test]
    fn switches_and_limits_are_respected() {
        assert!(alerts(&heat(90), &with(Rule::Heat(Part::Gpu), false, 85.0)).is_empty());
        assert!(alerts(&heat(90), &with(Rule::Heat(Part::Gpu), true, 95.0)).is_empty());
        assert_eq!(alerts(&heat(61), &with(Rule::Heat(Part::Gpu), true, 60.0)).len(), 1);
        let busy = Readings {
            cpu: 97.0,
            mem_used: 60 * GB,
            mem_total: 64 * GB,
            vram_used: 31 * GB,
            vram_total: 32 * GB,
            ..Default::default()
        };
        assert!(alerts(&busy, &Limits::default()).is_empty(), "off unless asked for");
        for rule in [Rule::Cpu, Rule::Ram, Rule::Vram] {
            assert_eq!(alerts(&busy, &with(rule, true, 90.0)).len(), 1, "{rule:?}");
        }
    }

    #[test]
    fn a_changed_limit_starts_afresh() {
        let mut w = Watcher::default();
        let mut count = |from: u32, to: u32, l: Limits| {
            (from..to).map(|t| w.check(t as f64, &heat(90), &l).len()).sum::<usize>()
        };
        assert_eq!(count(0, 30, with(Rule::Heat(Part::Gpu), true, 85.0)), 1);
        assert_eq!(count(30, 60, with(Rule::Heat(Part::Gpu), true, 80.0)), 1);
        assert_eq!(count(60, 90, with(Rule::Heat(Part::Gpu), false, 80.0)), 0);
        assert_eq!(count(90, 120, with(Rule::Heat(Part::Gpu), true, 80.0)), 1);
    }

    #[test]
    fn each_kind_of_part_has_its_own_limit() {
        let l = Limits::default();
        assert!(alerts(&warm(Part::Drive, 74.0), &l).is_empty());
        assert_eq!(alerts(&warm(Part::Drive, 80.0), &l), ["A drive is hot"]);
        assert!(alerts(&warm(Part::Cpu, 95.0), &l).is_empty(), "normal under load");
        assert!(alerts(&warm(Part::GpuSpot, 95.0), &l).is_empty());
        let strict = with(Rule::Heat(Part::Cpu), true, 60.0);
        assert_eq!(alerts(&warm(Part::Cpu, 61.0), &strict), ["The CPU is hot"]);
        let mut w = Watcher::default();
        let hot = (0..90).flat_map(|t| w.check(t as f64, &warm(Part::Cpu, 61.0), &strict)).next();
        let hot = hot.map(|a| (a.chart, a.key));
        assert_eq!(hot, Some((Some(Chart::Cpu), Some("temp/X".into()))), "where to look");
        assert!(
            alerts(&warm(Part::Cpu, 61.0), &with(Rule::Heat(Part::Cpu), false, 60.0)).is_empty()
        );
    }

    #[test]
    fn hot_drives_alert_one_by_one() {
        let mut w = Watcher::default();
        let (l, mut r) = (Limits::default(), warm(Part::Drive, 80.0));
        r.temps.push(Temp { name: "Y".into(), celsius: 40.0, ..r.temps[0].clone() });
        let first: Vec<_> = (0..60).flat_map(|t| w.check(t as f64, &r, &l)).collect();
        assert!(first.len() == 1 && first[0].body.starts_with("X is at 80 °C"));
        r.temps[1].celsius = 90.0;
        let second: Vec<_> = (60..120).flat_map(|t| w.check(t as f64, &r, &l)).collect();
        assert!(second.len() == 1 && second[0].body.starts_with("Y is at 90 °C"));
    }
}
