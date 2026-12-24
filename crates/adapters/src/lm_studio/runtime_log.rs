//! Token speeds from the llama.cpp log lines that LM Studio passes on.

use serde_json::Value;
use std::sync::Arc;
use vitals_core::lm::{Live, State};
use vitals_core::now;
use vitals_core::requests::{KEEP, Request, per_second};

/// Applies one event and returns the requests it finished.
pub fn on_event(s: &mut State, event: &Value) -> Vec<Request> {
    let mut done = Vec::new();
    let d = &event["data"];
    if d["type"] != "runtime.log" {
        return done;
    }
    let model = d["modelIdentifier"].as_str().unwrap_or_default();
    if let (Some(n), Some(v)) = (d["engineName"].as_str(), d["engineVersion"].as_str()) {
        let engine = format!("{} {v}", n.replace("-win-x86_64", "").replace("-avx2", ""));
        if s.engine != engine {
            s.engine = engine;
        }
    }
    for line in d["message"].as_str().unwrap_or_default().lines() {
        done.extend(on_line(s, model, line));
    }
    done
}

/// Parses one llama.cpp runtime log line. Unknown lines are ignored, so a format change in a
/// future engine costs the token stats and nothing else.
fn on_line(s: &mut State, model: &str, line: &str) -> Option<Request> {
    let mut done = None;
    if line.contains("launch_slot_") {
        s.live = Live { progress: Some(0.0), ..Default::default() };
    } else if line.contains("prompt processing, n_tokens") {
        s.live.progress = num(line, "progress =");
        s.live.prompt_tps = line.rsplit('/').next().and_then(|t| num(t, ""));
    } else if line.contains("tg_3s =") {
        s.live.progress = None;
        s.live.tps = num(line, "tg_3s =");
        s.live.tokens = num(line, "n_gen =").unwrap_or(0.0) as u64;
    } else if line.contains("prompt eval time =") {
        if let Some((ms, tokens)) = timing(line) {
            let list = Arc::make_mut(&mut s.requests);
            list.push(Request {
                model: model.into(),
                at: now(),
                prompt_tokens: tokens,
                prompt_tps: per_second(tokens, ms),
                prompt_ms: ms,
                length: 0,
                tokens: 0,
                tps: 0.0,
            });
            if list.len() > KEEP {
                list.remove(0);
            }
            s.total_requests += 1;
        }
    } else if line.contains("eval time =") {
        // Only the request that was just read. Older ones, from the file too, are complete.
        let last = Arc::make_mut(&mut s.requests).last_mut();
        if let (Some((ms, tokens)), Some(r)) = (timing(line), last.filter(|r| r.length == 0)) {
            r.tokens = tokens;
            r.tps = per_second(tokens, ms);
            s.total_tokens += tokens;
        }
    } else if line.contains("stop processing: n_tokens") {
        if let Some(n) = num(line, "n_tokens =") {
            let n = n as u64;
            s.context_used.insert(model.into(), n);
            let list = Arc::make_mut(&mut s.requests);
            if let Some(r) =
                list.last_mut().filter(|r| r.length == 0 && r.tokens > 0 && r.model == model)
            {
                r.length = n.saturating_sub(r.tokens).max(1);
                done = Some(r.clone());
            }
        }
        s.live = Live::default();
    }
    done
}

/// `... time =  481.68 ms /  28 tokens (...)` -> (481.68, 28)
fn timing(line: &str) -> Option<(f32, u64)> {
    Some((num(line, "time =")?, num(line, "ms /")? as u64))
}

/// The first number after `key`.
fn num(line: &str, key: &str) -> Option<f32> {
    let rest = line[line.find(key)? + key.len()..].trim_start();
    let end = rest.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(rest.len());
    rest[..end].parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // Captured from llama.cpp-win-x86_64-nvidia-cuda12-avx2 2.89.0.
    const RUN: &str = "\
50.44.662.785 I slot launch_slot_: id  0 | task 11248 | processing task, is_child = 0
50.48.198.716 I slot print_timing: id  0 | task 11248 | prompt processing, n_tokens =  12289, progress = 0.63, t =   3.54 s / 3475.96 tokens per second
50.55.558.864 I slot print_timing: id  0 | task 11248 | n_gen =    100, tg =  20.54 t/s, tg_3s =  20.74 t/s
50.58.499.737 I slot print_timing: id  0 | task 11248 | prompt eval time =    6073.91 ms / 19461 tokens (    0.31 ms per token,  3204.03 tokens per second)
50.58.499.743 I slot print_timing: id  0 | task 11248 |        eval time =    7761.24 ms /   120 tokens (   65.22 ms per token,    15.33 tokens per second)
50.58.499.745 I slot print_timing: id  0 | task 11248 |       total time =   13835.15 ms / 19581 tokens
50.58.500.345 I slot      release: id  0 | task 11248 | stop processing: n_tokens = 19586, truncated = 0";

    #[test]
    fn parses_a_full_request() {
        let mut s = State::default();
        let lines: Vec<_> = RUN.lines().collect();
        on_line(&mut s, "m", lines[0]);
        assert_eq!(s.live.progress, Some(0.0));
        on_line(&mut s, "m", lines[1]);
        assert_eq!(s.live.progress, Some(0.63));
        assert_eq!(s.live.prompt_tps, Some(3475.96));
        on_line(&mut s, "m", lines[2]);
        assert_eq!((s.live.progress, s.live.tps, s.live.tokens), (None, Some(20.74), 100));
        let done: Vec<_> = lines[3..].iter().filter_map(|l| on_line(&mut s, "m", l)).collect();
        let r = &s.requests[0];
        assert_eq!((r.prompt_tokens, r.tokens, s.requests.len()), (19461, 120, 1));
        assert!((r.tps - 15.46).abs() < 0.01 && (r.prompt_tps - 3204.03).abs() < 0.1);
        assert_eq!(s.context_used["m"], 19586);
        assert_eq!(r.length, 19466);
        assert_eq!(done, std::slice::from_ref(r));
        on_line(&mut s, "m", lines[4]);
        assert_eq!(s.total_tokens, 120, "a finished request stays as it is");
        assert_eq!((s.total_requests, s.total_tokens), (1, 120));
        assert!(s.live.tps.is_none());
    }

    #[test]
    fn ignores_message_content_and_junk() {
        let mut s = State::default();
        on_event(
            &mut s,
            &json!({"data": {"type": "llm.prediction.output", "output": "eval time = 1 ms / 1 tokens"}}),
        );
        on_event(&mut s, &json!({"nope": 1}));
        on_line(&mut s, "m", "prompt eval time = garbage");
        on_line(&mut s, "m", "eval time = 5.0 ms / 5 tokens");
        assert_eq!((s.requests.len(), s.total_tokens), (0, 0));
    }
}
