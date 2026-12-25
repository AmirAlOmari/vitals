//! Past alerts, one JSON line each in `alerts.jsonl`.

use super::recorder::Recorder;
use serde_json::{Value, json};
use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use vitals_core::alerts::{Alert, KEEP, PastAlert};
use vitals_core::ports::AlertLog;
use vitals_core::timeline::Chart;

pub struct AlertFile {
    dir: PathBuf,
    recorder: Recorder,
}

const CHARTS: [(Chart, &str); 8] = [
    (Chart::Cpu, "cpu"),
    (Chart::Mem, "memory"),
    (Chart::Gpu, "gpu"),
    (Chart::Vram, "vram"),
    (Chart::Disk, "disk"),
    (Chart::Net, "network"),
    (Chart::Lm, "lm"),
    (Chart::Temps, "temperatures"),
];

impl AlertFile {
    pub fn new(dir: PathBuf, recorder: Recorder) -> Self {
        Self { dir, recorder }
    }

    fn file(&self) -> PathBuf {
        self.dir.join("alerts.jsonl")
    }
}

impl AlertLog for AlertFile {
    /// Damaged lines are skipped.
    fn load(&self) -> Vec<PastAlert> {
        let bytes = std::fs::read(self.file()).unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes);
        let mut out: Vec<PastAlert> =
            text.lines().filter_map(|l| from_json(&serde_json::from_str(l).ok()?)).collect();
        out.drain(..out.len().saturating_sub(KEEP));
        if text.lines().count() > 2 * KEEP && self.recorder.is_us() {
            let short: String = out.iter().map(to_line).collect();
            let temp = self.dir.join("alerts.jsonl.new");
            if std::fs::write(&temp, short).is_ok() {
                let _ = std::fs::rename(temp, self.file());
            }
        }
        out
    }

    fn append(&self, alert: &PastAlert) -> std::io::Result<()> {
        if !self.recorder.is_us() {
            return Ok(());
        }
        std::fs::create_dir_all(&self.dir)?;
        let mut file = OpenOptions::new().create(true).read(true).append(true).open(self.file())?;
        let mut line = to_line(alert);
        // A crash or a full drive may have cut off the last line. This one must not join it.
        let mut last = *b"\n";
        if file.metadata()?.len() > 0 {
            file.seek(SeekFrom::End(-1))?;
            file.read_exact(&mut last)?;
        }
        if last != *b"\n" {
            line.insert(0, '\n');
        }
        file.write_all(line.as_bytes())
    }
}

fn to_line(p: &PastAlert) -> String {
    let a = &p.alert;
    let chart = CHARTS.iter().find(|c| Some(c.0) == a.chart).map(|c| c.1);
    let v = json!({
        "t": p.at.round(), "title": a.title, "body": a.body, "chart": chart, "number": a.key,
    });
    format!("{v}\n")
}

fn from_json(v: &Value) -> Option<PastAlert> {
    let alert = Alert {
        title: v["title"].as_str()?.into(),
        body: v["body"].as_str()?.into(),
        chart: CHARTS.iter().find(|c| v["chart"] == c.1).map(|c| c.0),
        key: v["number"].as_str().map(String::from),
    };
    Some(PastAlert { at: v["t"].as_f64()?, alert })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::testing::Dir;

    #[test]
    fn alerts_survive_a_restart_and_bad_lines() {
        let d = Dir::new("alerts");
        let log = |d: &Dir| AlertFile::new(d.0.clone(), Recorder::new(d.0.clone()));
        let alert = |at: usize, chart, key: Option<&str>| PastAlert {
            at: at as f64,
            alert: Alert {
                title: "A \"hot\" drive".into(),
                body: "80 °C\nnow".into(),
                chart,
                key: key.map(String::from),
            },
        };
        let first = log(&d);
        assert!(first.load().is_empty());
        let mut all: Vec<_> = CHARTS.iter().map(|c| alert(5, Some(c.0), Some("temp/X"))).collect();
        all.push(alert(6, None, None));
        first.append(&all[0]).unwrap();
        let mut file = OpenOptions::new().append(true).open(first.file()).unwrap();
        file.write_all(b"{\"t\":1}\n\xff\n\n{\"t\":1,\"tit").unwrap();
        all[1..].iter().for_each(|a| first.append(a).unwrap());
        // The second copy sees the same, and must not write it again.
        let second = log(&d);
        second.append(&all[0]).unwrap();
        assert_eq!(second.load(), all);

        (0..2 * KEEP).for_each(|i| first.append(&alert(i, None, None)).unwrap());
        assert_eq!(first.load().len(), KEEP);
        assert_eq!(std::fs::read_to_string(first.file()).unwrap().lines().count(), KEEP);
    }
}
