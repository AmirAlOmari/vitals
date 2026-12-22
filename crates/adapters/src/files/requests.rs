//! Finished requests, one JSON line each in `requests.jsonl`.
//!
//! Only sizes, speeds, times and model names are stored, never any text.

use super::recorder::Recorder;
use serde_json::{Value, json};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use vitals_core::ports::RequestLog;
use vitals_core::requests::{KEEP, Request, per_second};

#[derive(Clone)]
pub struct RequestFile {
    dir: PathBuf,
    recorder: Recorder,
}

impl RequestFile {
    pub fn new(dir: PathBuf, recorder: Recorder) -> Self {
        Self { dir, recorder }
    }

    fn file(&self) -> PathBuf {
        self.dir.join("requests.jsonl")
    }
}

impl RequestLog for RequestFile {
    /// The most recent requests, oldest first. Damaged lines are skipped.
    fn load(&self) -> Vec<Request> {
        let bytes = std::fs::read(self.file()).unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes);
        let mut out: Vec<Request> =
            text.lines().filter_map(|l| from_json(&serde_json::from_str(l).ok()?)).collect();
        out.drain(..out.len().saturating_sub(KEEP));
        if text.lines().count() > 2 * KEEP && self.recorder.is_us() {
            let short: String = out.iter().map(|r| to_line(r)).collect();
            let temp = self.dir.join("requests.jsonl.new");
            if std::fs::write(&temp, short).is_ok() {
                let _ = std::fs::rename(temp, self.file());
            }
        }
        out
    }

    fn append(&self, requests: &[Request]) -> std::io::Result<()> {
        // Another copy of Vitals sees the same requests.
        if !self.recorder.is_us() {
            return Ok(());
        }
        std::fs::create_dir_all(&self.dir)?;
        let text: String = requests.iter().map(to_line).collect();
        OpenOptions::new().create(true).append(true).open(self.file())?.write_all(text.as_bytes())
    }
}

fn to_line(r: &Request) -> String {
    let v = json!({
        "t": (r.at * 10.0).round() / 10.0, "model": r.model, "length": r.length,
        "read": r.prompt_tokens, "read_ms": r.prompt_ms, "wrote": r.tokens, "tps": r.tps,
    });
    format!("{v}\n")
}

fn from_json(v: &Value) -> Option<Request> {
    let read = v["read"].as_u64()?;
    let read_ms = v["read_ms"].as_f64()? as f32;
    Some(Request {
        model: v["model"].as_str()?.into(),
        at: v["t"].as_f64()?,
        prompt_tokens: read,
        prompt_tps: per_second(read, read_ms),
        prompt_ms: read_ms,
        length: v["length"].as_u64()?,
        tokens: v["wrote"].as_u64()?,
        tps: v["tps"].as_f64()? as f32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(model: &str, at: f64, tps: f32) -> Request {
        Request {
            model: model.into(),
            at,
            prompt_tokens: 1000,
            prompt_tps: 2000.0,
            prompt_ms: 500.0,
            length: 4000,
            tokens: 100,
            tps,
        }
    }

    #[test]
    fn requests_survive_a_restart_and_bad_lines() {
        let dir = std::env::temp_dir().join(format!("vitals-test-requests-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let log = RequestFile::new(dir.clone(), Recorder::new(dir.clone()));
        assert!(log.load().is_empty());
        let r = [request("a", 5.5, 20.5), request("b", 6.5, 30.0)];
        log.append(&r[..1]).unwrap();
        OpenOptions::new()
            .append(true)
            .open(log.file())
            .unwrap()
            .write_all(b"{\"t\":1\n\xff\n")
            .unwrap();
        log.append(&r[1..]).unwrap();
        assert_eq!(log.load(), r);

        let many: Vec<_> = (0..2 * KEEP).map(|i| request("c", i as f64, 1.0)).collect();
        log.append(&many).unwrap();
        assert_eq!(log.load(), many[KEEP..]);
        assert_eq!(std::fs::read_to_string(log.file()).unwrap().lines().count(), KEEP);
        drop(log);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
