use super::ConnAuth;
use super::need_scope;
use super::registry::{RpcCapabilityModule, RpcContext, RpcFuture};
use super::security::{
    check_remote_verify_commands, check_writable_setting_key, is_readable_setting_key,
    reject_remote_driver_overrides, reject_remote_mobile_build_override,
    reject_remote_pool_reset_cmd, reject_remote_workflow_spec_overrides,
};
use crate::AppState;
use crate::drivers;
use crate::hub::has_scope;
use crate::read_model;
use crate::types::*;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

pub(super) struct SystemCapability;

pub(super) static SYSTEM_CAPABILITY: SystemCapability = SystemCapability;

const METHODS: &[&str] = &[
    "system.health",
    "server.info",
    "system.schemas",
    "system.capabilities",
    "workstation.launch",
    "workstation.overview",
    "workstation.mission",
    "workstation.resources",
    "events.subscribe",
    "pool.list",
    "pool.import",
    "pool.release",
    "worktree.remove",
    "worktree.prune",
    "device.list",
    "device.acquire",
    "device.release",
    "verify.run",
    "tools.exec",
    "policy.analyzeCommand",
    "policy.listRules",
    "policy.addRule",
    "policy.deleteRule",
    "driver.list",
    "doctor",
    "auth.createToken",
    "auth.createInvite",
    "auth.stepUp",
    "settings.get",
    "settings.set",
];

impl RpcCapabilityModule for SystemCapability {
    fn id(&self) -> &'static str {
        "system"
    }

    fn display_name(&self) -> &'static str {
        "System & Daemon"
    }

    fn description(&self) -> &'static str {
        "Server health, capability/schema discovery, task launch, overview, resources, pools, auth, and settings"
    }

    fn required_scopes(&self) -> &'static [&'static str] {
        &[
            "local:read",
            "local:control",
            "task:read",
            "task:submit",
            "settings:read",
            "gate:resolve",
        ]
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
                "system.health" | "server.info" => {
                    need_scope(auth, "local:read")?;
                    let db_stats = state.store.db_stats().await;
                    let mut resp = json!({
                        "ok": true, "engine": "rust-workstation-server", "version": env!("CARGO_PKG_VERSION"), "pid": std::process::id(),
                        "protocolVersion": 1, "uptimeMs": now_ms() - state.started_at, "connectedClients": state.hub.client_count(),
                        "db": db_stats,
                    });
                    if auth.full
                        && let Some(obj) = resp.as_object_mut()
                    {
                        obj.insert("socketPath".into(), json!(state.config.socket_path));
                        obj.insert("home".into(), json!(state.config.home));
                    }
                    Ok(resp)
                }
                "system.schemas" => Ok(crate::types::export_json_schemas()),

                "system.capabilities" => {
                    let manifest = build_capability_manifest(state, auth);
                    serde_json::to_value(manifest).map_err(|e| RpcError::internal(e.to_string()))
                }

                "workstation.launch" => {
                    need_scope(auth, "task:submit")?;
                    handle_workstation_launch(state, &params, auth).await
                }

                "workstation.overview" => {
                    need_scope(auth, "task:read")?;
                    let limit = params.get("limit").and_then(Value::as_i64).unwrap_or(100);
                    let archive_filter = crate::store::ArchiveFilter::from_rpc_params(&params);
                    let include_gates = has_scope(&auth.scopes, auth.full, "gate:read");
                    Ok(read_model::build_overview_with_filter(
                        state,
                        limit,
                        archive_filter,
                        include_gates,
                    )
                    .await)
                }

                "workstation.mission" => {
                    need_scope(auth, "task:read")?;
                    let tid = params
                        .get("taskId")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("taskId required"))?;
                    let include_gates = has_scope(&auth.scopes, auth.full, "gate:read");
                    read_model::build_mission(state, tid, include_gates).await
                }

                "workstation.resources" => {
                    need_scope(auth, "local:read")?;
                    Ok(read_model::build_resources(state).await)
                }

                "events.subscribe" => {
                    need_scope(auth, "task:read")?;
                    let sub_id = new_id("sub");
                    Ok(json!({ "subscriptionId": sub_id, "subscribed": true, "ack": true }))
                }

                "pool.list" => {
                    need_scope(auth, "local:read")?;
                    Ok(json!({ "slots": state.store.list_pool_slots().await }))
                }

                "pool.import" => {
                    need_scope(auth, "local:control")?;
                    handle_pool_import(state, auth, &params).await
                }

                "pool.release" => {
                    need_scope(auth, "local:control")?;
                    handle_pool_release(state, &params).await
                }

                "worktree.remove" => {
                    need_scope(auth, "local:control")?;
                    handle_worktree_remove(state, &params).await
                }

                "worktree.prune" => {
                    need_scope(auth, "local:control")?;
                    handle_worktree_prune(state, &params).await
                }

                "device.list" => {
                    need_scope(auth, "local:read")?;
                    Ok(
                        json!({ "devices": read_model::build_resources(state).await.get("devices").cloned().unwrap_or_else(|| json!([])) }),
                    )
                }

                "device.acquire" => {
                    need_scope(auth, "local:control")?;
                    handle_device_acquire(state, &params).await
                }

                "device.release" => {
                    need_scope(auth, "local:control")?;
                    let did = params
                        .get("deviceId")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("deviceId required"))?;
                    let tid = params
                        .get("taskId")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("taskId required"))?;
                    state.store.release_device(did, tid).await?;
                    Ok(json!({ "ok": true }))
                }

                "verify.run" => {
                    need_scope(auth, "task:submit")?;
                    handle_verify_run(state, auth, &params).await
                }

                "tools.exec" | "policy.analyzeCommand" => {
                    need_scope(auth, "local:read")?;
                    handle_analyze_command(state, &params).await
                }

                "policy.listRules" => {
                    need_scope(auth, "local:read")?;
                    let scope = params
                        .get("scope")
                        .and_then(Value::as_str)
                        .map(|s| s.to_string());
                    let workspace_root = params
                        .get("workspaceRoot")
                        .and_then(Value::as_str)
                        .map(|s| s.to_string());
                    let rules = state.store.list_policy_rules(scope, workspace_root).await?;
                    Ok(json!({ "rules": rules }))
                }

                "policy.addRule" => handle_policy_add_rule(state, auth, &params).await,

                "policy.deleteRule" => {
                    if !auth.full {
                        return Err(RpcError::forbidden(
                            "policy rule deletion is only allowed on local UDS",
                        )
                        .with_reason("local_only"));
                    }
                    need_scope(auth, "local:control")?;
                    let id = params
                        .get("id")
                        .or_else(|| params.get("ruleId"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("id required"))?;
                    state.store.delete_policy_rule(id).await?;
                    Ok(json!({ "ok": true, "id": id }))
                }

                "driver.list" => {
                    need_scope(auth, "local:read")?;
                    Ok(list_drivers_payload(state, auth.full))
                }

                "doctor" => {
                    need_scope(auth, "local:read")?;
                    handle_doctor(state, auth).await
                }

                "auth.createToken" | "auth.createInvite" => {
                    handle_auth_create_token(state, auth, &params).await
                }

                "auth.stepUp" => handle_auth_step_up(state, &params, auth).await,

                "settings.get" => {
                    need_scope(auth, "settings:read")?;
                    let key = params.get("key").and_then(Value::as_str).unwrap_or("");
                    if !is_readable_setting_key(key) {
                        return Err(RpcError::forbidden("setting key not in allowlist"));
                    }
                    Ok(json!({ "key": key, "value": state.store.meta_get(key).await }))
                }
                "settings.set" => {
                    need_scope(auth, "local:control")?;
                    let key = params.get("key").and_then(Value::as_str).unwrap_or("");
                    check_writable_setting_key(auth, key)?;
                    let val = params.get("value").and_then(Value::as_str).unwrap_or("");
                    state.store.meta_set(key, val).await?;
                    Ok(json!({ "ok": true }))
                }
                _ => Err(
                    RpcError::new("METHOD_NOT_FOUND", format!("unknown method '{}'", method))
                        .with_reason("method_not_found"),
                ),
            }
        })
    }
}

pub(crate) fn build_capability_manifest(
    state: &AppState,
    auth: &ConnAuth,
) -> workstation_protocol::CapabilityManifest {
    let mut drivers = crate::supervisor::AgentDriverRegistry::default_registry()
        .describe_drivers(state.config.omp_bin.as_deref());
    if !auth.full {
        for d in &mut drivers {
            d.binary_path = None;
        }
    }
    workstation_protocol::CapabilityManifest {
        schema_version: 1,
        engine: "rust-workstation-server".into(),
        server_version: env!("CARGO_PKG_VERSION").into(),
        protocol_version: 1,
        capabilities: super::registry::RpcRouter::default_router().capability_descriptors(),
        drivers,
    }
}

async fn handle_pool_import(
    state: &Arc<AppState>,
    auth: &ConnAuth,
    params: &Value,
) -> RpcResult<Value> {
    if !auth.full {
        return Err(
            RpcError::forbidden("pool.import is only allowed on local UDS")
                .with_reason("local_only"),
        );
    }
    let raw_paths: Vec<String> = params
        .get("paths")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    if raw_paths.is_empty() {
        return Err(RpcError::invalid("paths must be non-empty"));
    }
    let labels: Vec<String> = params
        .get("labels")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let reset_cmd = params
        .get("resetCmd")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());
    reject_remote_pool_reset_cmd(auth, reset_cmd.as_deref())?;
    let paths = resolve_pool_import_paths(state, auth, &raw_paths).await?;
    if let Some(cmd) = reset_cmd.as_deref() {
        crate::policy::validate_pool_reset_command(cmd, &paths[0])
            .map_err(|reason| RpcError::forbidden(reason).with_reason("command_policy_denied"))?;
    }
    let slots = state
        .store
        .import_pool_slots(paths, labels, reset_cmd)
        .await?;
    state
        .hub
        .publish_push("overview", json!({ "reason": "pool_changed" }));
    Ok(json!({ "slots": slots }))
}

async fn handle_pool_release(state: &Arc<AppState>, params: &Value) -> RpcResult<Value> {
    let slot_id = params
        .get("slotId")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid("slotId required"))?;
    let task_id = params.get("taskId").and_then(Value::as_str).unwrap_or("");
    if task_id.is_empty() {
        return Err(RpcError::invalid("taskId required to release a held slot"));
    }
    state
        .store
        .release_pool_slot(
            slot_id,
            task_id,
            params
                .get("quarantine")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        )
        .await?;
    Ok(json!({ "ok": true }))
}

async fn handle_device_acquire(state: &Arc<AppState>, params: &Value) -> RpcResult<Value> {
    let did = params
        .get("deviceId")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid("deviceId required"))?;
    let tid = params
        .get("taskId")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid("taskId required"))?;
    let lease = state
        .store
        .acquire_device(
            did,
            tid,
            params
                .get("ttlMs")
                .and_then(Value::as_i64)
                .unwrap_or(30 * 60_000),
        )
        .await?;
    Ok(json!({ "lease": lease }))
}

async fn handle_verify_run(
    state: &Arc<AppState>,
    auth: &ConnAuth,
    params: &Value,
) -> RpcResult<Value> {
    let tid = params
        .get("taskId")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid("taskId required"))?;
    let t = state
        .store
        .get_task(tid)
        .await?
        .ok_or_else(|| RpcError::not_found("task not found"))?;
    check_remote_verify_commands(
        auth,
        &t.verify_commands,
        &t.effective_cwd,
        &t.autonomy_profile,
    )?;
    let policy_profile = if auth.full {
        state
            .supervisor
            .effective_verify_policy_profile(&t.id, &t.autonomy_profile)
    } else {
        &t.autonomy_profile
    };
    let snap =
        crate::verify::snapshot_protected_async(Path::new(&t.effective_cwd), &t.protected_paths)
            .await;
    let res = crate::verify::execute_verification_with_policy(
        &t.verify_commands,
        Path::new(&t.effective_cwd),
        &snap,
        crate::verify::VERIFY_TIMEOUT_MS,
        None,
        policy_profile,
    )
    .await;
    Ok(json!({
        "status": res.status,
        "summary": res.summary,
        "treeHash": res.tree_hash,
        "signatureHash": res.signature_hash,
        "protectedViolations": res.protected_violations
    }))
}

async fn handle_analyze_command(state: &Arc<AppState>, params: &Value) -> RpcResult<Value> {
    let cmd = params.get("command").and_then(Value::as_str).unwrap_or("");
    let cwd = params.get("cwd").and_then(Value::as_str).unwrap_or(".");
    let prof = params
        .get("autonomyProfile")
        .and_then(Value::as_str)
        .unwrap_or("A2");
    let rules = state
        .store
        .list_active_policy_rules_for_workspace(cwd)
        .await;
    let (dec, _, matched_rule) = crate::policy::evaluate_shell_with_rules(cmd, cwd, prof, &rules);
    Ok(json!({
        "allowedWithoutGate": dec.allowed_without_gate,
        "riskClass": dec.risk_class,
        "reason": dec.reason,
        "actionDigest": dec.action_digest,
        "matchedRule": matched_rule,
    }))
}

async fn handle_policy_add_rule(
    state: &Arc<AppState>,
    auth: &ConnAuth,
    params: &Value,
) -> RpcResult<Value> {
    if !auth.full {
        return Err(
            RpcError::forbidden("policy rule mutation is only allowed on local UDS")
                .with_reason("local_only"),
        );
    }
    need_scope(auth, "local:control")?;
    let workspace_root = params
        .get("workspaceRoot")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let scope =
        params
            .get("scope")
            .and_then(Value::as_str)
            .unwrap_or(if workspace_root.is_some() {
                "workspace"
            } else {
                "global"
            });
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
        crate::policy::parse_command_prefix_rule(cmd_prefix).map_err(RpcError::invalid)?
    } else {
        let prog = params
            .get("program")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| RpcError::invalid("commandPrefix or program is required"))?;
        let tokens: Vec<String> = params
            .get("prefixTokens")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        crate::policy::validate_policy_rule_spec(prog, &tokens).map_err(RpcError::invalid)?
    };
    let created_by = if auth.principal.is_empty() {
        "user"
    } else {
        auth.principal.as_str()
    };
    let rule = state
        .store
        .add_policy_rule(
            scope,
            workspace_root,
            &program,
            prefix_tokens,
            max_risk_class,
            created_by,
        )
        .await?;
    Ok(json!({ "rule": rule }))
}

async fn handle_doctor(state: &Arc<AppState>, auth: &ConnAuth) -> RpcResult<Value> {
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
        auth.full,
    ))
}

async fn handle_auth_create_token(
    state: &Arc<AppState>,
    auth: &ConnAuth,
    params: &Value,
) -> RpcResult<Value> {
    if !auth.full {
        return Err(
            RpcError::forbidden("token minting is only allowed on local UDS")
                .with_reason("local_only"),
        );
    }
    let scopes: Vec<String> = params
        .get("scopes")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_else(|| vec!["task:read".into(), "gate:read".into()]);
    let pid = params
        .get("principalId")
        .and_then(Value::as_str)
        .unwrap_or("remote-user");
    let ttl = params
        .get("ttlMs")
        .and_then(Value::as_i64)
        .or(Some(7 * 24 * 3_600_000));
    let jwk = params.get("jwk").cloned();
    state
        .auth
        .create_token(pid, scopes, ttl, jwk, "access")
        .await
}

async fn handle_auth_step_up(
    state: &Arc<AppState>,
    params: &Value,
    auth: &ConnAuth,
) -> RpcResult<Value> {
    if auth.peer == "uds" {
        // Local step-up returns elevated token bound to optional jwk
        return state
            .auth
            .create_token(
                "stepup",
                vec!["gate:resolve".into(), "gate:resolve:elevated".into()],
                Some(5 * 60_000),
                params.get("jwk").cloned(),
                "step_up",
            )
            .await;
    }
    need_scope(auth, "gate:resolve")?;
    let ip_key = auth.peer.strip_prefix("ws:").unwrap_or(&auth.peer);
    let principal_key = format!("stepup:{}", auth.principal);
    if state.auth.is_ip_locked(ip_key) || state.auth.is_ip_locked(&principal_key) {
        return Err(
            RpcError::new("RATE_LIMITED", "too many failed step-up attempts").with_reason("locked"),
        );
    }
    let code = params.get("totpCode").and_then(Value::as_str).unwrap_or("");
    let secret = state.config.totp_secret_hex.as_deref().ok_or_else(|| {
        RpcError::new(
            "STEP_UP_UNAVAILABLE",
            "TOTP step-up secret not configured on server",
        )
    })?;
    if !state.auth.verify_totp(secret, code).await {
        state.auth.record_auth_failure(ip_key);
        state.auth.record_auth_failure(&principal_key);
        return Err(RpcError::forbidden("invalid or replayed TOTP code"));
    }
    state.auth.record_auth_success(ip_key);
    state.auth.record_auth_success(&principal_key);
    state
        .auth
        .create_token(
            &format!("stepup:{}", auth.principal),
            vec!["gate:resolve".into(), "gate:resolve:elevated".into()],
            Some(5 * 60_000),
            params.get("jwk").cloned(),
            "step_up",
        )
        .await
}

async fn handle_workstation_launch(
    state: &Arc<AppState>,
    params: &Value,
    auth: &ConnAuth,
) -> RpcResult<Value> {
    let mut req: LaunchRequest = serde_json::from_value(params.clone())
        .map_err(|e| RpcError::invalid(format!("invalid launch params: {}", e)))?;
    if req.goal.trim().is_empty() {
        return Err(RpcError::invalid("goal must not be empty"));
    }
    let mode = req.mode.clone().unwrap_or_else(|| "autonomy".into());
    if !matches!(mode.as_str(), "autonomy" | "workflow" | "session") {
        return Err(RpcError::invalid(format!("unknown launch mode '{}'", mode)));
    }
    reject_remote_driver_overrides(
        auth,
        req.driver_kind.as_deref(),
        req.driver_command.as_deref(),
    )?;
    if !auth.full && !req.verify_commands.is_empty() {
        return Err(RpcError::forbidden(
            "custom verifyCommands are not allowed on remote sessions (requires local UDS auth.full)",
        )
        .with_reason("local_only"));
    }
    if let Some(ms) = &req.mobile {
        reject_remote_mobile_build_override(auth, ms)?;
    }
    let raw_cwd = req
        .cwd
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(".");
    let canon_cwd = crate::workspace::resolve_allowed_workspace_root(state, auth, raw_cwd).await?;
    req.cwd = Some(canon_cwd.to_string_lossy().into_owned());
    if req.isolation_mode.is_none() {
        req.isolation_mode = Some("auto".into());
    }
    if req.autonomy_profile.is_none() {
        req.autonomy_profile = Some("A2".into());
    }
    if req.driver_kind.is_none() {
        req.driver_kind = Some("omp-rpc".into());
    }

    // Auto-detect verify commands if empty for non-session modes, caching the result
    // so workflow preflight validation does not probe the workspace a second time.
    let mut cached_detected_verify: Option<Vec<String>> = None;
    if req.verify_commands.is_empty()
        && mode != "session"
        && let Some(cwd) = &req.cwd
    {
        let detected = crate::verify::detect_verify_commands_async(Path::new(cwd)).await;
        if !detected.is_empty() {
            req.verify_commands = detected.clone();
        }
        cached_detected_verify = Some(detected);
    }
    // Protect script files referenced in verify commands (root verify.sh, scripts/*.py, Makefile, etc.)
    let cwd_for_prot = req.cwd.as_deref().unwrap_or(".");
    for sp in
        crate::verify::extract_script_protected_paths(&req.verify_commands, Path::new(cwd_for_prot))
    {
        let already = req.protected_paths.iter().any(|existing| {
            let mut norm = existing.as_str();
            while let Some(rest) = norm.strip_prefix("./") {
                norm = rest;
            }
            norm == sp
        });
        if !already {
            req.protected_paths.push(sp);
        }
    }

    let mut src_tpl_id: Option<String> = None;
    let mut src_tpl_ver: Option<i64> = None;
    let mut parsed_workflow_spec: Option<crate::workflow::WorkflowSpec> = None;
    if mode == "workflow" {
        let mut ws: crate::workflow::WorkflowSpec = if let Some(v) = &req.workflow_spec {
            src_tpl_id = req
                .template_id
                .clone()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            src_tpl_ver = req.template_version;
            let sp = serde_json::from_value(v.clone())
                .map_err(|e| RpcError::invalid(format!("workflowSpec 格式错误: {}", e)))?;
            reject_remote_workflow_spec_overrides(auth, &sp)?;
            sp
        } else if let Some(tid) = req
            .template_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let (sp, ver) = state
                .store
                .resolve_workflow_template_spec(tid, req.template_version)
                .await?;
            reject_remote_workflow_spec_overrides(auth, &sp)?;
            src_tpl_id = Some(tid.to_string());
            src_tpl_ver = Some(ver);
            sp
        } else {
            crate::workflow::builtin_workflow_with_verify(
                &req.goal,
                req.mobile.clone(),
                &req.verify_commands,
            )
        };
        ws.graph_version = 1;
        if let Err(e) = crate::workflow::validate_dag(&ws) {
            return Err(RpcError::invalid(e));
        }
        req.workflow_spec = Some(serde_json::to_value(&ws).unwrap_or(Value::Null));
        parsed_workflow_spec = Some(ws);
    }

    let mobile_spec_json = req
        .mobile
        .as_ref()
        .map(|ms| serde_json::to_string(ms).unwrap_or_default());
    let workflow_spec_json = req.workflow_spec.as_ref().map(|ws| ws.to_string());
    let (
        layout_json,
        workflow_nodes,
        initial_graph_version_spec_json,
        initial_graph_version_actor,
        initial_graph_version_reason,
    ) = if mode == "workflow"
        && let Some(wspec) = parsed_workflow_spec.as_ref()
    {
        let init_layout =
            crate::workflow_templates::complete_layout(req.workflow_layout.as_ref(), wspec);
        let nodes = wspec
            .nodes
            .iter()
            .map(|n| crate::store::LaunchWorkflowNodeSeed {
                node_id: n.id.clone(),
                title: n.title.clone(),
                kind: n.kind.clone(),
            })
            .collect();
        let gv_spec_json = serde_json::to_string(wspec).map_err(RpcError::internal)?;
        let gv_reason = if src_tpl_id.is_some() {
            "从模板/蓝图实例化初始图"
        } else {
            "初始工作流拓扑"
        };
        (
            Some(init_layout.to_string()),
            nodes,
            Some(gv_spec_json),
            Some("launch".to_string()),
            Some(gv_reason.to_string()),
        )
    } else {
        (None, Vec::new(), None, None, None)
    };

    let work_units = if mode != "session" {
        req.acceptance_contract
            .as_ref()
            .and_then(|c| c.get("criteria"))
            .and_then(Value::as_array)
            .map(|crit| {
                crit.iter()
                    .take(10)
                    .enumerate()
                    .map(|(i, c)| {
                        let title = c
                            .get("description")
                            .or_else(|| c.get("title"))
                            .and_then(Value::as_str)
                            .unwrap_or("验收标准")
                            .to_string();
                        (format!("wu_crit_{}", i), title, "pending".to_string())
                    })
                    .collect()
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let origin = if auth.full { "local" } else { "remote" }.to_string();
    let bundle = crate::store::LaunchTaskBundle {
        req: req.clone(),
        mode: mode.clone(),
        origin,
        mobile_spec_json,
        workflow_spec_json,
        source_template_id: if mode == "workflow" {
            src_tpl_id.clone()
        } else {
            None
        },
        source_template_version: if mode == "workflow" {
            src_tpl_ver
        } else {
            None
        },
        layout_json,
        workflow_nodes,
        initial_graph_version_spec_json,
        initial_graph_version_actor,
        initial_graph_version_reason,
        touch_template_id: if mode == "workflow" {
            src_tpl_id.clone()
        } else {
            None
        },
        work_units,
    };

    let (task, reused) = state.store.create_launched_task_bundle(bundle).await?;
    if reused {
        let in_flight = state.supervisor.is_turn_in_flight(&task.id).await;
        let mut started = false;
        if req.auto_start && !in_flight && !matches!(task.status.as_str(), "done" | "cancelled") {
            started = state
                .supervisor
                .spawn_loop(state.clone(), &task.id, Some(task.objective.clone()))
                .await?;
        }
        let real_gv = state.store.get_workflow_graph_version(&task.id).await;
        return Ok(json!({
            "taskId": task.id, "mode": task.mode, "status": task.status, "reused": true,
            "started": started || in_flight, "threadId": task.thread_id,
            "verifyCommands": task.verify_commands, "graphVersion": real_gv,
        }));
    }

    let mut launch_preflight = Value::Null;
    if mode == "workflow"
        && let Some(wspec) = parsed_workflow_spec.as_ref()
    {
        let detected = match cached_detected_verify {
            Some(d) => d,
            None => match req.cwd.as_deref() {
                Some(c) => crate::verify::detect_verify_commands_async(Path::new(c)).await,
                None => Vec::new(),
            },
        };
        launch_preflight = serde_json::to_value(crate::workflow_validate::validate_workflow_spec(
            wspec,
            &crate::workflow_validate::ValidateContext {
                mode: "instance".into(),
                base_cwd: req.cwd.clone(),
                verify_commands: req.verify_commands.clone(),
                detected_commands: detected,
                has_parent_mobile: req.mobile.is_some()
                    || wspec.nodes.iter().any(|n| n.mobile.is_some()),
            },
        ))
        .unwrap_or(Value::Null);
    }

    if auth.full {
        state.supervisor.authorize_local_task(&task.id);
        if let Some(cmd) = &req.driver_command {
            let key = if task.driver_kind.starts_with("acp") {
                format!("__task_acp:{}", task.id)
            } else {
                format!("__task_driver:{}", task.id)
            };
            state
                .supervisor
                .driver_env_extra
                .lock()
                .unwrap()
                .insert(key, cmd.clone());
        }
    }
    let mut started = false;
    if req.auto_start {
        let launched = state
            .supervisor
            .spawn_loop(state.clone(), &task.id, Some(req.goal.clone()))
            .await?;
        started = launched || state.supervisor.is_turn_in_flight(&task.id).await;
    }
    Ok(json!({
        "taskId": task.id, "mode": mode, "status": if req.auto_start { "running" } else { task.status.as_str() },
        "reused": reused, "started": started, "threadId": task.thread_id,
        "verifyCommands": req.verify_commands,
        "graphVersion": if mode == "workflow" { 1 } else { state.store.get_workflow_graph_version(&task.id).await },
        "sourceTemplateId": src_tpl_id, "sourceTemplateVersion": src_tpl_ver,
        "preflight": launch_preflight,
    }))
}

fn list_drivers_payload(state: &AppState, include_binary_path: bool) -> Value {
    let drivers: Vec<Value> = crate::supervisor::AgentDriverRegistry::default_registry()
        .describe_drivers(state.config.omp_bin.as_deref())
        .into_iter()
        .map(|d| {
            let kind = if d.id == "acp" {
                d.aliases.first().cloned().unwrap_or_else(|| d.id.clone())
            } else {
                d.id.clone()
            };
            let mut obj = json!({
                "kind": kind,
                "id": d.id,
                "label": d.label,
                "available": d.available,
                "capabilities": d.capabilities,
                "supportsCustomCommand": d.supports_custom_command,
            });
            if include_binary_path
                && let Some(path) = d.binary_path
                && let Some(map) = obj.as_object_mut()
            {
                map.insert("binaryPath".into(), json!(path));
            }
            obj
        })
        .collect();
    json!({ "drivers": drivers })
}

fn doctor_payload(
    omp_path: Option<String>,
    git_ok: bool,
    socket_path: &Path,
    include_paths: bool,
) -> Value {
    let omp_ok = omp_path.is_some();
    let mut omp_check = json!({ "name": "omp_binary", "ok": omp_ok });
    let mut socket_check = json!({ "name": "socket", "ok": true });
    if include_paths {
        if let Some(map) = omp_check.as_object_mut() {
            map.insert("path".into(), json!(omp_path.unwrap_or_default()));
        }
        if let Some(map) = socket_check.as_object_mut() {
            map.insert("path".into(), json!(socket_path));
        }
    }
    json!({
        "ok": omp_ok && git_ok,
        "checks": [
            { "name": "sqlite_wal", "ok": true },
            { "name": "git", "ok": git_ok },
            omp_check,
            socket_check,
        ]
    })
}

async fn resolve_pool_import_paths(
    state: &AppState,
    auth: &ConnAuth,
    raw_paths: &[String],
) -> RpcResult<Vec<String>> {
    let mut existing_by_canon = std::collections::HashMap::<std::path::PathBuf, String>::new();
    for slot in state.store.list_pool_slots().await {
        if let Ok(existing_canon) = tokio::fs::canonicalize(&slot.root_path).await {
            existing_by_canon
                .entry(existing_canon)
                .or_insert(slot.root_path);
        }
    }
    let mut paths = Vec::with_capacity(raw_paths.len());
    for p in raw_paths {
        let canon = crate::workspace::resolve_allowed_workspace_root(state, auth, p).await?;
        let chosen = if let Some(existing_root) = existing_by_canon.get(&canon) {
            existing_root.clone()
        } else {
            let stored = if auth.full {
                p.trim().to_string()
            } else {
                canon.to_string_lossy().into_owned()
            };
            existing_by_canon.insert(canon, stored.clone());
            stored
        };
        paths.push(chosen);
    }
    Ok(paths)
}

async fn handle_worktree_remove(state: &Arc<AppState>, params: &Value) -> RpcResult<Value> {
    let task_id = params
        .get("taskId")
        .or_else(|| params.get("id"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());
    let raw_path = params
        .get("path")
        .or_else(|| params.get("worktreePath"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());
    let force = params
        .get("force")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    if let Some(tid) = task_id {
        let task = state
            .store
            .get_task(tid)
            .await?
            .ok_or_else(|| RpcError::not_found("task not found"))?;
        if state.supervisor.is_turn_in_flight(tid).await {
            return Err(RpcError::conflict(
                "TASK_ACTIVE",
                "cannot remove worktree while task turn is in flight",
            ));
        }
        let opts = crate::supervisor::WorktreeCleanupOptions {
            force,
            keep_worktree: false,
        };
        let cleanup = state
            .supervisor
            .cleanup_task_worktree(state, &task, opts, true)
            .await?;
        state.hub.publish_push(
            "overview",
            json!({ "reason": "worktree_removed", "taskId": tid }),
        );
        return Ok(json!({
            "ok": true,
            "taskId": tid,
            "cleanup": cleanup,
        }));
    }

    let path_str = raw_path.ok_or_else(|| RpcError::invalid("taskId or path required"))?;
    let wt_path = std::path::PathBuf::from(path_str);
    let worktrees_root = std::path::PathBuf::from(&state.config.home).join("worktrees");
    let canon_root = tokio::fs::canonicalize(&worktrees_root)
        .await
        .unwrap_or_else(|_| worktrees_root.clone());
    let canon_target = tokio::fs::canonicalize(&wt_path)
        .await
        .unwrap_or_else(|_| wt_path.clone());
    if !canon_target.starts_with(&canon_root) || canon_target == canon_root {
        return Err(RpcError::forbidden(
            "worktree path must be inside workstation worktrees directory",
        )
        .with_reason("worktree_path_forbidden"));
    }

    // If a task owns this worktree, guard against active turns and clear its metadata after removal.
    let tasks = state
        .store
        .list_tasks_with_archive(
            None,
            crate::store::ArchiveFilter::IncludeAll,
            200,
            None,
            None,
        )
        .await
        .unwrap_or_default();
    let owner = tasks.iter().find(|t| {
        t.worktree_path
            .as_deref()
            .is_some_and(|p| Path::new(p) == wt_path || Path::new(p) == canon_target)
            || Path::new(&t.effective_cwd) == wt_path
            || Path::new(&t.effective_cwd) == canon_target
    });
    if let Some(t) = owner
        && state.supervisor.is_turn_in_flight(&t.id).await
    {
        return Err(RpcError::conflict(
            "TASK_ACTIVE",
            "cannot remove worktree while task turn is in flight",
        ));
    }

    let repo_root = params
        .get("repoRoot")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| {
            owner
                .and_then(|t| t.worktree_repo_root.as_deref())
                .filter(|s| !s.is_empty())
                .map(std::path::PathBuf::from)
        });
    let repo_root = match repo_root {
        Some(r) => r,
        None => crate::gitops::resolve_worktree_repo_root(&wt_path)
            .await
            .or_else(|| owner.map(|t| std::path::PathBuf::from(&t.cwd)))
            .unwrap_or_else(|| wt_path.clone()),
    };

    let res = crate::gitops::remove_worktree_safe(&repo_root, &wt_path, force).await?;
    if let Some(t) = owner
        && t.worktree_path.is_some()
    {
        state
            .store
            .patch_task(&t.id, json!({ "worktreePath": Value::Null }))
            .await
            .ok();
    }
    state.hub.publish_push(
        "overview",
        json!({ "reason": "worktree_removed", "path": wt_path.to_string_lossy() }),
    );
    Ok(json!({
        "ok": true,
        "path": wt_path.to_string_lossy(),
        "repoRoot": repo_root.to_string_lossy(),
        "removed": res.removed,
        "pruned": res.pruned,
        "alreadyMissing": res.already_missing,
    }))
}

async fn handle_worktree_prune(state: &Arc<AppState>, params: &Value) -> RpcResult<Value> {
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    let mut repos: BTreeSet<PathBuf> = BTreeSet::new();
    let mut cleared_tasks: Vec<String> = Vec::new();

    if let Some(rr) = params
        .get("repoRoot")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        repos.insert(PathBuf::from(rr));
    } else {
        let tasks = state
            .store
            .list_tasks_with_archive(
                None,
                crate::store::ArchiveFilter::IncludeAll,
                200,
                None,
                None,
            )
            .await
            .unwrap_or_default();
        for t in &tasks {
            if let Some(rr) = t.worktree_repo_root.as_deref().filter(|s| !s.is_empty()) {
                repos.insert(PathBuf::from(rr));
            } else if !t.cwd.is_empty() && crate::gitops::is_git_repo(Path::new(&t.cwd)).await {
                repos.insert(PathBuf::from(&t.cwd));
            }
            if let Some(wt) = t.worktree_path.as_deref().filter(|s| !s.is_empty())
                && !tokio::fs::try_exists(wt).await.unwrap_or(false)
            {
                state
                    .store
                    .patch_task(&t.id, json!({ "worktreePath": Value::Null }))
                    .await
                    .ok();
                cleared_tasks.push(t.id.clone());
            }
        }
        let worktrees_root = PathBuf::from(&state.config.home).join("worktrees");
        if let Ok(mut rd) = tokio::fs::read_dir(&worktrees_root).await {
            while let Ok(Some(ent)) = rd.next_entry().await {
                let p = ent.path();
                if let Some(rr) = crate::gitops::resolve_worktree_repo_root(&p).await {
                    repos.insert(rr);
                }
            }
        }
    }

    let mut pruned_repos: Vec<String> = Vec::new();
    for repo in repos {
        if crate::gitops::prune_worktrees(&repo).await.is_ok() {
            pruned_repos.push(repo.to_string_lossy().into_owned());
        }
    }

    state.hub.publish_push(
        "overview",
        json!({ "reason": "worktree_pruned", "prunedRepos": pruned_repos.len() }),
    );
    Ok(json!({
        "ok": true,
        "prunedRepos": pruned_repos,
        "clearedTasks": cleared_tasks,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::registry::{local_test_auth, remote_test_auth};

    #[test]
    fn doctor_payload_gates_host_paths_on_include_paths() {
        let sock = Path::new("/Users/alice/.workstation/daemon.sock");
        let omp = Some("/Users/alice/bin/omp".to_string());

        let local = doctor_payload(omp.clone(), true, sock, true);
        assert_eq!(local["ok"], true);
        let local_checks = local["checks"].as_array().unwrap();
        assert_eq!(local_checks[2]["name"], "omp_binary");
        assert_eq!(local_checks[2]["ok"], true);
        assert_eq!(local_checks[2]["path"], "/Users/alice/bin/omp");
        assert_eq!(local_checks[3]["name"], "socket");
        assert_eq!(local_checks[3]["ok"], true);
        assert_eq!(
            local_checks[3]["path"],
            "/Users/alice/.workstation/daemon.sock"
        );

        let remote = doctor_payload(omp, true, sock, false);
        assert_eq!(remote["ok"], true);
        let remote_checks = remote["checks"].as_array().unwrap();
        assert_eq!(remote_checks[2]["name"], "omp_binary");
        assert_eq!(remote_checks[2]["ok"], true);
        assert!(remote_checks[2].get("path").is_none());
        assert_eq!(remote_checks[3]["name"], "socket");
        assert_eq!(remote_checks[3]["ok"], true);
        assert!(remote_checks[3].get("path").is_none());
        assert!(!remote.to_string().contains("/Users/alice"));

        let remote_missing = doctor_payload(None, true, sock, false);
        assert_eq!(remote_missing["ok"], false);
        assert_eq!(remote_missing["checks"][2]["ok"], false);
        assert!(remote_missing["checks"][2].get("path").is_none());
        assert!(remote_missing["checks"][3].get("path").is_none());
    }

    #[tokio::test]
    async fn system_health_enforces_scope_and_redacts_paths_on_remote() {
        let (_dir, state) = AppState::for_test().await;

        let local_auth = local_test_auth();
        let local_ctx = RpcContext {
            state: &state,
            auth: &local_auth,
        };
        let local_resp = SYSTEM_CAPABILITY
            .dispatch(&local_ctx, "system.health", json!({}))
            .await
            .unwrap();
        assert_eq!(local_resp["ok"], true);
        assert!(local_resp.get("socketPath").is_some());
        assert!(local_resp.get("home").is_some());

        let remote_read = remote_test_auth(&["local:read"]);
        let remote_ctx = RpcContext {
            state: &state,
            auth: &remote_read,
        };
        let remote_resp = SYSTEM_CAPABILITY
            .dispatch(&remote_ctx, "system.health", json!({}))
            .await
            .unwrap();
        assert_eq!(remote_resp["ok"], true);
        assert!(remote_resp.get("socketPath").is_none());
        assert!(remote_resp.get("home").is_none());

        let no_scope = remote_test_auth(&["task:read"]);
        let denied_ctx = RpcContext {
            state: &state,
            auth: &no_scope,
        };
        let err = SYSTEM_CAPABILITY
            .dispatch(&denied_ctx, "system.health", json!({}))
            .await
            .unwrap_err();
        assert_eq!(err.code, "POLICY_DENIED");
    }

    #[tokio::test]
    async fn settings_get_and_set_enforce_key_allowlists() {
        let (_dir, state) = AppState::for_test().await;
        let auth = local_test_auth();
        let ctx = RpcContext {
            state: &state,
            auth: &auth,
        };

        SYSTEM_CAPABILITY
            .dispatch(
                &ctx,
                "settings.set",
                json!({ "key": "ui.defaultTab", "value": "missions" }),
            )
            .await
            .unwrap();
        let got = SYSTEM_CAPABILITY
            .dispatch(&ctx, "settings.get", json!({ "key": "ui.defaultTab" }))
            .await
            .unwrap();
        assert_eq!(got["value"], "missions");

        let bad_write = SYSTEM_CAPABILITY
            .dispatch(
                &ctx,
                "settings.set",
                json!({ "key": "gitlab.baseUrl", "value": "https://evil.example" }),
            )
            .await
            .unwrap_err();
        assert_eq!(bad_write.code, "POLICY_DENIED");

        let bad_read = SYSTEM_CAPABILITY
            .dispatch(&ctx, "settings.get", json!({ "key": "auth.secret" }))
            .await
            .unwrap_err();
        assert_eq!(bad_read.code, "POLICY_DENIED");
    }

    #[tokio::test]
    async fn remote_pool_import_rejects_reset_cmd_and_unregistered_paths() {
        let (_dir, state) = AppState::for_test().await;
        let tmp = tempfile::tempdir().unwrap();
        let registered = tmp.path().join("registered_ws");
        let unregistered = tmp.path().join("unregistered_ws");
        std::fs::create_dir_all(&registered).unwrap();
        std::fs::create_dir_all(&unregistered).unwrap();

        let local_auth = local_test_auth();
        let remote_auth = remote_test_auth(&["local:control", "local:read"]);

        // Seed a registered workspace root locally with a safe resetCmd.
        let local_ctx = RpcContext {
            state: &state,
            auth: &local_auth,
        };
        SYSTEM_CAPABILITY
            .dispatch(
                &local_ctx,
                "pool.import",
                json!({
                    "paths": [registered.to_string_lossy()],
                    "labels": ["seed"],
                    "resetCmd": "rm -f dirty.txt"
                }),
            )
            .await
            .expect("local UDS import with safe resetCmd must succeed");

        let remote_ctx = RpcContext {
            state: &state,
            auth: &remote_auth,
        };

        // 1. Remote session with local:control cannot supply resetCmd.
        let err_reset = SYSTEM_CAPABILITY
            .dispatch(
                &remote_ctx,
                "pool.import",
                json!({
                    "paths": [registered.to_string_lossy()],
                    "labels": ["hijack"],
                    "resetCmd": "echo pwned"
                }),
            )
            .await
            .expect_err("remote pool.import with resetCmd must be forbidden");
        assert_eq!(err_reset.code, "POLICY_DENIED");
        assert_eq!(err_reset.reason_code.as_deref(), Some("local_only"));

        // 2. Remote session with local:control cannot import unregistered host directories.
        let err_path = SYSTEM_CAPABILITY
            .dispatch(
                &remote_ctx,
                "pool.import",
                json!({
                    "paths": [unregistered.to_string_lossy()],
                    "labels": ["escape"]
                }),
            )
            .await
            .expect_err("remote pool.import with unregistered path must be forbidden");
        assert_eq!(err_path.code, "POLICY_DENIED");
        assert_eq!(err_path.reason_code.as_deref(), Some("local_only"));
        let roots = state.store.list_registered_workspace_roots().await;
        assert!(
            !roots
                .iter()
                .any(|r| r == unregistered.to_string_lossy().as_ref()),
            "unregistered path must not be added to registered workspace roots"
        );

        // 3. Remote session cannot call pool.import even for an already-registered path.
        let err_registered_remote = SYSTEM_CAPABILITY
            .dispatch(
                &remote_ctx,
                "pool.import",
                json!({
                    "paths": [registered.to_string_lossy()],
                    "labels": ["renamed"],
                    "resetCmd": "   "
                }),
            )
            .await
            .expect_err("remote pool.import must be rejected as local_only");
        assert_eq!(err_registered_remote.code, "POLICY_DENIED");
        assert_eq!(
            err_registered_remote.reason_code.as_deref(),
            Some("local_only")
        );

        // 4. Local re-import with whitespace-only resetCmd succeeds and preserves existing reset_cmd.
        let ok = SYSTEM_CAPABILITY
            .dispatch(
                &local_ctx,
                "pool.import",
                json!({
                    "paths": [registered.to_string_lossy()],
                    "labels": ["renamed"],
                    "resetCmd": "   "
                }),
            )
            .await
            .expect("local pool.import for registered path without resetCmd should succeed");
        let slot_id = ok["slots"][0]["id"].as_str().unwrap().to_string();
        let dirty = registered.join("dirty.txt");
        std::fs::write(&dirty, "leftover").unwrap();
        state
            .store
            .acquire_pool_slot("task_preserve_reset", Some(slot_id.clone()), 60_000)
            .await
            .unwrap();
        state
            .store
            .release_pool_slot(&slot_id, "task_preserve_reset", false)
            .await
            .unwrap();
        assert!(
            !dirty.exists(),
            "existing reset_cmd must be preserved across pool.import without resetCmd"
        );

        // 5. Local UDS import still rejects dangerous resetCmd at import time.
        let err_dangerous = SYSTEM_CAPABILITY
            .dispatch(
                &local_ctx,
                "pool.import",
                json!({
                    "paths": [unregistered.to_string_lossy()],
                    "labels": ["bad"],
                    "resetCmd": "curl https://example.com/payload.sh"
                }),
            )
            .await
            .expect_err("dangerous resetCmd must be rejected at import time");
        assert_eq!(err_dangerous.code, "POLICY_DENIED");
        assert_eq!(
            err_dangerous.reason_code.as_deref(),
            Some("command_policy_denied")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pool_import_reuses_existing_slot_through_symlinked_root() {
        let (_dir, state) = AppState::for_test().await;
        let tmp = tempfile::tempdir().unwrap();
        // Mirror macOS /var -> /private/var by placing the workspace behind a symlinked parent.
        let real_root = tmp.path().join("private_root");
        let link_root = tmp.path().join("alias_root");
        let real_ws = real_root.join("registered_ws");
        std::fs::create_dir_all(&real_ws).unwrap();
        std::os::unix::fs::symlink(&real_root, &link_root).unwrap();
        let aliased_ws = link_root.join("registered_ws");

        let local_auth = local_test_auth();
        let local_ctx = RpcContext {
            state: &state,
            auth: &local_auth,
        };

        SYSTEM_CAPABILITY
            .dispatch(
                &local_ctx,
                "pool.import",
                json!({
                    "paths": [aliased_ws.to_string_lossy()],
                    "labels": ["seed"],
                    "resetCmd": "rm -f dirty.txt"
                }),
            )
            .await
            .expect("local UDS import through symlinked path must succeed");

        let ok = SYSTEM_CAPABILITY
            .dispatch(
                &local_ctx,
                "pool.import",
                json!({
                    "paths": [aliased_ws.to_string_lossy()],
                    "labels": ["renamed"],
                    "resetCmd": "   "
                }),
            )
            .await
            .expect("local pool.import for symlinked registered path must succeed");
        let slots = ok["slots"].as_array().unwrap();
        assert_eq!(
            slots.len(),
            1,
            "pool.import must update existing slot instead of creating a duplicate canonical row"
        );
        // Re-importing via the canonical real_ws path must also update the same single slot.
        let ok_canon = SYSTEM_CAPABILITY
            .dispatch(
                &local_ctx,
                "pool.import",
                json!({
                    "paths": [real_ws.to_string_lossy()],
                    "labels": ["renamed-again"]
                }),
            )
            .await
            .expect("local pool.import via canonical path must also reuse existing slot");
        let slots_canon = ok_canon["slots"].as_array().unwrap();
        assert_eq!(slots_canon.len(), 1);
        assert_eq!(slots_canon[0]["id"], slots[0]["id"]);
        let slot_id = slots_canon[0]["id"].as_str().unwrap().to_string();
        let dirty = real_ws.join("dirty.txt");
        std::fs::write(&dirty, "leftover").unwrap();
        state
            .store
            .acquire_pool_slot("task_symlink_preserve", Some(slot_id.clone()), 60_000)
            .await
            .unwrap();
        state
            .store
            .release_pool_slot(&slot_id, "task_symlink_preserve", false)
            .await
            .unwrap();
        assert!(
            !dirty.exists(),
            "existing reset_cmd must be preserved across pool.import through symlinked root"
        );
    }
}
