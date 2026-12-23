//! The history log: one file of fixed-size records per UTC day, so old days are dropped by deleting
//! a file. A week takes about 10 MB. Only program names and numbers are stored. All numbers beyond the
//! main ones are in files of their own, see [`super::more`].

use super::more::MoreFiles;
use super::recorder::Recorder;
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use vitals_core::extras::More;
use vitals_core::history::{DAY_S, Entry, GROUPS, METRICS, NamedCauses, Record, TOP};
use vitals_core::ports::{HistoryLog, MoreItem};

const RECORD: usize = 4 + METRICS * 8 + GROUPS * TOP * 6;

pub struct HistoryFiles {
    dir: PathBuf,
    recorder: Recorder,
    /// Known once this copy writes. Until then another one may be adding names.
    names: Option<Names>,
    more: MoreFiles,
}

/// The names in the file, and how the caller's numbers translate to theirs.
struct Names {
    ids: HashMap<String, u16>,
    count: usize,
    /// By the caller's number.
    translated: Vec<u16>,
    /// Whether the file has to be written from scratch.
    damaged: bool,
}

fn read_names(dir: &Path) -> (Vec<String>, bool) {
    let text = std::fs::read(dir.join("names.txt")).unwrap_or_default();
    let names = String::from_utf8_lossy(&text).lines().map(String::from).collect();
    // A last line without its end was cut off by a crash.
    (names, !text.ends_with(b"\n"))
}

/// Day numbers and paths of the files whose names start with `prefix`, oldest first.
pub(super) fn days(dir: &Path, prefix: &str) -> Vec<(u32, PathBuf)> {
    let mut out: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let day = name.strip_prefix(prefix)?.strip_suffix(".bin")?.parse().ok()?;
            Some((day, e.path()))
        })
        .collect();
    out.sort();
    out
}

pub(super) fn forget_before(dir: &Path, prefix: &str, day: u32) {
    for (_, path) in days(dir, prefix).into_iter().filter(|f| f.0 < day) {
        let _ = std::fs::remove_file(path);
    }
}

impl HistoryFiles {
    pub fn new(dir: PathBuf, recorder: Recorder) -> Self {
        Self { more: MoreFiles::new(dir.clone()), dir, recorder, names: None }
    }

    fn files(&self) -> Vec<(u32, PathBuf)> {
        days(&self.dir, "day-")
    }

    fn file(&self, day: u32) -> PathBuf {
        self.dir.join(format!("day-{day}.bin"))
    }

    fn forget_before(&self, day: u32) {
        forget_before(&self.dir, "day-", day);
    }

    /// Adds the names that the file doesn't have yet, and returns the caller's numbers in the
    /// file's terms.
    fn save_names(&mut self, names: &[String]) -> io::Result<&[u16]> {
        let known = self.names.get_or_insert_with(|| {
            let (names, damaged) = read_names(&self.dir);
            let ids = names.iter().enumerate().rev().map(|(i, n)| (n.clone(), i as u16)).collect();
            Names { ids, count: names.len(), translated: Vec::new(), damaged }
        });
        let path = self.dir.join("names.txt");
        if known.damaged {
            let text: String = read_names(&self.dir).0.iter().flat_map(|n| [n, "\n"]).collect();
            std::fs::write(&path, text)?;
            known.damaged = false;
        }
        let more = &names[known.translated.len()..];
        let new: Vec<&String> = more.iter().filter(|n| !known.ids.contains_key(*n)).collect();
        if !new.is_empty() {
            let text: String = new.iter().flat_map(|n| [n, "\n"]).collect();
            OpenOptions::new().append(true).open(path)?.write_all(text.as_bytes())?;
        }
        for name in new {
            // Number 0 means "none", which is also all that is left once numbers run out.
            let id = u16::try_from(known.count).unwrap_or(0);
            known.ids.insert(name.clone(), id);
            known.count += 1;
        }
        known.translated.extend(more.iter().map(|n| known.ids[n]));
        Ok(&known.translated)
    }
}

impl HistoryLog for HistoryFiles {
    fn load(&mut self, since: u32) -> Vec<Record> {
        self.forget_before(since / DAY_S);
        forget_before(&self.dir, super::more::PREFIX, since / DAY_S);
        let mut out = Vec::new();
        for (_, path) in self.files() {
            if let Ok(bytes) = std::fs::read(path) {
                out.extend(bytes.chunks_exact(RECORD).map(|b| decode(b).record));
            }
        }
        out
    }

    fn names(&self) -> Vec<String> {
        read_names(&self.dir).0
    }

    fn append(&mut self, entries: &[Entry], names: &[String], keep_since: u32) -> io::Result<()> {
        if !self.recorder.is_us() {
            return Ok(());
        }
        std::fs::create_dir_all(&self.dir)?;
        let ids = self.save_names(names)?.to_vec();
        let encode = |e: &Entry| {
            let causes = e.causes.map(|g| g.map(|(id, v)| (ids[id as usize], v)));
            encode(&Entry { causes, ..*e })
        };
        for day in entries.chunk_by(|a, b| a.record.t / DAY_S == b.record.t / DAY_S) {
            let bytes: Vec<u8> = day.iter().flat_map(encode).collect();
            let path = self.file(day[0].record.t / DAY_S);
            let new_day = !path.exists();
            append(&path, &bytes)?;
            if new_day {
                self.forget_before(keep_since / DAY_S);
            }
        }
        Ok(())
    }

    fn causes(&self, t: u32) -> Option<NamedCauses> {
        let mut bytes = Vec::new();
        File::open(self.file(t / DAY_S)).ok()?.read_to_end(&mut bytes).ok()?;
        let found = bytes.chunks_exact(RECORD).find(|b| b[..4] == t.to_le_bytes())?;
        // Read again every time, which is after a click: another copy may have added some.
        let names = read_names(&self.dir).0;
        let name = |id: u16| names.get(id as usize).cloned().unwrap_or_default();
        Some(decode(found).causes.map(|g| g.map(|(id, v)| (name(id), v))))
    }

    fn append_more(&mut self, records: &[More], keys: &[String], since: u32) -> io::Result<()> {
        if self.recorder.is_us() { self.more.append(records, keys, since) } else { Ok(()) }
    }

    fn read_more(&self, from: u32, to: u32, f: &mut dyn FnMut(MoreItem)) {
        self.more.read(from, to, f)
    }
}

/// Adds whole records, first cutting off a partial one left by a crash.
fn append(path: &Path, bytes: &[u8]) -> io::Result<()> {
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

fn encode(Entry { record: r, causes }: &Entry) -> [u8; RECORD] {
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

fn decode(b: &[u8]) -> Entry {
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
    let record = Record { t, avg: values(4), max: values(4 + METRICS * 4) };
    Entry { record, causes }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vitals_core::history::{Causes, Store, Values, top};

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

    fn files(d: &Dir) -> HistoryFiles {
        HistoryFiles::new(d.0.clone(), Recorder::new(d.0.clone()))
    }

    fn open(d: &Dir, now: u32) -> Store {
        Store::new(Box::new(files(d)), now, [3600, DAY_S, 7 * DAY_S])
    }

    const NOW: u32 = 20_000 * DAY_S + 40_000;

    fn values(cpu: f32) -> Values {
        [cpu, 50.0, f32::NAN, f32::NAN, 1.0, 2.0, 3.0, 4.0]
    }

    #[test]
    fn averages_peaks_and_causes_survive_a_restart() {
        let d = Dir::new("history");
        let mut s = open(&d, NOW);
        let (idle, busy) = (s.intern("idle"), s.intern("busy.exe\nx"));
        for i in 0..60 {
            let spike = i == 33;
            let mut c = Causes::default();
            c[0] = top([(idle, 1.0), (busy, if spike { 90.0 } else { 0.5 })].into_iter());
            s.push(NOW + i, &values(if spike { 100.0 } else { 10.0 }), &c);
        }
        s.finish();

        drop(s);
        let mut s = open(&d, NOW + 100);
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
        let mut s = open(&d, NOW);
        (0..30).for_each(|i| _ = s.push(NOW + i, &values(5.0), &Causes::default()));
        s.finish();
        drop(s);
        let path = files(&d).file(NOW / DAY_S);
        let mut bytes = std::fs::read(&path).unwrap();
        assert_eq!(bytes.len(), 3 * RECORD);
        bytes.truncate(2 * RECORD + 17);
        std::fs::write(&path, bytes).unwrap();
        let mut s = open(&d, NOW);
        (30..40).for_each(|i| _ = s.push(NOW + i, &values(7.0), &Causes::default()));
        s.finish();
        let v = open(&d, NOW).view(NOW + 40, 40, 4);
        assert_eq!(v.avg[0][..2], [5.0, 5.0]);
        assert!(v.avg[0][2].is_nan());
        assert_eq!(v.avg[0][3], 7.0);
    }

    #[test]
    fn old_days_are_deleted_but_other_files_are_not() {
        let d = Dir::new("old");
        std::fs::create_dir_all(&d.0).unwrap();
        let today = NOW / DAY_S;
        for name in
            [format!("day-{}.bin", today - 9), format!("day-{}.bin", today - 6), "day-x.bin".into()]
        {
            std::fs::write(d.0.join(name), [0u8; 5]).unwrap();
        }
        let s = open(&d, NOW);
        assert_eq!(files(&d).files().iter().map(|f| f.0).collect::<Vec<_>>(), [today - 6]);
        assert!(d.0.join("day-x.bin").exists());
        assert!(s.view(NOW, 7 * DAY_S, 1).avg[0][0].is_nan());
    }

    #[test]
    fn two_copies_record_once_and_understand_each_other() {
        let d = Dir::new("two");
        let (mut a, mut b) = (open(&d, NOW), open(&d, NOW));
        let record = |s: &mut Store, name: &str, from: u32, cpu: f32| {
            let mut c = Causes::default();
            c[0] = top([(s.intern(name), cpu)].into_iter());
            (from..from + 10).for_each(|i| _ = s.push(NOW + i, &values(cpu), &c));
            s.finish();
        };
        b.intern("only b knows this");
        record(&mut a, "game", 0, 50.0);
        record(&mut b, "browser", 0, 50.0);
        assert_eq!(std::fs::read(files(&d).file(NOW / DAY_S)).unwrap().len(), RECORD);
        // What b never saw being written, under a number that means something else to it.
        let (_, causes) = b.peak(0, NOW, NOW + 10).unwrap();
        assert_eq!(b.name(causes[0][0].0), "game");

        drop(a);
        record(&mut b, "browser", 10, 60.0);
        record(&mut b, "game", 20, 70.0);
        drop(b);
        let mut c = open(&d, NOW + 100);
        let name = |c: &mut Store, from: u32| {
            let causes = c.peak(0, NOW + from, NOW + from + 10).unwrap().1;
            c.name(causes[0][0].0).to_string()
        };
        assert_eq!([0, 10, 20].map(|t| name(&mut c, t)), ["game", "browser", "game"]);
    }
}
