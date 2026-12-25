//! The charts' data over time: the live window, saved history, and what caused a peak.

use crate::format::{Scale, bytes, pct, percent, rate};
use crate::history::{self, Causes, DAY_S, Grain, METRICS, SLOTS, Store, Values, Window};
use crate::lm;
use crate::metrics::{self, Metric, Unit};
use crate::model::{Proc, Snapshot};
use crate::now;
use crate::ports::{HistoryLog, LocalTime};
use std::collections::{HashMap, VecDeque};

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

/// The ids of the main numbers, which are also their positions in [`Values`].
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
    Month,
    Year,
}

impl Range {
    pub const ALL: [(Range, &str); 6] = [
        (Range::Live, "Live"),
        (Range::Hour, "1h"),
        (Range::Day, "24h"),
        (Range::Week, "7d"),
        (Range::Month, "30d"),
        (Range::Year, "1y"),
    ];

    /// Which records it is made of, and the seconds in a slot. Nothing for the live range.
    fn slot(self) -> Option<(Grain, u32)> {
        let (grain, span) = match self {
            Range::Live => return None,
            Range::Hour => (Grain::Fine, 3600),
            Range::Day => (Grain::Fine, DAY_S),
            Range::Week => (Grain::Fine, 7 * DAY_S),
            Range::Month => (Grain::Coarse, 30 * DAY_S),
            Range::Year => (Grain::Coarse, 365 * DAY_S),
        };
        Some((grain, span / SLOTS as u32))
    }
}

/// The least number of records that a zoom shows.
const CLOSEST: u32 = 30;

pub struct Timeline {
    pub range: Range,
    live: [Ring; METRICS],
    /// When each live reading was taken, and what was busy then.
    moments: VecDeque<(f64, Causes)>,
    store: Store,
    /// What is on screen, unless that is live.
    window: Window,
    /// Whether that is a time the user picked, instead of the latest.
    zoomed: bool,
    /// Whether the live readings were on screen before that.
    was_live: bool,
    /// The numbers beyond the main ones, with their live readings.
    more: Vec<(Metric, Ring)>,
    /// Those with a reading right now.
    present: Vec<usize>,
    /// What the user chose to see instead of a card's usual lines.
    picked: HashMap<Chart, usize>,
    /// The system's word for reserved memory.
    commit: &'static str,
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
    /// LM Studio's. Has no usual line, only what the user picks.
    Lm,
    /// Shows one temperature at a time.
    Temps,
}

impl Chart {
    /// The ones that always show something.
    pub const ALL: [Chart; 6] =
        [Chart::Cpu, Chart::Mem, Chart::Gpu, Chart::Vram, Chart::Disk, Chart::Net];

    /// The usual lines in it, by their position in [`Values`].
    fn metrics(self) -> &'static [usize] {
        match self {
            Chart::Cpu => &[CPU],
            Chart::Mem => &[MEM],
            Chart::Gpu => &[GPU],
            Chart::Vram => &[VRAM],
            Chart::Disk => &[READ, WRITE],
            Chart::Net => &[DOWN, UP],
            Chart::Lm | Chart::Temps => &[],
        }
    }

    fn unit(self) -> Unit {
        match self {
            Chart::Disk => Unit::Rate(1048576.0),
            Chart::Net => Unit::Rate(102400.0),
            _ => Unit::Percent,
        }
    }

    fn names(self) -> &'static [&'static str] {
        match self {
            Chart::Disk => &["Read", "Write"],
            Chart::Net => &["Down", "Up"],
            _ => &[""],
        }
    }
}

/// A chosen moment, and what was busy then.
#[derive(Clone)]
pub struct Detail {
    pub chart: Chart,
    pub t: f64,
    /// True when this is the peak of a longer stretch rather than one reading.
    pub peak: bool,
    /// The group of programs that explains the chart, if the system knows.
    pub group: Option<usize>,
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
    /// `commit` is the system's word for reserved memory.
    pub fn new(log: Box<dyn HistoryLog>, commit: &'static str) -> Self {
        let ranges: Vec<_> = Range::ALL.iter().filter_map(|r| r.0.slot()).collect();
        Self {
            range: Range::Live,
            live: Default::default(),
            moments: VecDeque::new(),
            store: Store::new(log, now() as u32, &ranges),
            window: Window { from: 0, slot_s: 1, slots: SLOTS, grain: Grain::Fine },
            zoomed: false,
            was_live: false,
            more: Vec::new(),
            present: Vec::new(),
            picked: HashMap::new(),
            commit,
        }
    }

    /// `usage` is what LM Studio uses, if it runs.
    pub fn push(&mut self, s: &Snapshot, lm: &lm::State, usage: Option<&Proc>) {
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
        let more = self.others(s, lm, usage);
        self.live.iter_mut().zip(v).for_each(|(ring, v)| ring.push(v));
        if self.moments.len() == POINTS {
            self.moments.pop_front();
        }
        self.moments.push_back((t, causes));
        if self.store.push(t as u32, &v, &more, &causes) {
            self.follow();
        }
    }

    /// The numbers beyond the main ones, by id.
    fn others(&mut self, s: &Snapshot, lm: &lm::State, usage: Option<&Proc>) -> Vec<(usize, f32)> {
        self.store.load(false);
        let mut values: Vec<(usize, f32)> = Vec::with_capacity(self.present.len());
        let mut groups = Vec::new();
        metrics::each(s, lm, usage, |key, v, group| {
            let id = self.store.key(key);
            values.push((id, v));
            groups.extend(group.map(|g| (id, g)));
        });
        self.learn_keys();
        for (id, group) in groups {
            self.more[id - METRICS].0.group = Some(group);
        }
        // Gaps for those without a reading, so that all stay in step with `moments`.
        let mut row = vec![f32::NAN; self.more.len()];
        values.iter().for_each(|&(id, v)| row[id - METRICS] = v);
        self.more.iter_mut().zip(row).for_each(|(m, v)| m.1.push(v));
        self.present = values.iter().map(|v| v.0).collect();
        values
    }

    /// Describes numbers seen for the first time, now or in the history.
    fn learn_keys(&mut self) {
        for key in &self.store.keys()[METRICS + self.more.len()..] {
            let unknown = Ring(vec![f32::NAN; self.moments.len()].into());
            self.more.push((Metric::of(key, self.commit), unknown));
        }
    }

    pub fn finish(&mut self) {
        self.store.finish();
    }

    // ---- what a chart shows ----

    /// Shows a number in a chart, or the usual lines again if it is there already.
    pub fn toggle(&mut self, chart: Chart, key: &str) {
        let Some(id) = self.store.find_key(key) else { return };
        if self.picked.get(&chart) == Some(&id) {
            self.picked.remove(&chart);
        } else {
            self.picked.insert(chart, id);
        }
    }

    pub fn show(&mut self, chart: Chart, key: &str) {
        if let Some(id) = self.store.find_key(key) {
            self.picked.insert(chart, id);
        }
    }

    pub fn reset(&mut self, chart: Chart) {
        self.picked.remove(&chart);
    }

    /// Whether there ever was a reading of a number, so that it can be picked.
    pub fn has(&self, key: &str) -> bool {
        self.store.find_key(key).is_some()
    }

    /// One of the numbers beyond the main ones.
    fn metric(&self, id: usize) -> &Metric {
        &self.more[id - METRICS].0
    }

    /// The number shown instead of the usual lines.
    pub fn picked(&self, chart: Chart) -> Option<&Metric> {
        // Of the temperatures there is always one.
        let first = || {
            let temps = |id: &&usize| self.metric(**id).chart == Chart::Temps;
            self.present.iter().find(temps).filter(|_| chart == Chart::Temps)
        };
        self.picked.get(&chart).or_else(first).map(|id| self.metric(*id))
    }

    /// Moves on to the next number that belongs to a chart, and after the last to its usual lines.
    pub fn next(&mut self, chart: Chart, forward: bool) {
        let group = chart.metrics().first().and_then(|m| history::group_of(*m));
        let fits = |id: &usize| {
            let m = self.metric(*id);
            m.chart == chart || m.chart == Chart::Temps && group.is_some() && m.group == group
        };
        // LM Studio's speeds only have a reading while a model works, but are always worth a look.
        // Elsewhere, those without one belong to things like drives that are gone.
        let all: Vec<usize> = match chart {
            Chart::Lm => (METRICS..METRICS + self.more.len()).filter(fits).collect(),
            _ => self.present.iter().copied().filter(fits).collect(),
        };
        let at = self.picked.get(&chart).and_then(|p| all.iter().position(|id| id == p));
        let next = match (at, forward) {
            (None, true) => all.first(),
            (None, false) => all.last(),
            (Some(i), true) => all.get(i + 1),
            (Some(i), false) => i.checked_sub(1).map(|i| &all[i]),
        };
        match next {
            Some(id) => _ = self.picked.insert(chart, *id),
            None => self.reset(chart),
        }
    }

    /// The lines of a chart, for [`Timeline::line`] and [`Timeline::last`].
    pub fn metrics(&self, chart: Chart) -> Vec<usize> {
        match self.picked(chart).and_then(|m| self.store.find_key(&m.key)) {
            Some(id) => vec![id],
            None => chart.metrics().to_vec(),
        }
    }

    pub fn unit(&self, chart: Chart) -> Unit {
        self.picked(chart).map_or(chart.unit(), |m| m.unit)
    }

    /// One that everything on screen fits on.
    pub fn scale(&self, chart: Chart) -> Scale {
        let highest = self.metrics(chart).into_iter().map(|m| self.highest(m)).fold(0.0, f32::max);
        self.unit(chart).scale(highest)
    }

    /// The highest reading on screen of a number that may not be in any chart.
    pub fn highest_of(&self, key: &str) -> Option<f32> {
        let id = self.store.find_key(key)?;
        Some(self.highest(id)).filter(|v| *v > 0.0)
    }

    // ---- which time is on screen ----

    /// Shows the latest readings.
    pub fn set_range(&mut self, range: Range) {
        self.range = range;
        self.zoomed = false;
        self.was_live = false;
        self.store.unzoom();
        self.follow();
    }

    /// Moves on to the present, unless the user picked a time.
    fn follow(&mut self) {
        let Some((grain, slot_s)) = self.range.slot().filter(|_| !self.zoomed) else { return };
        self.store.load(true);
        self.learn_keys();
        // Whole slots, so the picture doesn't shimmer as time moves on.
        let from = (now() as u32 / slot_s + 1).saturating_sub(SLOTS as u32) * slot_s;
        self.window = Window { from, slot_s, slots: SLOTS, grain };
    }

    /// Whether [`Timeline::zoom`] and the like do anything. The live chart already shows each
    /// single reading.
    pub fn can_zoom(&self) -> bool {
        self.range != Range::Live
    }

    pub fn zoomed(&self) -> bool {
        self.zoomed
    }

    /// Back to the latest readings.
    pub fn unzoom(&mut self) {
        self.set_range(if self.was_live { Range::Live } else { self.range });
    }

    /// Shows only the time between two points, given in slots from the right edge.
    pub fn select(&mut self, a: usize, b: usize) {
        let (end, slot) = (self.window.end() as f64, self.window.slot_s as f64);
        self.show_time(end - (a.max(b) + 1) as f64 * slot, end - a.min(b) as f64 * slot);
    }

    /// Shows half or twice the time, around a moment or else around the middle.
    pub fn zoom(&mut self, closer: bool, around: Option<f64>) {
        let (from, to) = (self.window.from as f64, self.window.end() as f64);
        let span = to - from;
        if !closer && (!self.zoomed || span * 2.0 > Grain::Coarse.keep() as f64) {
            let next = Range::ALL.iter().position(|r| r.0 == self.range).map_or(0, |i| i + 1);
            let longest = if self.zoomed { Range::Year } else { Range::ALL[next.min(5)].0 };
            return self.set_range(longest);
        }
        let factor = if closer { 0.5 } else { 2.0 };
        // The moment stays where it is on screen.
        let fixed = around.filter(|t| (from..to).contains(t)).unwrap_or((from + to) / 2.0);
        self.show_time(fixed - (fixed - from) * factor, fixed + (to - fixed) * factor);
    }

    /// Goes back or forward by half of what is on screen.
    pub fn move_by_half(&mut self, forward: bool) {
        let (from, to) = (self.window.from as f64, self.window.end() as f64);
        let by = (to - from) / if forward { 2.0 } else { -2.0 };
        self.show_time(from + by, to + by);
    }

    /// Shows an hour around a moment, or more if only the coarse records reach back that far.
    pub fn look_at(&mut self, t: f64) {
        if !self.can_zoom() {
            self.range = Range::Hour;
            self.was_live = true;
        }
        self.show_time(t - 1800.0, t + 1800.0);
    }

    fn show_time(&mut self, from: f64, to: f64) {
        if !self.can_zoom() {
            return;
        }
        let now = now();
        let kept = |grain: Grain| now - grain.keep() as f64;
        let grain = if from >= kept(Grain::Fine) { Grain::Fine } else { Grain::Coarse };
        let step = grain.step() as f64;
        let longest = Grain::Coarse.keep() as f64;
        let span = (to - from).clamp(step * CLOSEST as f64, longest);
        let from = ((from + to - span) / 2.0).max(now - longest).min(now - span);
        let slot = step * (span / (step * SLOTS as f64)).ceil();
        let slots = ((span / slot).round() as usize).min(SLOTS);
        let end = ((from + span) / slot).ceil() as u32;
        let from = end.saturating_sub(slots as u32) * slot as u32;
        self.window = Window { from, slot_s: slot as u32, slots, grain };
        self.zoomed = true;
        self.store.load(true);
        self.learn_keys();
        self.store.zoom(&self.window);
    }

    /// The time on screen, if the user picked it.
    pub fn zoom_label(&self, time: &dyn LocalTime) -> Option<String> {
        if !self.zoomed {
            return None;
        }
        let (from, to) = (self.window.from as f64, self.window.end() as f64);
        let (first, last) = (day(from, time), day(to, time));
        let clock = |t| time.clock(t, false);
        Some(if first == last {
            format!("{first}, {} – {}", clock(from), clock(to))
        } else if to - from < 4.0 * DAY_S as f64 {
            format!("{first}, {} – {last}, {}", clock(from), clock(to))
        } else {
            format!("{} – {}", time.date(from), time.date(to))
        })
    }

    /// When something was, like "11:02 AM", with the day if that is needed.
    pub fn moment(&self, t: f64, time: &dyn LocalTime) -> String {
        let clock = time.clock(t, false);
        if now() - t < 12.0 * 3600.0 { clock } else { format!("{}, {clock}", day(t, time)) }
    }

    // ---- readings ----

    fn ring(&self, metric: usize) -> &Ring {
        if metric < METRICS { &self.live[metric] } else { &self.more[metric - METRICS].1 }
    }

    pub fn last(&self, metric: usize) -> f32 {
        self.ring(metric).last()
    }

    /// When the last reading was taken.
    pub fn latest(&self) -> f64 {
        self.moments.back().map_or_else(now, |m| m.0)
    }

    /// How many points a chart has.
    pub fn slots(&self) -> usize {
        if self.range == Range::Live { POINTS } else { self.window.slots }
    }

    /// The newest `n` live readings, whatever range is on screen.
    pub fn recent(&self, metric: usize, n: usize) -> Vec<f32> {
        let mut values = self.ring(metric).values();
        values.drain(..values.len().saturating_sub(n));
        values
    }

    pub fn line(&self, metric: usize) -> Line {
        if self.range == Range::Live {
            Line { values: self.ring(metric).values(), peaks: Vec::new() }
        } else {
            self.store.line(metric, &self.window)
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
            self.window.slot_s as f64
        }
    }

    /// The time shown `back` slots from the right edge.
    pub fn time_at(&self, back: usize, interval_ms: u64) -> f64 {
        let slot = self.slot_s(interval_ms);
        if self.range != Range::Live {
            return self.window.end() as f64 - (back as f64 + 0.5) * slot;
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
        let back = (self.window.end() as f64 - t) / self.slot_s(interval_ms);
        (back >= 0.0 && back < self.window.slots as f64).then_some(back as usize)
    }

    /// Labels for the left edge, the middle and the right edge.
    pub fn time_ticks(&self, interval_ms: u64, time: &dyn LocalTime) -> [String; 3] {
        let at = |back| self.time_at(back, interval_ms);
        let last = self.slots() - 1;
        let span = self.window.end() - self.window.from;
        let label = |t: f64| match span {
            _ if self.range == Range::Live => short_age(now() - t),
            0..=129_600 => time.clock(t, false),
            129_601..=777_600 => day(t, time),
            _ => time.date(t),
        };
        let right = if self.zoomed { label(at(0)) } else { "now".into() };
        [label(at(last)), label(at(last / 2)), right]
    }

    /// The time shown `back` slots from the right edge, as precisely as the range can tell.
    pub fn when(&self, back: usize, interval_ms: u64, time: &dyn LocalTime) -> String {
        let t = self.time_at(back, interval_ms);
        if self.range == Range::Live {
            let age = (now() - t).max(0.0);
            return if age < 1.5 { "now".into() } else { format!("{age:.0}s ago") };
        }
        let slot = self.window.slot_s;
        let clock = time.clock(t, slot < 60);
        match self.range {
            _ if slot >= DAY_S / 2 => time.date(t),
            Range::Hour | Range::Day if !self.zoomed => clock,
            _ => format!("{} {clock}", day(t, time)),
        }
    }

    /// The values `back` slots from the right edge, and when that was.
    pub fn reading(
        &self,
        chart: Chart,
        back: usize,
        interval_ms: u64,
        time: &dyn LocalTime,
    ) -> Option<String> {
        let format = self.unit(chart).format();
        let names = match self.picked(chart) {
            Some(m) => vec![m.label.as_str()],
            None => chart.names().to_vec(),
        };
        let one = |(name, metric): (&str, usize)| {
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
        let values: Vec<String> =
            names.into_iter().zip(self.metrics(chart)).filter_map(one).collect();
        let when = self.when(back, interval_ms, time);
        (!values.is_empty()).then(|| format!("{}  ·  {when}", values.join("  ")))
    }

    /// What was busy `back` slots from the right edge of a chart.
    pub fn explain(&mut self, chart: Chart, back: usize) -> Option<Detail> {
        let mut metrics = self.metrics(chart);
        if metrics.is_empty() {
            // LM Studio's card has no line at first, and works on the graphics card.
            metrics.push(GPU);
        }
        let group = match self.picked(chart) {
            Some(m) => m.group,
            None => history::group_of(*metrics.first()?),
        };
        if self.range == Range::Live {
            let i = self.moments.len().checked_sub(back + 1)?;
            let (t, causes) = self.moments[i];
            return Some(Detail { chart, t, peak: false, group, causes });
        }
        let w = self.window;
        let i = w.slots.checked_sub(back + 1)?;
        let from = w.from + i as u32 * w.slot_s;
        // Of two lines, the higher one is what drew the eye.
        let high = |m: usize| {
            Some(self.store.line(m, &w).peaks[i]).filter(|v| v.is_finite()).unwrap_or(-1.0)
        };
        let metric = metrics.into_iter().max_by(|a, b| high(*a).total_cmp(&high(*b)))?;
        let (t, causes) = self.store.peak(metric, w.grain, from, from + w.slot_s)?;
        Some(Detail { chart, t: t as f64, peak: true, group, causes })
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
        order.sort_by_key(|g| Some(*g) != d.group);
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
            format!(" on {}", day(self.t, time))
        } else {
            String::new()
        };
        format!("Busiest {what} {clock}{day}")
    }

    /// Why the chart's own programs are missing, if they are.
    pub fn note(&self) -> Option<&'static str> {
        (self.chart == Chart::Net).then_some(
            "The system doesn't record which program used the network. This is what else was busy.",
        )
    }
}

/// Like "Tue 22", or "22 Dec" once that could be mistaken.
fn day(t: f64, time: &dyn LocalTime) -> String {
    if now() - t < 6.5 * DAY_S as f64 { time.weekday(t) } else { time.date(t) }
}

fn short_age(s: f64) -> String {
    if s < 90.0 { format!("{s:.0}s ago") } else { format!("{:.0} min ago", s / 60.0) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{NamedCauses, Row};
    use crate::ports::{HistoryReader, Item};
    use std::io;

    /// A year of made-up records up to now. CPU use says how many days ago it was.
    #[derive(Clone, Copy)]
    struct Year(u32);
    impl HistoryReader for Year {
        fn read(&self, grain: Grain, from: u32, to: u32, f: &mut dyn FnMut(Item)) {
            f(Item::Keys(&["cpu".into(), "temp/CPU".into()]));
            let first = from.max(self.0 - grain.keep()).next_multiple_of(grain.step());
            for t in (first..to.min(self.0)).step_by(grain.step() as usize) {
                let v = ((self.0 - t) / DAY_S) as f32;
                f(Item::Values(t, &[(v, v), (50.0, 60.0)], None));
            }
        }
    }
    impl HistoryLog for Year {
        fn names(&self) -> Vec<String> {
            Vec::new()
        }
        fn append(
            &mut self,
            _: Grain,
            _: &[Row],
            _: &[String],
            _: &[String],
            _: u32,
        ) -> io::Result<()> {
            Ok(())
        }
        fn causes(&self, _: Grain, _: u32) -> Option<NamedCauses> {
            Some(Default::default())
        }
        fn reader(&self) -> Box<dyn HistoryReader> {
            Box::new(*self)
        }
    }

    struct Plain;
    impl LocalTime for Plain {
        fn clock(&self, t: f64, seconds: bool) -> String {
            let t = t as u32 % DAY_S;
            let s = if seconds { format!(":{:02}", t % 60) } else { String::new() };
            format!("{}:{:02}{s}", t / 3600, t / 60 % 60)
        }
        fn weekday(&self, t: f64) -> String {
            format!("weekday {}", t as u32 / DAY_S)
        }
        fn date(&self, t: f64) -> String {
            format!("date {}", t as u32 / DAY_S)
        }
    }

    fn timeline(range: Range) -> Timeline {
        let mut t = Timeline::new(Box::new(Year(now() as u32)), "");
        t.set_range(range);
        t
    }

    fn span(t: &Timeline) -> u32 {
        t.window.end() - t.window.from
    }

    fn known(t: &Timeline) -> usize {
        t.line(CPU).values.iter().filter(|v| v.is_finite()).count()
    }

    #[test]
    fn every_range_is_full_of_readings() {
        for (range, days) in [
            (Range::Hour, 1.0 / 24.0),
            (Range::Day, 1.0),
            (Range::Week, 7.0),
            (Range::Month, 30.0),
            (Range::Year, 365.0),
        ] {
            let mut t = timeline(range);
            assert_eq!(span(&t) as f32, days * DAY_S as f32);
            assert!(known(&t) >= SLOTS - 1, "{range:?}: {}", known(&t));
            // Whole slots are shown, so the first may begin up to one later. Then whole days are counted.
            let missing = days - t.highest(CPU);
            let slot = t.window.slot_s as f32 / DAY_S as f32;
            assert!((0.0..=slot + 1.0).contains(&missing), "{range:?}: {missing} days");
            assert_eq!(t.highest_of("temp/CPU"), Some(60.0));
            assert!(t.explain(Chart::Cpu, 100).unwrap().peak);
        }
    }

    #[test]
    fn zooms_down_to_single_records_and_back() {
        let mut t = timeline(Range::Year);
        // About 100 days ago, for about 15 days.
        let slot = 1.52;
        let (a, b) = ((100.0 / slot) as usize, (115.0 / slot) as usize);
        let mut last = span(&t);
        t.select(b, a);
        assert!(t.zoomed() && t.window.grain == Grain::Coarse);
        for _ in 0..10 {
            assert!(span(&t) <= last && t.window.slots <= SLOTS);
            assert_eq!(known(&t), t.window.slots, "{:?}", t.window);
            let days = t.line(CPU).values[t.window.slots / 2];
            assert!((97.0..118.0).contains(&days), "{days} days ago");
            last = span(&t);
            t.zoom(true, None);
        }
        assert_eq!((last, t.window.slot_s), (CLOSEST * 300, 300));
        t.unzoom();
        assert_eq!((t.zoomed(), span(&t), t.range), (false, 365 * DAY_S, Range::Year));

        // This week there are the finer ones.
        let mut t = timeline(Range::Day);
        (0..12).for_each(|_| t.zoom(true, None));
        assert_eq!((span(&t), t.window.slot_s, known(&t)), (CLOSEST * 10, 10, 30));
        // Out again, until there is no more.
        (0..30).for_each(|_| t.zoom(false, None));
        assert_eq!((t.zoomed(), t.range), (false, Range::Year));
        let mut t = timeline(Range::Hour);
        t.zoom(false, None);
        assert_eq!((t.zoomed(), t.range), (false, Range::Day));
    }

    #[test]
    fn keeps_the_chosen_moment_in_place() {
        let mut t = timeline(Range::Week);
        let moment = t.time_at(60, 1000);
        for _ in 0..6 {
            t.zoom(true, Some(moment));
            let share = t.back_of(moment, 1000).unwrap() as f32 / t.window.slots as f32;
            assert!((share - 0.25).abs() < 0.05, "{share}");
        }
    }

    #[test]
    fn moves_through_time_but_not_out_of_it() {
        let mut t = timeline(Range::Day);
        t.move_by_half(false);
        assert_eq!((t.zoomed(), span(&t)), (true, DAY_S));
        let back = t.window;
        t.move_by_half(false);
        assert_eq!(back.from - t.window.from, DAY_S / 2);
        t.move_by_half(true);
        assert_eq!(t.window, back);
        (0..5).for_each(|_| t.move_by_half(true));
        assert!(t.window.end() <= now() as u32 + t.window.slot_s);
        // What is over a week old comes from the coarse records.
        (0..20).for_each(|_| t.move_by_half(false));
        // Of five minutes each, so there are fewer slots for a day.
        assert_eq!((t.window.grain, t.window.slots, known(&t)), (Grain::Coarse, 144, 144));
        (0..900).for_each(|_| t.move_by_half(false));
        let oldest = now() as u32 - Grain::Coarse.keep();
        assert!(t.window.from + t.window.slot_s >= oldest && span(&t) == DAY_S);

        // The live chart stays as it is.
        let mut t = timeline(Range::Live);
        t.move_by_half(false);
        t.zoom(true, None);
        t.select(3, 50);
        assert!(!t.zoomed() && t.slots() == POINTS);
    }

    #[test]
    fn says_which_time_it_shows() {
        let mut t = timeline(Range::Year);
        assert_eq!(t.zoom_label(&Plain), None);
        assert_eq!(t.time_ticks(1000, &Plain)[2], "now");
        assert!(t.when(5, 1000, &Plain).starts_with("date"), "a slot is over a day long");
        let day = DAY_S as f64;
        // Noon to noon, 40 days ago.
        let noon = (now() / day).floor() * day - 39.5 * day;
        t.show_time(noon, noon + day);
        let n = (noon / day) as u32;
        let label = format!("date {n}, 12:00 – date {}, 12:00", n + 1);
        assert_eq!(t.zoom_label(&Plain).unwrap(), label);
        assert!(t.when(0, 1000, &Plain).starts_with(&format!("date {} 11:", n + 1)));
        t.show_time(noon, noon + 6.0 * 3600.0);
        assert_eq!(t.zoom_label(&Plain).unwrap(), format!("date {n}, 12:00 – 18:00"));
        assert_eq!(t.time_ticks(1000, &Plain)[0], "12:02", "the middle of the first slot");
        t.show_time(noon, noon + 20.0 * day);
        assert_eq!(t.zoom_label(&Plain).unwrap(), format!("date {n} – date {}", n + 20));
        let yesterday = noon + 38.0 * day;
        t.show_time(yesterday, yesterday + 3600.0);
        assert!(t.zoom_label(&Plain).unwrap().starts_with("weekday"));
    }
}
