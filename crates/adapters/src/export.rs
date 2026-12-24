//! The history as a table, for spreadsheets and scripts.

use std::collections::{BTreeMap, HashMap};
use std::io::{self, Write};
use vitals_core::history::{DAY_S, Grain, MAIN, Pair};
use vitals_core::metrics::{Metric, Unit};
use vitals_core::ports::{HistoryLog, Item};

/// The lengths of time there are, with the records they are made of.
pub const RANGES: [(&str, Grain, u32); 5] = [
    ("1h", Grain::Fine, 3600),
    ("24h", Grain::Fine, DAY_S),
    ("7d", Grain::Fine, 7 * DAY_S),
    ("30d", Grain::Coarse, 30 * DAY_S),
    ("1y", Grain::Coarse, 365 * DAY_S),
];

/// What the busiest programs are known for, in the order of [`vitals_core::history::Causes`].
const BUSIEST: [&str; 5] = ["cpu", "memory", "gpu", "vram", "read and write"];

#[derive(Default)]
struct Row {
    values: Vec<Pair>,
    busiest: [u16; BUSIEST.len()],
}

fn unit(key: &str) -> Unit {
    match MAIN.iter().position(|k| *k == key) {
        Some(0..4) => Unit::Percent,
        Some(_) => Unit::Rate(0.0),
        None => Metric::of(key, "").unit,
    }
}

/// Writes one line per record between two times, and returns how many there were.
pub fn csv(
    log: &dyn HistoryLog,
    grain: Grain,
    from: u32,
    to: u32,
    out: &mut dyn Write,
) -> io::Result<usize> {
    let mut keys: Vec<String> = Vec::new();
    let mut places: HashMap<String, usize> = HashMap::new();
    let mut rows: BTreeMap<u32, Row> = BTreeMap::new();
    let mut ids = Vec::new();
    log.reader().read(grain, from, to, &mut |item| match item {
        Item::Keys(now) => {
            ids.clear();
            for key in now {
                ids.push(*places.entry(key.clone()).or_insert_with(|| {
                    keys.push(key.clone());
                    keys.len() - 1
                }));
            }
        }
        Item::Values(t, values, causes) => {
            let row = rows.entry(t).or_default();
            row.values.resize(keys.len().max(row.values.len()), (f32::NAN, f32::NAN));
            ids.iter().zip(values).for_each(|(id, v)| row.values[*id] = *v);
            if let Some(causes) = causes {
                row.busiest = causes.map(|group| group[0].0);
            }
        }
    });

    let mut line = String::from("time (UTC)");
    for key in &keys {
        let unit = match unit(key).name() {
            "" => String::new(),
            unit => format!(" ({unit})"),
        };
        for name in [format!("{key}{unit}"), format!("{key} peak{unit}")] {
            line += ",";
            line += &quoted(&name);
        }
    }
    for what in BUSIEST {
        line += &format!(",busiest by {what}");
    }
    writeln!(out, "{line}")?;
    let units: Vec<Unit> = keys.iter().map(|k| unit(k)).collect();
    let names = log.names();
    for (t, row) in &rows {
        line = time(*t);
        for (i, unit) in units.iter().enumerate() {
            let (average, peak) = row.values.get(i).copied().unwrap_or((f32::NAN, f32::NAN));
            for v in [average, peak] {
                line += ",";
                if v.is_finite() {
                    line += &match unit {
                        Unit::Bytes | Unit::Rate(_) => format!("{v:.0}"),
                        _ => format!("{v:.2}"),
                    };
                }
            }
        }
        for id in row.busiest {
            line += ",";
            line += &quoted(names.get(id as usize).map_or("", String::as_str));
        }
        writeln!(out, "{line}")?;
    }
    Ok(rows.len())
}

fn quoted(text: &str) -> String {
    if text.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.into()
    }
}

/// Like "2026-12-24 10:47:56", which spreadsheets recognise.
fn time(unix: u32) -> String {
    // Counts in years that begin in March, so that leap days come last.
    let days = (unix / DAY_S) as i64 + 719_468;
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let (d, m) = (day - (153 * month + 2) / 5 + 1, if month < 10 { month + 3 } else { month - 9 });
    let y = year + era * 400 + (m <= 2) as i64;
    let s = unix % DAY_S;
    format!("{y}-{m:02}-{d:02} {:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::testing::*;
    use vitals_core::history::{Causes, top};

    #[test]
    fn times() {
        assert_eq!(time(0), "1970-01-01 00:00:00");
        assert_eq!(time(951_782_400), "2000-02-29 00:00:00");
        assert_eq!(time(1_798_109_276), "2026-12-24 10:47:56");
        assert_eq!(time(1_798_675_200), "2026-12-31 00:00:00");
        assert_eq!(time(1_798_761_600), "2027-01-01 00:00:00");
    }

    #[test]
    fn one_line_per_record_with_every_number() {
        let d = Dir::new("export");
        let mut s = d.open(NOW);
        let game = s.intern("a \"game\", modded");
        let main = [10.0, 50.0, f32::NAN, f32::NAN, 1000.4, 2.0, 3.0, 4.0];
        for t in NOW..NOW + 30 {
            // The second number only turns up later.
            let mut more = vec![(s.key("temp/CPU, hot"), 61.0)];
            if t >= NOW + 10 {
                more.push((s.key("threads"), 9.0));
            }
            let mut c = Causes::default();
            c[0] = top([(game, 9.0)].into_iter());
            s.push(t, &main, &more, &c);
        }
        s.finish();
        let mut out = Vec::new();
        let n = csv(&d.files(), Grain::Fine, NOW, NOW + 20, &mut out).unwrap();
        let out = String::from_utf8(out).unwrap();
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!((n, lines.len()), (2, 3), "{out}");
        assert!(lines[0].starts_with("time (UTC),cpu (%),cpu peak (%),memory (%)"));
        assert!(lines[0].contains(",read (bytes/s),"));
        assert!(lines[0].contains(",\"temp/CPU, hot (C)\",\"temp/CPU, hot peak (C)\",threads,"));
        assert!(lines[1].contains(" 02:00:00,10.00,10.00,50.00,50.00,,,,,1000,1000,2,2,"));
        assert!(lines[1].contains(",61.00,61.00,,,\"a \"\"game\"\", modded\",,,,"), "{out}");
        assert!(lines[2].contains(",61.00,61.00,9.00,9.00,\"a"), "{out}");
    }
}
