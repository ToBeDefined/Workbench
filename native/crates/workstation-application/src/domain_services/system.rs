use crate::error::AppError;
use crate::policy::ActorContext;
use crate::ports::SystemOpsPort;
use crate::security_policy::{
    check_writable_setting_key, is_readable_setting_key, reject_remote_pool_reset_cmd,
};
use serde_json::{Value, json};
use std::sync::Arc;

pub struct SystemOpsAppService {
    port: Arc<dyn SystemOpsPort>,
}

impl SystemOpsAppService {
    pub fn new(port: Arc<dyn SystemOpsPort>) -> Self {
        Self { port }
    }

    pub async fn health(&self, actor: &ActorContext) -> Result<Value, AppError> {
        self.port.health(actor.is_local_full()).await
    }

    pub fn schemas(&self) -> Value {
        self.port.schemas()
    }

    pub async fn capabilities(&self, actor: &ActorContext) -> Result<Value, AppError> {
        self.port.capabilities(actor.is_local_full()).await
    }

    pub async fn launch(&self, params: Value, actor: &ActorContext) -> Result<Value, AppError> {
        self.port.launch(params, actor).await
    }

    pub async fn overview(
        &self,
        limit: i64,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        let include_gates = actor.has_scope("gate:read");
        self.port.overview(limit, params, include_gates).await
    }

    pub async fn mission(&self, task_id: &str, actor: &ActorContext) -> Result<Value, AppError> {
        let include_gates = actor.has_scope("gate:read");
        self.port.mission(task_id, include_gates).await
    }

    pub async fn resources(&self) -> Result<Value, AppError> {
        self.port.resources().await
    }

    pub fn events_subscribe(&self) -> Value {
        let sub_id = self.port.new_subscription_id();
        json!({ "subscriptionId": sub_id, "subscribed": true, "ack": true })
    }

    pub async fn pool_list(&self) -> Result<Value, AppError> {
        self.port.list_pool_slots().await
    }

    pub async fn pool_import(
        &self,
        raw_paths: Vec<String>,
        labels: Vec<String>,
        reset_cmd: Option<String>,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        if actor.is_remote() {
            return Err(AppError::forbidden_with_reason(
                "pool.import is only allowed on local UDS",
                "local_only",
            ));
        }
        if raw_paths.is_empty() {
            return Err(AppError::invalid("paths must be non-empty"));
        }
        reject_remote_pool_reset_cmd(actor, reset_cmd.as_deref())?;
        self.port
            .import_pool_slots(raw_paths, labels, reset_cmd, actor)
            .await
    }

    pub async fn pool_release(
        &self,
        slot_id: &str,
        task_id: &str,
        quarantine: bool,
    ) -> Result<Value, AppError> {
        if task_id.is_empty() {
            return Err(AppError::invalid("taskId required to release a held slot"));
        }
        self.port
            .release_pool_slot(slot_id, task_id, quarantine)
            .await?;
        Ok(json!({ "ok": true }))
    }

    pub async fn worktree_remove(&self, params: Value) -> Result<Value, AppError> {
        self.port.worktree_remove(params).await
    }

    pub async fn worktree_prune(&self, params: Value) -> Result<Value, AppError> {
        self.port.worktree_prune(params).await
    }

    pub async fn device_list(&self) -> Result<Value, AppError> {
        self.port.list_devices().await
    }

    pub async fn device_acquire(
        &self,
        device_id: &str,
        task_id: &str,
        ttl_ms: i64,
    ) -> Result<Value, AppError> {
        let lease = self.port.acquire_device(device_id, task_id, ttl_ms).await?;
        Ok(json!({ "lease": lease }))
    }

    pub async fn device_release(&self, device_id: &str, task_id: &str) -> Result<Value, AppError> {
        self.port.release_device(device_id, task_id).await?;
        Ok(json!({ "ok": true }))
    }

    pub async fn verify_run(&self, task_id: &str, actor: &ActorContext) -> Result<Value, AppError> {
        let task = self
            .port
            .get_verify_task(task_id)
            .await?
            .ok_or_else(|| AppError::not_found("task not found"))?;
        if actor.is_remote() {
            self.port.check_remote_verify_commands(
                &task.verify_commands,
                &task.effective_cwd,
                &task.autonomy_profile,
            )?;
        }
        let policy_profile = if actor.is_local_full() {
            self.port
                .effective_verify_policy_profile(&task.id, &task.autonomy_profile)
        } else {
            task.autonomy_profile.clone()
        };
        self.port.execute_verify(&task, &policy_profile).await
    }

    pub async fn analyze_command(
        &self,
        command: &str,
        cwd: &str,
        autonomy_profile: &str,
    ) -> Result<Value, AppError> {
        self.port
            .analyze_command(command, cwd, autonomy_profile)
            .await
    }

    pub async fn policy_list_rules(
        &self,
        scope: Option<String>,
        workspace_root: Option<String>,
    ) -> Result<Value, AppError> {
        self.port.list_policy_rules(scope, workspace_root).await
    }

    pub async fn policy_add_rule(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        if actor.is_remote() {
            return Err(AppError::forbidden_with_reason(
                "policy rule mutation is only allowed on local UDS",
                "local_only",
            ));
        }
        let created_by = if actor.actor_id.is_empty() {
            "user"
        } else {
            actor.actor_id.as_str()
        };
        self.port.add_policy_rule(params, created_by).await
    }

    pub async fn policy_delete_rule(
        &self,
        id: Option<&str>,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        if actor.is_remote() {
            return Err(AppError::forbidden_with_reason(
                "policy rule deletion is only allowed on local UDS",
                "local_only",
            ));
        }
        let id = id.ok_or_else(|| AppError::invalid("id required"))?;
        self.port.delete_policy_rule(id).await?;
        Ok(json!({ "ok": true, "id": id }))
    }

    pub fn driver_list(&self, actor: &ActorContext) -> Value {
        self.port.list_drivers(actor.is_local_full())
    }

    pub async fn doctor(&self, actor: &ActorContext) -> Result<Value, AppError> {
        self.port.doctor(actor.is_local_full()).await
    }

    pub async fn auth_create_token(
        &self,
        principal_id: &str,
        scopes: Vec<String>,
        ttl_ms: Option<i64>,
        jwk: Option<Value>,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        if actor.is_remote() {
            return Err(AppError::forbidden_with_reason(
                "token minting is only allowed on local UDS",
                "local_only",
            ));
        }
        self.port
            .create_token(principal_id, scopes, ttl_ms, jwk, "access")
            .await
    }

    pub async fn auth_step_up(
        &self,
        params: Value,
        actor: &ActorContext,
        peer: &str,
    ) -> Result<Value, AppError> {
        self.port.step_up(params, actor, peer).await
    }

    pub async fn settings_get(&self, key: &str) -> Result<Value, AppError> {
        if !is_readable_setting_key(key) {
            return Err(AppError::forbidden("setting key not in allowlist"));
        }
        let val = self.port.setting_get(key).await?;
        Ok(json!({ "key": key, "value": val }))
    }

    pub async fn settings_set(
        &self,
        key: &str,
        value: &str,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        check_writable_setting_key(actor.is_local_full(), key).map_err(|v| match v.reason {
            Some(r) => AppError::forbidden_with_reason(v.message, r),
            None => AppError::forbidden(v.message),
        })?;
        self.port.setting_set(key, value).await?;
        Ok(json!({ "ok": true }))
    }

    pub async fn mcp_list(&self, params: Value) -> Result<Value, AppError> {
        self.port.mcp_list(params).await
    }

    pub async fn mcp_upsert(&self, params: Value, actor: &ActorContext) -> Result<Value, AppError> {
        self.port.mcp_upsert(params, actor).await
    }

    pub async fn mcp_delete(&self, params: Value, actor: &ActorContext) -> Result<Value, AppError> {
        self.port.mcp_delete(params, actor).await
    }
}
