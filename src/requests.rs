//! Finished LM Studio requests, kept in a file so models can be compared over time.
//!
//! Only sizes, speeds, times and model names are stored, never any text.

use serde_json::{Value, json};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Request {
    pub model: String,
    /// Unix seconds.
    pub at: f64,
    /// Prompt tokens that had to be read, so without the cached ones.
    pub prompt_tokens: u64,
    pub prompt_tps: f32,
    pub prompt_ms: f32,
    /// All prompt tokens, cached ones included. 0 until the request has finished.
    pub length: u64,
    pub tokens: u64,
    pub tps: f32,
}

pub const KEEP: usize = 2000;

fn file(dir: &Path) -> PathBuf {
    dir.join("requests.jsonl")
}

/// The most recent requests, oldest first. Damaged lines are skipped.
pub fn load(dir: &Path) -> Vec<Request> {
    let bytes = std::fs::read(file(dir)).unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    let mut out: Vec<Request> =
        text.lines().filter_map(|l| from_json(&serde_json::from_str(l).ok()?)).collect();
    out.drain(..out.len().saturating_sub(KEEP));
    if text.lines().count() > 2 * KEEP {
        let short: String = out.iter().map(|r| to_line(r)).collect();
        let temp = dir.join("requests.jsonl.new");
        if std::fs::write(&temp, short).is_ok() {
            let _ = std::fs::rename(temp, file(dir));
        }
    }
    out
}

pub fn append(dir: &Path, requests: &[Request]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let text: String = requests.iter().map(to_line).collect();
    OpenOptions::new().create(true).append(true).open(file(dir))?.write_all(text.as_bytes())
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

pub fn per_second(tokens: u64, ms: f32) -> f32 {
    if ms > 0.0 { tokens as f32 * 1000.0 / ms } else { 0.0 }
}

/// The model a loaded copy belongs to: LM Studio names a second copy `model:2`.
pub fn model_key(instance: &str) -> &str {
    match instance.rsplit_once(':') {
        Some((key, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => key,
        _ => instance,
    }
}

/// How a model has done across its requests.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub model: String,
    pub requests: usize,
    /// Medians, which a few odd requests can't skew.
    pub tps: Option<f32>,
    pub prompt_tps: Option<f32>,
}

pub fn compare(requests: &[Request]) -> Vec<Summary> {
    let mut models: Vec<&str> = requests.iter().map(|r| model_key(&r.model)).collect();
    models.sort();
    models.dedup();
    let summary = |model: &str| {
        let own = || requests.iter().filter(|r| model_key(&r.model) == model);
        Summary {
            model: model.into(),
            requests: own().count(),
            // Very short replies and prompts mostly measure start-up time.
            tps: median(own().filter(|r| r.tokens >= 10).map(|r| r.tps).collect()),
            prompt_tps: median(own().filter(|r| r.prompt_tokens >= 200).map(|r| r.prompt_tps).collect()),
        }
    };
    models.into_iter().map(summary).collect()
}

fn median(mut v: Vec<f32>) -> Option<f32> {
    v.sort_by(f32::total_cmp);
    let mid = v.len() / 2;
    match v.len() {
        0 => None,
        n if n % 2 == 1 => Some(v[mid]),
        _ => Some((v[mid - 1] + v[mid]) / 2.0),
    }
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
        assert!(load(&dir).is_empty());
        let r = [request("a", 5.5, 20.5), request("b", 6.5, 30.0)];
        append(&dir, &r[..1]).unwrap();
        OpenOptions::new().append(true).open(file(&dir)).unwrap().write_all(b"{\"t\":1\n\xff\n").unwrap();
        append(&dir, &r[1..]).unwrap();
        assert_eq!(load(&dir), r);

        let many: Vec<_> = (0..2 * KEEP).map(|i| request("c", i as f64, 1.0)).collect();
        append(&dir, &many).unwrap();
        assert_eq!(load(&dir), many[KEEP..]);
        assert_eq!(std::fs::read_to_string(file(&dir)).unwrap().lines().count(), KEEP);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn compares_models_by_median() {
        let mut r = vec![request("a", 1.0, 10.0), request("a:2", 2.0, 20.0), request("a", 3.0, 90.0)];
        r.push(Request { tokens: 2, prompt_tokens: 5, ..request("b", 4.0, 500.0) });
        let s = compare(&r);
        assert_eq!((s[0].model.as_str(), s[0].requests, s[0].tps), ("a", 3, Some(20.0)));
        assert_eq!((s[1].model.as_str(), s[1].requests, s[1].tps, s[1].prompt_tps), ("b", 1, None, None));
        assert_eq!(model_key("qwen:14b"), "qwen:14b");
    }
}
