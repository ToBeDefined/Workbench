use super::{app_err_from_rpc, upgrade_state};
use crate::AppState;
use crate::read_model;
use crate::types::*;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::{Arc, Weak};
use workstation_application::{
    AppError, BoxFuture, ForkTaskInput, GateInfo, GateResolveInput, TaskGatePort,
    WorktreeCleanupInput,
};

pub(super) struct ServerTaskGatePort {
    pub(super) state: Weak<AppState>,
}

async fn resolve_task_for_context_ids(
    state: &Arc<AppState>,
    task_id: Option<&str>,
    thread_id: Option<&str>,
) -> Result<TaskRecord, AppError> {
    if let Some(tid) = task_id {
        return state
            .store
            .get_task(tid)
            .await
            .map_err(app_err_from_rpc)?
            .ok_or_else(|| AppError::not_found("task not found"));
    }
    if let Some(th) = thread_id {
        if let Some(t) = state
            .store
            .get_task_by_thread(th)
            .await
            .map_err(app_err_from_rpc)?
        {
            return Ok(t);
        }
        if let Some(t) = state.store.get_task(th).await.map_err(app_err_from_rpc)? {
            return Ok(t);
        }
    }
    Err(AppError::not_found(
        "task/thread not found for context operation",
    ))
}

impl TaskGatePort for ServerTaskGatePort {
    fn list_tasks(&self, params: Value, include_gates: bool) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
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
            let archive_filter = crate::store::ArchiveFilter::from_rpc_params(&params);
            let tasks = state
                .store
                .list_tasks_with_archive(status, archive_filter, limit, cur_ts, cur_id)
                .await
                .map_err(app_err_from_rpc)?;
            let next = tasks
                .last()
                .map(|t| json!({ "cursorUpdatedAt": t.updated_at, "cursorId": t.id }));
            let open_g = if include_gates {
                state
                    .store
                    .list_gates(Some("open".into()), None, 200)
                    .await
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            let seq_max = tasks.iter().map(|t| t.last_seq).max().unwrap_or(0);
            Ok(json!({
                "tasks": tasks,
                "gates": open_g,
                "nextCursor": next,
                "seq": seq_max,
                "version": seq_max,
            }))
        })
    }

    fn search_tasks_and_events(
        &self,
        query: String,
        limit: Option<i64>,
        include_gates: bool,
        include_evidence: bool,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let resp = state
                .store
                .search_tasks_and_events(query, limit, include_gates, include_evidence)
                .await
                .map_err(app_err_from_rpc)?;
            serde_json::to_value(resp).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn list_threads(&self, task_id: Option<String>, limit: i64) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let mut threads = Vec::new();
            if let Some(tid) = task_id {
                if let Some(t) = state.store.get_task(&tid).await.map_err(app_err_from_rpc)? {
                    let id = t.thread_id.clone().unwrap_or_else(|| t.id.clone());
                    threads.push(json!({
                        "id": id, "threadId": id, "taskId": t.id,
                        "driverKind": t.driver_kind, "status": t.status, "title": t.title
                    }));
                }
            } else {
                let ts = state
                    .store
                    .list_tasks(None, limit, None, None)
                    .await
                    .unwrap_or_default();
                for t in ts {
                    let id = t.thread_id.clone().unwrap_or_else(|| t.id.clone());
                    threads.push(json!({
                        "id": id, "threadId": id, "taskId": t.id,
                        "driverKind": t.driver_kind, "status": t.status, "title": t.title
                    }));
                }
            }
            Ok(json!({ "threads": threads }))
        })
    }

    fn get_mission(&self, task_id: &str, include_gates: bool) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            read_model::build_mission(&state, &tid, include_gates)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn interrupt_turn(&self, task_id: &str) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let t = state
                .supervisor
                .interrupt_turn(&state, &tid)
                .await
                .map_err(app_err_from_rpc)?;
            Ok(json!({ "ok": true, "task": t, "status": t.status }))
        })
    }

    fn cancel_task(&self, task_id: &str) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let t = state
                .supervisor
                .cancel_task(&state, &tid)
                .await
                .map_err(app_err_from_rpc)?;
            Ok(json!({ "task": t, "status": t.status }))
        })
    }

    fn pause_task(&self, task_id: &str) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let t = state
                .supervisor
                .pause_task(&state, &tid)
                .await
                .map_err(app_err_from_rpc)?;
            Ok(json!({ "task": t, "status": t.status }))
        })
    }

    fn resume_task(&self, task_id: &str) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let t = state
                .supervisor
                .resume_task(&state, &tid)
                .await
                .map_err(app_err_from_rpc)?;
            Ok(json!({ "task": t, "status": t.status }))
        })
    }

    fn retry_task(&self, task_id: &str) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let t = state
                .supervisor
                .retry_task(&state, &tid)
                .await
                .map_err(app_err_from_rpc)?;
            Ok(json!({ "task": t, "status": t.status }))
        })
    }

    fn list_checkpoints(&self, task_id: &str, limit: i64) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let task = state
                .store
                .get_task(&tid)
                .await
                .map_err(app_err_from_rpc)?
                .ok_or_else(|| AppError::not_found("task not found"))?;
            let checkpoints = state
                .store
                .list_checkpoints(&task.id, limit)
                .await
                .map_err(app_err_from_rpc)?;
            let is_git = crate::gitops::is_git_repo(Path::new(&task.effective_cwd)).await;
            Ok(json!({
                "taskId": task.id,
                "isGitRepo": is_git,
                "checkpoints": checkpoints,
            }))
        })
    }

    fn rewind_task(&self, task_id: &str, checkpoint_id: &str) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        let cid = checkpoint_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .supervisor
                .rewind_task(&state, &tid, &cid)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn fork_task(
        &self,
        task_id: &str,
        checkpoint_id: &str,
        input: ForkTaskInput,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        let cid = checkpoint_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .supervisor
                .fork_task(
                    &state,
                    &tid,
                    &cid,
                    crate::supervisor::ForkTaskOptions {
                        title: input.title,
                        prompt: input.prompt,
                        driver_kind: input.driver_kind,
                        authorize_local: input.authorize_local,
                    },
                )
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn archive_task(
        &self,
        task_id: &str,
        archived: bool,
        cleanup: WorktreeCleanupInput,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let opts = crate::supervisor::WorktreeCleanupOptions {
                force: cleanup.force,
                keep_worktree: cleanup.keep_worktree,
            };
            state
                .supervisor
                .archive_task(&state, &tid, archived, opts)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn delete_task(&self, task_id: &str, cleanup: WorktreeCleanupInput) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let opts = crate::supervisor::WorktreeCleanupOptions {
                force: cleanup.force,
                keep_worktree: cleanup.keep_worktree,
            };
            state
                .supervisor
                .delete_task(&state, &tid, opts)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn submit_prompt(&self, params: Value) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let req: PromptSubmitRequest = serde_json::from_value(params)
                .map_err(|e| AppError::invalid(format!("invalid prompt.submit: {}", e)))?;
            state
                .supervisor
                .submit_prompt(&state, &req)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn list_gates(
        &self,
        status: Option<String>,
        task_id: Option<String>,
        limit: i64,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let gates = state
                .store
                .list_gates(status, task_id, limit)
                .await
                .map_err(app_err_from_rpc)?;
            Ok(json!({ "gates": gates }))
        })
    }

    fn get_gate(&self, gate_id: &str) -> BoxFuture<'_, Option<GateInfo>> {
        let weak = self.state.clone();
        let gid = gate_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let g = state.store.get_gate(&gid).await.map_err(app_err_from_rpc)?;
            Ok(g.map(|g| GateInfo {
                id: g.id,
                kind: g.kind,
                status: g.status,
                risk_class: g.risk_class,
                is_secret: g.is_secret,
                prefill: g.prefill,
            }))
        })
    }

    fn store_ephemeral_secret_input(&self, gate_id: &str, note: String) {
        if let Some(state) = self.state.upgrade() {
            state.supervisor.store_ephemeral_secret_input(gate_id, note);
        }
    }

    fn take_ephemeral_secret_input(&self, gate_id: &str) {
        if let Some(state) = self.state.upgrade() {
            let _ = state.supervisor.take_ephemeral_secret_input(gate_id);
        }
    }

    fn resolve_gate_with_transition(&self, req: &GateResolveInput) -> BoxFuture<'_, (Value, bool)> {
        let weak = self.state.clone();
        let rpc_req = GateResolveRequest {
            gate_id: req.gate_id.clone(),
            choice: req.choice.clone(),
            note: req.note.clone(),
            expected_revision: req.expected_revision,
            idempotency_key: req.idempotency_key.clone(),
            action_digest: req.action_digest.clone(),
        };
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let (updated, transitioned) = state
                .store
                .resolve_gate_with_transition(&rpc_req)
                .await
                .map_err(app_err_from_rpc)?;
            let val =
                serde_json::to_value(&updated).map_err(|e| AppError::internal(e.to_string()))?;
            Ok((val, transitioned))
        })
    }

    fn handle_gate_resolved_followup(
        &self,
        gate_json: Value,
        transitioned: bool,
    ) -> BoxFuture<'_, ()> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let updated: GateRecord =
                serde_json::from_value(gate_json).map_err(|e| AppError::internal(e.to_string()))?;
            if transitioned {
                state
                    .supervisor
                    .handle_gate_resolved_followup(&state, &updated)
                    .await;
            } else {
                state.supervisor.notify_gate_resolved(updated);
            }
            Ok(())
        })
    }

    fn publish_overview_push(&self, payload: Value) {
        if let Some(state) = self.state.upgrade() {
            state.hub.publish_push("overview", payload);
        }
    }

    fn preview_context(
        &self,
        task_id: Option<String>,
        thread_id: Option<String>,
        target_driver: &str,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let target = target_driver.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let task =
                resolve_task_for_context_ids(&state, task_id.as_deref(), thread_id.as_deref())
                    .await?;
            let cap = crate::capsule::build_capsule(&state.store, &task, &target).await;
            Ok(json!({
                "threadId": task.thread_id.unwrap_or_else(|| task.id.clone()),
                "taskId": task.id,
                "fromDriver": task.driver_kind,
                "targetDriverKind": target,
                "estimatedTokens": cap.estimated_tokens,
                "estimated_tokens": cap.estimated_tokens,
                "omittedCount": cap.omitted_count,
                "omitted_count": cap.omitted_count,
                "summaryMarkdown": cap.summary_markdown,
                "capsule": cap.capsule,
            }))
        })
    }

    fn context_instructions(
        &self,
        task_id: Option<String>,
        thread_id: Option<String>,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let task =
                resolve_task_for_context_ids(&state, task_id.as_deref(), thread_id.as_deref())
                    .await?;
            let cwd = task.effective_cwd.clone();
            let files =
                tokio::task::spawn_blocking(move || crate::mcp::discover_instructions(&cwd))
                    .await
                    .map_err(|e| AppError::internal(e.to_string()))?;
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
        })
    }

    fn context_commands(
        &self,
        task_id: Option<String>,
        thread_id: Option<String>,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let task =
                resolve_task_for_context_ids(&state, task_id.as_deref(), thread_id.as_deref())
                    .await?;
            let cwd = task.effective_cwd.clone();
            let driver_kind = task.driver_kind.clone();
            let commands = tokio::task::spawn_blocking(move || {
                crate::mcp::discover_commands(&cwd, &driver_kind)
            })
            .await
            .map_err(|e| AppError::internal(e.to_string()))?;
            Ok(json!({
                "taskId": task.id,
                "effectiveCwd": task.effective_cwd,
                "driverKind": task.driver_kind,
                "commands": commands,
            }))
        })
    }

    fn resolve_task_id_by_thread(&self, thread_id: &str) -> BoxFuture<'_, Option<String>> {
        let weak = self.state.clone();
        let th = thread_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            if let Ok(Some(t)) = state.store.get_task_by_thread(&th).await {
                return Ok(Some(t.id));
            }
            if let Ok(Some(t)) = state.store.get_task(&th).await {
                return Ok(Some(t.id));
            }
            Ok(None)
        })
    }

    fn recent_events_page(
        &self,
        task_id: Option<String>,
        before: Option<i64>,
        limit: i64,
    ) -> BoxFuture<'_, (Vec<EventEnvelope>, bool)> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            Ok(state.store.recent_events_page(task_id, before, limit).await)
        })
    }

    fn events_after_page(
        &self,
        task_id: Option<String>,
        after: i64,
        limit: i64,
    ) -> BoxFuture<'_, (Vec<EventEnvelope>, bool)> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .store
                .events_after_page(task_id, after, limit)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn events_after(
        &self,
        task_id: Option<String>,
        after: i64,
        limit: i64,
    ) -> BoxFuture<'_, Vec<EventEnvelope>> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .store
                .events_after(task_id, after, limit)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn switch_driver(
        &self,
        task_id: Option<String>,
        thread_id: Option<String>,
        target_driver: &str,
        driver_command: Option<String>,
        allow_full: bool,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let target = target_driver.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let task =
                resolve_task_for_context_ids(&state, task_id.as_deref(), thread_id.as_deref())
                    .await?;
            state
                .supervisor
                .switch_driver(&state, &task.id, &target, driver_command, allow_full)
                .await
                .map_err(app_err_from_rpc)
        })
    }
}
