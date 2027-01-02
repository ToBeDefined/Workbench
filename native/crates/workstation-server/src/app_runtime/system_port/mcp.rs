use crate::AppState;
use crate::app_runtime::app_err_from_rpc;
use crate::types::RpcError;
use serde_json::{Value, json};
use std::sync::Arc;
use workstation_application::{ActorContext, AppError, BoxFuture};

pub(super) fn mcp_list<'a>(state: &'a Arc<AppState>, params: Value) -> BoxFuture<'a, Value> {
    Box::pin(async move {
        let ws_filter = params
            .get("workspaceRoot")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let enabled_only = params
            .get("enabledOnly")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let raw = state.store.list_mcp_servers_raw().await;
        let servers: Vec<crate::mcp::McpServerView> = raw
            .iter()
            .filter(|r| !enabled_only || r.enabled)
            .filter(|r| ws_filter.map(|ws| r.matches_workspace(ws)).unwrap_or(true))
            .map(|r| r.redacted_view())
            .collect();
        Ok(json!({ "servers": servers }))
    })
}

pub(super) fn mcp_upsert<'a>(
    state: &'a Arc<AppState>,
    params: Value,
    actor: &ActorContext,
) -> BoxFuture<'a, Value> {
    let actor = actor.clone();
    Box::pin(async move {
        let raw_input = params.get("server").unwrap_or(&params);
        let input: crate::mcp::McpServerUpsertInput = serde_json::from_value(raw_input.clone())
            .map_err(|e| AppError::invalid(format!("invalid mcp.upsert params: {}", e)))?;

        workstation_application::security_policy::reject_remote_mcp_stdio(
            &actor,
            &input.transport,
            input.command.as_deref(),
        )?;

        let mut servers = state.store.list_mcp_servers_raw().await;
        let existing_idx = input
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|id| servers.iter().position(|s| s.id == id))
            .or_else(|| {
                let trimmed_name = input.name.trim();
                servers
                    .iter()
                    .position(|s| s.name.eq_ignore_ascii_case(trimmed_name))
            });

        if let Some(idx) = existing_idx {
            let existing = &servers[idx];
            workstation_application::security_policy::reject_remote_mcp_stdio(
                &actor,
                &existing.transport,
                existing.command.as_deref(),
            )?;
        }

        if !actor.has_scope("local:control") {
            return Err(AppError::forbidden_with_reason(
                "missing required scope 'local:control'",
                "scope_missing",
            ));
        }

        let existing_ref = existing_idx.map(|i| &servers[i]);
        let record =
            crate::mcp::validate_and_build_record(input, existing_ref).map_err(app_err_from_rpc)?;

        if servers
            .iter()
            .enumerate()
            .any(|(i, s)| Some(i) != existing_idx && s.name.eq_ignore_ascii_case(&record.name))
        {
            return Err(app_err_from_rpc(RpcError::conflict(
                "MCP_NAME_CONFLICT",
                format!("MCP server named '{}' already exists", record.name),
            )));
        }

        let view = record.redacted_view();
        if let Some(idx) = existing_idx {
            servers[idx] = record;
        } else {
            servers.push(record);
        }
        state
            .store
            .save_mcp_servers_raw(&servers)
            .await
            .map_err(app_err_from_rpc)?;
        state
            .hub
            .publish_push("overview", json!({ "reason": "mcp_servers_changed" }));

        let views: Vec<crate::mcp::McpServerView> =
            servers.iter().map(|s| s.redacted_view()).collect();
        Ok(json!({ "server": view, "servers": views }))
    })
}

pub(super) fn mcp_delete<'a>(
    state: &'a Arc<AppState>,
    params: Value,
    actor: &ActorContext,
) -> BoxFuture<'a, Value> {
    let actor = actor.clone();
    Box::pin(async move {
        let target = params
            .get("id")
            .or_else(|| params.get("serverId"))
            .or_else(|| params.get("name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| AppError::invalid("id or name is required"))?;

        let mut servers = state.store.list_mcp_servers_raw().await;
        let idx = servers
            .iter()
            .position(|s| s.id == target || s.name.eq_ignore_ascii_case(target))
            .ok_or_else(|| AppError::not_found(format!("MCP server '{}' not found", target)))?;

        workstation_application::security_policy::reject_remote_mcp_stdio(
            &actor,
            &servers[idx].transport,
            servers[idx].command.as_deref(),
        )?;

        if !actor.has_scope("local:control") {
            return Err(AppError::forbidden_with_reason(
                "missing required scope 'local:control'",
                "scope_missing",
            ));
        }

        let removed = servers.remove(idx);
        state
            .store
            .save_mcp_servers_raw(&servers)
            .await
            .map_err(app_err_from_rpc)?;
        state
            .hub
            .publish_push("overview", json!({ "reason": "mcp_servers_changed" }));

        Ok(json!({ "ok": true, "deleted": true, "id": removed.id, "name": removed.name }))
    })
}
