//! Where all numbers beyond the main ones are saved, next to the files of those. About 25 MB for a
//! week of 50 numbers, and 45 MB for a year of five-minute records.
//!
//! Which numbers there are differs between computers, and changes when a drive is plugged in. So a
//! file says itself what is in it: a list of keys, then records with one average and one peak per
//! key, until another list follows.

use super::history::{Series, forget_before};
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use vitals_core::history::{METRICS, Pair, Row};
use vitals_core::ports::Item;

/// Stands where a record has its time, and says that a list of keys follows.
const KEYS: u32 = u32::MAX;

pub struct MoreFiles {
    dir: PathBuf,
    series: Series,
    writing: Option<Writing>,
}

/// The file that was written to last.
struct Writing {
    period: u32,
    /// Its length then. If it has another one now, someone else has written to it.
    len: u64,
    /// The keys that records at its end have.
    keys: Vec<String>,
}

impl MoreFiles {
    pub fn new(dir: PathBuf, series: Series) -> Self {
        Self { dir, series, writing: None }
    }

    /// `rows` and `keys` begin with the main numbers, which are left out.
    pub fn append(&mut self, rows: &[Row], keys: &[String], keep_since: u32) -> io::Result<()> {
        let keys = &keys[METRICS..];
        for rows in rows.chunk_by(|a, b| a.t / self.series.seconds == b.t / self.series.seconds) {
            let period = rows[0].t / self.series.seconds;
            let path = self.series.path(&self.dir, period);
            let len = std::fs::metadata(&path).map_or(0, |m| m.len());
            // Taken, so that after an error the file is looked at again.
            let state = self.writing.take().filter(|w| w.period == period && w.len == len);
            let mut w = match state {
                Some(w) => w,
                None => {
                    let len = whole(&path, self.series.times(period))?;
                    Writing { period, len, keys: Vec::new() }
                }
            };
            let bytes = encode(rows, keys, &mut w.keys);
            OpenOptions::new().create(true).append(true).open(&path)?.write_all(&bytes)?;
            if w.len == 0 {
                forget_before(&self.dir, self.series, keep_since);
            }
            w.len += bytes.len() as u64;
            self.writing = Some(w);
        }
        Ok(())
    }
}

/// Cuts off a partial record left by a crash, and returns the length.
fn whole(path: &Path, times: Range<u32>) -> io::Result<u64> {
    let bytes = match std::fs::read(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        other => other?,
    };
    let good = parse(&bytes, times, &mut |_| {});
    if good < bytes.len() {
        OpenOptions::new().write(true).open(path)?.set_len(good as u64)?;
    }
    Ok(good as u64)
}

/// `known` are the keys at the end of the file, which only grow. That way, numbers that come and go
/// don't need a new list each time.
fn encode(rows: &[Row], keys: &[String], known: &mut Vec<String>) -> Vec<u8> {
    let value = |r: &Row, i: usize| r.values.get(METRICS + i).copied().filter(|v| v.0.is_finite());
    let mut out = Vec::new();
    let before = known.len();
    for i in (0..keys.len()).filter(|i| rows.iter().any(|r| value(r, *i).is_some())) {
        let key = keys[i].replace('\n', " ");
        if !known.contains(&key) {
            known.push(key);
        }
    }
    if known.len() > before {
        let text = known.join("\n");
        out.extend(KEYS.to_le_bytes());
        out.extend((text.len() as u32).to_le_bytes());
        out.extend(text.as_bytes());
    }
    if known.is_empty() {
        return out;
    }
    let place = |k: &String| keys.iter().position(|x| x == k || x.replace('\n', " ") == *k);
    let places: Vec<Option<usize>> = known.iter().map(place).collect();
    for r in rows {
        out.extend(r.t.to_le_bytes());
        for p in &places {
            let (avg, max) = p.and_then(|i| value(r, i)).unwrap_or((f32::NAN, f32::NAN));
            out.extend(avg.to_le_bytes());
            out.extend(max.to_le_bytes());
        }
    }
    out
}

/// Returns how many bytes made sense. Records from other `times` don't.
pub fn parse(bytes: &[u8], times: Range<u32>, f: &mut dyn FnMut(Item)) -> usize {
    let number = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    let mut at = 0;
    let mut values: Vec<Pair> = Vec::new();
    while let Some(t) = number(at) {
        if t == KEYS {
            let Some(len) = number(at + 4) else { break };
            let text = bytes.get(at + 8..).and_then(|rest| rest.get(..len as usize));
            let Some(Ok(text)) = text.map(std::str::from_utf8) else { break };
            let keys: Vec<String> = text.split('\n').map(String::from).collect();
            values = vec![(f32::NAN, f32::NAN); keys.len()];
            f(Item::Keys(&keys));
            at += 8 + len as usize;
            continue;
        }
        let size = values.len() * 8;
        let Some(b) = bytes.get(at + 4..at + 4 + size) else { break };
        if !times.contains(&t) || size == 0 {
            break;
        }
        for (v, b) in values.iter_mut().zip(b.as_chunks::<8>().0) {
            let [a, b, c, d, e, f, g, h] = *b;
            *v = (f32::from_le_bytes([a, b, c, d]), f32::from_le_bytes([e, f, g, h]));
        }
        f(Item::Values(t, &values, None));
        at += 4 + size;
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::testing::*;
    use vitals_core::history::{Causes, DAY_S, Grain, Store, top};

    /// Seconds of readings, like a running Vitals takes them.
    fn run(s: &mut Store, from: u32, seconds: u32, readings: impl Fn(u32) -> Vec<(String, f32)>) {
        for t in from..from + seconds {
            let mut c = Causes::default();
            c[0] = top([(s.intern(&format!("program {}", t % 100)), 1.0)].into_iter());
            let more: Vec<_> = readings(t).into_iter().map(|(k, v)| (s.key(&k), v)).collect();
            s.push(t, &[1.0; METRICS], &more, &c);
        }
    }

    fn hour(s: &mut Store, key: &str, end: u32) -> Vec<(f32, f32)> {
        line(s, key, &window(HOUR, end))
    }

    fn path(d: &Dir, day: u32) -> PathBuf {
        d.0.join(format!("more-{day}.bin"))
    }

    #[test]
    fn numbers_come_and_go_and_survive_a_restart() {
        let d = Dir::new("more-restart");
        let mut s = d.open(NOW);
        // Nothing is known of this one after a restart, except for what the file says.
        run(&mut s, NOW, 60, |t| {
            let mut v = vec![("temp/GPU".into(), if t == NOW + 33 { 90.0 } else { 50.0 })];
            v.extend((t >= NOW + 30).then(|| ("free/stick\nx".into(), 7e9)));
            v
        });
        let live = hour(&mut s, "temp/GPU", NOW + 60);
        s.finish();
        drop(s);

        let mut s = d.open(NOW + 60);
        run(&mut s, NOW + 60, 60, |_| vec![("clock".into(), 4.0), ("temp/GPU".into(), 60.0)]);
        let gpu = hour(&mut s, "temp/GPU", NOW + 120);
        assert_eq!(gpu.len(), 240);
        // Slots of 15 seconds with records of 10, so every other one gets two.
        assert_eq!(gpu[232..236].iter().map(|v| v.1).collect::<Vec<_>>(), [50., 50., 90., 50.]);
        assert_eq!(gpu[236..239], [(60.0, 60.0); 3]);
        assert!(gpu[..232].iter().all(|v| v.0.is_nan()));
        assert_eq!(live[236..239], gpu[232..235], "the same with and without a restart");
        let stick = hour(&mut s, "free/stick x", NOW + 120);
        assert!(stick[232].0.is_nan() && stick[234].1 == 7e9 && stick[237].0.is_nan());

        // Who was busy when it was hottest.
        let id = s.find_key("temp/GPU").unwrap();
        let (t, causes) = s.peak(id, Grain::Fine, NOW, NOW + 60).unwrap();
        assert_eq!((t, s.name(causes[0][0].0)), (NOW + 30, "program 30"));
        assert!(s.peak(id, Grain::Fine, NOW - 60, NOW).is_none());
    }

    #[test]
    fn loading_in_the_background_loses_nothing() {
        let d = Dir::new("more-background");
        let clock = |_| vec![("clock".to_string(), 1.0)];
        let mut s = d.open(NOW);
        run(&mut s, NOW, 60, clock);
        s.finish();
        drop(s);
        // This one knows other numbers first, and goes on measuring before it takes over the rest.
        let mut s = d.open(NOW + 60);
        run(&mut s, NOW + 60, 30, |t| [vec![("fan".into(), 9.0)], clock(t)].concat());
        let (started, w) = (std::time::Instant::now(), window(HOUR, NOW + 120));
        let id = s.find_key("clock").unwrap();
        while s.line(id, &w).values[232].is_nan() {
            assert!(started.elapsed().as_secs() < 20, "never loaded");
            s.load(false);
            std::thread::yield_now();
        }
        run(&mut s, NOW + 90, 40, clock);
        let both = |s: &mut Store| ["clock", "fan"].map(|k| hour(s, k, NOW + 120));
        let l = both(&mut s);
        assert!(l[0][232..240].iter().all(|v| *v == (1.0, 1.0)), "{:?}", &l[0][228..]);
        assert_eq!(known(&l[1]), [(9.0, 9.0); 2]);
        s.finish();
        drop(s);
        assert_eq!(format!("{:?}", both(&mut d.open(NOW + 130))), format!("{l:?}"));
    }

    #[test]
    fn a_torn_file_keeps_its_good_records() {
        let d = Dir::new("more-torn");
        let one = |v: f32| move |_| vec![("clock".to_string(), v)];
        let mut s = d.open(NOW);
        run(&mut s, NOW, 60, one(1.0));
        s.finish();
        drop(s);
        let path = path(&d, NOW / DAY_S);
        let good = std::fs::metadata(&path).unwrap().len();
        OpenOptions::new().append(true).open(&path).unwrap().write_all(&[1, 2, 3, 4, 5]).unwrap();
        let mut s = d.open(NOW + 60);
        run(&mut s, NOW + 60, 60, one(2.0));
        s.finish();
        drop(s);
        let bytes = std::fs::read(&path).unwrap();
        let today = NOW - NOW % DAY_S..u32::MAX;
        assert_eq!(parse(&bytes, today.clone(), &mut |_| {}), bytes.len());
        assert_eq!(bytes.len() as u64, good * 2);
        let l = hour(&mut d.open(NOW + 120), "clock", NOW + 120);
        assert_eq!([l[232].0, l[238].0], [1.0, 2.0]);

        // Nonsense, even with a huge length, ends the reading and nothing else.
        let mut odd = bytes.clone();
        odd.extend([0xff; 8]);
        assert_eq!(parse(&odd, today, &mut |_| {}), bytes.len());
        assert_eq!(parse(&bytes, 0..DAY_S, &mut |_| {}), 8 + "clock".len());
    }

    #[test]
    fn a_new_day_starts_a_file() {
        let d = Dir::new("more-days");
        let day = NOW / DAY_S;
        let end = (day + 1) * DAY_S;
        let mut s = d.open(end - 20);
        run(&mut s, end - 20, 40, |_| vec![("clock".into(), 3.0)]);
        s.finish();
        assert!(path(&d, day).exists() && path(&d, day + 1).exists());
        // Four records, of which the last two share a slot.
        let l = hour(&mut d.open(end + 20), "clock", end + 30);
        assert_eq!(known(&l), [(3.0, 3.0); 3]);
    }
}
