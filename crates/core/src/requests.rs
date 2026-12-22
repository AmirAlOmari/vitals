//! Finished language model requests, and comparing models by them.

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

/// How many are remembered.
pub const KEEP: usize = 2000;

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
            prompt_tps: median(
                own().filter(|r| r.prompt_tokens >= 200).map(|r| r.prompt_tps).collect(),
            ),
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
    fn compares_models_by_median() {
        let mut r =
            vec![request("a", 1.0, 10.0), request("a:2", 2.0, 20.0), request("a", 3.0, 90.0)];
        r.push(Request { tokens: 2, prompt_tokens: 5, ..request("b", 4.0, 500.0) });
        let s = compare(&r);
        assert_eq!((s[0].model.as_str(), s[0].requests, s[0].tps), ("a", 3, Some(20.0)));
        assert_eq!(
            (s[1].model.as_str(), s[1].requests, s[1].tps, s[1].prompt_tps),
            ("b", 1, None, None)
        );
        assert_eq!(model_key("qwen:14b"), "qwen:14b");
    }
}
