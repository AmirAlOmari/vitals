//! A year of readings, and which programs were behind each peak.
//!
//! Every reading goes into a record of ten seconds. Those are kept for a week. Every thirty of them
//! are summed up in a record of five minutes, which are kept for a year. All records go to the log.
//! Memory only holds what the charts draw.

use super::ports::{HistoryLog, HistoryReader, Item};
use super::timeline::Line;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::mpsc::{Receiver, channel};

/// CPU, memory, GPU, VRAM, disk read, disk write, network down, network up. All other numbers come
/// after these, in the order they were first seen.
pub const METRICS: usize = 8;
pub type Values = [f32; METRICS];

/// The keys of the main numbers. Those of all others are in [`crate::metrics`].
pub const MAIN: [&str; METRICS] = ["cpu", "memory", "gpu", "vram", "read", "write", "down", "up"];

/// What a peak can be blamed on: CPU, memory, GPU, VRAM and reads plus writes.
pub const GROUPS: usize = 5;
pub const TOP: usize = 3;
/// Program (an index into the names, 0 for none) and its value.
pub type Causes = [[(u16, f32); TOP]; GROUPS];

/// The same with the names themselves, as a log gives them back.
pub type NamedCauses = [[(String, f32); TOP]; GROUPS];

/// The average and the highest reading of a record. Unknown ones are NaN.
pub type Pair = (f32, f32);

pub const DAY_S: u32 = 86_400;

/// Points per chart.
pub const SLOTS: usize = 240;

/// The two kinds of records.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Grain {
    Fine,
    Coarse,
}

impl Grain {
    /// Seconds in one record.
    pub const fn step(self) -> u32 {
        match self {
            Grain::Fine => 10,
            Grain::Coarse => 300,
        }
    }

    /// Seconds until a record may be deleted.
    pub const fn keep(self) -> u32 {
        match self {
            Grain::Fine => 7 * DAY_S,
            Grain::Coarse => 366 * DAY_S,
        }
    }
}

/// A record: every number by its id, and what was busy when each group peaked.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// When it began, in Unix seconds.
    pub t: u32,
    pub values: Vec<Pair>,
    pub causes: Causes,
}

/// A stretch of time, cut into slots. Begins at a multiple of a slot.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Window {
    pub from: u32,
    pub slot_s: u32,
    pub slots: usize,
    pub grain: Grain,
}

impl Window {
    pub fn end(&self) -> u32 {
        self.from + self.slot_s * self.slots as u32
    }
}

/// Records kept in memory even when they are in the log, for when they have to be found again.
const RECENT: usize = 12;
/// If the drive is full, an hour of unsaved ones.
const UNSAVED: usize = 360;

/// The reading that decides which moment's programs are kept for a group.
fn group_value(v: impl Fn(usize) -> f32, group: usize) -> f32 {
    if group == 4 { v(4) + v(5) } else { v(group) }
}

/// The group of programs that explains a main number, if the system knows.
pub fn group_of(metric: usize) -> Option<usize> {
    match metric {
        0..=4 => Some(metric),
        5 => Some(4),
        _ => None,
    }
}

/// A record that is still being filled.
#[derive(Clone)]
struct Bucket {
    /// Count, sum and highest.
    numbers: Vec<(u32, f32, f32)>,
    peak: [f32; GROUPS],
    causes: Causes,
}

impl Bucket {
    fn new() -> Self {
        let peak = [f32::NEG_INFINITY; GROUPS];
        Self { numbers: Vec::new(), peak, causes: Default::default() }
    }

    fn add(&mut self, id: usize, (avg, max): Pair) {
        if !avg.is_finite() {
            return;
        }
        if self.numbers.len() <= id {
            self.numbers.resize(id + 1, (0, 0.0, f32::NEG_INFINITY));
        }
        let n = &mut self.numbers[id];
        *n = (n.0 + 1, n.1 + avg, n.2.max(max));
    }

    /// Remembers what was busy, for each group that is higher than ever before in this record.
    fn blame(&mut self, main: impl Fn(usize) -> f32, causes: &Causes) {
        for (g, cause) in causes.iter().enumerate() {
            let now = group_value(&main, g);
            if now > self.peak[g] {
                self.peak[g] = now;
                self.causes[g] = *cause;
            }
        }
    }

    fn row(&self, t: u32) -> Row {
        let pair = |&(n, sum, max): &(u32, f32, f32)| match n {
            0 => (f32::NAN, f32::NAN),
            _ => (sum / n as f32, max),
        };
        Row { t, values: self.numbers.iter().map(pair).collect(), causes: self.causes }
    }
}

/// Unfinished records of five minutes, by when they began.
type Buckets = BTreeMap<u32, Bucket>;

fn sum_up(buckets: &mut Buckets, t: u32) -> &mut Bucket {
    let step = Grain::Coarse.step();
    buckets.entry(t - t % step).or_insert_with(Bucket::new)
}

#[derive(Clone, Copy)]
struct Cell {
    /// Which slot since 1970, because cells are reused as time moves on.
    slot: u32,
    n: u32,
    sum: f32,
    max: f32,
}

const EMPTY: Cell = Cell { slot: 0, n: 0, sum: 0.0, max: 0.0 };

/// What the charts draw of every number, for one length of slots.
struct Rolling {
    grain: Grain,
    slot_s: u32,
    numbers: Vec<[Cell; SLOTS]>,
}

impl Rolling {
    fn new(grain: Grain, slot_s: u32) -> Self {
        Self { grain, slot_s, numbers: Vec::new() }
    }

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

    fn add_row(&mut self, r: &Row) {
        r.values.iter().enumerate().for_each(|(id, v)| self.add(id, r.t, *v));
    }

    fn line(&self, id: usize, w: &Window) -> Line {
        let first = w.from / self.slot_s;
        let cell = |i: usize| {
            let slot = first + i as u32;
            let c = self.numbers.get(id)?[slot as usize % SLOTS];
            (c.slot == slot && c.n > 0).then_some(c)
        };
        let values =
            |f: fn(Cell) -> f32| (0..w.slots).map(|i| cell(i).map_or(f32::NAN, f)).collect();
        Line { values: values(|c| c.sum / c.n as f32), peaks: values(|c| c.max) }
    }
}

/// The keys of all numbers by id, starting with the main ones.
struct Keys {
    all: Vec<String>,
    ids: HashMap<String, usize>,
}

impl Keys {
    fn new() -> Self {
        let mut k = Self { all: Vec::new(), ids: HashMap::new() };
        MAIN.iter().for_each(|key| _ = k.id(key));
        k
    }

    fn id(&mut self, key: &str) -> usize {
        if let Some(&i) = self.ids.get(key) {
            return i;
        }
        self.all.push(key.into());
        self.ids.insert(key.into(), self.all.len() - 1);
        self.all.len() - 1
    }
}

/// What the log had when Vitals started, by its own ids.
struct Loaded {
    keys: Keys,
    ranges: Vec<Rolling>,
    /// The time of the last fine record in it.
    last: u32,
    /// Everything that was not summed up yet: the minutes before Vitals was closed, or the whole
    /// week if it comes from a version that didn't do that.
    open: Buckets,
}

fn load(log: &dyn HistoryReader, now: u32, mut ranges: Vec<Rolling>) -> Loaded {
    let mut keys = Keys::new();
    let mut open = Buckets::new();
    let mut last = [None; 2];
    // The coarse ones first, to know where they end.
    for grain in [Grain::Coarse, Grain::Fine] {
        let mut ids = Vec::new();
        // Nothing from the future, in case the clock was wrong once.
        log.read(grain, now.saturating_sub(grain.keep()), now + 1, &mut |item| match item {
            Item::Keys(k) => ids = k.iter().map(|k| keys.id(k)).collect(),
            Item::Values(t, values, causes) => {
                for range in ranges.iter_mut().filter(|r| r.grain == grain) {
                    ids.iter().zip(values).for_each(|(id, v)| range.add(*id, t, *v));
                }
                let summed_up = last[Grain::Coarse as usize];
                let step = Grain::Coarse.step();
                if grain == Grain::Fine && summed_up.is_none_or(|s| t >= s + step) {
                    let b = sum_up(&mut open, t);
                    ids.iter().zip(values).for_each(|(id, v)| b.add(*id, *v));
                    if let Some(causes) = causes {
                        b.blame(|m| values[m].1, causes);
                    }
                }
                last[grain as usize] = last[grain as usize].max(Some(t));
            }
        });
    }
    Loaded { keys, ranges, last: last[Grain::Fine as usize].unwrap_or(0), open }
}

pub struct Store {
    log: Box<dyn HistoryLog>,
    /// The time of the last reading.
    now: u32,
    keys: Keys,
    names: Vec<String>,
    name_ids: HashMap<String, u16>,
    open: Option<(u32, Bucket)>,
    /// The last fine records, of which the newest `unsaved` are not in the log yet.
    recent: VecDeque<Row>,
    unsaved: usize,
    coarse: Buckets,
    /// PERF: a pure model would keep the records and work out each chart from them. A week of them
    /// takes 30 MB and a year of the coarse ones 60 MB, most of which nobody ever looks at. Instead
    /// the slots of all ranges are kept up to date, which takes about 1 MB. A thread of its own
    /// fills them from the log at the start, so that neither the start nor the first look at a range
    /// has to wait for it.
    ranges: Option<Vec<Rolling>>,
    loading: Receiver<Loaded>,
    zoomed: Option<Rolling>,
}

impl Store {
    /// Starts reading the log. `ranges` are what [`Store::line`] is always ready for, as the kind of
    /// records and the seconds in a slot.
    pub fn new(log: Box<dyn HistoryLog>, now: u32, ranges: &[(Grain, u32)]) -> Self {
        // The names first: whatever is read later can only refer to these.
        let mut names = log.names();
        if names.is_empty() {
            // Number 0 means "none".
            names.push(String::new());
        }
        let name_ids = names.iter().enumerate().map(|(i, n)| (n.clone(), i as u16)).collect();
        let ranges = ranges.iter().map(|r| Rolling::new(r.0, r.1)).collect();
        let reader = log.reader();
        let (send, loading) = channel();
        std::thread::spawn(move || _ = send.send(load(&*reader, now, ranges)));
        Self {
            log,
            now,
            keys: Keys::new(),
            names,
            name_ids,
            open: None,
            recent: VecDeque::new(),
            unsaved: 0,
            coarse: Buckets::new(),
            ranges: None,
            loading,
            zoomed: None,
        }
    }

    /// The id that stands for a key.
    pub fn key(&mut self, key: &str) -> usize {
        self.keys.id(key)
    }

    pub fn find_key(&self, key: &str) -> Option<usize> {
        self.keys.ids.get(key).copied()
    }

    /// By their ids. The first are [`MAIN`].
    pub fn keys(&self) -> &[String] {
        &self.keys.all
    }

    /// The number a program name is stored as.
    pub fn intern(&mut self, name: &str) -> u16 {
        if let Some(&i) = self.name_ids.get(name) {
            return i;
        }
        if self.names.len() >= u16::MAX as usize {
            return 0;
        }
        let i = self.names.len() as u16;
        self.names.push(name.replace(['\r', '\n'], " "));
        self.name_ids.insert(name.into(), i);
        i
    }

    pub fn name(&self, id: u16) -> &str {
        self.names.get(id as usize).map_or("", String::as_str)
    }

    // ---- recording ----

    /// Adds one reading: the main numbers, and any others by their ids. Returns `true` when that
    /// completed a record.
    pub fn push(&mut self, now: u32, v: &Values, more: &[(usize, f32)], causes: &Causes) -> bool {
        self.now = now;
        let t = now - now % Grain::Fine.step();
        let done = self.open.as_ref().is_some_and(|b| b.0 != t);
        if done {
            self.close();
        }
        let b = &mut self.open.get_or_insert_with(|| (t, Bucket::new())).1;
        for (id, v) in v.iter().copied().enumerate().chain(more.iter().copied()) {
            b.add(id, (v, v));
        }
        b.blame(|m| v[m], causes);
        done
    }

    fn close(&mut self) {
        let Some((t, b)) = self.open.take() else { return };
        self.recent.push_back(b.row(t));
        self.unsaved += 1;
        if self.ranges.is_some() {
            self.take_in(self.recent.len() - 1);
            self.close_coarse();
        }
        // Once a minute is gentle on the drive and loses little if the power goes.
        if self.unsaved >= 6 {
            self.save();
        }
        while self.recent.len() > RECENT.max(self.unsaved.min(UNSAVED)) {
            self.recent.pop_front();
        }
        self.unsaved = self.unsaved.min(self.recent.len());
    }

    fn save(&mut self) {
        // What leaves the memory has to be summed up first. Never waits in practice, because
        // reading takes far less than the minute until the first save.
        self.load(true);
        let from = self.recent.len() - self.unsaved;
        let rows = &self.recent.make_contiguous()[from..];
        let keep = self.now.saturating_sub(Grain::Fine.keep());
        if self.log.append(Grain::Fine, rows, &self.keys.all, &self.names, keep).is_ok() {
            self.unsaved = 0;
        }
    }

    pub fn finish(&mut self) {
        self.close();
        self.save();
    }

    /// Adds a recent record to the slots and to its five minutes.
    fn take_in(&mut self, i: usize) {
        let r = &self.recent[i];
        for range in self.ranges.iter_mut().flatten().filter(|x| x.grain == Grain::Fine) {
            range.add_row(r);
        }
        let b = sum_up(&mut self.coarse, r.t);
        r.values.iter().enumerate().for_each(|(id, v)| b.add(id, *v));
        b.blame(|m| r.values.get(m).map_or(f32::NAN, |v| v.1), &r.causes);
    }

    /// Saves the five minutes that are over. The others need no saving when Vitals ends, because
    /// they are summed up from the log again at the next start.
    fn close_coarse(&mut self) {
        let over = |t: u32| t + Grain::Coarse.step() <= self.now;
        let rows: Vec<Row> =
            self.coarse.iter().filter(|b| over(*b.0)).map(|(t, b)| b.row(*t)).collect();
        let keep = self.now.saturating_sub(Grain::Coarse.keep());
        if rows.is_empty()
            || self.log.append(Grain::Coarse, &rows, &self.keys.all, &self.names, keep).is_err()
        {
            return;
        }
        for r in rows {
            self.coarse.remove(&r.t);
            for range in self.ranges.iter_mut().flatten().filter(|x| x.grain == Grain::Coarse) {
                range.add_row(&r);
            }
        }
    }

    // ---- looking back ----

    /// Takes over what was read from the log, if that is done or `wait` is set. New keys may turn
    /// up. [`Store::line`] knows nothing before that.
    pub fn load(&mut self, wait: bool) {
        if self.ranges.is_some() {
            return;
        }
        let loaded = if wait { self.loading.recv().ok() } else { self.loading.try_recv().ok() };
        let Some(Loaded { keys, mut ranges, last, mut open }) = loaded else { return };
        // From its ids to ours, which are the same for the main numbers.
        let ids: Vec<usize> = keys.all.iter().map(|k| self.keys.id(k)).collect();
        let count = self.keys.all.len();
        for r in &mut ranges {
            let mut numbers = vec![[EMPTY; SLOTS]; count];
            ids.iter().zip(&r.numbers).for_each(|(id, n)| numbers[*id] = *n);
            r.numbers = numbers;
        }
        for b in open.values_mut() {
            let mut numbers = vec![(0, 0.0, f32::NEG_INFINITY); count];
            ids.iter().zip(&b.numbers).for_each(|(id, n)| numbers[*id] = *n);
            b.numbers = numbers;
        }
        self.ranges = Some(ranges);
        self.coarse = open;
        // And what has been measured since.
        for i in 0..self.recent.len() {
            if self.recent[i].t > last {
                self.take_in(i);
            }
        }
        self.close_coarse();
    }

    /// Makes [`Store::line`] ready for a stretch of time that isn't one of the ranges.
    ///
    /// PERF: reads from disk while the user waits, which takes a few milliseconds per day or month
    /// on screen. All numbers come along, so that changing between them is instant.
    pub fn zoom(&mut self, w: &Window) {
        let mut view = Rolling::new(w.grain, w.slot_s);
        self.each(w.grain, w.from, w.end(), |id, t, v| view.add(id, t, v));
        self.zoomed = Some(view);
    }

    pub fn unzoom(&mut self) {
        self.zoomed = None;
    }

    /// Calls `f` with the id, time and value of every number in the records between two times.
    fn each(&self, grain: Grain, from: u32, to: u32, mut f: impl FnMut(usize, u32, Pair)) {
        let mut ids = Vec::new();
        let mut last = None;
        self.log.reader().read(grain, from, to, &mut |item| match item {
            Item::Keys(keys) => ids = keys.iter().map(|k| self.find_key(k)).collect(),
            Item::Values(t, values, _) => {
                last = last.max(Some(t));
                for (id, v) in ids.iter().zip(values) {
                    if let Some(id) = id {
                        f(*id, t, *v);
                    }
                }
            }
        });
        // The log may lack the last ones.
        let mut add = |r: &Row| {
            if (from..to).contains(&r.t) && last.is_none_or(|l| r.t > l) {
                r.values.iter().enumerate().for_each(|(id, v)| f(id, r.t, *v));
            }
        };
        match grain {
            Grain::Fine => self.recent.iter().for_each(add),
            Grain::Coarse => self.coarse.iter().for_each(|(t, b)| add(&b.row(*t))),
        }
    }

    /// A number over the time shown.
    pub fn line(&self, id: usize, w: &Window) -> Line {
        let fits = |r: &&Rolling| r.grain == w.grain && r.slot_s == w.slot_s;
        let ready = || self.ranges.iter().flatten().find(fits);
        match self.zoomed.as_ref().or_else(ready) {
            Some(r) => r.line(id, w),
            None => Line { values: vec![f32::NAN; w.slots], peaks: vec![f32::NAN; w.slots] },
        }
    }

    /// The moment a number peaked between two times, and the programs behind it.
    pub fn peak(&mut self, id: usize, grain: Grain, from: u32, to: u32) -> Option<(u32, Causes)> {
        let mut best: Option<(u32, f32)> = None;
        self.each(grain, from, to, |i, t, (_, max)| {
            if i == id && max.is_finite() && best.is_none_or(|b| max > b.1) {
                best = Some((t, max));
            }
        });
        let t = best?.0;
        Some((t, self.causes_at(grain, t)?))
    }

    fn causes_at(&mut self, grain: Grain, t: u32) -> Option<Causes> {
        let recent = match grain {
            Grain::Fine => self.recent.iter().find(|r| r.t == t).map(|r| r.causes),
            Grain::Coarse => self.coarse.get(&t).map(|b| b.causes),
        };
        match recent {
            Some(c) => Some(c),
            // Numbered anew, because another copy of Vitals may have written them.
            None => {
                let named = self.log.causes(grain, t)?;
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
