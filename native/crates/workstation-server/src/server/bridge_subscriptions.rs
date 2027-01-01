use super::security::{event_visibility_flags, event_visible_to_auth};
use super::transport::{EventSubState, SubSpec};
use super::{ConnAuth, actor_from_auth, invoke_method, need_scope};
use crate::AppState;
use crate::types::{RpcError, RpcResult, new_id};
use parking_lot::Mutex as StdMutex;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::mpsc;

pub(super) struct BridgeSubscriptionCoordinator;

struct EventSubActivation<'a> {
    sub_key: &'a str,
    channel: &'a str,
    task_filter: &'a Option<String>,
    ev_state: &'a Arc<StdMutex<EventSubState>>,
    out_tx: &'a mpsc::Sender<Value>,
    include_gates: bool,
    include_evidence: bool,
}

impl BridgeSubscriptionCoordinator {
    pub(super) async fn handle_bridge_local(
        state: &Arc<AppState>,
        subs: &Arc<StdMutex<HashMap<String, SubSpec>>>,
        out_tx: &mpsc::Sender<Value>,
        method: &str,
        params: Value,
        auth: &ConnAuth,
    ) -> RpcResult<Value> {
        match method {
            "bridge.ping" | "bridge.status" => {
                Ok(json!({ "ok": true, "connected": true, "subscriptions": subs.lock().len() }))
            }
            "bridge.subscribe" => Self::subscribe(state, subs, out_tx, params, auth).await,
            "bridge.unsubscribe"
            | "subscription.unsubscribe"
            | "rpc.unsubscribe"
            | "unsubscribe" => Ok(Self::unsubscribe(subs, &params)),
            "bridge.resync" => Ok(json!({ "ok": true, "resynced": 0 })),
            _ => Err(RpcError::new(
                "METHOD_NOT_FOUND",
                format!("unknown bridge method {}", method),
            )),
        }
    }

    async fn subscribe(
        state: &Arc<AppState>,
        subs: &Arc<StdMutex<HashMap<String, SubSpec>>>,
        out_tx: &mpsc::Sender<Value>,
        params: Value,
        auth: &ConnAuth,
    ) -> RpcResult<Value> {
        let channel = params
            .get("channel")
            .and_then(Value::as_str)
            .map(|s| s.to_string())
            .unwrap_or_else(|| new_id("sub"));
        let core_method = params
            .get("method")
            .or_else(|| params.get("subscribeMethod"))
            .and_then(Value::as_str)
            .unwrap_or("events.subscribe");
        if core_method.starts_with("bridge.") {
            return Err(RpcError::invalid("cannot subscribe to bridge-local method"));
        }
        if core_method.ends_with(".subscribe") && core_method != "events.subscribe" {
            return Err(RpcError::forbidden(
                "bridge.subscribe cannot wrap another .subscribe method",
            ));
        }
        let base_params = params
            .get("params")
            .or_else(|| params.get("subscribeParams"))
            .cloned()
            .unwrap_or_else(|| json!({}));
        let sub_key = params
            .get("subscriptionId")
            .and_then(Value::as_str)
            .map(|s| s.to_string())
            .unwrap_or_else(|| channel.clone());
        let after_seq = params
            .get("afterSeq")
            .and_then(Value::as_i64)
            .unwrap_or_else(|| {
                base_params
                    .get("afterSeq")
                    .and_then(Value::as_i64)
                    .unwrap_or(0)
            });

        // Authorize core_method before running snapshotMethod or registering any subscription (fail-closed).
        let topic_f = if core_method == "events.subscribe" {
            need_scope(auth, "task:read")?;
            None
        } else {
            need_scope(auth, "local:read")?;
            let topic = base_params
                .get("topic")
                .and_then(Value::as_str)
                .unwrap_or(&channel)
                .to_string();
            if !auth.full {
                if topic == "*" {
                    return Err(RpcError::forbidden(
                        "wildcard topic subscription is not allowed on remote bridge.subscribe",
                    )
                    .with_reason("local_only"));
                }
                return Err(RpcError::forbidden(
                    "custom topic bridge.subscribe is only allowed on local UDS",
                )
                .with_reason("local_only"));
            }
            Some(topic)
        };

        let snap_method = params
            .get("snapshotMethod")
            .and_then(Value::as_str)
            .map(|s| s.to_string());
        let snap_params = params
            .get("snapshotParams")
            .cloned()
            .unwrap_or_else(|| json!({}));
        if let Some(sm) = snap_method {
            if sm.starts_with("bridge.") {
                return Err(RpcError::invalid(
                    "snapshotMethod cannot be a bridge-local method",
                ));
            }
            let snap = invoke_method(state, &sm, snap_params, auth).await?;
            let wrapped = json!({ "kind": "snapshot", "afterSeq": after_seq, "snapshot": snap });
            let _ = out_tx
                .send(crate::ndjson::notification(&channel, wrapped))
                .await;
        }

        let (include_gates, include_evidence) = event_visibility_flags(auth);
        let ev_state = EventSubState::new_buffering(after_seq);
        if core_method == "events.subscribe" {
            let task_filter = base_params
                .get("taskId")
                .and_then(Value::as_str)
                .map(|s| s.to_string());
            Self::activate_event_subscription(
                state,
                subs,
                EventSubActivation {
                    sub_key: &sub_key,
                    channel: &channel,
                    task_filter: &task_filter,
                    ev_state: &ev_state,
                    out_tx,
                    include_gates,
                    include_evidence,
                },
            )
            .await?;
            Ok(
                json!({ "ok": true, "subscriptionId": sub_key, "channel": channel, "subscribed": true }),
            )
        } else {
            let topic_f = topic_f.unwrap_or_else(|| channel.clone());
            let ack = invoke_method(state, core_method, base_params, auth).await?;
            subs.lock().insert(
                sub_key.clone(),
                SubSpec {
                    channel: channel.clone(),
                    kind: "topic".into(),
                    topic: topic_f,
                    task_id: None,
                    ev_state: EventSubState::new_inactive(),
                    include_gates,
                    include_evidence,
                },
            );
            Ok(json!({ "ok": true, "subscriptionId": sub_key, "channel": channel, "handle": ack }))
        }
    }

    fn unsubscribe(subs: &Arc<StdMutex<HashMap<String, SubSpec>>>, params: &Value) -> Value {
        let target = params
            .get("subscriptionId")
            .or_else(|| params.get("channel"))
            .or_else(|| params.get("id"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let mut map = subs.lock();
        let key_opt = if map.contains_key(target) {
            Some(target.to_string())
        } else {
            map.iter()
                .find(|(_, s)| s.channel == target)
                .map(|(k, _)| k.clone())
        };
        if let Some(k) = key_opt {
            map.remove(&k);
            json!({ "ok": true, "unsubscribed": true, "subscriptionId": target })
        } else {
            json!({ "ok": true, "unsubscribed": false })
        }
    }

    pub(super) async fn handle_generic_subscribe(
        state: &Arc<AppState>,
        subs: &Arc<StdMutex<HashMap<String, SubSpec>>>,
        _req_id: &Value,
        method: &str,
        mut params: Value,
        out_tx: &mpsc::Sender<Value>,
        auth: &ConnAuth,
    ) -> RpcResult<Value> {
        need_scope(auth, "task:read")?;
        let (include_gates, include_evidence) = event_visibility_flags(auth);
        if method == "live.subscribe" || method == "overview.subscribe" {
            let channel = params
                .get("channel")
                .and_then(Value::as_str)
                .unwrap_or("overview")
                .to_string();
            let topic = if method == "overview.subscribe" {
                "overview".to_string()
            } else {
                params
                    .get("topic")
                    .and_then(Value::as_str)
                    .unwrap_or("overview")
                    .to_string()
            };
            let sub_id = new_id("sub");
            subs.lock().insert(
                sub_id.clone(),
                SubSpec {
                    channel: channel.clone(),
                    kind: "topic".into(),
                    topic: topic.clone(),
                    task_id: None,
                    ev_state: EventSubState::new_inactive(),
                    include_gates,
                    include_evidence,
                },
            );
            if topic == "overview" {
                let actor = actor_from_auth(auth);
                let snap = state
                    .app_runtime
                    .system
                    .overview(100, json!({}), &actor)
                    .await
                    .map_err(RpcError::from)?;
                let _ = out_tx
                    .send(crate::ndjson::notification(&channel, snap))
                    .await;
            }
            return Ok(json!({ "subscriptionId": sub_id, "subscribed": true, "channel": channel }));
        }
        if params.get("channel").is_none() {
            params
                .as_object_mut()
                .map(|m| m.insert("channel".into(), Value::String("events".into())));
        }
        let sub_id = params
            .get("subscriptionId")
            .and_then(Value::as_str)
            .map(|s| s.to_string())
            .unwrap_or_else(|| new_id("sub"));
        let channel = params
            .get("channel")
            .and_then(Value::as_str)
            .unwrap_or("events")
            .to_string();
        let task_id = params
            .get("taskId")
            .and_then(Value::as_str)
            .map(|s| s.to_string());
        let after = params.get("afterSeq").and_then(Value::as_i64).unwrap_or(0);
        let ev_state = EventSubState::new_buffering(after);
        Self::activate_event_subscription(
            state,
            subs,
            EventSubActivation {
                sub_key: &sub_id,
                channel: &channel,
                task_filter: &task_id,
                ev_state: &ev_state,
                out_tx,
                include_gates,
                include_evidence,
            },
        )
        .await?;
        Ok(json!({ "subscriptionId": sub_id, "subscribed": true }))
    }

    async fn activate_event_subscription(
        state: &Arc<AppState>,
        subs: &Arc<StdMutex<HashMap<String, SubSpec>>>,
        act: EventSubActivation<'_>,
    ) -> RpcResult<()> {
        Self::replay_events_catchup(
            state,
            act.task_filter,
            act.ev_state,
            act.channel,
            act.out_tx,
            act.include_gates,
            act.include_evidence,
        )
        .await?;
        subs.lock().insert(
            act.sub_key.to_string(),
            SubSpec {
                channel: act.channel.to_string(),
                kind: "events".into(),
                topic: "events".into(),
                task_id: act.task_filter.clone(),
                ev_state: act.ev_state.clone(),
                include_gates: act.include_gates,
                include_evidence: act.include_evidence,
            },
        );
        let handoff_res = async {
            Self::replay_events_catchup(
                state,
                act.task_filter,
                act.ev_state,
                act.channel,
                act.out_tx,
                act.include_gates,
                act.include_evidence,
            )
            .await?;
            Self::drain_pending_and_activate_live(act.ev_state, act.channel, act.out_tx).await
        }
        .await;
        if let Err(e) = handoff_res {
            subs.lock().remove(act.sub_key);
            return Err(e);
        }
        Ok(())
    }

    async fn replay_events_catchup(
        state: &Arc<AppState>,
        task_filter: &Option<String>,
        ev_state: &Arc<StdMutex<EventSubState>>,
        channel: &str,
        out_tx: &mpsc::Sender<Value>,
        include_gates: bool,
        include_evidence: bool,
    ) -> RpcResult<()> {
        loop {
            let from_seq = ev_state.lock().last_seq;
            let batch = state
                .app_runtime
                .task_gate
                .events_after(task_filter.clone(), from_seq, 500)
                .await
                .map_err(RpcError::from)?;
            let batch_len = batch.len();
            for ev in batch {
                let should_send = {
                    let mut guard = ev_state.lock();
                    if ev.seq > guard.last_seq {
                        guard.last_seq = ev.seq;
                        true
                    } else {
                        false
                    }
                };
                if should_send && event_visible_to_auth(&ev.kind, include_gates, include_evidence) {
                    let frame = json!({
                        "seq": ev.seq,
                        "taskSeq": ev.task_seq,
                        "taskId": ev.task_id,
                        "type": ev.kind,
                        "ts": ev.ts,
                        "payload": ev.payload
                    });
                    out_tx
                        .send(crate::ndjson::notification(channel, frame))
                        .await
                        .map_err(|_| RpcError::internal("client channel closed during replay"))?;
                }
            }
            if batch_len < 500 {
                break;
            }
        }
        Ok(())
    }

    async fn drain_pending_and_activate_live(
        ev_state: &Arc<StdMutex<EventSubState>>,
        channel: &str,
        out_tx: &mpsc::Sender<Value>,
    ) -> RpcResult<()> {
        loop {
            let mut drained = {
                let mut guard = ev_state.lock();
                match guard.pending.as_mut() {
                    Some(buf) if !buf.is_empty() => std::mem::take(buf),
                    Some(_) => {
                        guard.pending = None;
                        return Ok(());
                    }
                    None => return Ok(()),
                }
            };
            drained.sort_by_key(|(seq, _)| *seq);
            for (seq, data) in drained {
                let should_send = {
                    let mut guard = ev_state.lock();
                    if seq > guard.last_seq {
                        guard.last_seq = seq;
                        true
                    } else {
                        false
                    }
                };
                if should_send {
                    out_tx
                        .send(crate::ndjson::notification(channel, data))
                        .await
                        .map_err(|_| {
                            RpcError::internal("client channel closed during live handoff")
                        })?;
                }
            }
        }
    }
}
