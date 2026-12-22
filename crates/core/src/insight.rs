//! What is worth showing about language models, in words and numbers.

use crate::format::{bytes, duration, gb, length_range, ratio, thousands};
use crate::lm::{Link, Model, Phase, State};
use crate::model::Proc;
use crate::now;
use crate::requests::{Request, Summary, compare, model_key};

/// How a message is meant. Each user interface has its own colours for these.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tone {
    Quiet,
    Busy,
    Good,
    Warn,
    Bad,
}

pub const OFFLINE: &str = "The local server isn't running. Start it in LM Studio under Developer, or run: lms server start";

impl State {
    /// The model that is working, or else the first one loaded.
    pub fn main_model(&self) -> Option<&Model> {
        self.models.iter().find(|m| m.phase != Phase::Idle).or(self.models.first())
    }

    pub fn status(&self) -> (Tone, String) {
        let (tone, text) = match (&self.link, self.main_model().map(|m| &m.phase)) {
            (Link::Connecting, _) => (Tone::Quiet, "Connecting"),
            (Link::Offline, _) => (Tone::Quiet, "Offline"),
            (_, None) => (Tone::Quiet, "No model loaded"),
            (_, Some(Phase::Idle)) => (Tone::Quiet, "Idle"),
            (_, Some(Phase::Prompt)) => match self.live.progress {
                Some(p) if p > 0.0 => {
                    return (Tone::Busy, format!("Reading prompt {:.0}%", p * 100.0));
                }
                _ => (Tone::Busy, "Reading prompt"),
            },
            (_, Some(Phase::Generating)) => (Tone::Good, "Generating"),
        };
        (tone, text.into())
    }

    /// What to say instead when no model is loaded.
    pub fn nothing_loaded(&self) -> String {
        let (n, size) = self.library;
        format!("{n} models on disk, using {}.", gb(size))
    }

    /// Size, format and what else there is to know at a glance.
    pub fn about(&self, m: &Model) -> String {
        let mut about: Vec<String> =
            [&m.params, &m.quant].into_iter().filter(|s| !s.is_empty()).cloned().collect();
        about.push(gb(m.size));
        if m.phase == Phase::Idle {
            about.extend(m.unload_at.map(|t| {
                format!("unloads in {}", duration((t as f64 / 1000.0 - now()).max(0.0) as u64))
            }));
        }
        if m.queued > 0 {
            about.push(format!("{} queued", m.queued));
        }
        if self.models.len() > 1 {
            about.push(format!("+{} more loaded", self.models.len() - 1));
        }
        about.join("  ·  ")
    }

    /// Finished requests of a model, newest first.
    fn requests_of<'a>(&'a self, m: &'a Model) -> impl Iterator<Item = &'a Request> {
        self.requests.iter().rev().filter(|r| model_key(&r.model) == model_key(&m.id))
    }

    /// Label, value and unit, most important first.
    pub fn stats(&self, m: &Model) -> [(&'static str, String, &'static str); 5] {
        let last = self.requests_of(m).next();
        let dash = || "–".to_string();
        let speed = self.live.tps.or(last.map(|r| r.tps));
        let read = self.live.prompt_tps.or(last.map(|r| r.prompt_tps));
        let first = last.map(|r| format!("{:.2}", r.prompt_ms / 1000.0));
        [
            ("Speed", speed.map_or_else(dash, |t| format!("{t:.1}")), "tok/s"),
            ("Prompt speed", read.map_or_else(dash, |t| thousands(t as u64)), "tok/s"),
            ("First token", first.unwrap_or_else(dash), "s"),
            ("Requests", self.total_requests.to_string(), ""),
            ("Tokens written", thousands(self.total_tokens), ""),
        ]
    }

    /// Reply speeds of the latest `n` requests, oldest first.
    pub fn speeds(&self, m: &Model, n: usize) -> Vec<f32> {
        let mut v: Vec<f32> = self.requests_of(m).take(n).map(|r| r.tps).collect();
        v.reverse();
        v
    }

    /// How full the context is, from 0 to 1, and in words.
    pub fn context(&self, m: &Model) -> (f32, String) {
        match self.context_used.get(&m.id) {
            Some(&u) => {
                (ratio(u, m.context), format!("{} / {}", thousands(u), thousands(m.context)))
            }
            None => (0.0, format!("{} max", thousands(m.context))),
        }
    }

    /// The one thing most worth knowing about the model right now. `usage` is LM Studio's.
    pub fn note(&self, m: &Model, usage: &Proc) -> Option<(Tone, String)> {
        if let Some(e) = &self.stream_error {
            return Some((Tone::Warn, format!("Token stats unavailable: {e}")));
        }
        let fill = self.context(m).0;
        if fill > CONTEXT_FULL {
            return Some((Tone::Warn, format!("Context is {:.0}% full.", fill * 100.0)));
        }
        // Windows moves GPU allocations here when VRAM runs out.
        if usage.shared_gpu > 512 * 1024 * 1024 {
            let text = format!(
                "{} of LM Studio's GPU memory is in system RAM instead of VRAM, which is slower.",
                gb(usage.shared_gpu)
            );
            return Some((Tone::Warn, text));
        }
        let best = self.requests_of(m).take(40).map(|r| r.tps).fold(0.0, f32::max);
        if let Some(r) = self.requests_of(m).next().filter(|r| r.tps > 0.0 && r.tps < best * 0.5) {
            let text = format!(
                "The last reply ran at {:.0} tok/s; the best recently was {best:.0}.",
                r.tps
            );
            return Some((Tone::Warn, text));
        }
        (!self.engine.is_empty()).then(|| (Tone::Quiet, format!("Engine: {}", self.engine)))
    }

    /// The name of a model as LM Studio shows it, or its key.
    pub fn model_name(&self, key: &str) -> String {
        let found = self.catalog.iter().find(|e| e.key == key).map(|e| e.name.clone());
        found.filter(|n| !n.is_empty()).unwrap_or_else(|| key.to_string())
    }

    /// All models on disk or with requests, the fastest first. Or why there are none.
    pub fn model_lines(&self) -> Result<Vec<ModelLine>, String> {
        let stats = compare(&self.requests);
        let line = |key: &str, about: String, instance: Option<&String>, on_disk: bool| ModelLine {
            key: key.into(),
            name: self.model_name(key),
            about,
            stats: stats.iter().find(|s| s.model == key).cloned(),
            instance: instance.cloned(),
            busy: instance.is_some_and(|i| {
                let working = |m: &Model| m.phase != Phase::Idle || m.queued > 0;
                self.models.iter().any(|m| &m.id == i && working(m))
            }),
            on_disk,
        };
        let mut lines: Vec<ModelLine> = Vec::new();
        for e in &self.catalog {
            let mut about = vec![e.quant.clone(), bytes(e.size as f64)];
            about.retain(|s| !s.is_empty());
            match e.instances.len() {
                0 => {}
                1 => about.push("loaded".into()),
                n => about.push(format!("{n} copies loaded")),
            }
            lines.push(line(&e.key, about.join("  ·  "), e.instances.last(), true));
        }
        // Without a catalog there is no telling what is on disk.
        let gone = if self.catalog.is_empty() { "" } else { "no longer on disk" };
        for s in stats.iter().filter(|s| self.catalog.iter().all(|e| e.key != s.model)) {
            lines.push(line(&s.model, gone.into(), None, false));
        }
        if lines.is_empty() {
            return Err(match (&self.link, &self.catalog_error) {
                (Link::Offline | Link::Connecting, _) => {
                    "LM Studio's local server isn't running.".into()
                }
                (_, Some(e)) => format!("Can't list the models. {e}."),
                _ => "No models on disk.".to_string(),
            });
        }
        let speed = |l: &ModelLine| l.stats.as_ref().and_then(|s| s.tps).unwrap_or(-1.0);
        // Loaded models stay in place: a row that jumps could put another one under the pointer.
        lines.sort_by(|a, b| b.on_disk.cmp(&a.on_disk).then(speed(b).total_cmp(&speed(a))));
        Ok(lines)
    }

    /// Reply speeds by prompt length. `wanted` picks out a model, otherwise it's the latest.
    pub fn speed_by_length(&self, wanted: Option<&str>) -> Option<SpeedByLength> {
        let usable = |r: &&Request| r.length > 0 && r.tokens >= 10;
        let mut requests: Vec<Request> = self.requests.iter().filter(usable).cloned().collect();
        let latest = model_key(&requests.last()?.model).to_string();
        let mut models: Vec<String> = Vec::new();
        for r in requests.iter().rev() {
            let key = model_key(&r.model);
            if models.iter().all(|m| m != key) {
                models.push(key.into());
            }
        }
        let chosen = wanted.filter(|f| models.iter().any(|m| m == f));
        let focus = chosen.map_or(latest, String::from);
        // Drawn in this order, so that the chosen model goes on top.
        requests.sort_by_key(|r| model_key(&r.model) == focus);
        let powers = length_range(requests.iter().map(|r| r.length));
        Some(SpeedByLength { models, focus, requests, powers })
    }
}

/// From here on it is worth a warning.
pub const CONTEXT_FULL: f32 = 0.85;

/// A model in the comparison.
pub struct ModelLine {
    pub key: String,
    pub name: String,
    pub about: String,
    pub stats: Option<Summary>,
    /// The loaded copy to unload, or none when it could be loaded.
    pub instance: Option<String>,
    /// Whether that copy is answering someone.
    pub busy: bool,
    pub on_disk: bool,
}

pub struct SpeedByLength {
    /// Most recently used first.
    pub models: Vec<String>,
    pub focus: String,
    pub requests: Vec<Request>,
    /// The axis runs between these two powers of two.
    pub powers: (u32, u32),
}

impl SpeedByLength {
    /// Where a request sits on the axis, from 0 to 1.
    pub fn x(&self, r: &Request) -> f32 {
        let (lo, hi) = self.powers;
        ((r.length as f32).log2() - lo as f32) / (hi - lo) as f32
    }

    pub fn focused(&self, r: &Request) -> bool {
        model_key(&r.model) == self.focus
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lm::Entry;
    use std::sync::Arc;

    fn state() -> State {
        let request = |model: &str, tps| Request {
            model: model.into(),
            length: 1000,
            tokens: 50,
            tps,
            ..Default::default()
        };
        let entry = |key: &str, copies: &[&str]| Entry {
            key: key.into(),
            instances: copies.iter().map(|c| c.to_string()).collect(),
            ..Default::default()
        };
        State {
            link: Link::Online,
            catalog: vec![entry("slow", &["slow"]), entry("fast", &[]), entry("new", &[])],
            requests: Arc::new(vec![
                request("fast", 90.0),
                request("gone", 200.0),
                request("slow", 40.0),
                request("slow", 10.0),
            ]),
            models: vec![Model { id: "slow".into(), queued: 1, ..Default::default() }],
            ..Default::default()
        }
    }

    #[test]
    fn lists_models_by_speed_with_missing_ones_last() {
        let lines = state().model_lines().ok().unwrap();
        let keys: Vec<_> = lines.iter().map(|l| l.key.as_str()).collect();
        assert_eq!(keys, ["fast", "slow", "new", "gone"]);
        assert!(lines[1].busy && !lines[0].busy && !lines[3].on_disk);
        assert!(State::default().model_lines().is_err());
    }

    #[test]
    fn says_when_a_reply_was_slow() {
        let s = state();
        let (tone, text) = s.note(&s.models[0], &Proc::default()).unwrap();
        assert_eq!(tone, Tone::Warn);
        assert!(text.contains("10 tok/s") && text.contains("40"), "{text}");
        assert_eq!(s.stats(&s.models[0])[0].1, "10.0");
    }

    #[test]
    fn puts_the_chosen_model_on_top() {
        let s = state().speed_by_length(Some("fast")).unwrap();
        assert_eq!(s.models, ["slow", "gone", "fast"]);
        assert!(s.focused(s.requests.last().unwrap()));
        assert_eq!(state().speed_by_length(Some("unknown")).unwrap().focus, "slow");
    }
}
