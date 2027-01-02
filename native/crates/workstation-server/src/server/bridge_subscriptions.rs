use super::security::{event_visibility_flags, event_visible_to_auth};
use super::transport::{EventSubState, SubSpec};
use super::{ConnAuth, actor_from_auth, invoke_method, need_scope};
use crate::AppState;
use crate::types::{EventEnvelope, RpcError, RpcResult, new_id};
use parking_lot::Mutex as StdMutex;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{mpsc, watch};

pub(super) type SubMap = Arc<StdMutex<HashMap<String, SubSpec>>>;
pub(super) type SubMembership<'a> = (&'a SubMap, &'a str);

pub(super) fn event_envelope_to_json(ev: &EventEnvelope) -> Value {
    json!({
        "seq": ev.seq,
        "taskSeq": ev.task_seq,
        "taskId": ev.task_id,
        "runId": ev.run_id,
        "type": ev.kind,
        "kind": ev.kind,
        "eventType": ev.kind,
        "ts": ev.ts,
        "payload": ev.payload
    })
}

pub(super) async fn send_cancellable(
    tx: &mpsc::Sender<Value>,
    frame: Value,
    stop_rx: &mut watch::Receiver<bool>,
) -> bool {
    if *stop_rx.borrow() {
        return false;
    }
    tokio::select! {
        _ = crate::wait_for_true(stop_rx) => false,
        res = tx.send(frame) => res.is_ok(),
    }
}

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
        subs: &SubMap,
        out_tx: &mpsc::Sender<Value>,
        stop_rx: &mut watch::Receiver<bool>,
        method: &str,
        params: Value,
        auth: &ConnAuth,
    ) -> RpcResult<Value> {
        match method {
            "bridge.ping" | "bridge.status" => {
                Ok(json!({ "ok": true, "connected": true, "subscriptions": subs.lock().len() }))
            }
            "bridge.subscribe" => Self::subscribe(state, subs, out_tx, stop_rx, params, auth).await,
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
        subs: &SubMap,
        out_tx: &mpsc::Sender<Value>,
        stop_rx: &mut watch::Receiver<bool>,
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
            // Invoke with the caller's real identity/scopes; failures are fail-closed (never leak cross-scope snapshots).
            let snap = invoke_method(state, &sm, snap_params, auth).await?;
            let wrapped = json!({ "kind": "snapshot", "afterSeq": after_seq, "snapshot": snap });
            let _ = send_cancellable(
                out_tx,
                crate::ndjson::notification(&channel, wrapped),
                stop_rx,
            )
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
                stop_rx,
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

    fn unsubscribe(subs: &SubMap, params: &Value) -> Value {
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

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn handle_generic_subscribe(
        state: &Arc<AppState>,
        subs: &SubMap,
        _req_id: &Value,
        method: &str,
        mut params: Value,
        out_tx: &mpsc::Sender<Value>,
        stop_rx: &mut watch::Receiver<bool>,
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
                let snap = crate::app_runtime::RequestPorts::new(state)
                    .system()
                    .overview(100, json!({}), &actor)
                    .await
                    .map_err(RpcError::from)?;
                let _ =
                    send_cancellable(out_tx, crate::ndjson::notification(&channel, snap), stop_rx)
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
            stop_rx,
        )
        .await?;
        Ok(json!({ "subscriptionId": sub_id, "subscribed": true }))
    }

    async fn activate_event_subscription(
        state: &Arc<AppState>,
        subs: &SubMap,
        act: EventSubActivation<'_>,
        stop_rx: &mut watch::Receiver<bool>,
    ) -> RpcResult<()> {
        // 1) Catch up bulk historical backlog before registering in `subs`.
        Self::replay_events_catchup(
            state,
            None,
            act.task_filter,
            act.ev_state,
            act.channel,
            act.out_tx,
            stop_rx,
            act.include_gates,
            act.include_evidence,
        )
        .await?;
        // 2) Register subscription in buffering mode so the live forwarder captures newly
        //    broadcast events without advancing `last_seq` past un-replayed DB rows.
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
        // 3) Replay any events committed between steps 1 and 2, then drain buffered live events and switch to live mode.
        let handoff_res = Self::run_events_catchup_loop(
            state,
            Some((subs, act.sub_key)),
            act.task_filter,
            act.ev_state,
            act.channel,
            act.out_tx,
            stop_rx,
            act.include_gates,
            act.include_evidence,
        )
        .await;
        if let Err(e) = handoff_res {
            subs.lock().remove(act.sub_key);
            return Err(e);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn run_events_catchup_loop(
        state: &Arc<AppState>,
        membership: Option<SubMembership<'_>>,
        task_filter: &Option<String>,
        ev_state: &Arc<StdMutex<EventSubState>>,
        channel: &str,
        out_tx: &mpsc::Sender<Value>,
        stop_rx: &mut watch::Receiver<bool>,
        include_gates: bool,
        include_evidence: bool,
    ) -> RpcResult<()> {
        loop {
            if *stop_rx.borrow() {
                return Err(RpcError::internal("session stopped during catchup"));
            }
            if let Some((subs, sub_key)) = membership
                && !subs.lock().contains_key(sub_key)
            {
                return Err(RpcError::internal("subscription removed during catchup"));
            }
            {
                let mut guard = ev_state.lock();
                guard.needs_catchup = false;
            }
            Self::replay_events_catchup(
                state,
                membership,
                task_filter,
                ev_state,
                channel,
                out_tx,
                stop_rx,
                include_gates,
                include_evidence,
            )
            .await?;
            let activated = Self::drain_pending_and_activate_live(
                membership, ev_state, channel, out_tx, stop_rx,
            )
            .await?;
            if activated {
                return Ok(());
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn replay_events_catchup(
        state: &Arc<AppState>,
        membership: Option<SubMembership<'_>>,
        task_filter: &Option<String>,
        ev_state: &Arc<StdMutex<EventSubState>>,
        channel: &str,
        out_tx: &mpsc::Sender<Value>,
        stop_rx: &mut watch::Receiver<bool>,
        include_gates: bool,
        include_evidence: bool,
    ) -> RpcResult<()> {
        loop {
            if *stop_rx.borrow() {
                return Err(RpcError::internal("session stopped during replay"));
            }
            if let Some((subs, sub_key)) = membership
                && !subs.lock().contains_key(sub_key)
            {
                return Err(RpcError::internal("subscription removed during replay"));
            }
            let from_seq = ev_state.lock().last_seq;
            let batch = crate::app_runtime::RequestPorts::new(state)
                .task_gate()
                .events_after(task_filter.clone(), from_seq, 500)
                .await
                .map_err(RpcError::from)?;
            let batch_len = batch.len();
            for ev in batch {
                let should_send = ev.seq > ev_state.lock().last_seq;
                if should_send {
                    if event_visible_to_auth(&ev.kind, include_gates, include_evidence) {
                        let frame = event_envelope_to_json(&ev);
                        if !send_cancellable(
                            out_tx,
                            crate::ndjson::notification(channel, frame),
                            stop_rx,
                        )
                        .await
                        {
                            return Err(RpcError::internal("client channel closed during replay"));
                        }
                    }
                    let mut guard = ev_state.lock();
                    if ev.seq > guard.last_seq {
                        guard.last_seq = ev.seq;
                    }
                }
            }
            if batch_len < 500 {
                break;
            }
        }
        Ok(())
    }

    /// Drains buffered live events and attempts to transition the subscription to
    /// live mode. Returns `Ok(true)` if live mode was activated, or `Ok(false)` if
    /// `needs_catchup` was set during draining and another SQLite pass is required.
    pub(super) async fn drain_pending_and_activate_live(
        membership: Option<SubMembership<'_>>,
        ev_state: &Arc<StdMutex<EventSubState>>,
        channel: &str,
        out_tx: &mpsc::Sender<Value>,
        stop_rx: &mut watch::Receiver<bool>,
    ) -> RpcResult<bool> {
        loop {
            if *stop_rx.borrow() {
                return Err(RpcError::internal("session stopped during live handoff"));
            }
            if let Some((subs, sub_key)) = membership
                && !subs.lock().contains_key(sub_key)
            {
                return Err(RpcError::internal(
                    "subscription removed during live handoff",
                ));
            }
            let mut drained = {
                let mut guard = ev_state.lock();
                if guard.needs_catchup {
                    if let Some(buf) = guard.pending.as_mut() {
                        buf.clear();
                    }
                    return Ok(false);
                }
                match guard.pending.as_mut() {
                    Some(buf) if !buf.is_empty() => std::mem::take(buf),
                    Some(_) => {
                        guard.pending = None;
                        guard.catchup_running = false;
                        return Ok(true);
                    }
                    None => {
                        guard.catchup_running = false;
                        return Ok(true);
                    }
                }
            };
            drained.sort_by_key(|(seq, _)| *seq);
            for (seq, data) in drained {
                let should_send = seq > ev_state.lock().last_seq;
                if should_send {
                    if !send_cancellable(
                        out_tx,
                        crate::ndjson::notification(channel, data),
                        stop_rx,
                    )
                    .await
                    {
                        return Err(RpcError::internal(
                            "client channel closed during live handoff",
                        ));
                    }
                    let mut guard = ev_state.lock();
                    if seq > guard.last_seq {
                        guard.last_seq = seq;
                    }
                }
            }
        }
    }
}
