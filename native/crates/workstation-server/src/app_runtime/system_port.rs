use super::handles::ServerSystemOpsPort;
use super::launch_ops::{
    build_capability_manifest, doctor_payload, execute_workstation_launch, list_drivers_payload,
    resolve_pool_import_paths,
};
use super::worktree_ops::{execute_worktree_prune, execute_worktree_remove};
use super::{app_err_from_rpc, auth_from_actor, check_remote_verify_commands_app};
use crate::drivers;
use crate::read_model;
use crate::types::*;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use workstation_application::{ActorContext, AppError, BoxFuture, SystemOpsPort, VerifyTaskInfo};
mod mcp;
mod meta;
mod policy;
use workstation_protocol::{
    AddPolicyRuleInput, AnalyzeCommandResponse, ArchiveFilter, CapabilityManifest,
    CreateTokenResponse, DeviceLease, DeviceListResponse, DoctorResponse, DriverListResponse,
    JwkParams, LaunchRequest, McpDeleteInput, McpDeleteResponse, McpListInput, McpListResponse,
    McpServerUpsertInput, McpUpsertResponse, MissionResponse, PolicyRuleListResponse,
    PolicyRuleResponse, PoolSlotsResponse, RpcSchemaBundle, StepUpInput, SystemHealthResponse,
    SystemLaunchResponse, SystemOverviewResponse, SystemResourcesResponse, VerifyRunResponse,
    WorktreePruneInput, WorktreePruneResponse, WorktreeRemoveInput, WorktreeRemoveResponse,
};

fn decode_dto<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, AppError> {
    serde_json::from_value(value).map_err(|e| AppError::internal(e.to_string()))
}

impl SystemOpsPort for ServerSystemOpsPort {
    fn health(&self, include_paths: bool) -> BoxFuture<'_, SystemHealthResponse> {
        // 优先走细粒度句柄，避免继续扩大对 AppState 过渡桥的依赖。
        let store = self.handles.store.clone();
        let hub = self.handles.hub.clone();
        let config = self.handles.config.clone();
        let started_at = self.handles.started_at;
        Box::pin(async move {
            let db_stats = meta::db_stats_value(&store).await;
            let mut resp = json!({
                "ok": true,
                "engine": "rust-workstation-server",
                "version": env!("CARGO_PKG_VERSION"),
                "pid": std::process::id(),
                "protocolVersion": 1,
                "uptimeMs": now_ms() - started_at,
                "connectedClients": hub.client_count(),
                "db": db_stats,
            });
            if include_paths && let Some(obj) = resp.as_object_mut() {
                obj.insert("socketPath".into(), json!(config.socket_path));
                obj.insert("home".into(), json!(config.home));
            }
            decode_dto(resp)
        })
    }

    fn schemas(&self) -> RpcSchemaBundle {
        serde_json::from_value(crate::types::export_json_schemas()).unwrap_or_default()
    }

    fn capabilities(&self, include_binary_path: bool) -> BoxFuture<'_, CapabilityManifest> {
        let omp_bin = self.handles.config.omp_bin.clone();
        Box::pin(async move {
            Ok(build_capability_manifest(
                omp_bin.as_deref(),
                include_binary_path,
            ))
        })
    }

    fn launch(
        &self,
        req: LaunchRequest,
        actor: &ActorContext,
    ) -> BoxFuture<'_, SystemLaunchResponse> {
        let ctx = self.handles.loop_ctx();
        let roots = Arc::clone(&self.handles.roots);
        let actor = actor.clone();
        Box::pin(async move {
            let value = execute_workstation_launch(&ctx, &roots, req, &actor).await?;
            decode_dto(value)
        })
    }

    fn overview(
        &self,
        limit: i64,
        archive_filter: ArchiveFilter,
        include_gates: bool,
    ) -> BoxFuture<'_, SystemOverviewResponse> {
        let store = self.handles.store.clone();
        Box::pin(async move {
            let value = read_model::build_overview_with_filter(
                &store,
                limit,
                archive_filter,
                include_gates,
            )
            .await;
            decode_dto(value)
        })
    }

    fn mission(&self, task_id: &str, include_gates: bool) -> BoxFuture<'_, MissionResponse> {
        let store = self.handles.store.clone();
        let supervisor = Arc::clone(&self.handles.supervisor);
        let tid = task_id.to_string();
        Box::pin(async move {
            let value = read_model::build_mission(&store, &supervisor, &tid, include_gates)
                .await
                .map_err(app_err_from_rpc)?;
            decode_dto(value)
        })
    }

    fn resources(&self) -> BoxFuture<'_, SystemResourcesResponse> {
        let store = self.handles.store.clone();
        let hub = Arc::clone(&self.handles.hub);
        let config = self.handles.config.clone();
        Box::pin(
            async move { decode_dto(read_model::build_resources(&store, &hub, &config).await) },
        )
    }

    fn new_subscription_id(&self) -> String {
        new_id("sub")
    }

    fn list_pool_slots(&self) -> BoxFuture<'_, PoolSlotsResponse> {
        let store = self.handles.store.clone();
        Box::pin(async move {
            Ok(PoolSlotsResponse {
                slots: store.list_pool_slots().await,
            })
        })
    }

    fn import_pool_slots(
        &self,
        raw_paths: Vec<String>,
        labels: Vec<String>,
        reset_cmd: Option<String>,
        actor: &ActorContext,
    ) -> BoxFuture<'_, PoolSlotsResponse> {
        let roots = Arc::clone(&self.handles.roots);
        let store = self.handles.store.clone();
        let hub = Arc::clone(&self.handles.hub);
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let paths = resolve_pool_import_paths(&roots, &store, &auth, &raw_paths)
                .await
                .map_err(app_err_from_rpc)?;
            if let Some(cmd) = reset_cmd.as_deref() {
                workstation_application::policy::validate_pool_reset_command(cmd, &paths[0])
                    .map_err(|reason| {
                        AppError::forbidden_with_reason(reason, "command_policy_denied")
                    })?;
            }
            let slots = store
                .import_pool_slots(paths, labels, reset_cmd)
                .await
                .map_err(app_err_from_rpc)?;
            hub.publish_push("overview", json!({ "reason": "pool_changed" }));
            Ok(PoolSlotsResponse { slots })
        })
    }

    fn release_pool_slot(
        &self,
        slot_id: &str,
        task_id: &str,
        quarantine: bool,
    ) -> BoxFuture<'_, ()> {
        let store = self.handles.store.clone();
        let sid = slot_id.to_string();
        let tid = task_id.to_string();
        Box::pin(async move {
            store
                .release_pool_slot(&sid, &tid, quarantine)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn worktree_remove(&self, input: WorktreeRemoveInput) -> BoxFuture<'_, WorktreeRemoveResponse> {
        let store = self.handles.store.clone();
        let hub = Arc::clone(&self.handles.hub);
        let supervisor = Arc::clone(&self.handles.supervisor);
        let home = self.handles.config.home.clone();
        Box::pin(async move {
            execute_worktree_remove(&store, &hub, &supervisor, &home, &input)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn worktree_prune(&self, input: WorktreePruneInput) -> BoxFuture<'_, WorktreePruneResponse> {
        let store = self.handles.store.clone();
        let hub = Arc::clone(&self.handles.hub);
        let home = self.handles.config.home.clone();
        Box::pin(async move {
            execute_worktree_prune(&store, &hub, &home, &input)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn list_devices(&self) -> BoxFuture<'_, DeviceListResponse> {
        let store = self.handles.store.clone();
        let hub = Arc::clone(&self.handles.hub);
        let config = self.handles.config.clone();
        Box::pin(async move {
            let devices = read_model::build_resources(&store, &hub, &config)
                .await
                .get("devices")
                .cloned()
                .unwrap_or_else(|| json!([]));
            decode_dto(json!({ "devices": devices }))
        })
    }

    fn acquire_device(
        &self,
        device_id: &str,
        task_id: &str,
        ttl_ms: i64,
    ) -> BoxFuture<'_, DeviceLease> {
        let store = self.handles.store.clone();
        let did = device_id.to_string();
        let tid = task_id.to_string();
        Box::pin(async move {
            store
                .acquire_device(&did, &tid, ttl_ms)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn release_device(&self, device_id: &str, task_id: &str) -> BoxFuture<'_, ()> {
        let store = self.handles.store.clone();
        let did = device_id.to_string();
        let tid = task_id.to_string();
        Box::pin(async move {
            store
                .release_device(&did, &tid)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn get_verify_task(&self, task_id: &str) -> BoxFuture<'_, Option<VerifyTaskInfo>> {
        let store = self.handles.store.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let t = store.get_task(&tid).await.map_err(app_err_from_rpc)?;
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
        self.handles
            .supervisor
            .effective_verify_policy_profile(task_id, default_profile)
            .to_string()
    }

    fn execute_verify(
        &self,
        task: &VerifyTaskInfo,
        policy_profile: &str,
    ) -> BoxFuture<'_, VerifyRunResponse> {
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
            Ok(VerifyRunResponse {
                status: res.status,
                summary: res.summary,
                tree_hash: res.tree_hash,
                signature_hash: res.signature_hash,
                protected_violations: res.protected_violations,
            })
        })
    }

    fn analyze_command(
        &self,
        command: &str,
        cwd: &str,
        autonomy_profile: &str,
    ) -> BoxFuture<'_, AnalyzeCommandResponse> {
        policy::analyze_command(&self.handles.store, command, cwd, autonomy_profile)
    }

    fn list_policy_rules(
        &self,
        scope: Option<String>,
        workspace_root: Option<String>,
    ) -> BoxFuture<'_, PolicyRuleListResponse> {
        policy::list_policy_rules(&self.handles.store, scope, workspace_root)
    }

    fn add_policy_rule(
        &self,
        input: AddPolicyRuleInput,
        created_by: &str,
    ) -> BoxFuture<'_, PolicyRuleResponse> {
        policy::add_policy_rule(&self.handles.store, input, created_by)
    }

    fn delete_policy_rule(&self, id: &str) -> BoxFuture<'_, ()> {
        policy::delete_policy_rule(&self.handles.store, id)
    }

    fn list_drivers(&self, include_binary_path: bool) -> DriverListResponse {
        list_drivers_payload(self.handles.config.omp_bin.as_deref(), include_binary_path)
    }

    fn doctor(&self, include_paths: bool) -> BoxFuture<'_, DoctorResponse> {
        let config = self.handles.config.clone();
        Box::pin(async move {
            let omp = drivers::resolve_omp_bin(config.omp_bin.as_deref());
            let git_ok = if tokio::fs::try_exists("/usr/bin/git").await.unwrap_or(false) {
                true
            } else {
                let std_cmd = workstation_git_cmd::HardenedGitCommand::read_only(&config.home)
                    .arg("--version")
                    .build_std();
                let mut cmd = tokio::process::Command::from(std_cmd);
                cmd.stdin(std::process::Stdio::null())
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
            decode_dto(doctor_payload(
                omp.ok(),
                git_ok,
                &config.socket_path,
                include_paths,
            ))
        })
    }

    fn create_token(
        &self,
        principal_id: &str,
        scopes: Vec<String>,
        ttl_ms: Option<i64>,
        jwk: Option<JwkParams>,
        kind: &str,
    ) -> BoxFuture<'_, CreateTokenResponse> {
        let auth = Arc::clone(&self.handles.auth);
        let pid = principal_id.to_string();
        let kind = kind.to_string();
        Box::pin(async move {
            let value = auth
                .create_token(
                    &pid,
                    scopes,
                    ttl_ms,
                    jwk.as_ref().map(JwkParams::to_rpc_value),
                    &kind,
                )
                .await
                .map_err(app_err_from_rpc)?;
            decode_dto(value)
        })
    }

    fn step_up(
        &self,
        input: StepUpInput,
        actor: &ActorContext,
        peer: &str,
    ) -> BoxFuture<'_, CreateTokenResponse> {
        let auth = Arc::clone(&self.handles.auth);
        let config = self.handles.config.clone();
        let actor = actor.clone();
        let peer = peer.to_string();
        Box::pin(async move {
            let jwk_value = input.jwk.as_ref().map(JwkParams::to_rpc_value);
            if peer == "uds" {
                let value = auth
                    .create_token(
                        "stepup",
                        vec!["gate:resolve".into(), "gate:resolve:elevated".into()],
                        Some(5 * 60_000),
                        jwk_value,
                        "step_up",
                    )
                    .await
                    .map_err(app_err_from_rpc)?;
                return decode_dto(value);
            }
            let ip_key = peer.strip_prefix("ws:").unwrap_or(&peer);
            let principal_key = format!("stepup:{}", actor.actor_id);
            if auth.is_ip_locked(ip_key) || auth.is_ip_locked(&principal_key) {
                return Err(AppError::rate_limited(
                    "too many failed step-up attempts",
                    "locked",
                ));
            }
            let code = input.totp_code.as_str();
            let secret = config.totp_secret_hex.as_deref().ok_or_else(|| {
                AppError::wire(
                    "STEP_UP_UNAVAILABLE",
                    "TOTP step-up secret not configured on server",
                    400,
                )
            })?;
            if !auth.verify_totp(secret, code).await {
                auth.record_auth_failure(ip_key);
                auth.record_auth_failure(&principal_key);
                return Err(AppError::forbidden("invalid or replayed TOTP code"));
            }
            auth.record_auth_success(ip_key);
            auth.record_auth_success(&principal_key);
            let value = auth
                .create_token(
                    &format!("stepup:{}", actor.actor_id),
                    vec!["gate:resolve".into(), "gate:resolve:elevated".into()],
                    Some(5 * 60_000),
                    jwk_value,
                    "step_up",
                )
                .await
                .map_err(app_err_from_rpc)?;
            decode_dto(value)
        })
    }

    fn setting_get(&self, key: &str) -> BoxFuture<'_, Option<String>> {
        let store = self.handles.store.clone();
        let key = key.to_string();
        Box::pin(async move { store.repos.meta.meta_get(&key).await })
    }

    fn setting_set(&self, key: &str, value: &str) -> BoxFuture<'_, ()> {
        let store = self.handles.store.clone();
        let key = key.to_string();
        let value = value.to_string();
        Box::pin(async move { store.repos.meta.meta_set(&key, &value).await })
    }

    fn mcp_list(&self, input: McpListInput) -> BoxFuture<'_, McpListResponse> {
        mcp::mcp_list(&self.handles.store, input)
    }

    fn mcp_upsert(
        &self,
        input: McpServerUpsertInput,
        actor: &ActorContext,
    ) -> BoxFuture<'_, McpUpsertResponse> {
        mcp::mcp_upsert(&self.handles.store, &self.handles.hub, input, actor)
    }

    fn mcp_delete(
        &self,
        input: McpDeleteInput,
        actor: &ActorContext,
    ) -> BoxFuture<'_, McpDeleteResponse> {
        mcp::mcp_delete(&self.handles.store, &self.handles.hub, input, actor)
    }
}
