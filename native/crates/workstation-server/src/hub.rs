use crate::types::EventEnvelope;
use parking_lot::Mutex;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::{broadcast, mpsc};

pub struct ClientHandle {
    pub id: u64,
    pub tx: mpsc::Sender<Value>,
    pub scopes: Vec<String>,
    pub principal_id: String,
    pub peer: String,
    pub full_scopes: bool,
}

pub struct Hub {
    clients: Mutex<HashMap<u64, ClientHandle>>,
    next_id: AtomicU64,
    pub event_tx: broadcast::Sender<EventEnvelope>,
    pub push_tx: broadcast::Sender<(String, Value)>,
}

impl Hub {
    pub fn new() -> Self {
        let (event_tx, _) = broadcast::channel(8192);
        let (push_tx, _) = broadcast::channel(2048);
        Self {
            clients: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            event_tx,
            push_tx,
        }
    }

    pub fn register(
        &self,
        tx: mpsc::Sender<Value>,
        scopes: Vec<String>,
        principal_id: String,
        peer: String,
        full_scopes: bool,
    ) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.clients.lock().insert(
            id,
            ClientHandle {
                id,
                tx,
                scopes,
                principal_id,
                peer,
                full_scopes,
            },
        );
        id
    }

    pub fn unregister(&self, id: u64) {
        self.clients.lock().remove(&id);
    }

    pub fn client_count(&self) -> usize {
        self.clients.lock().len()
    }

    pub fn publish_event(&self, ev: EventEnvelope) {
        let _ = self.event_tx.send(ev);
    }

    pub fn publish_push(&self, channel: &str, data: Value) {
        let _ = self.push_tx.send((channel.to_string(), data));
    }
}

impl Default for Hub {
    fn default() -> Self {
        Self::new()
    }
}

pub fn has_scope(scopes: &[String], full: bool, required: &str) -> bool {
    if full {
        return true;
    }
    if scopes
        .iter()
        .any(|s| s == "local:all" || s == "*" || s == required)
    {
        return true;
    }
    match required {
        "local:read" => scopes
            .iter()
            .any(|s| matches!(s.as_str(), "task:read" | "gate:read" | "evidence:read")),
        "local:control" => scopes.iter().any(|s| s == "local:control"),
        "task:submit" => scopes
            .iter()
            .any(|s| s == "task:submit" || s == "local:control"),
        "gate:resolve" => scopes.iter().any(|s| {
            matches!(
                s.as_str(),
                "gate:resolve" | "gate:resolve:elevated" | "local:control"
            )
        }),
        _ => false,
    }
}
