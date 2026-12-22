//! LM Studio insights.
//!
//! Three sources, the REST API being in `lm_api`:
//! * The SDK websocket on the local server, for loaded models and whether they are busy.
//! * `lms log stream --source runtime`, for token speeds. LM Studio only allows log access to its
//!   own CLI, and with this source the CLI drops prompt and reply text before we see anything.

use crate::lm_api::{self, Entry};
use crate::requests::{self, KEEP, Request, per_second};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::net::{SocketAddr, TcpStream};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tungstenite::{Message, WebSocket};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::JobObjects::*;

#[derive(Clone, Debug, PartialEq, Default)]
pub enum Link {
    #[default]
    Connecting,
    Online,
    /// The app is closed or its local server is off.
    Offline,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub enum Phase {
    #[default]
    Idle,
    Prompt,
    Generating,
}

#[derive(Clone, Debug, Default)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub quant: String,
    pub params: String,
    pub size: u64,
    pub context: u64,
    pub phase: Phase,
    pub queued: u64,
    /// Unix ms at which LM Studio unloads the model if it stays idle.
    pub unload_at: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct Live {
    /// 0..1 while a prompt is being read.
    pub progress: Option<f32>,
    pub prompt_tps: Option<f32>,
    pub tps: Option<f32>,
    pub tokens: u64,
}

#[derive(Clone, Debug, Default)]
pub struct State {
    pub link: Link,
    pub models: Vec<Model>,
    /// Number of models on disk and their total size.
    pub library: (usize, u64),
    pub catalog: Vec<Entry>,
    pub catalog_error: Option<String>,
    /// Set to read the catalog again at the next chance.
    pub catalog_stale: bool,
    /// The model being loaded (`true`) or unloaded, and what went wrong the last time.
    pub action: Option<(String, bool)>,
    pub action_error: Option<String>,
    pub live: Live,
    /// Shared, because the UI takes a copy of this state for every update.
    pub requests: Arc<Vec<Request>>,
    /// Finished requests that are not in the file yet.
    unsaved: Vec<Request>,
    pub total_requests: u64,
    pub total_tokens: u64,
    /// Tokens held in context after the last request, per model.
    pub context_used: HashMap<String, u64>,
    pub engine: String,
    /// Whether the token-speed stream is attached.
    pub streaming: bool,
    pub stream_error: Option<String>,
}

pub type Shared = Arc<Mutex<State>>;

/// Requests are remembered in `dir`.
pub fn start(stats_enabled: Arc<AtomicBool>, dir: PathBuf) -> Shared {
    let shared: Shared = Arc::default();
    shared.lock().unwrap().requests = Arc::new(requests::load(&dir));
    let s = shared.clone();
    std::thread::Builder::new().name("lm-poll".into()).spawn(move || poll_loop(s)).unwrap();
    let s = shared.clone();
    std::thread::Builder::new()
        .name("lm-stats".into())
        .spawn(move || stats_loop(s, stats_enabled, dir))
        .unwrap();
    shared
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

// ---- model state over the SDK websocket ----

struct Rpc {
    ws: WebSocket<TcpStream>,
    next: u64,
}

type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

impl Rpc {
    fn connect(port: u16, namespace: &str) -> Res<Self> {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        let tcp = TcpStream::connect_timeout(&addr, Duration::from_millis(800))?;
        tcp.set_read_timeout(Some(Duration::from_secs(5)))?;
        tcp.set_nodelay(true)?;
        let (mut ws, _) =
            tungstenite::client(format!("ws://127.0.0.1:{port}/{namespace}"), tcp)
                .map_err(|e| e.to_string())?;
        // Any client may identify itself like this; it grants read access to model state only.
        let id = format!("vitals-{}", std::process::id());
        let hello = json!({"authVersion": 1, "clientIdentifier": id, "clientPasskey": id});
        ws.send(Message::text(hello.to_string()))?;
        let reply: Value = serde_json::from_str(ws.read()?.to_text()?)?;
        if reply["success"] != true {
            return Err("LM Studio refused the connection".into());
        }
        Ok(Self { ws, next: 0 })
    }

    fn call(&mut self, endpoint: &str, parameter: Value) -> Res<Value> {
        let id = self.next;
        self.next += 1;
        let mut msg = json!({"type": "rpcCall", "endpoint": endpoint, "callId": id});
        if !parameter.is_null() {
            msg["parameter"] = parameter;
        }
        self.ws.send(Message::text(msg.to_string()))?;
        loop {
            let Message::Text(t) = self.ws.read()? else { continue };
            let mut v: Value = serde_json::from_str(&t)?;
            if v["callId"] != id {
                continue;
            }
            return match v["type"].as_str() {
                Some("rpcResult") => Ok(v["result"].take()),
                _ => Err(format!("{endpoint} failed").into()),
            };
        }
    }
}

fn port() -> u16 {
    std::env::var("VITALS_LMS_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(1234)
}

/// Loads the model `target`, or unloads the copy `target`. Blocks until that is done, and keeps
/// the outcome in the shared state.
pub fn change(shared: &Shared, model: String, target: &str, load: bool) {
    {
        let mut s = shared.lock().unwrap();
        s.action = Some((model, load));
        s.action_error = None;
    }
    let result = if load { lm_api::load(port(), target) } else { lm_api::unload(port(), target) };
    let catalog = lm_api::models(port());
    let mut s = shared.lock().unwrap();
    s.action = None;
    s.action_error = result.err();
    s.set_catalog(catalog);
}

impl State {
    fn set_catalog(&mut self, list: Result<Vec<Entry>, String>) {
        self.catalog_stale = false;
        match list {
            Ok(list) => {
                self.library = (list.len(), list.iter().map(|m| m.size).sum());
                self.catalog = list;
                self.catalog_error = None;
            }
            Err(e) => {
                self.catalog.clear();
                self.catalog_error = Some(e);
            }
        }
    }
}

fn poll_loop(shared: Shared) {
    let port = port();
    loop {
        let _ = poll_session(port, &shared);
        {
            let mut s = shared.lock().unwrap();
            s.link = Link::Offline;
            s.models.clear();
            s.live = Live::default();
        }
        std::thread::sleep(Duration::from_secs(3));
    }
}

fn poll_session(port: u16, shared: &Shared) -> Res<()> {
    let mut llm = Rpc::connect(port, "llm")?;
    let mut system = Rpc::connect(port, "system")?;
    let mut tick = 0u32;
    loop {
        if tick % 15 == 0 || shared.lock().unwrap().catalog_stale {
            let list = lm_api::models(port);
            shared.lock().unwrap().set_catalog(list);
        }
        // Older versions of LM Studio only have this.
        if tick % 60 == 0 && shared.lock().unwrap().catalog_error.is_some() {
            let list = system.call("listDownloadedModels", Value::Null)?;
            let list = list.as_array().map(Vec::as_slice).unwrap_or_default();
            let bytes = list.iter().filter_map(|m| m["sizeBytes"].as_u64()).sum();
            shared.lock().unwrap().library = (list.len(), bytes);
        }
        let loaded = llm.call("listLoaded", Value::Null)?;
        let mut models = Vec::new();
        for m in loaded.as_array().into_iter().flatten() {
            let id = m["identifier"].as_str().unwrap_or_default().to_string();
            let state = llm.call(
                "getInstanceProcessingState",
                json!({"specifier": {"type": "query", "query": {"identifier": id}},
                       "throwIfNotFound": false}),
            )?;
            let text = |k: &str| m[k].as_str().unwrap_or_default().to_string();
            models.push(Model {
                name: text("displayName"),
                quant: m["quantization"]["name"].as_str().unwrap_or_default().into(),
                params: text("paramsString"),
                size: m["sizeBytes"].as_u64().unwrap_or(0),
                context: m["contextLength"].as_u64().unwrap_or(0),
                phase: match state["status"].as_str() {
                    Some("processingPrompt") => Phase::Prompt,
                    Some("generating") => Phase::Generating,
                    _ => Phase::Idle,
                },
                queued: state["queued"].as_u64().unwrap_or(0),
                unload_at: m["ttlMs"].as_u64().zip(m["lastUsedTime"].as_u64()).map(|(a, b)| a + b),
                id,
            });
        }
        {
            let mut s = shared.lock().unwrap();
            s.link = Link::Online;
            if models.iter().all(|m| m.phase == Phase::Idle) {
                s.live = Live::default();
            }
            s.context_used.retain(|k, _| models.iter().any(|m| &m.id == k));
            // A model that came or went makes the catalog out of date.
            s.catalog_stale |= s.models.len() != models.len();
            s.models = models;
        }
        tick += 1;
        std::thread::sleep(Duration::from_millis(1000));
    }
}

// ---- token speeds from the CLI's runtime log ----

/// Kills the CLI if this process dies for any reason.
struct KillOnExit(HANDLE);
unsafe impl Send for KillOnExit {}

impl KillOnExit {
    fn new() -> Option<Self> {
        unsafe {
            let job = CreateJobObjectW(None, None).ok()?;
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const _,
                std::mem::size_of_val(&info) as u32,
            )
            .ok()?;
            Some(Self(job))
        }
    }

    fn adopt(&self, child: &Child) {
        let _ = unsafe { AssignProcessToJobObject(self.0, HANDLE(child.as_raw_handle())) };
    }
}

fn stats_loop(shared: Shared, enabled: Arc<AtomicBool>, dir: PathBuf) {
    let job = KillOnExit::new();
    let wanted = |s: &Shared| enabled.load(Ordering::Relaxed) && !s.lock().unwrap().models.is_empty();
    loop {
        if !wanted(&shared) {
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        let mut child = match spawn_cli() {
            Ok(c) => c,
            Err(e) => {
                shared.lock().unwrap().stream_error = Some(format!("lms CLI: {e}"));
                std::thread::sleep(Duration::from_secs(30));
                continue;
            }
        };
        if let Some(j) = &job {
            j.adopt(&child);
        }
        let out = child.stdout.take().unwrap();
        let sink = shared.clone();
        let dir = dir.clone();
        let reader = std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    let done = {
                        let mut s = sink.lock().unwrap();
                        on_event(&mut s, &v);
                        std::mem::take(&mut s.unsaved)
                    };
                    if !done.is_empty() {
                        let _ = requests::append(&dir, &done);
                    }
                }
            }
        });
        {
            let mut s = shared.lock().unwrap();
            s.streaming = true;
            s.stream_error = None;
        }
        // Stop the CLI once no model is loaded or the user turns stats off: it is not small.
        while wanted(&shared) && matches!(child.try_wait(), Ok(None)) {
            std::thread::sleep(Duration::from_millis(500));
        }
        let _ = child.kill();
        let _ = child.wait();
        let _ = reader.join();
        let mut s = shared.lock().unwrap();
        s.streaming = false;
        s.live = Live::default();
        drop(s);
        std::thread::sleep(Duration::from_secs(2));
    }
}

fn spawn_cli() -> std::io::Result<Child> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let home = std::env::var("USERPROFILE").unwrap_or_default();
    let bundled = std::path::Path::new(&home).join(r".lmstudio\bin\lms.exe");
    let exe = if bundled.exists() { bundled } else { "lms.exe".into() };
    Command::new(exe)
        .args(["log", "stream", "--source", "runtime", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
}

fn on_event(s: &mut State, event: &Value) {
    let d = &event["data"];
    if d["type"] != "runtime.log" {
        return;
    }
    let model = d["modelIdentifier"].as_str().unwrap_or_default();
    if let (Some(n), Some(v)) = (d["engineName"].as_str(), d["engineVersion"].as_str()) {
        let engine = format!("{} {v}", n.replace("-win-x86_64", "").replace("-avx2", ""));
        if s.engine != engine {
            s.engine = engine;
        }
    }
    for line in d["message"].as_str().unwrap_or_default().lines() {
        on_line(s, model, line);
    }
}

/// Parses one llama.cpp runtime log line. Unknown lines are ignored, so a format change in a
/// future engine costs the token stats and nothing else.
fn on_line(s: &mut State, model: &str, line: &str) {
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
                at: now_ms() as f64 / 1000.0,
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
            if let Some(r) = list.last_mut().filter(|r| r.length == 0 && r.tokens > 0 && r.model == model) {
                r.length = n.saturating_sub(r.tokens).max(1);
                s.unsaved.push(r.clone());
            }
        }
        s.live = Live::default();
    }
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
        for l in &lines[3..] {
            on_line(&mut s, "m", l);
        }
        let r = &s.requests[0];
        assert_eq!((r.prompt_tokens, r.tokens, s.requests.len()), (19461, 120, 1));
        assert!((r.tps - 15.46).abs() < 0.01 && (r.prompt_tps - 3204.03).abs() < 0.1);
        assert_eq!(s.context_used["m"], 19586);
        assert_eq!(r.length, 19466);
        assert_eq!(s.unsaved, [r.clone()]);
        on_line(&mut s, "m", lines[4]);
        assert_eq!(s.total_tokens, 120, "a finished request stays as it is");
        assert_eq!((s.total_requests, s.total_tokens), (1, 120));
        assert!(s.live.tps.is_none());
    }

    #[test]
    fn ignores_message_content_and_junk() {
        let mut s = State::default();
        on_event(&mut s, &json!({"data": {"type": "llm.prediction.output", "output": "eval time = 1 ms / 1 tokens"}}));
        on_event(&mut s, &json!({"nope": 1}));
        on_line(&mut s, "m", "prompt eval time = garbage");
        on_line(&mut s, "m", "eval time = 5.0 ms / 5 tokens");
        assert_eq!((s.requests.len(), s.total_tokens), (0, 0));
    }
}
