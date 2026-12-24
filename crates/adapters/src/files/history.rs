//! The history log. Records of ten seconds go to one file per UTC day and those of five minutes to
//! one per 30 days, so old ones are dropped by deleting a file. A week takes about 10 MB, a year of
//! the coarse ones 17 MB. Only program names and numbers are stored. All numbers beyond the main
//! ones are in files of their own, see [`super::more`].

use super::more::{self, MoreFiles};
use super::recorder::Recorder;
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use vitals_core::history::*;
use vitals_core::ports::{HistoryLog, HistoryReader, Item};

const RECORD: usize = 4 + METRICS * 8 + GROUPS * TOP * 6;

/// Files that each cover the same number of seconds, and are numbered since 1970.
#[derive(Clone, Copy)]
pub struct Series {
    prefix: &'static str,
    pub seconds: u32,
}

/// The files for the main numbers and for all others.
fn series(grain: Grain) -> [Series; 2] {
    match grain {
        Grain::Fine => ["day-", "more-"].map(|prefix| Series { prefix, seconds: DAY_S }),
        Grain::Coarse => {
            ["long-", "long-more-"].map(|prefix| Series { prefix, seconds: 30 * DAY_S })
        }
    }
}

impl Series {
    pub fn path(self, dir: &Path, period: u32) -> PathBuf {
        dir.join(format!("{}{period}.bin", self.prefix))
    }

    /// The times that belong into a file.
    pub fn times(self, period: u32) -> Range<u32> {
        let from = period.saturating_mul(self.seconds);
        from..from.saturating_add(self.seconds)
    }

    /// Numbers and paths of the files there are, oldest first.
    fn files(self, dir: &Path) -> Vec<(u32, PathBuf)> {
        let mut out: Vec<_> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let n = name.strip_prefix(self.prefix)?.strip_suffix(".bin")?.parse().ok()?;
                Some((n, e.path()))
            })
            .collect();
        out.sort();
        out
    }
}

pub(super) fn forget_before(dir: &Path, series: Series, t: u32) {
    for (_, path) in series.files(dir).into_iter().filter(|f| f.0 < t / series.seconds) {
        let _ = std::fs::remove_file(path);
    }
}

pub struct HistoryFiles {
    dir: PathBuf,
    recorder: Recorder,
    /// Known once this copy writes. Until then another one may be adding names.
    names: Option<Names>,
    /// By grain.
    more: [MoreFiles; 2],
    /// The time up to which the main numbers were saved, when the others then failed.
    half_done: [Option<u32>; 2],
}

/// The names in the file, and how the caller's numbers translate to theirs.
struct Names {
    ids: HashMap<String, u16>,
    count: usize,
    /// By the caller's number.
    translated: Vec<u16>,
    /// Whether the last line has no end, because a crash or a full drive cut it off.
    cut_off: bool,
}

fn names_path(dir: &Path) -> PathBuf {
    dir.join("names.txt")
}

fn read_names(dir: &Path) -> io::Result<(Vec<String>, bool)> {
    let text = match std::fs::read(names_path(dir)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        other => other?,
    };
    let names = String::from_utf8_lossy(&text).lines().map(String::from).collect();
    Ok((names, !text.is_empty() && !text.ends_with(b"\n")))
}

impl HistoryFiles {
    pub fn new(dir: PathBuf, recorder: Recorder) -> Self {
        let more = [Grain::Fine, Grain::Coarse].map(|g| MoreFiles::new(dir.clone(), series(g)[1]));
        Self { dir, recorder, names: None, more, half_done: [None; 2] }
    }

    /// Adds the names that the file doesn't have yet, and returns the caller's numbers in the
    /// file's terms.
    fn save_names(&mut self, names: &[String]) -> io::Result<Vec<u16>> {
        let mut known = match self.names.take() {
            Some(known) => known,
            None => {
                let (names, cut_off) = read_names(&self.dir)?;
                // Of names that are there twice, the first one counts.
                let ids = names.iter().enumerate().rev();
                let ids = ids.map(|(i, n)| (n.clone(), number(i))).collect();
                Names { ids, count: names.len(), translated: Vec::new(), cut_off }
            }
        };
        // If this fails, some of it may be in the file. What we know is dropped then, so that the
        // next try reads the file again instead of counting on from a wrong number.
        add_names(&self.dir, &mut known, names)?;
        Ok(self.names.insert(known).translated.clone())
    }
}

/// Number 0 means "none", which is also all that is left once numbers run out.
fn number(place: usize) -> u16 {
    u16::try_from(place).unwrap_or(0)
}

fn add_names(dir: &Path, known: &mut Names, names: &[String]) -> io::Result<()> {
    let more = &names[known.translated.len()..];
    let new: Vec<&String> = more.iter().filter(|n| !known.ids.contains_key(*n)).collect();
    if !new.is_empty() {
        // The rest of a line that was cut off stays as a name nobody has. All others keep their
        // numbers.
        let end = if known.cut_off { "\n" } else { "" };
        let lines = new.iter().flat_map(|n| [n.as_str(), "\n"]);
        let text: String = std::iter::once(end).chain(lines).collect();
        let mut file = OpenOptions::new().create(true).append(true).open(names_path(dir))?;
        file.write_all(text.as_bytes())?;
        known.cut_off = false;
    }
    for name in new {
        known.ids.insert(name.clone(), number(known.count));
        known.count += 1;
    }
    known.translated.extend(more.iter().map(|n| known.ids[n]));
    Ok(())
}

impl HistoryLog for HistoryFiles {
    fn names(&self) -> Vec<String> {
        read_names(&self.dir).unwrap_or_default().0
    }

    fn append(
        &mut self,
        grain: Grain,
        rows: &[Row],
        keys: &[String],
        names: &[String],
        keep_since: u32,
    ) -> io::Result<()> {
        if rows.is_empty() || !self.recorder.is_us() {
            return Ok(());
        }
        std::fs::create_dir_all(&self.dir)?;
        let ids = self.save_names(names)?;
        let main = series(grain)[0];
        let half_done = self.half_done[grain as usize].take();
        let first = half_done.and_then(|t| rows.iter().position(|r| r.t == t)).map_or(0, |i| i + 1);
        for rows in rows[first..].chunk_by(|a, b| a.t / main.seconds == b.t / main.seconds) {
            let bytes: Vec<u8> = rows.iter().flat_map(|r| encode(r, &ids)).collect();
            let path = main.path(&self.dir, rows[0].t / main.seconds);
            let new = !path.exists();
            append(&path, &bytes)?;
            if new {
                forget_before(&self.dir, main, keep_since);
            }
        }
        let done = self.more[grain as usize].append(rows, keys, keep_since);
        if done.is_err() {
            self.half_done[grain as usize] = rows.last().map(|r| r.t);
        }
        done
    }

    fn causes(&self, grain: Grain, t: u32) -> Option<NamedCauses> {
        let main = series(grain)[0];
        let mut bytes = Vec::new();
        let mut file = File::open(main.path(&self.dir, t / main.seconds)).ok()?;
        file.read_to_end(&mut bytes).ok()?;
        let found = bytes.as_chunks::<RECORD>().0.iter().find(|b| b[..4] == t.to_le_bytes())?;
        // Read again every time, which is after a click: another copy may have added some.
        let names = read_names(&self.dir).unwrap_or_default().0;
        let name = |id: u16| names.get(id as usize).cloned().unwrap_or_default();
        Some(decode(found).1.map(|g| g.map(|(id, v)| (name(id), v))))
    }

    fn reader(&self) -> Box<dyn HistoryReader> {
        Box::new(FileReader(self.dir.clone()))
    }
}

struct FileReader(PathBuf);

impl HistoryReader for FileReader {
    fn read(&self, grain: Grain, from: u32, to: u32, f: &mut dyn FnMut(Item)) {
        let wanted = from..to;
        let [main, others] = series(grain);
        let read = |series: Series, f: &mut dyn FnMut(&[u8], Range<u32>)| {
            for (n, path) in series.files(&self.0) {
                let times = series.times(n);
                if times.start < to
                    && times.end > from
                    && let Ok(bytes) = std::fs::read(path)
                {
                    f(&bytes, times);
                }
            }
        };
        f(Item::Keys(&MAIN.map(String::from)));
        read(main, &mut |bytes, _| {
            for b in bytes.as_chunks::<RECORD>().0 {
                let t = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                if wanted.contains(&t) {
                    let (values, causes) = decode(b);
                    f(Item::Values(t, &values, Some(&causes)));
                }
            }
        });
        read(others, &mut |bytes, times| {
            more::parse(bytes, times, &mut |item| match item {
                Item::Values(t, ..) if !wanted.contains(&t) => {}
                item => f(item),
            });
        });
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

/// `ids` are the numbers of the programs in the file, by those in the record.
fn encode(r: &Row, ids: &[u16]) -> [u8; RECORD] {
    let mut out = [0u8; RECORD];
    let mut at = 0;
    let mut put = |b: &[u8]| {
        out[at..at + b.len()].copy_from_slice(b);
        at += b.len();
    };
    let main = || (0..METRICS).map(|m| r.values.get(m).copied().unwrap_or((f32::NAN, f32::NAN)));
    put(&r.t.to_le_bytes());
    main().for_each(|v| put(&v.0.to_le_bytes()));
    main().for_each(|v| put(&v.1.to_le_bytes()));
    for (id, v) in r.causes.iter().flatten() {
        put(&ids[*id as usize].to_le_bytes());
        put(&v.to_le_bytes());
    }
    out
}

/// Everything but the time.
fn decode(b: &[u8; RECORD]) -> ([Pair; METRICS], Causes) {
    let f = |i: usize| f32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    let values = std::array::from_fn(|m| (f(4 + m * 4), f(4 + (METRICS + m) * 4)));
    let base = 4 + METRICS * 8;
    let causes = std::array::from_fn(|g| {
        std::array::from_fn(|k| {
            let i = base + (g * TOP + k) * 6;
            (u16::from_le_bytes([b[i], b[i + 1]]), f(i + 2))
        })
    });
    (values, causes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::testing::*;

    fn values(cpu: f32) -> Values {
        [cpu, 50.0, f32::NAN, f32::NAN, 1.0, 2.0, 3.0, 4.0]
    }

    /// Seconds with the same CPU use and nobody to blame.
    fn run(s: &mut Store, times: Range<u32>, cpu: f32) {
        times.for_each(|t| _ = s.push(t, &values(cpu), &[], &Causes::default()));
    }

    #[test]
    fn averages_peaks_and_causes_survive_a_restart() {
        let d = Dir::new("history");
        let mut s = d.open(NOW);
        let (idle, busy) = (s.intern("idle"), s.intern("busy.exe\nx"));
        for i in 0..60 {
            let spike = i == 33;
            let mut c = Causes::default();
            c[0] = top([(idle, 1.0), (busy, if spike { 90.0 } else { 0.5 })].into_iter());
            s.push(NOW + i, &values(if spike { 100.0 } else { 10.0 }), &[], &c);
        }
        s.finish();

        drop(s);
        let mut s = d.open(NOW + 100);
        let w = window(HOUR, NOW + 60);
        // Slots of 15 seconds with records of 10, so every other one gets two.
        let cpu = line(&mut s, "cpu", &w);
        assert_eq!(cpu[236..], [(10.0, 10.0), (10.0, 10.0), (14.5, 100.0), (10.0, 10.0)]);
        assert!(cpu[..236].iter().all(|v| v.0.is_nan()));
        let gpu = line(&mut s, "gpu", &w);
        assert!(known(&gpu).is_empty(), "no GPU stays unknown, not zero");
        let (t, causes) = s.peak(0, Grain::Fine, NOW, NOW + 60).unwrap();
        assert_eq!((t, s.name(causes[0][0].0), causes[0][0].1), (NOW + 30, "busy.exe x", 90.0));
        assert!(s.peak(0, Grain::Fine, NOW + 60, NOW + 90).is_none());
    }

    #[test]
    fn a_torn_file_keeps_its_good_records_and_accepts_new_ones() {
        let d = Dir::new("torn");
        let mut s = d.open(NOW);
        run(&mut s, NOW..NOW + 30, 5.0);
        s.finish();
        drop(s);
        let path = series(Grain::Fine)[0].path(&d.0, NOW / DAY_S);
        let mut bytes = std::fs::read(&path).unwrap();
        assert_eq!(bytes.len(), 3 * RECORD);
        bytes.truncate(2 * RECORD + 17);
        std::fs::write(&path, bytes).unwrap();
        let mut s = d.open(NOW + 30);
        run(&mut s, NOW + 30..NOW + 40, 7.0);
        s.finish();
        let mut s = d.open(NOW + 40);
        assert_eq!(known(&line(&mut s, "cpu", &window(HOUR, NOW + 40))), [(5.0, 5.0), (7.0, 7.0)]);
        assert_eq!(std::fs::read(&path).unwrap().len(), 3 * RECORD);
    }

    #[test]
    fn old_files_are_deleted_but_others_are_not() {
        let d = Dir::new("old");
        std::fs::create_dir_all(&d.0).unwrap();
        let today = NOW / DAY_S;
        let month = today / 30;
        let old = |name: String| std::fs::write(d.0.join(name), [0u8; 5]).unwrap();
        for ago in [9, 7, 6] {
            old(format!("day-{}.bin", today - ago));
            old(format!("more-{}.bin", today - ago));
        }
        for ago in [14, 13, 12] {
            old(format!("long-{}.bin", month - ago));
            old(format!("long-more-{}.bin", month - ago));
        }
        old("day-x.bin".into());
        let mut s = d.open(NOW);
        let clock = s.key("clock");
        for t in NOW..NOW + 310 {
            s.push(t, &values(1.0), &[(clock, 4.0)], &Causes::default());
        }
        s.finish();
        for grain in [Grain::Fine, Grain::Coarse] {
            let (now, ago) = match grain {
                Grain::Fine => (today, &[7, 6, 0][..]),
                // 366 days before this one is in the file of 12 times 30 days ago.
                Grain::Coarse => (month, &[12, 0][..]),
            };
            for s in series(grain) {
                let found: Vec<u32> = s.files(&d.0).iter().map(|f| now - f.0).collect();
                assert_eq!(found, ago, "{}", s.prefix);
            }
        }
        assert!(d.0.join("day-x.bin").exists());
    }

    #[test]
    fn two_copies_record_once_and_understand_each_other() {
        let d = Dir::new("two");
        let (mut a, mut b) = (d.open(NOW), d.open(NOW));
        let record = |s: &mut Store, name: &str, from: u32, cpu: f32| {
            let mut c = Causes::default();
            c[0] = top([(s.intern(name), cpu)].into_iter());
            (from..from + 10).for_each(|i| _ = s.push(NOW + i, &values(cpu), &[], &c));
            s.finish();
        };
        b.intern("only b knows this");
        record(&mut a, "game", 0, 50.0);
        record(&mut b, "browser", 0, 50.0);
        let path = series(Grain::Fine)[0].path(&d.0, NOW / DAY_S);
        assert_eq!(std::fs::read(path).unwrap().len(), RECORD);

        drop(a);
        record(&mut b, "browser", 10, 60.0);
        record(&mut b, "game", 20, 70.0);
        drop(b);
        let mut c = d.open(NOW + 100);
        let name = |c: &mut Store, from: u32| {
            let causes = c.peak(0, Grain::Fine, NOW + from, NOW + from + 10).unwrap().1;
            c.name(causes[0][0].0).to_string()
        };
        assert_eq!([0, 10, 20].map(|t| name(&mut c, t)), ["game", "browser", "game"]);
    }

    #[test]
    fn names_stay_right_after_a_failed_write() {
        let d = Dir::new("names");
        let mut files = d.files();
        std::fs::create_dir_all(&d.0).unwrap();
        let names = |n: &[&str]| n.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        assert_eq!(files.save_names(&names(&["", "a"])).unwrap(), [0, 1]);
        // As on a full drive: nothing of it is written, and another time only half of it.
        let path = names_path(&d.0);
        let kept = d.0.join("kept");
        std::fs::rename(&path, &kept).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(files.save_names(&names(&["", "a", "bee", "cat"])).is_err());
        assert!(files.save_names(&names(&["", "a", "bee", "cat"])).is_err());
        std::fs::remove_dir(&path).unwrap();
        std::fs::rename(&kept, &path).unwrap();
        OpenOptions::new().append(true).open(&path).unwrap().write_all(b"bee\nca").unwrap();
        let ids = files.save_names(&names(&["", "a", "bee", "cat", "dog"])).unwrap();
        let (saved, cut_off) = read_names(&d.0).unwrap();
        assert!(!cut_off);
        assert_eq!(saved, ["", "a", "bee", "ca", "cat", "dog"]);
        assert_eq!(ids, [0, 1, 2, 4, 5]);
    }

    /// What the file says about one number, as the start of each record with its values.
    fn saved(d: &Dir, grain: Grain, key: &str) -> Vec<(u32, f32, f32)> {
        let (mut place, mut out) = (None, Vec::new());
        d.files().reader().read(grain, 0, u32::MAX, &mut |item| match item {
            Item::Keys(k) => place = k.iter().position(|k| k == key),
            Item::Values(t, v, _) => {
                out.extend(place.map(|p| (t, v[p].0, v[p].1)).filter(|r| r.1.is_finite()))
            }
        });
        out
    }

    #[test]
    fn five_minutes_are_summed_up_across_restarts() {
        let d = Dir::new("coarse");
        // Two copies in a row, neither of which sees all of the first five minutes.
        let mut s = d.open(NOW);
        let (fan, game) = (s.key("gpu/fan"), s.intern("game"));
        for t in NOW..NOW + 120 {
            let mut c = Causes::default();
            c[0] = top([(game, 9.0)].into_iter());
            let cpu = if t == NOW + 50 { 100.0 } else { 20.0 };
            s.push(t, &values(cpu), &[(fan, 30.0)], &c);
        }
        s.finish();
        drop(s);
        assert!(saved(&d, Grain::Coarse, "cpu").is_empty(), "not over yet");

        let mut s = d.open(NOW + 180);
        run(&mut s, NOW + 180..NOW + 620, 40.0);
        s.finish();
        let cpu = saved(&d, Grain::Coarse, "cpu");
        // 12 records, one of them higher by 8 on average, and 12 more after the gap.
        let first = (12.0 * 20.0 + 8.0 + 12.0 * 40.0) / 24.0;
        assert_eq!(cpu.iter().map(|r| r.0 - NOW).collect::<Vec<_>>(), [0, 300]);
        assert!((cpu[0].1 - first).abs() < 0.001 && cpu[0].2 == 100.0, "{cpu:?}");
        assert_eq!((cpu[1].1, cpu[1].2), (40.0, 40.0));
        assert_eq!(saved(&d, Grain::Coarse, "gpu/fan"), [(NOW, 30.0, 30.0)]);
        let (t, causes) = s.peak(0, Grain::Coarse, NOW, NOW + 600).unwrap();
        assert_eq!((t, s.name(causes[0][0].0)), (NOW, "game"));

        // And once more without anything new, which must not add them again.
        drop(s);
        let mut s = d.open(NOW + 700);
        let year = known(&line(&mut s, "cpu", &window(YEAR, NOW + 700)));
        assert_eq!(year.len(), 1);
        assert_eq!(year[0].1, 100.0);
        s.finish();
        assert_eq!(saved(&d, Grain::Coarse, "cpu"), cpu);
    }

    #[test]
    fn a_week_from_an_older_version_is_summed_up() {
        let d = Dir::new("older");
        let mut s = d.open(NOW);
        run(&mut s, NOW..NOW + 3000, 10.0);
        s.finish();
        drop(s);
        for s in series(Grain::Coarse) {
            let _ = std::fs::remove_file(s.path(&d.0, NOW / s.seconds));
        }
        // It started days later. Nothing has to be measured for this.
        let mut s = d.open(NOW + 3 * DAY_S);
        s.load(true);
        let cpu = saved(&d, Grain::Coarse, "cpu");
        assert_eq!(cpu.len(), 10);
        assert!(cpu.iter().all(|r| (r.1, r.2) == (10.0, 10.0)));
    }

    #[test]
    fn a_zoom_reads_both_files_and_memory() {
        let d = Dir::new("zoom");
        let mut s = d.open(NOW);
        let clock = s.key("clock");
        for t in NOW..NOW + 700 {
            s.push(t, &values((t - NOW) as f32), &[(clock, 4.0)], &Causes::default());
        }
        // The last minute isn't saved yet.
        let w = Window { from: NOW + 600, slot_s: 20, slots: 5, grain: Grain::Fine };
        s.zoom(&w);
        let cpu = line(&mut s, "cpu", &w);
        assert_eq!(cpu[..4].iter().map(|v| v.1).collect::<Vec<_>>(), [619., 639., 659., 679.]);
        assert_eq!(cpu[0].0, 609.5);
        assert!(line(&mut s, "clock", &w)[..4].iter().all(|v| *v == (4.0, 4.0)));
        // The five minutes that are still going on are on screen as well.
        let w = Window { from: NOW, slot_s: 300, slots: 4, grain: Grain::Coarse };
        s.zoom(&w);
        let cpu = line(&mut s, "cpu", &w);
        assert_eq!([cpu[0].1, cpu[1].1, cpu[2].1], [299.0, 599.0, 689.0]);
        assert!(cpu[3].0.is_nan());
        s.unzoom();
        assert!(!known(&line(&mut s, "cpu", &window(HOUR, NOW + 700))).is_empty());
    }
}
