//! What is known about the local language model server.

use super::requests::Request;
use std::collections::HashMap;
use std::sync::Arc;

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
    pub total_requests: u64,
    pub total_tokens: u64,
    /// Tokens held in context after the last request, per model.
    pub context_used: HashMap<String, u64>,
    pub engine: String,
    /// Whether the token-speed stream is attached.
    pub streaming: bool,
    pub stream_error: Option<String>,
}

/// A model on disk.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub key: String,
    pub name: String,
    pub quant: String,
    pub size: u64,
    /// Identifiers of its loaded copies.
    pub instances: Vec<String>,
}

impl State {
    pub fn set_catalog(&mut self, list: Result<Vec<Entry>, String>) {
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
