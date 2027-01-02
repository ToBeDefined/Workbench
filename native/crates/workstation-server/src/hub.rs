use crate::types::EventEnvelope;
use parking_lot::Mutex;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::{broadcast, mpsc};
use workstation_application::EventBroadcaster;

/// Hub → Outbox/EventBroadcaster 适配器；装配层注入，Store 不再持有 Hub。
pub struct HubEventBroadcaster(pub Arc<Hub>);

impl EventBroadcaster for HubEventBroadcaster {
    fn broadcast(&self, ev: &EventEnvelope) {
        self.0.publish_event(ev.clone());
    }
}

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
    pub event_tx: broadcast::Sender<Arc<EventEnvelope>>,
    pub push_tx: broadcast::Sender<Arc<(String, Value)>>,
    pub(crate) device_cache: crate::read_model::DeviceCache,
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
            device_cache: crate::read_model::DeviceCache::default(),
        }
    }

    pub(crate) fn register(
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

    pub(crate) fn unregister(&self, id: u64) {
        self.clients.lock().remove(&id);
    }

    pub(crate) fn client_count(&self) -> usize {
        self.clients.lock().len()
    }

    pub fn publish_event(&self, ev: EventEnvelope) {
        let _ = self.event_tx.send(Arc::new(ev));
    }

    pub fn publish_push(&self, channel: &str, data: Value) {
        let _ = self.push_tx.send(Arc::new((channel.to_string(), data)));
    }
}

impl Default for Hub {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) fn has_scope(scopes: &[String], full: bool, required: &str) -> bool {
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
        "task:read" | "gate:read" | "evidence:read" | "repo:read" | "gitlab:read"
        | "settings:read" => scopes.iter().any(|s| s == "local:read"),
        "local:read" => false,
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

#[cfg(test)]
mod tests {
    use super::has_scope;

    fn scopes(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn narrow_read_scopes_do_not_imply_local_read_or_siblings() {
        for narrow in [
            "task:read",
            "gate:read",
            "evidence:read",
            "repo:read",
            "gitlab:read",
            "settings:read",
        ] {
            let s = scopes(&[narrow]);
            assert!(has_scope(&s, false, narrow), "{narrow} must satisfy itself");
            assert!(
                !has_scope(&s, false, "local:read"),
                "{narrow} must NOT imply local:read"
            );
            for sibling in [
                "task:read",
                "gate:read",
                "evidence:read",
                "repo:read",
                "gitlab:read",
                "settings:read",
            ] {
                if sibling != narrow {
                    assert!(
                        !has_scope(&s, false, sibling),
                        "{narrow} must NOT imply sibling scope {sibling}"
                    );
                }
            }
        }
    }

    #[test]
    fn local_read_implies_all_domain_read_scopes_downward() {
        let s = scopes(&["local:read"]);
        for domain in [
            "local:read",
            "task:read",
            "gate:read",
            "evidence:read",
            "repo:read",
            "gitlab:read",
            "settings:read",
        ] {
            assert!(
                has_scope(&s, false, domain),
                "local:read must imply {domain}"
            );
        }
        assert!(!has_scope(&s, false, "task:submit"));
        assert!(!has_scope(&s, false, "gate:resolve"));
        assert!(!has_scope(&s, false, "local:control"));
    }

    #[test]
    fn full_local_uds_always_authorized() {
        assert!(has_scope(&[], true, "local:read"));
        assert!(has_scope(&[], true, "gate:read"));
        assert!(has_scope(&[], true, "local:control"));
        assert!(has_scope(&[], true, "gate:resolve:elevated"));
    }
}
