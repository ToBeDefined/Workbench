use super::super::app_err_from_rpc;
use crate::AppState;
use crate::types::*;
use serde_json::{Value, json};
use std::sync::Arc;
use workstation_application::{AppError, BoxFuture};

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

pub(super) fn preview_context<'a>(
    state: &'a Arc<AppState>,
    task_id: Option<String>,
    thread_id: Option<String>,
    target_driver: &str,
) -> BoxFuture<'a, Value> {
    let target = target_driver.to_string();
    Box::pin(async move {
        let task =
            resolve_task_for_context_ids(state, task_id.as_deref(), thread_id.as_deref()).await?;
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

pub(super) fn context_instructions<'a>(
    state: &'a Arc<AppState>,
    task_id: Option<String>,
    thread_id: Option<String>,
) -> BoxFuture<'a, Value> {
    Box::pin(async move {
        let task =
            resolve_task_for_context_ids(state, task_id.as_deref(), thread_id.as_deref()).await?;
        let cwd = task.effective_cwd.clone();
        let files = tokio::task::spawn_blocking(move || crate::mcp::discover_instructions(&cwd))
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

pub(super) fn context_commands<'a>(
    state: &'a Arc<AppState>,
    task_id: Option<String>,
    thread_id: Option<String>,
) -> BoxFuture<'a, Value> {
    Box::pin(async move {
        let task =
            resolve_task_for_context_ids(state, task_id.as_deref(), thread_id.as_deref()).await?;
        let cwd = task.effective_cwd.clone();
        let driver_kind = task.driver_kind.clone();
        let commands =
            tokio::task::spawn_blocking(move || crate::mcp::discover_commands(&cwd, &driver_kind))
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

pub(super) fn switch_driver<'a>(
    state: &'a Arc<AppState>,
    task_id: Option<String>,
    thread_id: Option<String>,
    target_driver: &str,
    driver_command: Option<String>,
    allow_full: bool,
) -> BoxFuture<'a, Value> {
    let target = target_driver.to_string();
    Box::pin(async move {
        let task =
            resolve_task_for_context_ids(state, task_id.as_deref(), thread_id.as_deref()).await?;
        state
            .supervisor
            .switch_driver(state, &task.id, &target, driver_command, allow_full)
            .await
            .map_err(app_err_from_rpc)
    })
}
