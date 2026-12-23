//! Where all numbers beyond the main ones are saved, again in one file per UTC day. About 25 MB for a
//! week of 50 numbers.
//!
//! Which numbers there are differs between computers, and changes when a drive is plugged in. So a
//! file says itself what is in it: a list of keys, then records with one average and one peak per
//! key, until another list follows.

use super::history::{days, forget_before};
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use vitals_core::extras::{More, Pair};
use vitals_core::history::DAY_S;
use vitals_core::ports::{MoreItem, MoreLog};

pub const PREFIX: &str = "more-";

/// Stands where a record has its time, and says that a list of keys follows.
const KEYS: u32 = u32::MAX;

pub struct MoreFiles {
    dir: PathBuf,
    writing: Option<Writing>,
}

/// The file that was written to last.
struct Writing {
    day: u32,
    /// Its length then. If it has another one now, someone else has written to it.
    len: u64,
    /// The keys that records at its end have.
    keys: Vec<String>,
}

impl MoreFiles {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, writing: None }
    }

    fn file(&self, day: u32) -> PathBuf {
        self.dir.join(format!("{PREFIX}{day}.bin"))
    }

    pub fn append(&mut self, all: &[More], keys: &[String], keep_since: u32) -> io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        for records in all.chunk_by(|a, b| a.t / DAY_S == b.t / DAY_S) {
            let day = records[0].t / DAY_S;
            let path = self.file(day);
            let len = std::fs::metadata(&path).map_or(0, |m| m.len());
            // Taken, so that after an error the file is looked at again.
            let state = self.writing.take().filter(|w| w.day == day && w.len == len);
            let mut w = match state {
                Some(w) => w,
                None => Writing { day, len: whole(&path, day)?, keys: Vec::new() },
            };
            let bytes = encode(records, keys, &mut w.keys);
            OpenOptions::new().create(true).append(true).open(&path)?.write_all(&bytes)?;
            if w.len == 0 {
                forget_before(&self.dir, PREFIX, keep_since / DAY_S);
            }
            w.len += bytes.len() as u64;
            self.writing = Some(w);
        }
        Ok(())
    }
}

impl MoreLog for MoreFiles {
    fn read(&self, from: u32, to: u32, f: &mut dyn FnMut(MoreItem)) {
        for (day, path) in days(&self.dir, PREFIX) {
            if day >= from / DAY_S
                && day <= to / DAY_S
                && let Ok(bytes) = std::fs::read(path)
            {
                parse(&bytes, day, f);
            }
        }
    }
}

/// Cuts off a partial record left by a crash, and returns the length.
fn whole(path: &Path, day: u32) -> io::Result<u64> {
    let bytes = match std::fs::read(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        other => other?,
    };
    let good = parse(&bytes, day, &mut |_| {});
    if good < bytes.len() {
        OpenOptions::new().write(true).open(path)?.set_len(good as u64)?;
    }
    Ok(good as u64)
}

/// `known` are the keys at the end of the file, which only grow. That way, numbers that come and go
/// don't need a new list each time.
fn encode(records: &[More], keys: &[String], known: &mut Vec<String>) -> Vec<u8> {
    let present = |i: &usize| {
        records.iter().any(|r| r.values.get(*i).is_some_and(|v: &Pair| v.0.is_finite()))
    };
    let mut out = Vec::new();
    let before = known.len();
    for i in (0..keys.len()).filter(present) {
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
    for r in records {
        out.extend(r.t.to_le_bytes());
        for p in &places {
            let (avg, max) =
                p.and_then(|i| r.values.get(i)).copied().unwrap_or((f32::NAN, f32::NAN));
            out.extend(avg.to_le_bytes());
            out.extend(max.to_le_bytes());
        }
    }
    out
}

/// Returns how many bytes made sense.
fn parse(bytes: &[u8], day: u32, f: &mut dyn FnMut(MoreItem)) -> usize {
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
            f(MoreItem::Keys(&keys));
            at += 8 + len as usize;
            continue;
        }
        let size = values.len() * 8;
        let Some(b) = bytes.get(at + 4..at + 4 + size) else { break };
        if t / DAY_S != day || size == 0 {
            break;
        }
        for (v, b) in values.iter_mut().zip(b.as_chunks::<8>().0) {
            let [a, b, c, d, e, f, g, h] = *b;
            *v = (f32::from_le_bytes([a, b, c, d]), f32::from_le_bytes([e, f, g, h]));
        }
        f(MoreItem::Values(t, &values));
        at += 4 + size;
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::history::HistoryFiles;
    use crate::files::recorder::Recorder;
    use vitals_core::history::{Causes, Store, top};

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("vitals-more-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            Self(d)
        }
        fn open(&self) -> Store {
            let log = HistoryFiles::new(self.0.clone(), Recorder::new(self.0.clone()));
            Store::new(Box::new(log), NOW, [3600, DAY_S, 7 * DAY_S])
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const HOUR: usize = 0;
    /// The start of an hour, two hours into a day.
    const NOW: u32 = 20_000 * DAY_S + 7200;

    /// Seconds of readings, like a running Vitals takes them.
    fn run(s: &mut Store, from: u32, seconds: u32, readings: impl Fn(u32) -> Vec<(String, f32)>) {
        for t in from..from + seconds {
            let mut c = Causes::default();
            c[0] = top([(s.intern(&format!("program {}", t % 100)), 1.0)].into_iter());
            let more: Vec<_> = readings(t).into_iter().map(|(k, v)| (s.key(&k), v)).collect();
            s.push_more(t, &more);
            s.push(t, &[1.0; 8], &c);
        }
    }

    fn line(s: &mut Store, key: &str, end: u32) -> Vec<(f32, f32)> {
        s.load_more(true);
        let id = s.find_key(key).unwrap();
        let l = s.more_line(id, HOUR, end);
        l.values.into_iter().zip(l.peaks).collect()
    }

    #[test]
    fn numbers_come_and_go_and_survive_a_restart() {
        let d = Dir::new("restart");
        let mut s = d.open();
        // Nothing is known of this one after a restart, except for what the file says.
        run(&mut s, NOW, 60, |t| {
            let mut v = vec![("temp/GPU".into(), if t == NOW + 33 { 90.0 } else { 50.0 })];
            v.extend((t >= NOW + 30).then(|| ("free/stick\nx".into(), 7e9)));
            v
        });
        let live = line(&mut s, "temp/GPU", NOW + 60);
        s.finish();
        drop(s);

        let mut s = d.open();
        run(&mut s, NOW + 60, 60, |_| vec![("clock".into(), 4.0), ("temp/GPU".into(), 60.0)]);
        let gpu = line(&mut s, "temp/GPU", NOW + 120);
        assert_eq!(gpu.len(), 240);
        // Slots of 15 seconds with records of 10, so every other one gets two.
        assert_eq!(
            gpu[232..240].iter().map(|v| v.1).collect::<Vec<_>>()[..4],
            [50., 50., 90., 50.]
        );
        assert_eq!(gpu[236..239], [(60.0, 60.0); 3]);
        assert!(gpu[..232].iter().all(|v| v.0.is_nan()));
        assert_eq!(live[236..239], gpu[232..235], "the same with and without a restart");
        let stick = line(&mut s, "free/stick x", NOW + 120);
        assert!(stick[232].0.is_nan() && stick[234].1 == 7e9 && stick[237].0.is_nan());

        // Who was busy when it was hottest.
        let id = s.find_key("temp/GPU").unwrap();
        let (t, causes) = s.more_peak(id, NOW, NOW + 60).unwrap();
        assert_eq!((t, s.name(causes[0][0].0)), (NOW + 30, "program 30"));
        assert!(s.more_peak(id, NOW - 60, NOW).is_none());
    }

    #[test]
    fn loading_in_the_background_loses_nothing() {
        let d = Dir::new("background");
        let clock = |_| vec![("clock".to_string(), 1.0)];
        let mut s = d.open();
        run(&mut s, NOW, 60, clock);
        s.finish();
        drop(s);
        // This one knows other numbers first, and goes on measuring before it takes over the rest.
        let mut s = d.open();
        run(&mut s, NOW + 60, 30, |t| [vec![("fan".into(), 9.0)], clock(t)].concat());
        let started = std::time::Instant::now();
        while s.more_line(1, HOUR, NOW + 120).values[232].is_nan() {
            assert!(started.elapsed().as_secs() < 20, "never loaded");
            s.load_more(false);
            std::thread::yield_now();
        }
        run(&mut s, NOW + 90, 40, clock);
        let both = |s: &mut Store| ["clock", "fan"].map(|k| line(s, k, NOW + 120));
        let l = both(&mut s);
        assert!(l[0][232..240].iter().all(|v| *v == (1.0, 1.0)), "{:?}", &l[0][228..]);
        assert_eq!(l[1].iter().filter(|v| v.0 == 9.0).count(), 2);
        s.finish();
        drop(s);
        assert_eq!(format!("{:?}", both(&mut d.open())), format!("{l:?}"));
    }

    #[test]
    fn a_torn_file_keeps_its_good_records() {
        let d = Dir::new("torn");
        let one = |v: f32| move |_| vec![("clock".to_string(), v)];
        let mut s = d.open();
        run(&mut s, NOW, 60, one(1.0));
        s.finish();
        drop(s);
        let path = MoreFiles::new(d.0.clone()).file(NOW / DAY_S);
        let good = std::fs::metadata(&path).unwrap().len();
        OpenOptions::new().append(true).open(&path).unwrap().write_all(&[1, 2, 3, 4, 5]).unwrap();
        let mut s = d.open();
        run(&mut s, NOW + 60, 60, one(2.0));
        s.finish();
        drop(s);
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(parse(&bytes, NOW / DAY_S, &mut |_| {}), bytes.len());
        assert_eq!(bytes.len() as u64, good * 2);
        let l = line(&mut d.open(), "clock", NOW + 120);
        assert_eq!([l[232].0, l[238].0], [1.0, 2.0]);

        // Nonsense, even with a huge length, ends the reading and nothing else.
        let mut odd = bytes.clone();
        odd.extend([0xff; 8]);
        assert_eq!(parse(&odd, NOW / DAY_S, &mut |_| {}), bytes.len());
        assert_eq!(parse(&bytes, 3, &mut |_| {}), 8 + "clock".len());
    }

    #[test]
    fn old_days_go_and_new_ones_start_a_file() {
        let d = Dir::new("days");
        std::fs::create_dir_all(&d.0).unwrap();
        let day = NOW / DAY_S;
        for old in [day - 9, day - 3] {
            std::fs::write(d.0.join(format!("{PREFIX}{old}.bin")), [0; 5]).unwrap();
        }
        let mut s = d.open();
        run(&mut s, (day + 1) * DAY_S - 20, 40, |_| vec![("clock".into(), 3.0)]);
        s.finish();
        let found: Vec<u32> = days(&d.0, PREFIX).iter().map(|f| f.0).collect();
        assert_eq!(found, [day - 3, day, day + 1]);
        let l = line(&mut d.open(), "clock", (day + 1) * DAY_S + 30);
        // Four records, of which the last two share a slot.
        assert_eq!(l.iter().filter(|v| v.0 == 3.0).count(), 3);
    }
}
