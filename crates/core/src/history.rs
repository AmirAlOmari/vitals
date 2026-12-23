//! A week of readings, plus which programs were behind each peak. One record covers ten seconds.

use super::extras::Extras;
use super::ports::HistoryLog;
use super::timeline::Line;
use std::collections::{HashMap, VecDeque};

/// CPU, memory, GPU, VRAM, disk read, disk write, network down, network up.
pub const METRICS: usize = 8;
pub type Values = [f32; METRICS];

/// What a peak can be blamed on: CPU, memory, GPU, VRAM and reads plus writes.
pub const GROUPS: usize = 5;
pub const TOP: usize = 3;
/// Program (an index into the names, 0 for none) and its value.
pub type Causes = [[(u16, f32); TOP]; GROUPS];

/// The same with the names themselves, as a log gives them back.
pub type NamedCauses = [[(String, f32); TOP]; GROUPS];

const STEP_S: u32 = 10;
pub const DAY_S: u32 = 86_400;
const KEEP_DAYS: u32 = 7;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Record {
    /// When it began, in Unix seconds.
    pub t: u32,
    pub avg: Values,
    pub max: Values,
}

/// A record as it goes to the log.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Entry {
    pub record: Record,
    pub causes: Causes,
}

/// Averages and peaks per slot, oldest first. Slots without readings are NaN.
#[derive(Clone, Default)]
pub struct View {
    pub avg: [Vec<f32>; METRICS],
    pub max: [Vec<f32>; METRICS],
}

pub struct Store {
    log: Box<dyn HistoryLog>,
    records: VecDeque<Record>,
    names: Vec<String>,
    ids: HashMap<String, u16>,
    /// Records that are not in the log yet.
    pending: Vec<Entry>,
    open: Option<Bucket>,
    more: Extras,
}

struct Bucket {
    t: u32,
    n: [u32; METRICS],
    sum: Values,
    max: Values,
    peak: [f32; GROUPS],
    causes: Causes,
}

/// The reading that decides which moment's programs are kept for a group.
fn group_value(v: &Values, group: usize) -> f32 {
    if group == 4 { v[4] + v[5] } else { v[group] }
}

/// The group that explains a metric. Windows doesn't say which program used the network.
pub fn group_of(metric: usize) -> Option<usize> {
    [Some(0), Some(1), Some(2), Some(3), Some(4), Some(4), None, None][metric]
}

impl Store {
    /// `spans` are the ranges that all other numbers are ready to be shown for, in seconds.
    pub fn new(mut log: Box<dyn HistoryLog>, now: u32, spans: [u32; 3]) -> Self {
        let records = log.load(now.saturating_sub(KEEP_DAYS * DAY_S)).into();
        let mut names = log.names();
        if names.is_empty() {
            // Number 0 means "none".
            names.push(String::new());
        }
        let ids = names.iter().enumerate().map(|(i, n)| (n.clone(), i as u16)).collect();
        let since = now.saturating_sub(KEEP_DAYS * DAY_S);
        let more = Extras::new(log.more(), since, spans);
        Self { log, records, names, ids, pending: Vec::new(), open: None, more }
    }

    // ---- all numbers but the main ones ----

    /// The number that stands for a key from [`crate::metrics`].
    pub fn key(&mut self, key: &str) -> usize {
        self.more.id(key)
    }

    pub fn find_key(&self, key: &str) -> Option<usize> {
        self.more.find(key)
    }

    pub fn keys(&self) -> &[String] {
        &self.more.keys
    }

    pub fn push_more(&mut self, now: u32, values: &[(usize, f32)]) {
        let keep = now.saturating_sub(KEEP_DAYS * DAY_S);
        self.more.push(now - now % STEP_S, values, &mut *self.log, keep);
    }

    /// Takes over the saved numbers once they are read. [`Store::more_line`] needs them, so `wait`
    /// before that. New keys may turn up.
    pub fn load_more(&mut self, wait: bool) {
        self.more.load(wait);
    }

    pub fn more_line(&self, id: usize, range: usize, end: u32) -> Line {
        self.more.line(id, range, end)
    }

    /// Like [`Store::peak`].
    pub fn more_peak(&mut self, id: usize, from: u32, to: u32) -> Option<(u32, Causes)> {
        let t = self.more.peak(&*self.log, id, from, to)?;
        Some((t, self.causes_at(t)?))
    }

    // ---- the main ones ----

    fn flush(&mut self) {
        let Some(last) = self.pending.last() else { return };
        let keep_since = last.record.t.saturating_sub(KEEP_DAYS * DAY_S);
        if self.log.append(&self.pending, &self.names, keep_since).is_ok() {
            self.pending.clear();
        }
        // If the drive is full, keep an hour of unsaved records and let the rest go.
        let extra = self.pending.len().saturating_sub(360);
        self.pending.drain(..extra);
    }

    /// The number a program name is stored as.
    pub fn intern(&mut self, name: &str) -> u16 {
        if let Some(&i) = self.ids.get(name) {
            return i;
        }
        if self.names.len() >= u16::MAX as usize {
            return 0;
        }
        let i = self.names.len() as u16;
        self.names.push(name.replace(['\r', '\n'], " "));
        self.ids.insert(name.into(), i);
        i
    }

    pub fn name(&self, id: u16) -> &str {
        self.names.get(id as usize).map_or("", String::as_str)
    }

    /// Adds one reading. Returns `true` when a ten-second record was completed.
    pub fn push(&mut self, now: u32, v: &Values, causes: &Causes) -> bool {
        let t = now - now % STEP_S;
        let done = self.open.as_ref().is_some_and(|b| b.t != t);
        if done {
            self.close_bucket();
        }
        let b = self.open.get_or_insert(Bucket {
            t,
            n: [0; METRICS],
            sum: [0.0; METRICS],
            max: [f32::NAN; METRICS],
            peak: [f32::NEG_INFINITY; GROUPS],
            causes: Default::default(),
        });
        for m in 0..METRICS {
            if v[m].is_finite() {
                b.n[m] += 1;
                b.sum[m] += v[m];
                b.max[m] = b.max[m].max(v[m]);
            }
        }
        for g in 0..GROUPS {
            let now = group_value(v, g);
            if now > b.peak[g] {
                b.peak[g] = now;
                b.causes[g] = causes[g];
            }
        }
        done
    }

    fn close_bucket(&mut self) {
        let Some(b) = self.open.take() else { return };
        let avg = std::array::from_fn(|m| b.sum[m] / b.n[m] as f32);
        let r = Record { t: b.t, avg, max: b.max };
        self.pending.push(Entry { record: r, causes: b.causes });
        self.records.push_back(r);
        let oldest = b.t.saturating_sub(KEEP_DAYS * DAY_S);
        while self.records.front().is_some_and(|r| r.t < oldest) {
            self.records.pop_front();
        }
        // Once a minute is gentle on the drive and loses little if the power goes.
        if self.pending.len() >= 6 {
            self.flush();
        }
    }

    pub fn finish(&mut self) {
        self.close_bucket();
        self.flush();
        let last = self.records.back().map_or(0, |r| r.t);
        self.more.finish(&mut *self.log, last.saturating_sub(KEEP_DAYS * DAY_S));
    }

    /// Readings from `end - span` to `end`, squeezed into `slots`.
    pub fn view(&self, end: u32, span: u32, slots: usize) -> View {
        let blank = || std::array::from_fn(|_| vec![f32::NAN; slots]);
        let mut v = View { avg: blank(), max: blank() };
        let mut n = vec![[0u32; METRICS]; slots];
        let start = end.saturating_sub(span);
        for r in self.records.iter().filter(|r| r.t >= start && r.t < end) {
            let i = ((r.t - start) as u64 * slots as u64 / span as u64) as usize;
            for m in 0..METRICS {
                if r.avg[m].is_finite() {
                    let old = v.avg[m][i];
                    let k = n[i][m] as f32;
                    v.avg[m][i] =
                        if k == 0.0 { r.avg[m] } else { (old * k + r.avg[m]) / (k + 1.0) };
                    n[i][m] += 1;
                    v.max[m][i] = v.max[m][i].max(r.max[m]);
                }
            }
        }
        v
    }

    /// The moment `metric` peaked between two times, and the programs behind it.
    pub fn peak(&mut self, metric: usize, from: u32, to: u32) -> Option<(u32, Causes)> {
        let t = self
            .records
            .iter()
            .filter(|r| r.t >= from && r.t < to && r.max[metric].is_finite())
            .max_by(|a, b| a.max[metric].total_cmp(&b.max[metric]))?
            .t;
        Some((t, self.causes_at(t)?))
    }

    fn causes_at(&mut self, t: u32) -> Option<Causes> {
        let recent = self.pending.iter().find(|p| p.record.t == t).map(|p| p.causes);
        match recent {
            Some(c) => Some(c),
            // Numbered anew, because another copy of Vitals may have written them.
            None => {
                let named = self.log.causes(t)?;
                Some(named.map(|g| g.map(|(name, v)| (self.intern(&name), v))))
            }
        }
    }
}

/// The largest few of `items`, as stored in [`Causes`].
pub fn top(items: impl Iterator<Item = (u16, f32)>) -> [(u16, f32); TOP] {
    let mut out = [(0u16, 0f32); TOP];
    for item in items {
        if item.1 > out[TOP - 1].1 {
            out[TOP - 1] = item;
            out.sort_by(|a, b| b.1.total_cmp(&a.1));
        }
    }
    out
}
