use super::ConnAuth;
use super::need_scope;
use super::registry::{RpcCapabilityModule, RpcContext, RpcFuture};
use super::security::{
    event_visibility_flags, event_visible_to_auth, reject_remote_driver_overrides,
};
use crate::AppState;
use crate::hub::has_scope;
use crate::read_model;
use crate::types::*;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

pub(super) struct TaskCapability;

pub(super) static TASK_CAPABILITY: TaskCapability = TaskCapability;

const METHODS: &[&str] = &[
    "task.list",
    "thread.list",
    "task.get",
    "turn.interrupt",
    "task.cancel",
    "task.pause",
    "task.resume",
    "task.retry",
    "task.checkpoints",
    "task.rewind",
    "task.archive",
    "task.delete",
    "prompt.submit",
    "gate.list",
    "gate.resolve",
    "context.preview",
    "context.events",
    "context.instructions",
    "context.commands",
    "events.history",
    "thread.switchDriver",
];

impl RpcCapabilityModule for TaskCapability {
    fn id(&self) -> &'static str {
        "task"
    }

    fn display_name(&self) -> &'static str {
        "Task & Gate Runtime"
    }

    fn description(&self) -> &'static str {
        "Task lifecycle, prompts, approval gates, checkpoints, and driver handoff"
    }

    fn required_scopes(&self) -> &'static [&'static str] {
        &["task:read", "task:submit", "gate:read", "gate:resolve"]
    }

    fn methods(&self) -> &'static [&'static str] {
        METHODS
    }

    fn dispatch<'a>(
        &'a self,
        ctx: &'a RpcContext<'a>,
        method: &'a str,
        params: Value,
    ) -> RpcFuture<'a> {
        Box::pin(async move {
            let state = ctx.state;
            let auth = ctx.auth;
            match method {
                "task.list" => {
                    need_scope(auth, "task:read")?;
                    handle_task_list(state, auth, &params).await
                }

                "thread.list" => {
                    need_scope(auth, "task:read")?;
                    handle_thread_list(state, &params).await
                }

                "task.get" => {
                    need_scope(auth, "task:read")?;
                    let tid = params
                        .get("taskId")
                        .or_else(|| params.get("id"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("taskId required"))?;
                    let include_gates = has_scope(&auth.scopes, auth.full, "gate:read");
                    read_model::build_mission(state, tid, include_gates).await
                }

                "turn.interrupt" => {
                    need_scope(auth, "task:submit")?;
                    let tid = params
                        .get("taskId")
                        .or_else(|| params.get("id"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("taskId required"))?;
                    let t = state.supervisor.interrupt_turn(state, tid).await?;
                    Ok(json!({ "ok": true, "task": t, "status": t.status }))
                }

                "task.cancel" => {
                    need_scope(auth, "task:submit")?;
                    let tid = params
                        .get("taskId")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("taskId required"))?;
                    let t = state.supervisor.cancel_task(state, tid).await?;
                    Ok(json!({ "task": t, "status": t.status }))
                }

                "task.pause" => {
                    need_scope(auth, "task:submit")?;
                    let tid = params
                        .get("taskId")
                        .or_else(|| params.get("id"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("taskId required"))?;
                    let t = state.supervisor.pause_task(state, tid).await?;
                    Ok(json!({ "task": t, "status": t.status }))
                }

                "task.resume" => {
                    need_scope(auth, "task:submit")?;
                    let tid = params
                        .get("taskId")
                        .or_else(|| params.get("id"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("taskId required"))?;
                    let t = state.supervisor.resume_task(state, tid).await?;
                    Ok(json!({ "task": t, "status": t.status }))
                }

                "task.retry" => {
                    need_scope(auth, "task:submit")?;
                    let tid = params
                        .get("taskId")
                        .or_else(|| params.get("id"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("taskId required"))?;
                    let t = state.supervisor.retry_task(state, tid).await?;
                    Ok(json!({ "task": t, "status": t.status }))
                }

                "task.checkpoints" => {
                    need_scope(auth, "task:read")?;
                    let tid = params
                        .get("taskId")
                        .or_else(|| params.get("id"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("taskId required"))?;
                    let task = state
                        .store
                        .get_task(tid)
                        .await?
                        .ok_or_else(|| RpcError::not_found("task not found"))?;
                    let limit = params.get("limit").and_then(Value::as_i64).unwrap_or(50);
                    let checkpoints = state.store.list_checkpoints(&task.id, limit).await?;
                    let is_git = crate::gitops::is_git_repo(Path::new(&task.effective_cwd)).await;
                    Ok(
                        json!({ "taskId": task.id, "isGitRepo": is_git, "checkpoints": checkpoints }),
                    )
                }

                "task.rewind" => {
                    need_scope(auth, "task:submit")?;
                    let tid = params
                        .get("taskId")
                        .or_else(|| params.get("id"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("taskId required"))?;
                    let cid = params
                        .get("checkpointId")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("checkpointId required"))?;
                    state.supervisor.rewind_task(state, tid, cid).await
                }

                "task.archive" => {
                    need_scope(auth, "task:submit")?;
                    let tid = params
                        .get("taskId")
                        .or_else(|| params.get("id"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("taskId required"))?;
                    let archived = params
                        .get("archived")
                        .and_then(Value::as_bool)
                        .unwrap_or(true);
                    state.supervisor.archive_task(state, tid, archived).await
                }

                "task.delete" => {
                    need_scope(auth, "task:submit")?;
                    let tid = params
                        .get("taskId")
                        .or_else(|| params.get("id"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("taskId required"))?;
                    state.supervisor.delete_task(state, tid).await
                }

                "prompt.submit" => {
                    need_scope(auth, "task:submit")?;
                    let req: PromptSubmitRequest = serde_json::from_value(params.clone())
                        .map_err(|e| RpcError::invalid(format!("invalid prompt.submit: {}", e)))?;
                    state.supervisor.submit_prompt(state, &req).await
                }

                "gate.list" => {
                    need_scope(auth, "gate:read")?;
                    let status = params
                        .get("status")
                        .and_then(Value::as_str)
                        .map(|s| s.to_string());
                    let task_id = params
                        .get("taskId")
                        .and_then(Value::as_str)
                        .map(|s| s.to_string());
                    let limit = params.get("limit").and_then(Value::as_i64).unwrap_or(200);
                    let gates = state.store.list_gates(status, task_id, limit).await?;
                    Ok(json!({ "gates": gates }))
                }

                "gate.resolve" => {
                    if !has_scope(&auth.scopes, auth.full, "gate:resolve") {
                        return Err(RpcError::forbidden("missing scope gate:resolve"));
                    }
                    handle_gate_resolve(state, auth, &params).await
                }

                "context.preview" => {
                    need_scope(auth, "task:read")?;
                    let target = params
                        .get("targetDriverKind")
                        .or_else(|| params.get("targetDriver"))
                        .and_then(Value::as_str)
                        .unwrap_or("omp-rpc");
                    let task = resolve_task_for_context(state, &params).await?;
                    let cap = crate::capsule::build_capsule(&state.store, &task, target).await;
                    Ok(json!({
                        "threadId": task.thread_id.unwrap_or_else(|| task.id.clone()), "taskId": task.id,
                        "fromDriver": task.driver_kind, "targetDriverKind": target,
                        "estimatedTokens": cap.estimated_tokens, "estimated_tokens": cap.estimated_tokens,
                        "omittedCount": cap.omitted_count, "omitted_count": cap.omitted_count,
                        "summaryMarkdown": cap.summary_markdown, "capsule": cap.capsule,
                    }))
                }

                "context.events" | "events.history" => {
                    need_scope(auth, "task:read")?;
                    handle_events_history(state, auth, &params).await
                }

                "context.instructions" => {
                    need_scope(auth, "task:read")?;
                    handle_context_instructions(state, &params).await
                }

                "context.commands" => {
                    need_scope(auth, "task:read")?;
                    handle_context_commands(state, &params).await
                }

                "thread.switchDriver" => {
                    need_scope(auth, "local:control")?;
                    let target = params
                        .get("targetDriverKind")
                        .or_else(|| params.get("targetDriver"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("targetDriverKind required"))?;
                    let cmd = params
                        .get("driverCommand")
                        .and_then(Value::as_str)
                        .map(|s| s.to_string());
                    reject_remote_driver_overrides(auth, Some(target), cmd.as_deref())?;
                    let task = resolve_task_for_context(state, &params).await?;
                    state
                        .supervisor
                        .switch_driver(state, &task.id, target, cmd, auth.full)
                        .await
                }

                _ => Err(
                    RpcError::new("METHOD_NOT_FOUND", format!("unknown method '{}'", method))
                        .with_reason("method_not_found"),
                ),
            }
        })
    }
}

async fn handle_task_list(
    state: &Arc<AppState>,
    auth: &ConnAuth,
    params: &Value,
) -> RpcResult<Value> {
    let limit = params.get("limit").and_then(Value::as_i64).unwrap_or(50);
    let status = params
        .get("status")
        .and_then(Value::as_str)
        .map(|s| s.to_string());
    let cur_ts = params.get("cursorUpdatedAt").and_then(Value::as_i64);
    let cur_id = params
        .get("cursorId")
        .and_then(Value::as_str)
        .map(|s| s.to_string());
    let archive_filter = crate::store::ArchiveFilter::from_rpc_params(params);
    let tasks = state
        .store
        .list_tasks_with_archive(status, archive_filter, limit, cur_ts, cur_id)
        .await?;
    let next = tasks
        .last()
        .map(|t| json!({ "cursorUpdatedAt": t.updated_at, "cursorId": t.id }));
    let open_g = if has_scope(&auth.scopes, auth.full, "gate:read") {
        state
            .store
            .list_gates(Some("open".into()), None, 200)
            .await
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let seq_max = tasks.iter().map(|t| t.last_seq).max().unwrap_or(0);
    Ok(
        json!({ "tasks": tasks, "gates": open_g, "nextCursor": next, "seq": seq_max, "version": seq_max }),
    )
}

async fn handle_thread_list(state: &Arc<AppState>, params: &Value) -> RpcResult<Value> {
    let tid = params.get("taskId").and_then(Value::as_str);
    let mut threads = Vec::new();
    if let Some(tid) = tid {
        if let Some(t) = state.store.get_task(tid).await? {
            let id = t.thread_id.clone().unwrap_or_else(|| t.id.clone());
            threads.push(json!({ "id": id, "threadId": id, "taskId": t.id, "driverKind": t.driver_kind, "status": t.status, "title": t.title }));
        }
    } else {
        let ts = state
            .store
            .list_tasks(
                None,
                params.get("limit").and_then(Value::as_i64).unwrap_or(20),
                None,
                None,
            )
            .await
            .unwrap_or_default();
        for t in ts {
            let id = t.thread_id.clone().unwrap_or_else(|| t.id.clone());
            threads.push(json!({ "id": id, "threadId": id, "taskId": t.id, "driverKind": t.driver_kind, "status": t.status, "title": t.title }));
        }
    }
    Ok(json!({ "threads": threads }))
}

async fn handle_gate_resolve(
    state: &Arc<AppState>,
    auth: &ConnAuth,
    params: &Value,
) -> RpcResult<Value> {
    let req: GateResolveRequest = serde_json::from_value(params.clone())
        .map_err(|e| RpcError::invalid(format!("invalid gate.resolve params: {}", e)))?;
    let existing = state
        .store
        .get_gate(&req.gate_id)
        .await?
        .ok_or_else(|| RpcError::not_found("gate not found"))?;
    let has_elevated = has_scope(&auth.scopes, false, "gate:resolve:elevated");
    workstation_application::security_policy::authorize_gate_resolution(
        auth.full,
        has_elevated,
        &existing.kind,
        &existing.risk_class,
        &req.choice,
    )
    .map_err(|v| {
        let err = RpcError::forbidden(v.message);
        match v.reason {
            Some(r) => err.with_reason(r),
            None => err,
        }
    })?;
    if existing.status == "open" {
        workstation_application::security_policy::validate_gate_resolution_input(
            &existing.kind,
            &req.choice,
            req.note.as_deref(),
            existing.is_secret,
            existing.prefill.as_deref(),
        )
        .map_err(|v| {
            let err = RpcError::invalid(v.message);
            match v.reason {
                Some(r) => err.with_reason(r),
                None => err,
            }
        })?;
    }
    let is_secret_input = existing.kind == "input_request" && existing.is_secret == Some(true);
    if is_secret_input && let Some(note) = req.note.clone() {
        state
            .supervisor
            .store_ephemeral_secret_input(&req.gate_id, note);
    }
    let (updated, transitioned) = match state.store.resolve_gate_with_transition(&req).await {
        Ok(v) => v,
        Err(e) => {
            if is_secret_input {
                let _ = state.supervisor.take_ephemeral_secret_input(&req.gate_id);
            }
            return Err(e);
        }
    };
    if transitioned {
        state
            .supervisor
            .handle_gate_resolved_followup(state, &updated)
            .await;
    } else {
        state.supervisor.notify_gate_resolved(updated.clone());
    }
    state.hub.publish_push(
        "overview",
        json!({ "reason": "gate_resolved", "gateId": updated.id }),
    );
    Ok(
        json!({ "gateId": updated.id, "status": updated.status, "choice": updated.choice, "revision": updated.revision, "resolution": updated }),
    )
}

async fn handle_events_history(
    state: &Arc<AppState>,
    auth: &ConnAuth,
    params: &Value,
) -> RpcResult<Value> {
    let mut tid = params
        .get("taskId")
        .and_then(Value::as_str)
        .map(|s| s.to_string());
    if tid.is_none()
        && let Some(th) = params.get("threadId").and_then(Value::as_str)
    {
        if let Ok(Some(t)) = state.store.get_task_by_thread(th).await {
            tid = Some(t.id);
        } else if let Ok(Some(t)) = state.store.get_task(th).await {
            tid = Some(t.id);
        }
    }
    let after = params
        .get("afterSeq")
        .or_else(|| params.get("after_seq"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let before = params
        .get("beforeSeq")
        .or_else(|| params.get("before_seq"))
        .and_then(Value::as_i64)
        .filter(|&s| s > 0);
    let tail = params.get("tail").and_then(Value::as_bool).unwrap_or(false);
    let limit = params.get("limit").and_then(Value::as_i64).unwrap_or(200);
    let (include_gates, include_evidence) = event_visibility_flags(auth);
    let is_backward = before.is_some() || (tail && tid.is_some());
    let (evs, has_more) = if include_gates && include_evidence {
        if is_backward {
            state.store.recent_events_page(tid, before, limit).await
        } else {
            state.store.events_after_page(tid, after, limit).await?
        }
    } else {
        fetch_filtered_events_page(
            state,
            tid,
            after,
            before,
            is_backward,
            limit,
            (include_gates, include_evidence),
        )
        .await?
    };
    let arr: Vec<Value> = evs
        .into_iter()
        .map(|e| {
            let mut v = serde_json::to_value(&e).unwrap_or_else(|_| json!({}));
            if let Some(m) = v.as_object_mut() {
                m.insert("type".into(), Value::String(e.kind.clone()));
            }
            v
        })
        .collect();
    Ok(json!({ "events": arr, "hasMore": has_more }))
}

async fn handle_context_instructions(state: &Arc<AppState>, params: &Value) -> RpcResult<Value> {
    let task = resolve_task_for_context(state, params).await?;
    let cwd = task.effective_cwd.clone();
    let files = tokio::task::spawn_blocking(move || crate::mcp::discover_instructions(&cwd))
        .await
        .map_err(internal_err)?;
    let registry = state.store.list_mcp_servers_raw().await;
    let overrides = state.store.get_task_mcp_servers(&task.id).await;
    let allow_custom = state.supervisor.is_local_trusted(&task.id);

    let mut mcp_servers: Vec<crate::mcp::McpServerSummary> = registry
        .iter()
        .filter(|r| r.enabled && r.matches_workspace(&task.effective_cwd))
        .map(|r| r.summary("registry"))
        .collect();
    for (idx, entry) in overrides.iter().enumerate() {
        if !allow_custom && crate::mcp::is_stdio_acp_entry(entry) {
            continue;
        }
        let summary = crate::mcp::summarize_acp_entry(entry, idx, "session");
        if let Some(existing) = mcp_servers.iter_mut().find(|s| s.name == summary.name) {
            *existing = summary;
        } else {
            mcp_servers.push(summary);
        }
    }

    Ok(json!({
        "taskId": task.id,
        "effectiveCwd": task.effective_cwd,
        "files": files,
        "mcpServers": mcp_servers,
    }))
}

async fn handle_context_commands(state: &Arc<AppState>, params: &Value) -> RpcResult<Value> {
    let task = resolve_task_for_context(state, params).await?;
    let cwd = task.effective_cwd.clone();
    let driver_kind = task.driver_kind.clone();
    let commands =
        tokio::task::spawn_blocking(move || crate::mcp::discover_commands(&cwd, &driver_kind))
            .await
            .map_err(internal_err)?;
    Ok(json!({
        "taskId": task.id,
        "effectiveCwd": task.effective_cwd,
        "driverKind": task.driver_kind,
        "commands": commands,
    }))
}

async fn fetch_filtered_events_page(
    state: &Arc<AppState>,
    tid: Option<String>,
    after: i64,
    before: Option<i64>,
    is_backward: bool,
    limit: i64,
    visibility: (bool, bool),
) -> RpcResult<(Vec<EventEnvelope>, bool)> {
    let (include_gates, include_evidence) = visibility;
    let lim = limit.clamp(1, 500) as usize;
    let batch_limit = (lim as i64).clamp(64, 500);
    if is_backward {
        let mut cursor = before;
        let mut collected_rev = Vec::with_capacity(lim);
        let mut has_more = false;
        'backward: loop {
            let (batch, raw_has_more) = state
                .store
                .recent_events_page(tid.clone(), cursor, batch_limit)
                .await;
            let Some(oldest_seq) = batch.first().map(|e| e.seq) else {
                break;
            };
            for ev in batch.into_iter().rev() {
                if event_visible_to_auth(&ev.kind, include_gates, include_evidence) {
                    if collected_rev.len() < lim {
                        collected_rev.push(ev);
                    } else {
                        has_more = true;
                        break 'backward;
                    }
                }
            }
            if !raw_has_more || oldest_seq <= 1 || cursor == Some(oldest_seq) {
                break;
            }
            cursor = Some(oldest_seq);
        }
        collected_rev.reverse();
        Ok((collected_rev, has_more))
    } else {
        let mut cursor = after;
        let mut collected = Vec::with_capacity(lim);
        let mut has_more = false;
        'forward: loop {
            let (batch, raw_has_more) = state
                .store
                .events_after_page(tid.clone(), cursor, batch_limit)
                .await?;
            if batch.is_empty() {
                break;
            }
            for ev in batch {
                cursor = ev.seq;
                if event_visible_to_auth(&ev.kind, include_gates, include_evidence) {
                    if collected.len() < lim {
                        collected.push(ev);
                    } else {
                        has_more = true;
                        break 'forward;
                    }
                }
            }
            if !raw_has_more {
                break;
            }
        }
        Ok((collected, has_more))
    }
}

async fn resolve_task_for_context(state: &Arc<AppState>, params: &Value) -> RpcResult<TaskRecord> {
    if let Some(tid) = params.get("taskId").and_then(Value::as_str) {
        return state
            .store
            .get_task(tid)
            .await?
            .ok_or_else(|| RpcError::not_found("task not found"));
    }
    if let Some(th) = params.get("threadId").and_then(Value::as_str) {
        if let Some(t) = state.store.get_task_by_thread(th).await? {
            return Ok(t);
        }
        if let Some(t) = state.store.get_task(th).await? {
            return Ok(t);
        }
    }
    Err(RpcError::not_found(
        "task/thread not found for context operation",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::registry::{local_test_auth, remote_test_auth};
    use crate::store::test_launch_req;

    #[tokio::test]
    async fn task_list_and_task_get_return_persisted_tasks_and_enforce_scope() {
        let (dir, state) = AppState::for_test().await;
        let (task, _) = state
            .store
            .create_task(&test_launch_req("rpc task test", dir.path()), "autonomy")
            .await
            .unwrap();

        let auth = local_test_auth();
        let ctx = RpcContext {
            state: &state,
            auth: &auth,
        };

        let listed = TASK_CAPABILITY
            .dispatch(&ctx, "task.list", json!({ "limit": 10 }))
            .await
            .unwrap();
        assert_eq!(listed["tasks"].as_array().unwrap().len(), 1);
        assert_eq!(listed["tasks"][0]["id"], task.id);

        let mission = TASK_CAPABILITY
            .dispatch(&ctx, "task.get", json!({ "taskId": task.id }))
            .await
            .unwrap();
        assert_eq!(mission["task"]["id"], task.id);
        assert_eq!(mission["mode"], "autonomy");

        let denied_auth = remote_test_auth(&[]);
        let denied_ctx = RpcContext {
            state: &state,
            auth: &denied_auth,
        };
        let err = TASK_CAPABILITY
            .dispatch(&denied_ctx, "task.list", json!({}))
            .await
            .unwrap_err();
        assert_eq!(err.code, "POLICY_DENIED");
    }
}
