use super::launch_ops::{
    build_capability_manifest, doctor_payload, execute_workstation_launch, execute_worktree_prune,
    execute_worktree_remove, list_drivers_payload, resolve_pool_import_paths,
};
use super::{app_err_from_rpc, auth_from_actor, check_remote_verify_commands_app, upgrade_state};
use crate::AppState;
use crate::drivers;
use crate::read_model;
use crate::types::*;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Weak;
use workstation_application::{ActorContext, AppError, BoxFuture, SystemOpsPort, VerifyTaskInfo};

pub(super) struct ServerSystemOpsPort {
    pub(super) state: Weak<AppState>,
}

impl SystemOpsPort for ServerSystemOpsPort {
    fn health(&self, include_paths: bool) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let db_stats = state.store.db_stats().await;
            let mut resp = json!({
                "ok": true,
                "engine": "rust-workstation-server",
                "version": env!("CARGO_PKG_VERSION"),
                "pid": std::process::id(),
                "protocolVersion": 1,
                "uptimeMs": now_ms() - state.started_at,
                "connectedClients": state.hub.client_count(),
                "db": db_stats,
            });
            if include_paths && let Some(obj) = resp.as_object_mut() {
                obj.insert("socketPath".into(), json!(state.config.socket_path));
                obj.insert("home".into(), json!(state.config.home));
            }
            Ok(resp)
        })
    }

    fn schemas(&self) -> Value {
        crate::types::export_json_schemas()
    }

    fn capabilities(&self, include_binary_path: bool) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let manifest = build_capability_manifest(&state, include_binary_path);
            serde_json::to_value(manifest).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn launch(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let actor = actor.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            execute_workstation_launch(&state, params, &actor).await
        })
    }

    fn overview(&self, limit: i64, params: Value, include_gates: bool) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let archive_filter = crate::store::ArchiveFilter::from_rpc_params(&params);
            Ok(
                read_model::build_overview_with_filter(
                    &state,
                    limit,
                    archive_filter,
                    include_gates,
                )
                .await,
            )
        })
    }

    fn mission(&self, task_id: &str, include_gates: bool) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            read_model::build_mission(&state, &tid, include_gates)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn resources(&self) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            Ok(read_model::build_resources(&state).await)
        })
    }

    fn new_subscription_id(&self) -> String {
        new_id("sub")
    }

    fn list_pool_slots(&self) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            Ok(json!({ "slots": state.store.list_pool_slots().await }))
        })
    }

    fn import_pool_slots(
        &self,
        raw_paths: Vec<String>,
        labels: Vec<String>,
        reset_cmd: Option<String>,
        actor: &ActorContext,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let paths = resolve_pool_import_paths(&state, &auth, &raw_paths)
                .await
                .map_err(app_err_from_rpc)?;
            if let Some(cmd) = reset_cmd.as_deref() {
                workstation_application::policy::validate_pool_reset_command(cmd, &paths[0])
                    .map_err(|reason| {
                        AppError::forbidden_with_reason(reason, "command_policy_denied")
                    })?;
            }
            let slots = state
                .store
                .import_pool_slots(paths, labels, reset_cmd)
                .await
                .map_err(app_err_from_rpc)?;
            state
                .hub
                .publish_push("overview", json!({ "reason": "pool_changed" }));
            Ok(json!({ "slots": slots }))
        })
    }

    fn release_pool_slot(
        &self,
        slot_id: &str,
        task_id: &str,
        quarantine: bool,
    ) -> BoxFuture<'_, ()> {
        let weak = self.state.clone();
        let sid = slot_id.to_string();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .store
                .release_pool_slot(&sid, &tid, quarantine)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn worktree_remove(&self, params: Value) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            execute_worktree_remove(&state, &params)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn worktree_prune(&self, params: Value) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            execute_worktree_prune(&state, &params)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn list_devices(&self) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let devices = read_model::build_resources(&state)
                .await
                .get("devices")
                .cloned()
                .unwrap_or_else(|| json!([]));
            Ok(json!({ "devices": devices }))
        })
    }

    fn acquire_device(&self, device_id: &str, task_id: &str, ttl_ms: i64) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let did = device_id.to_string();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let lease = state
                .store
                .acquire_device(&did, &tid, ttl_ms)
                .await
                .map_err(app_err_from_rpc)?;
            serde_json::to_value(lease).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn release_device(&self, device_id: &str, task_id: &str) -> BoxFuture<'_, ()> {
        let weak = self.state.clone();
        let did = device_id.to_string();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .store
                .release_device(&did, &tid)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn get_verify_task(&self, task_id: &str) -> BoxFuture<'_, Option<VerifyTaskInfo>> {
        let weak = self.state.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let t = state.store.get_task(&tid).await.map_err(app_err_from_rpc)?;
            Ok(t.map(|t| VerifyTaskInfo {
                id: t.id,
                effective_cwd: t.effective_cwd,
                autonomy_profile: t.autonomy_profile,
                verify_commands: t.verify_commands,
                protected_paths: t.protected_paths,
            }))
        })
    }

    fn check_remote_verify_commands(
        &self,
        commands: &[String],
        cwd: &str,
        autonomy_profile: &str,
    ) -> Result<(), AppError> {
        check_remote_verify_commands_app(commands, cwd, autonomy_profile)
    }

    fn effective_verify_policy_profile(&self, task_id: &str, default_profile: &str) -> String {
        if let Some(state) = self.state.upgrade() {
            state
                .supervisor
                .effective_verify_policy_profile(task_id, default_profile)
                .to_string()
        } else {
            default_profile.to_string()
        }
    }

    fn execute_verify(&self, task: &VerifyTaskInfo, policy_profile: &str) -> BoxFuture<'_, Value> {
        let task = task.clone();
        let profile = policy_profile.to_string();
        Box::pin(async move {
            let snap = crate::verify::snapshot_protected_async(
                Path::new(&task.effective_cwd),
                &task.protected_paths,
            )
            .await;
            let res = crate::verify::execute_verification_with_policy(
                &task.verify_commands,
                Path::new(&task.effective_cwd),
                &snap,
                crate::verify::VERIFY_TIMEOUT_MS,
                None,
                &profile,
            )
            .await;
            Ok(json!({
                "status": res.status,
                "summary": res.summary,
                "treeHash": res.tree_hash,
                "signatureHash": res.signature_hash,
                "protectedViolations": res.protected_violations,
            }))
        })
    }

    fn analyze_command(
        &self,
        command: &str,
        cwd: &str,
        autonomy_profile: &str,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let cmd = command.to_string();
        let cwd = cwd.to_string();
        let prof = autonomy_profile.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let rules = state
                .store
                .list_active_policy_rules_for_workspace(&cwd)
                .await;
            let (dec, _, matched_rule) = workstation_application::policy::evaluate_shell_with_rules(
                &cmd, &cwd, &prof, &rules,
            );
            Ok(json!({
                "allowedWithoutGate": dec.allowed_without_gate,
                "riskClass": dec.risk_class,
                "reason": dec.reason,
                "actionDigest": dec.action_digest,
                "matchedRule": matched_rule,
            }))
        })
    }

    fn list_policy_rules(
        &self,
        scope: Option<String>,
        workspace_root: Option<String>,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let rules = state
                .store
                .list_policy_rules(scope, workspace_root)
                .await
                .map_err(app_err_from_rpc)?;
            Ok(json!({ "rules": rules }))
        })
    }

    fn add_policy_rule(&self, params: Value, created_by: &str) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let created_by = created_by.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let workspace_root = params
                .get("workspaceRoot")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let scope = params.get("scope").and_then(Value::as_str).unwrap_or(
                if workspace_root.is_some() {
                    "workspace"
                } else {
                    "global"
                },
            );
            let max_risk_class = params
                .get("maxRiskClass")
                .and_then(Value::as_str)
                .unwrap_or("medium");
            let (program, prefix_tokens) = if let Some(cmd_prefix) = params
                .get("commandPrefix")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                workstation_application::policy::parse_command_prefix_rule_detailed(cmd_prefix)
                    .map_err(|e| AppError::invalid_with_reason(e.message, e.reason_code))?
            } else {
                let prog = params
                    .get("program")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        AppError::invalid_with_reason(
                            "commandPrefix or program is required",
                            "policy_prefix_empty",
                        )
                    })?;
                let tokens: Vec<String> = params
                    .get("prefixTokens")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(|s| s.to_string()))
                            .collect()
                    })
                    .unwrap_or_default();
                workstation_application::policy::validate_policy_rule_spec_detailed(prog, &tokens)
                    .map_err(|e| AppError::invalid_with_reason(e.message, e.reason_code))?
            };
            let rule = state
                .store
                .add_policy_rule(
                    scope,
                    workspace_root,
                    &program,
                    prefix_tokens,
                    max_risk_class,
                    &created_by,
                )
                .await
                .map_err(app_err_from_rpc)?;
            Ok(json!({ "rule": rule }))
        })
    }

    fn delete_policy_rule(&self, id: &str) -> BoxFuture<'_, ()> {
        let weak = self.state.clone();
        let id = id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .store
                .delete_policy_rule(&id)
                .await
                .map(|_| ())
                .map_err(app_err_from_rpc)
        })
    }

    fn list_drivers(&self, include_binary_path: bool) -> Value {
        if let Some(state) = self.state.upgrade() {
            list_drivers_payload(&state, include_binary_path)
        } else {
            json!({ "drivers": [] })
        }
    }

    fn doctor(&self, include_paths: bool) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let omp = drivers::resolve_omp_bin(state.config.omp_bin.as_deref());
            let git_ok = if tokio::fs::try_exists("/usr/bin/git").await.unwrap_or(false) {
                true
            } else {
                let mut cmd = tokio::process::Command::new("git");
                cmd.arg("--version")
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .kill_on_drop(true);
                tokio::time::timeout(std::time::Duration::from_secs(5), cmd.status())
                    .await
                    .ok()
                    .and_then(|r| r.ok())
                    .map(|s| s.success())
                    .unwrap_or(false)
            };
            Ok(doctor_payload(
                omp.ok(),
                git_ok,
                &state.config.socket_path,
                include_paths,
            ))
        })
    }

    fn create_token(
        &self,
        principal_id: &str,
        scopes: Vec<String>,
        ttl_ms: Option<i64>,
        jwk: Option<Value>,
        kind: &str,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let pid = principal_id.to_string();
        let kind = kind.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .auth
                .create_token(&pid, scopes, ttl_ms, jwk, &kind)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn step_up(&self, params: Value, actor: &ActorContext, peer: &str) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let actor = actor.clone();
        let peer = peer.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            if peer == "uds" {
                return state
                    .auth
                    .create_token(
                        "stepup",
                        vec!["gate:resolve".into(), "gate:resolve:elevated".into()],
                        Some(5 * 60_000),
                        params.get("jwk").cloned(),
                        "step_up",
                    )
                    .await
                    .map_err(app_err_from_rpc);
            }
            let ip_key = peer.strip_prefix("ws:").unwrap_or(&peer);
            let principal_key = format!("stepup:{}", actor.actor_id);
            if state.auth.is_ip_locked(ip_key) || state.auth.is_ip_locked(&principal_key) {
                return Err(AppError::rate_limited(
                    "too many failed step-up attempts",
                    "locked",
                ));
            }
            let code = params.get("totpCode").and_then(Value::as_str).unwrap_or("");
            let secret = state.config.totp_secret_hex.as_deref().ok_or_else(|| {
                AppError::wire(
                    "STEP_UP_UNAVAILABLE",
                    "TOTP step-up secret not configured on server",
                    400,
                )
            })?;
            if !state.auth.verify_totp(secret, code).await {
                state.auth.record_auth_failure(ip_key);
                state.auth.record_auth_failure(&principal_key);
                return Err(AppError::forbidden("invalid or replayed TOTP code"));
            }
            state.auth.record_auth_success(ip_key);
            state.auth.record_auth_success(&principal_key);
            state
                .auth
                .create_token(
                    &format!("stepup:{}", actor.actor_id),
                    vec!["gate:resolve".into(), "gate:resolve:elevated".into()],
                    Some(5 * 60_000),
                    params.get("jwk").cloned(),
                    "step_up",
                )
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn setting_get(&self, key: &str) -> BoxFuture<'_, Option<String>> {
        let weak = self.state.clone();
        let key = key.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            Ok(state.store.meta_get(&key).await)
        })
    }

    fn setting_set(&self, key: &str, value: &str) -> BoxFuture<'_, ()> {
        let weak = self.state.clone();
        let key = key.to_string();
        let value = value.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .store
                .meta_set(&key, &value)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn mcp_list(&self, params: Value) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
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

    fn mcp_upsert(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let actor = actor.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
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
            let record = crate::mcp::validate_and_build_record(input, existing_ref)
                .map_err(app_err_from_rpc)?;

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

    fn mcp_delete(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let actor = actor.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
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
}
