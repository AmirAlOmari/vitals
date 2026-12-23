//! A week of the numbers in [`crate::metrics`]. There are dozens, so they are kept differently from
//! the main ones: every record goes to the log, and memory only holds what the charts draw.

use crate::ports::{HistoryLog, MoreItem, MoreLog};
use crate::timeline::Line;
use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{Receiver, channel};

/// Points per chart.
pub const SLOTS: usize = 240;

/// The average and the highest reading of ten seconds. Unknown ones are NaN.
pub type Pair = (f32, f32);

/// Ten seconds of every number, by its position in the list of keys.
#[derive(Clone, Debug, PartialEq)]
pub struct More {
    pub t: u32,
    pub values: Vec<Pair>,
}

/// Records kept in memory even when they are in the log, for when they have to be found again.
const RECENT: usize = 12;

#[derive(Clone, Copy)]
struct Cell {
    /// Which slot since 1970, because cells are reused as time moves on.
    slot: u32,
    n: u32,
    sum: f32,
    max: f32,
}

const EMPTY: Cell = Cell { slot: 0, n: 0, sum: 0.0, max: 0.0 };

/// One range, like the last day, of every number.
struct Rolling {
    slot_s: u32,
    numbers: Vec<[Cell; SLOTS]>,
}

impl Rolling {
    fn add(&mut self, id: usize, t: u32, (avg, max): Pair) {
        if !avg.is_finite() {
            return;
        }
        if self.numbers.len() <= id {
            self.numbers.resize(id + 1, [EMPTY; SLOTS]);
        }
        let slot = t / self.slot_s;
        let c = &mut self.numbers[id][slot as usize % SLOTS];
        if c.slot > slot {
            return;
        }
        if c.slot < slot {
            *c = Cell { slot, max, ..EMPTY };
        }
        c.n += 1;
        c.sum += avg;
        c.max = c.max.max(max);
    }

    fn line(&self, id: usize, end: u32) -> Line {
        let first = (end / self.slot_s).saturating_sub(SLOTS as u32);
        let cell = |i: usize| {
            let slot = first + i as u32;
            let c = self.numbers.get(id)?[slot as usize % SLOTS];
            (c.slot == slot && c.n > 0).then_some(c)
        };
        let values = |f: fn(Cell) -> f32| (0..SLOTS).map(|i| cell(i).map_or(f32::NAN, f)).collect();
        Line { values: values(|c| c.sum / c.n as f32), peaks: values(|c| c.max) }
    }
}

/// What the log had when Vitals started, by its own list of keys.
struct Loaded {
    keys: Vec<String>,
    ranges: [Rolling; 3],
    /// The time of the last record in it.
    last: u32,
}

fn load(log: &dyn MoreLog, since: u32, spans: [u32; 3]) -> Loaded {
    let empty = |span| Rolling { slot_s: span / SLOTS as u32, numbers: Vec::new() };
    let mut all = Loaded { keys: Vec::new(), ranges: spans.map(empty), last: 0 };
    let mut ids = Vec::new();
    log.read(since, u32::MAX, &mut |item| match item {
        MoreItem::Keys(keys) => {
            let id = |k: &String| {
                all.keys.iter().position(|x| x == k).unwrap_or_else(|| {
                    all.keys.push(k.clone());
                    all.keys.len() - 1
                })
            };
            ids = keys.iter().map(id).collect();
        }
        MoreItem::Values(t, values) => {
            all.last = t.max(all.last);
            for range in &mut all.ranges {
                ids.iter().zip(values).for_each(|(id, v)| range.add(*id, t, *v));
            }
        }
    });
    all
}

struct Bucket {
    t: u32,
    /// Count, sum and highest.
    numbers: Vec<(u32, f32, f32)>,
}

pub struct Extras {
    pub keys: Vec<String>,
    ids: HashMap<String, usize>,
    open: Option<Bucket>,
    /// The last records, of which the newest `unsaved` are not in the log yet.
    recent: VecDeque<More>,
    unsaved: usize,
    /// PERF: a pure model would keep the records and work out each chart from them. A week of them
    /// takes 25 MB, most of which nobody ever looks at. Instead the slots of all three ranges are
    /// kept up to date, which takes less than 1 MB. A thread of its own fills them from the log at
    /// the start, so that neither the start nor the first look at a range has to wait for it.
    ranges: Option<[Rolling; 3]>,
    loading: Receiver<Loaded>,
}

impl Extras {
    /// Starts reading the log. `spans` are the seconds covered by each range.
    pub fn new(log: Box<dyn MoreLog>, since: u32, spans: [u32; 3]) -> Self {
        let (send, loading) = channel();
        std::thread::spawn(move || send.send(load(&*log, since, spans)));
        Self {
            keys: Vec::new(),
            ids: HashMap::new(),
            open: None,
            recent: VecDeque::new(),
            unsaved: 0,
            ranges: None,
            loading,
        }
    }

    pub fn id(&mut self, key: &str) -> usize {
        if let Some(&i) = self.ids.get(key) {
            return i;
        }
        self.keys.push(key.into());
        self.ids.insert(key.into(), self.keys.len() - 1);
        self.keys.len() - 1
    }

    pub fn find(&self, key: &str) -> Option<usize> {
        self.ids.get(key).copied()
    }

    /// Adds one reading to the record that begins at `t`.
    pub fn push(&mut self, t: u32, values: &[(usize, f32)], log: &mut dyn HistoryLog, keep: u32) {
        if self.open.as_ref().is_some_and(|b| b.t != t) {
            self.close(log, keep);
        }
        let b = self.open.get_or_insert_with(|| Bucket { t, numbers: Vec::new() });
        b.numbers.resize(self.keys.len().max(b.numbers.len()), (0, 0.0, f32::NEG_INFINITY));
        for &(id, v) in values.iter().filter(|v| v.1.is_finite()) {
            let n = &mut b.numbers[id];
            *n = (n.0 + 1, n.1 + v, n.2.max(v));
        }
    }

    fn close(&mut self, log: &mut dyn HistoryLog, keep: u32) {
        let Some(b) = self.open.take() else { return };
        let pair = |&(n, sum, max): &(u32, f32, f32)| match n {
            0 => (f32::NAN, f32::NAN),
            _ => (sum / n as f32, max),
        };
        let r = More { t: b.t, values: b.numbers.iter().map(pair).collect() };
        for range in self.ranges.iter_mut().flatten() {
            r.values.iter().enumerate().for_each(|(id, v)| range.add(id, r.t, *v));
        }
        self.recent.push_back(r);
        self.unsaved += 1;
        if self.unsaved >= 6 {
            self.save(log, keep);
        }
        // If the drive is full, let the oldest unsaved ones go.
        while self.recent.len() > RECENT {
            self.recent.pop_front();
        }
        self.unsaved = self.unsaved.min(RECENT);
    }

    fn save(&mut self, log: &mut dyn HistoryLog, keep: u32) {
        let from = self.recent.len() - self.unsaved;
        if log.append_more(&self.recent.make_contiguous()[from..], &self.keys, keep).is_ok() {
            self.unsaved = 0;
        }
    }

    pub fn finish(&mut self, log: &mut dyn HistoryLog, keep: u32) {
        self.close(log, keep);
        self.save(log, keep);
    }

    /// Takes over what was read from the log, if that is done or `wait` is set.
    pub fn load(&mut self, wait: bool) {
        if self.ranges.is_some() {
            return;
        }
        let loaded = if wait { self.loading.recv().ok() } else { self.loading.try_recv().ok() };
        let Some(Loaded { keys, ranges, last }) = loaded else { return };
        let ids: Vec<usize> = keys.iter().map(|k| self.id(k)).collect();
        let count = self.keys.len();
        let mut ranges = ranges.map(|r| {
            let mut numbers = vec![[EMPTY; SLOTS]; count];
            ids.iter().zip(r.numbers).for_each(|(id, n)| numbers[*id] = n);
            Rolling { numbers, ..r }
        });
        // And what has been measured since.
        for r in self.recent.iter().filter(|r| r.t > last) {
            for range in &mut ranges {
                r.values.iter().enumerate().for_each(|(id, v)| range.add(id, r.t, *v));
            }
        }
        self.ranges = Some(ranges);
    }

    /// A number over one of the ranges, up to `end`.
    pub fn line(&self, id: usize, range: usize, end: u32) -> Line {
        match &self.ranges {
            Some(r) => r[range].line(id, end),
            None => Line { values: vec![f32::NAN; SLOTS], peaks: vec![f32::NAN; SLOTS] },
        }
    }

    /// When a number was highest between two times.
    pub fn peak(&self, log: &dyn HistoryLog, id: usize, from: u32, to: u32) -> Option<u32> {
        let mut best: Option<(u32, f32)> = None;
        let mut look = |t: u32, max: f32| {
            if (from..to).contains(&t) && max.is_finite() && best.is_none_or(|b| max > b.1) {
                best = Some((t, max));
            }
        };
        let mut place = None;
        log.more().read(from, to, &mut |item| match item {
            MoreItem::Keys(keys) => place = keys.iter().position(|k| *k == self.keys[id]),
            MoreItem::Values(t, values) => {
                if let Some(v) = place.and_then(|p| values.get(p)) {
                    look(t, v.1);
                }
            }
        });
        for r in &self.recent {
            if let Some(v) = r.values.get(id) {
                look(r.t, v.1);
            }
        }
        best.map(|b| b.0)
    }
}
