//! Decides when something is worth a notification.
//!
//! A condition must hold for a while before it alerts, and must clearly end before it can alert
//! again, so a value hovering around its limit doesn't nag.

const GB: u64 = 1 << 30;

/// The readings the rules look at.
#[derive(Clone, Default, Debug)]
pub struct Readings {
    pub commit: u64,
    pub commit_limit: u64,
    /// The program using the most memory, and how much.
    pub top_memory: (String, u64),
    pub vram_used: u64,
    pub vram_total: u64,
    /// LM Studio's GPU memory that lives in system RAM.
    pub spilled: u64,
    pub gpu_temp: u32,
    /// Letter, free bytes and total bytes.
    pub volumes: Vec<(char, u64, u64)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Alert {
    pub title: String,
    pub body: String,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Commit,
    Spill,
    Heat,
    Disk(char),
}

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
    pub fn check(&mut self, now: f64, r: &Readings) -> Vec<Alert> {
        let mut out = Vec::new();
        let gb = |b: u64| format!("{:.1} GB", b as f64 / GB as f64);

        let used = ratio(r.commit, r.commit_limit);
        if self.fires(now, Kind::Commit, 10.0, level(used, 0.95, 0.90)) {
            let (name, size) = &r.top_memory;
            out.push(Alert {
                title: "Memory is almost used up".into(),
                body: format!(
                    "Programs have reserved {} of {}. New ones may fail or crash. {name} uses the most: {}.",
                    gb(r.commit), gb(r.commit_limit), gb(*size)
                ),
            });
        }

        // Some shared memory is normal, so VRAM has to be full as well.
        let full = ratio(r.vram_used, r.vram_total) >= 0.85;
        let spill = if full { level(r.spilled as f64 / GB as f64, 1.0, 0.5) } else { Level::Fine };
        if self.fires(now, Kind::Spill, 10.0, spill) {
            out.push(Alert {
                title: "The model doesn't fit in VRAM".into(),
                body: format!(
                    "{} of LM Studio's GPU memory is in system RAM, which slows replies. A shorter context or smaller quant would help.",
                    gb(r.spilled)
                ),
            });
        }

        if self.fires(now, Kind::Heat, 15.0, level(r.gpu_temp as f64, 85.0, 80.0)) {
            out.push(Alert {
                title: "The GPU is hot".into(),
                body: format!("It has been at {} °C or close to it for a while.", r.gpu_temp),
            });
        }

        for &(letter, free, total) in &r.volumes {
            // Both limits matter: 5% of a large drive is still plenty of room.
            let limit = (20 * GB).min(total / 20);
            let state = level(-(free as f64), -(limit as f64), -(limit as f64 * 1.25));
            if total > 0 && self.fires(now, Kind::Disk(letter), 5.0, state) {
                out.push(Alert {
                    title: format!("{letter}: is almost full"),
                    body: format!("{} free of {}.", gb(free), gb(total)),
                });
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

    fn heat(t: u32) -> Readings {
        Readings { gpu_temp: t, ..Default::default() }
    }

    #[test]
    fn waits_then_alerts_once_until_it_clearly_ends() {
        let mut w = Watcher::default();
        let mut count = |from: u32, to: u32, temp: u32| {
            (from..to).map(|t| w.check(t as f64, &heat(temp)).len()).sum::<usize>()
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
            assert!(w.check(t as f64, &heat(if t % 12 == 0 { 60 } else { 95 })).is_empty());
        }
    }

    #[test]
    fn each_condition_has_its_own_limits() {
        let alerts = |r: &Readings| {
            let mut w = Watcher::default();
            (0..30).flat_map(|t| w.check(t as f64, r)).map(|a| a.title).collect::<Vec<_>>()
        };
        assert!(alerts(&Readings::default()).is_empty(), "missing sensors must stay quiet");
        let commit = Readings { commit: 73 * GB, commit_limit: 76 * GB, ..Default::default() };
        assert_eq!(alerts(&commit), ["Memory is almost used up"]);
        let mut spill =
            Readings { vram_used: 15 * GB, vram_total: 16 * GB, spilled: 4 * GB, ..Default::default() };
        assert_eq!(alerts(&spill), ["The model doesn't fit in VRAM"]);
        spill.vram_used = 5 * GB;
        assert!(alerts(&spill).is_empty());
        let disks = |free| Readings {
            volumes: vec![('C', free * GB, 1900 * GB), ('D', 3 * GB, 50 * GB)],
            ..Default::default()
        };
        assert!(alerts(&disks(28)).is_empty());
        assert_eq!(alerts(&disks(17)), ["C: is almost full"]);
    }
}
