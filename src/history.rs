//! A week of readings on disk, plus which programs were behind each peak.
//!
//! One record covers ten seconds. Records go to one file per UTC day, so old days are dropped by
//! deleting a file. Only program names and numbers are stored.

use std::collections::{HashMap, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::PathBuf;

/// CPU, memory, GPU, VRAM, disk read, disk write, network down, network up.
pub const METRICS: usize = 8;
pub type Values = [f32; METRICS];

/// What a peak can be blamed on: CPU, memory, GPU, VRAM and reads plus writes.
pub const GROUPS: usize = 5;
const TOP: usize = 3;
/// Program (an index into the names, 0 for none) and its value.
pub type Causes = [[(u16, f32); TOP]; GROUPS];

const STEP_S: u32 = 10;
const DAY_S: u32 = 86_400;
const KEEP_DAYS: u32 = 7;
const RECORD: usize = 4 + METRICS * 8 + GROUPS * TOP * 6;

#[derive(Clone, Copy)]
struct Record {
    t: u32,
    avg: Values,
    max: Values,
}

/// Averages and peaks per slot, oldest first. Slots without readings are NaN.
#[derive(Clone, Default)]
pub struct View {
    pub avg: [Vec<f32>; METRICS],
    pub max: [Vec<f32>; METRICS],
}

pub struct Store {
    dir: PathBuf,
    records: VecDeque<Record>,
    names: Vec<String>,
    ids: HashMap<String, u16>,
    names_saved: usize,
    /// Encoded records that are not on disk yet.
    pending: Vec<(u32, [u8; RECORD])>,
    open: Option<Bucket>,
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
    pub fn open(dir: PathBuf, now: u32) -> Self {
        let text = std::fs::read(dir.join("names.txt")).unwrap_or_default();
        let mut names: Vec<String> =
            String::from_utf8_lossy(&text).lines().map(String::from).collect();
        if names.is_empty() {
            names.push(String::new());
        }
        let mut s = Self {
            ids: names.iter().enumerate().map(|(i, n)| (n.clone(), i as u16)).collect(),
            names_saved: if text.ends_with(b"\n") { names.len() } else { 0 },
            names,
            dir,
            records: VecDeque::new(),
            pending: Vec::new(),
            open: None,
        };
        let first = (now / DAY_S).saturating_sub(KEEP_DAYS);
        for (day, path) in s.files() {
            if day < first {
                let _ = std::fs::remove_file(path);
            } else if let Ok(bytes) = std::fs::read(path) {
                s.records.extend(bytes.chunks_exact(RECORD).map(|b| decode(b).0));
            }
        }
        s
    }

    /// Day numbers and paths of the history files, oldest first.
    fn files(&self) -> Vec<(u32, PathBuf)> {
        let mut out: Vec<_> = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let day = name.strip_prefix("day-")?.strip_suffix(".bin")?.parse().ok()?;
                Some((day, e.path()))
            })
            .collect();
        out.sort();
        out
    }

    fn file(&self, day: u32) -> PathBuf {
        self.dir.join(format!("day-{day}.bin"))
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
        self.pending.push((b.t, encode(&r, &b.causes)));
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
    }

    fn flush(&mut self) {
        if std::fs::create_dir_all(&self.dir).is_err() || self.save_names().is_err() {
            return self.trim_pending();
        }
        while let Some(&(t, _)) = self.pending.first() {
            let day = t / DAY_S;
            let n = self.pending.iter().take_while(|p| p.0 / DAY_S == day).count();
            let bytes: Vec<u8> = self.pending[..n].iter().flat_map(|p| p.1).collect();
            let path = self.file(day);
            let new_day = !path.exists();
            if append(&path, &bytes).is_err() {
                return self.trim_pending();
            }
            self.pending.drain(..n);
            if new_day {
                for (d, old) in self.files() {
                    if d + KEEP_DAYS < day {
                        let _ = std::fs::remove_file(old);
                    }
                }
            }
        }
    }

    /// If the drive is full, keep an hour of unsaved records and let the rest go.
    fn trim_pending(&mut self) {
        let extra = self.pending.len().saturating_sub(360);
        self.pending.drain(..extra);
    }

    fn save_names(&mut self) -> std::io::Result<()> {
        if self.names_saved == self.names.len() {
            return Ok(());
        }
        let text: String = self.names[self.names_saved..].iter().flat_map(|n| [n, "\n"]).collect();
        let path = self.dir.join("names.txt");
        if self.names_saved == 0 {
            std::fs::write(path, text)?;
        } else {
            OpenOptions::new().append(true).open(path)?.write_all(text.as_bytes())?;
        }
        self.names_saved = self.names.len();
        Ok(())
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
                    v.avg[m][i] = if k == 0.0 { r.avg[m] } else { (old * k + r.avg[m]) / (k + 1.0) };
                    n[i][m] += 1;
                    v.max[m][i] = v.max[m][i].max(r.max[m]);
                }
            }
        }
        v
    }

    /// The moment `metric` peaked between two times, and the programs behind it.
    pub fn peak(&self, metric: usize, from: u32, to: u32) -> Option<(u32, Causes)> {
        let t = self
            .records
            .iter()
            .filter(|r| r.t >= from && r.t < to && r.max[metric].is_finite())
            .max_by(|a, b| a.max[metric].total_cmp(&b.max[metric]))?
            .t;
        if let Some(p) = self.pending.iter().find(|p| p.0 == t) {
            return Some((t, decode(&p.1).1));
        }
        let mut bytes = Vec::new();
        File::open(self.file(t / DAY_S)).ok()?.read_to_end(&mut bytes).ok()?;
        let found = bytes.chunks_exact(RECORD).find(|b| b[..4] == t.to_le_bytes())?;
        Some((t, decode(found).1))
    }
}

/// Adds whole records, first cutting off a partial one left by a crash.
fn append(path: &PathBuf, bytes: &[u8]) -> std::io::Result<()> {
    let mut f = OpenOptions::new().create(true).append(true).open(path)?;
    let len = f.metadata()?.len();
    let whole = len - len % RECORD as u64;
    if whole != len {
        // Shortening needs a handle that isn't append-only.
        OpenOptions::new().write(true).open(path)?.set_len(whole)?;
    }
    if let Err(e) = f.write_all(bytes) {
        let _ = OpenOptions::new().write(true).open(path).and_then(|f| f.set_len(whole));
        return Err(e);
    }
    Ok(())
}

fn encode(r: &Record, causes: &Causes) -> [u8; RECORD] {
    let mut out = [0u8; RECORD];
    let mut at = 0;
    let mut put = |b: &[u8]| {
        out[at..at + b.len()].copy_from_slice(b);
        at += b.len();
    };
    put(&r.t.to_le_bytes());
    r.avg.iter().chain(&r.max).for_each(|v| put(&v.to_le_bytes()));
    for (id, v) in causes.iter().flatten() {
        put(&id.to_le_bytes());
        put(&v.to_le_bytes());
    }
    out
}

fn decode(b: &[u8]) -> (Record, Causes) {
    let f = |i: usize| f32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let values = |start: usize| std::array::from_fn(|m| f(start + m * 4));
    let base = 4 + METRICS * 8;
    let causes = std::array::from_fn(|g| {
        std::array::from_fn(|k| {
            let i = base + (g * TOP + k) * 6;
            (u16::from_le_bytes([b[i], b[i + 1]]), f(i + 2))
        })
    });
    let t = u32::from_le_bytes(b[..4].try_into().unwrap());
    (Record { t, avg: values(4), max: values(4 + METRICS * 4) }, causes)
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

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("vitals-test-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            Self(d)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const NOW: u32 = 20_000 * DAY_S + 40_000;

    fn values(cpu: f32) -> Values {
        [cpu, 50.0, f32::NAN, f32::NAN, 1.0, 2.0, 3.0, 4.0]
    }

    #[test]
    fn averages_peaks_and_causes_survive_a_restart() {
        let d = Dir::new("history");
        let mut s = Store::open(d.0.clone(), NOW);
        let (idle, busy) = (s.intern("idle"), s.intern("busy.exe\nx"));
        for i in 0..60 {
            let spike = i == 33;
            let mut c = Causes::default();
            c[0] = top([(idle, 1.0), (busy, if spike { 90.0 } else { 0.5 })].into_iter());
            s.push(NOW + i, &values(if spike { 100.0 } else { 10.0 }), &c);
        }
        s.finish();

        let s = Store::open(d.0.clone(), NOW + 100);
        let v = s.view(NOW + 60, 60, 6);
        assert_eq!(v.avg[0], [10.0, 10.0, 10.0, 19.0, 10.0, 10.0]);
        assert_eq!(v.max[0][3], 100.0);
        assert!(v.avg[2].iter().all(|x| x.is_nan()), "no GPU stays unknown, not zero");
        let (t, causes) = s.peak(0, NOW, NOW + 60).unwrap();
        assert_eq!((t, s.name(causes[0][0].0), causes[0][0].1), (NOW + 30, "busy.exe x", 90.0));
        assert_eq!(s.view(NOW + 60, 60, 3).avg[0], [10.0, 14.5, 10.0]);
        assert!(s.peak(0, NOW + 60, NOW + 90).is_none());
    }

    #[test]
    fn a_torn_file_keeps_its_good_records_and_accepts_new_ones() {
        let d = Dir::new("torn");
        let mut s = Store::open(d.0.clone(), NOW);
        (0..30).for_each(|i| _ = s.push(NOW + i, &values(5.0), &Causes::default()));
        s.finish();
        let path = s.file(NOW / DAY_S);
        let mut bytes = std::fs::read(&path).unwrap();
        assert_eq!(bytes.len(), 3 * RECORD);
        bytes.truncate(2 * RECORD + 17);
        std::fs::write(&path, bytes).unwrap();
        let mut s = Store::open(d.0.clone(), NOW);
        (30..40).for_each(|i| _ = s.push(NOW + i, &values(7.0), &Causes::default()));
        s.finish();
        let v = Store::open(d.0.clone(), NOW).view(NOW + 40, 40, 4);
        assert_eq!(v.avg[0][..2], [5.0, 5.0]);
        assert!(v.avg[0][2].is_nan());
        assert_eq!(v.avg[0][3], 7.0);
    }

    #[test]
    fn old_days_are_deleted_but_other_files_are_not() {
        let d = Dir::new("old");
        std::fs::create_dir_all(&d.0).unwrap();
        let today = NOW / DAY_S;
        for name in [format!("day-{}.bin", today - 9), format!("day-{}.bin", today - 6), "day-x.bin".into()] {
            std::fs::write(d.0.join(name), [0u8; 5]).unwrap();
        }
        let s = Store::open(d.0.clone(), NOW);
        assert_eq!(s.files().iter().map(|f| f.0).collect::<Vec<_>>(), [today - 6]);
        assert!(d.0.join("day-x.bin").exists());
        assert!(s.records.is_empty());
    }
}
