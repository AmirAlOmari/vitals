//! The charts' data over time: the live window, saved history, and what caused a peak.

use crate::format::{bytes, pct, percent, rate};
use crate::history::{self, Causes, METRICS, Store, Values, View};
use crate::model::{Proc, Snapshot};
use crate::now;
use crate::ports::{HistoryLog, LocalTime};
use std::collections::VecDeque;

/// Readings kept and shown in the live charts.
pub const POINTS: usize = 120;

#[derive(Clone, Default)]
struct Ring(VecDeque<f32>);

impl Ring {
    fn push(&mut self, v: f32) {
        if self.0.len() == POINTS {
            self.0.pop_front();
        }
        self.0.push_back(v);
    }

    fn last(&self) -> f32 {
        self.0.back().copied().filter(|v| v.is_finite()).unwrap_or(0.0)
    }

    fn values(&self) -> Vec<f32> {
        self.0.iter().copied().collect()
    }
}

/// Positions in [`Values`].
pub const CPU: usize = 0;
pub const MEM: usize = 1;
pub const GPU: usize = 2;
pub const VRAM: usize = 3;
pub const READ: usize = 4;
pub const WRITE: usize = 5;
pub const DOWN: usize = 6;
pub const UP: usize = 7;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Range {
    Live,
    Hour,
    Day,
    Week,
}

impl Range {
    pub const ALL: [(Range, &str); 4] =
        [(Range::Live, "Live"), (Range::Hour, "1h"), (Range::Day, "24h"), (Range::Week, "7d")];

    /// Seconds covered, for the saved ranges.
    fn span(self) -> u32 {
        match self {
            Range::Live => 0,
            Range::Hour => 3600,
            Range::Day => 86_400,
            Range::Week => 7 * 86_400,
        }
    }
}

const SLOTS: usize = 240;

pub struct Timeline {
    pub range: Range,
    live: [Ring; METRICS],
    /// When each live reading was taken, and what was busy then.
    moments: VecDeque<(f64, Causes)>,
    store: Store,
    view: View,
    view_end: u32,
}

/// The charts, one per card.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Chart {
    Cpu,
    Mem,
    Gpu,
    Vram,
    Disk,
    Net,
}

impl Chart {
    pub const ALL: [Chart; 6] =
        [Chart::Cpu, Chart::Mem, Chart::Gpu, Chart::Vram, Chart::Disk, Chart::Net];

    /// The lines in it, by their position in [`Values`].
    pub fn metrics(self) -> &'static [usize] {
        match self {
            Chart::Cpu => &[CPU],
            Chart::Mem => &[MEM],
            Chart::Gpu => &[GPU],
            Chart::Vram => &[VRAM],
            Chart::Disk => &[READ, WRITE],
            Chart::Net => &[DOWN, UP],
        }
    }

    /// The group of programs that explains it, if the system knows.
    pub fn group(self) -> Option<usize> {
        history::group_of(self.metrics()[0])
    }
}

/// A chosen moment, and what was busy then.
#[derive(Clone)]
pub struct Detail {
    pub chart: Chart,
    pub t: f64,
    /// True when this is the peak of a longer stretch rather than one reading.
    pub peak: bool,
    causes: Causes,
}

/// A title, and the busiest programs with how much they used.
pub type Busy = (&'static str, Vec<(String, String)>);

/// The readings on screen, oldest first. Unknown ones are NaN.
pub struct Line {
    pub values: Vec<f32>,
    /// The highest reading of each slot. Empty for live readings, where a slot is one reading.
    pub peaks: Vec<f32>,
}

impl Timeline {
    pub fn new(log: Box<dyn HistoryLog>) -> Self {
        Self {
            range: Range::Live,
            live: Default::default(),
            moments: VecDeque::new(),
            store: Store::new(log, now() as u32),
            view: View::default(),
            view_end: 0,
        }
    }

    pub fn push(&mut self, s: &Snapshot) {
        let mut v: Values = [f32::NAN; METRICS];
        v[CPU] = s.cpu;
        v[MEM] = pct(s.mem_used, s.mem_total);
        if let Some(g) = &s.gpu {
            v[GPU] = g.util;
            v[VRAM] = pct(g.vram_used, g.vram_total);
        }
        v[READ] = s.disks.iter().map(|d| d.read).sum::<f64>() as f32;
        v[WRITE] = s.disks.iter().map(|d| d.write).sum::<f64>() as f32;
        v[DOWN] = s.nets.iter().map(|n| n.down).sum::<f64>() as f32;
        v[UP] = s.nets.iter().map(|n| n.up).sum::<f64>() as f32;

        let store = &mut self.store;
        let ids: Vec<u16> = s.procs.iter().map(|p| store.intern(&p.name)).collect();
        let top =
            |f: fn(&Proc) -> f32| history::top(s.procs.iter().zip(&ids).map(|(p, id)| (*id, f(p))));
        let causes = [
            top(|p| p.cpu),
            top(|p| p.mem as f32),
            top(|p| p.gpu),
            top(|p| p.vram as f32),
            top(|p| p.io),
        ];

        let t = now();
        self.live.iter_mut().zip(v).for_each(|(ring, v)| ring.push(v));
        if self.moments.len() == POINTS {
            self.moments.pop_front();
        }
        self.moments.push_back((t, causes));
        if self.store.push(t as u32, &v, &causes) {
            self.refresh_view();
        }
    }

    pub fn finish(&mut self) {
        self.store.finish();
    }

    pub fn set_range(&mut self, range: Range) {
        self.range = range;
        self.refresh_view();
    }

    fn refresh_view(&mut self) {
        let span = self.range.span();
        if span > 0 {
            // Whole slots, so the picture doesn't shimmer as time moves on.
            let slot = span / SLOTS as u32;
            self.view_end = (now() as u32 / slot + 1) * slot;
            self.view = self.store.view(self.view_end, span, SLOTS);
        }
    }

    pub fn last(&self, metric: usize) -> f32 {
        self.live[metric].last()
    }

    /// How many points a chart has.
    pub fn slots(&self) -> usize {
        if self.range == Range::Live { POINTS } else { SLOTS }
    }

    /// The newest `n` live readings, whatever range is on screen.
    pub fn recent(&self, metric: usize, n: usize) -> Vec<f32> {
        let mut values = self.live[metric].values();
        values.drain(..values.len().saturating_sub(n));
        values
    }

    pub fn line(&self, metric: usize) -> Line {
        if self.range == Range::Live {
            Line { values: self.live[metric].values(), peaks: Vec::new() }
        } else {
            Line { values: self.view.avg[metric].clone(), peaks: self.view.max[metric].clone() }
        }
    }

    /// The highest reading on screen.
    pub fn highest(&self, metric: usize) -> f32 {
        let s = self.line(metric);
        s.values.iter().chain(&s.peaks).copied().filter(|v| v.is_finite()).fold(0.0, f32::max)
    }

    /// Seconds covered by one slot.
    fn slot_s(&self, interval_ms: u64) -> f64 {
        if self.range == Range::Live {
            interval_ms as f64 / 1000.0
        } else {
            self.range.span() as f64 / SLOTS as f64
        }
    }

    /// The time shown `back` slots from the right edge.
    pub fn time_at(&self, back: usize, interval_ms: u64) -> f64 {
        let slot = self.slot_s(interval_ms);
        if self.range != Range::Live {
            return self.view_end as f64 - (back as f64 + 0.5) * slot;
        }
        match self.moments.len().checked_sub(back + 1) {
            Some(i) => self.moments[i].0,
            // Left of the first reading: where it would have been.
            None => {
                let first = self.moments.front().map_or_else(now, |m| m.0);
                first - (back + 1 - self.moments.len()) as f64 * slot
            }
        }
    }

    /// The slot that shows time `t`, if it is on screen.
    pub fn back_of(&self, t: f64, interval_ms: u64) -> Option<usize> {
        if self.range == Range::Live {
            let i = self.moments.iter().position(|m| m.0 >= t - 0.001)?;
            return (t >= self.moments[0].0 - 0.001).then_some(self.moments.len() - 1 - i);
        }
        let back = (self.view_end as f64 - t) / self.slot_s(interval_ms);
        (back >= 0.0 && back < SLOTS as f64).then_some(back as usize)
    }

    /// Labels for the left edge, the middle and the right edge.
    pub fn time_ticks(&self, interval_ms: u64, time: &dyn LocalTime) -> [String; 3] {
        let at = |back| self.time_at(back, interval_ms);
        let label = |t: f64| match self.range {
            Range::Live => short_age(now() - t),
            Range::Hour | Range::Day => time.clock(t, false),
            Range::Week => time.weekday(t),
        };
        let last = self.slots() - 1;
        [label(at(last)), label(at(last / 2)), "now".into()]
    }

    /// The time shown `back` slots from the right edge, as precisely as the range can tell.
    pub fn when(&self, back: usize, interval_ms: u64, time: &dyn LocalTime) -> String {
        let t = self.time_at(back, interval_ms);
        match self.range {
            Range::Live => {
                let age = (now() - t).max(0.0);
                if age < 1.5 { "now".into() } else { format!("{age:.0}s ago") }
            }
            Range::Hour => time.clock(t, true),
            Range::Day => time.clock(t, false),
            Range::Week => format!("{} {}", time.weekday(t), time.clock(t, false)),
        }
    }

    /// The values `back` slots from the right edge, and when that was.
    pub fn reading(
        &self,
        lines: &[(&str, usize)],
        back: usize,
        format: fn(f32) -> String,
        interval_ms: u64,
        time: &dyn LocalTime,
    ) -> Option<String> {
        let one = |&(name, metric): &(&str, usize)| {
            let line = self.line(metric);
            let i = line.values.len().checked_sub(back + 1)?;
            let v = Some(line.values[i]).filter(|v| v.is_finite())?;
            let mut text = format(v);
            // Only worth the space when the peak was clearly higher.
            if let Some(p) = line.peaks.get(i).filter(|p| format(**p) != text) {
                text += &format!(" (peak {})", format(*p));
            }
            Some(if name.is_empty() { text } else { format!("{name} {text}") })
        };
        let values: Vec<String> = lines.iter().filter_map(one).collect();
        let when = self.when(back, interval_ms, time);
        (!values.is_empty()).then(|| format!("{}  ·  {when}", values.join("  ")))
    }

    /// What was busy `back` slots from the right edge of a chart.
    pub fn explain(&mut self, chart: Chart, back: usize) -> Option<Detail> {
        if self.range == Range::Live {
            let i = self.moments.len().checked_sub(back + 1)?;
            let (t, causes) = self.moments[i];
            return Some(Detail { chart, t, peak: false, causes });
        }
        // Of two lines, the higher one is what drew the eye.
        let i = self.slots().checked_sub(back + 1)?;
        let high = |m: usize| Some(self.view.max[m][i]).filter(|v| v.is_finite()).unwrap_or(-1.0);
        let metric = chart.metrics().iter().max_by(|a, b| high(**a).total_cmp(&high(**b)))?;
        let slot = self.range.span() / SLOTS as u32;
        let from = self.view_end - (back as u32 + 1) * slot;
        let (t, causes) = self.store.peak(*metric, from, from + slot)?;
        Some(Detail { chart, t: t as f64, peak: true, causes })
    }

    /// The busiest programs of a moment, starting with what the chart itself shows.
    pub fn busiest(&self, d: &Detail) -> Vec<Busy> {
        type Group = (&'static str, fn(f32) -> String);
        let groups: [Group; history::GROUPS] = [
            ("CPU", |v| format!("{v:.1}%")),
            ("Memory", |v| bytes(v as f64)),
            ("GPU", percent),
            ("VRAM", |v| bytes(v as f64)),
            ("Reads and writes", rate),
        ];
        let mut order: Vec<usize> = (0..groups.len()).collect();
        order.sort_by_key(|g| Some(*g) != d.chart.group());
        let named = |g: usize| {
            let (title, format) = groups[g];
            let known = d.causes[g].iter().filter(|c| c.0 != 0);
            let rows = known.map(|&(id, v)| (self.store.name(id).to_string(), format(v)));
            (title, rows.collect())
        };
        order.into_iter().map(named).collect()
    }
}

impl Detail {
    /// "Busiest at 5:49:10 PM".
    pub fn title(&self, time: &dyn LocalTime) -> String {
        let what = if self.peak { "at the peak around" } else { "at" };
        let clock = time.clock(self.t, true);
        let day = if now() - self.t > 20.0 * 3600.0 {
            format!(" on {}", time.weekday(self.t))
        } else {
            String::new()
        };
        format!("Busiest {what} {clock}{day}")
    }

    /// Why the chart's own programs are missing, if they are.
    pub fn note(&self) -> Option<&'static str> {
        self.chart.group().is_none().then_some(
            "The system doesn't record which program used the network. This is what else was busy.",
        )
    }
}

fn short_age(s: f64) -> String {
    if s < 90.0 { format!("{s:.0}s ago") } else { format!("{:.0} min ago", s / 60.0) }
}
