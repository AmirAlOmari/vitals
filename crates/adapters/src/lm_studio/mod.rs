//! LM Studio insights.
//!
//! Three sources, the REST API being in `api`:
//! * The SDK websocket on the local server, for loaded models and whether they are busy.
//! * `lms log stream --source runtime`, for token speeds. LM Studio only allows log access to its
//!   own CLI, and with this source the CLI drops prompt and reply text before we see anything.

mod api;
mod runtime_log;

use super::os::process::{KillOnExit, lms, quiet};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader};
use std::net::{SocketAddr, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket};
use vitals_core::lm::*;
use vitals_core::ports::{ModelServer, RequestLog};

type Shared = Arc<Mutex<State>>;

pub struct LmStudio(Shared);

impl ModelServer for LmStudio {
    fn state(&self) -> &Mutex<State> {
        &self.0
    }

    fn change(&self, model: String, target: &str, load: bool) {
        change(&self.0, model, target, load);
    }
}

/// `stats_enabled` switches the token speeds, which cost memory. Requests are remembered in `log`.
pub fn start(stats_enabled: Arc<AtomicBool>, log: impl RequestLog + Clone + 'static) -> LmStudio {
    let shared: Shared = Arc::default();
    shared.lock().unwrap().requests = Arc::new(log.load());
    let s = shared.clone();
    std::thread::Builder::new().name("lm-poll".into()).spawn(move || poll_loop(s)).unwrap();
    let s = shared.clone();
    std::thread::Builder::new()
        .name("lm-stats".into())
        .spawn(move || stats_loop(s, stats_enabled, log))
        .unwrap();
    LmStudio(shared)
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
        let (mut ws, _) = tungstenite::client(format!("ws://127.0.0.1:{port}/{namespace}"), tcp)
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

fn change(shared: &Shared, model: String, target: &str, load: bool) {
    {
        let mut s = shared.lock().unwrap();
        s.action = Some((model, load));
        s.action_error = None;
    }
    let result = if load { api::load(port(), target) } else { api::unload(port(), target) };
    let catalog = api::models(port());
    let mut s = shared.lock().unwrap();
    s.action = None;
    s.action_error = result.err();
    s.set_catalog(catalog);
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
        if tick.is_multiple_of(15) || shared.lock().unwrap().catalog_stale {
            let list = api::models(port);
            shared.lock().unwrap().set_catalog(list);
        }
        // Older versions of LM Studio only have this.
        if tick.is_multiple_of(60) && shared.lock().unwrap().catalog_error.is_some() {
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

fn stats_loop(shared: Shared, enabled: Arc<AtomicBool>, log: impl RequestLog + Clone + 'static) {
    let job = KillOnExit::new();
    let wanted =
        |s: &Shared| enabled.load(Ordering::Relaxed) && !s.lock().unwrap().models.is_empty();
    let mut failures = 0;
    loop {
        if !wanted(&shared) {
            // Loading a model or turning the speeds on again is a fresh start.
            failures = 0;
            shared.lock().unwrap().stream_error = None;
            std::thread::sleep(CHECK);
            continue;
        }
        let started = Instant::now();
        let mut child = match spawn_cli() {
            Ok(c) => c,
            Err(e) => {
                failures += 1;
                shared.lock().unwrap().stream_error = Some(format!("lms CLI: {e}"));
                rest(pause(failures), || wanted(&shared));
                continue;
            }
        };
        if let Some(j) = &job {
            j.adopt(&child);
        }
        let out = child.stdout.take().unwrap();
        let sink = shared.clone();
        let log = log.clone();
        let reader = std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    let done = runtime_log::on_event(&mut sink.lock().unwrap(), &v);
                    if !done.is_empty() {
                        let _ = log.append(&done);
                    }
                }
            }
        });
        shared.lock().unwrap().streaming = true;
        // Stop the CLI once no model is loaded or the user turns stats off: it is not small.
        while wanted(&shared) && matches!(child.try_wait(), Ok(None)) {
            // Only now it is clear that it works.
            if started.elapsed() > WORKS && failures > 0 {
                failures = 0;
                shared.lock().unwrap().stream_error = None;
            }
            std::thread::sleep(CHECK);
        }
        let _ = child.kill();
        let _ = child.wait();
        let _ = reader.join();
        let mut s = shared.lock().unwrap();
        s.streaming = false;
        s.live = Live::default();
        drop(s);
        if wanted(&shared) {
            failures += 1;
            // Once can happen, such as when LM Studio updates itself.
            if failures > 1 {
                let text = "LM Studio's log tool (lms) keeps ending. Trying again now and then.";
                shared.lock().unwrap().stream_error = Some(text.into());
            }
        }
        rest(pause(failures), || wanted(&shared));
    }
}

/// Between two looks at whether the log tool runs and is needed.
const CHECK: Duration = Duration::from_millis(500);
/// How long it has to run to count as working.
const WORKS: Duration = Duration::from_secs(20);

/// Before the next start. A tool that never works must not be started all the time.
fn pause(failures: u32) -> Duration {
    Duration::from_secs((1 << failures.clamp(1, 8)).min(240))
}

/// Waits, but not longer than it is `wanted`.
fn rest(time: Duration, wanted: impl Fn() -> bool) {
    let started = Instant::now();
    while started.elapsed() < time && wanted() {
        std::thread::sleep(CHECK);
    }
}

fn spawn_cli() -> std::io::Result<Child> {
    quiet(&mut Command::new(lms()))
        .args(["log", "stream", "--source", "runtime", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
}
