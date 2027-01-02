use super::BoxFuture;
use crate::error::AppError;
use crate::policy::ActorContext;
use serde_json::Value;
use std::future::Future;
use std::pin::Pin;
use workstation_domain::MobileVerifySpec;

pub type BackgroundJob = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

pub trait BackgroundJobPort: Send + Sync {
    fn spawn(&self, name: &'static str, job: BackgroundJob);
}

#[derive(Debug, Clone)]
pub struct EventsHistoryQuery {
    pub task_id: Option<String>,
    pub thread_id: Option<String>,
    pub after_seq: i64,
    pub before_seq: Option<i64>,
    pub tail: bool,
    pub limit: i64,
}

#[derive(Debug, Clone)]
pub struct MobileTaskContext {
    pub task_id: String,
    pub effective_cwd: String,
    pub autonomy_profile: String,
    pub mobile_spec: Option<MobileVerifySpec>,
}

#[derive(Debug, Clone)]
pub struct MobileVerifyRequest {
    pub task_id: Option<String>,
    pub inline_spec: Option<MobileVerifySpec>,
    pub explicit_cwd: Option<String>,
    pub background: bool,
}

#[derive(Debug, Clone)]
pub struct MobileVerifyExecRequest {
    pub task_id: String,
    pub cwd: String,
    pub spec: MobileVerifySpec,
    pub policy_profile: String,
}

#[derive(Debug, Clone)]
pub struct MobileVerifyExecResult {
    pub passed: bool,
    pub payload: Value,
}

#[derive(Debug, Clone)]
pub struct VerifyTaskInfo {
    pub id: String,
    pub effective_cwd: String,
    pub autonomy_profile: String,
    pub verify_commands: Vec<String>,
    pub protected_paths: Vec<String>,
}

pub trait MobileVerifyPort: Send + Sync {
    fn list_devices(&self, platform: Option<String>, include_full: bool) -> BoxFuture<'_, Value>;
    fn list_runs(&self, task_id: Option<String>, limit: i64) -> BoxFuture<'_, Value>;
    fn read_artifact(&self, path: &str) -> BoxFuture<'_, Value>;
    fn boot_device(&self, device_key: &str) -> BoxFuture<'_, bool>;
    fn shutdown_device(&self, device_key: &str) -> BoxFuture<'_, bool>;
    fn get_task_mobile_context(&self, task_id: &str) -> BoxFuture<'_, Option<MobileTaskContext>>;
    fn resolve_verify_cwd(
        &self,
        explicit_cwd: Option<String>,
        task_effective_cwd: Option<String>,
        actor: &ActorContext,
    ) -> BoxFuture<'_, String>;
    fn validate_mobile_spec(&self, spec: &MobileVerifySpec) -> Result<(), AppError>;
    fn check_remote_build_command(
        &self,
        cmd: &str,
        cwd: &str,
        autonomy_profile: &str,
    ) -> Result<(), AppError>;
    fn run_mobile_verify(
        &self,
        req: MobileVerifyExecRequest,
    ) -> BoxFuture<'_, MobileVerifyExecResult>;
    fn record_mobile_adhoc_done(&self, task_id: &str, passed: bool) -> BoxFuture<'_, ()>;
    fn new_adhoc_task_id(&self) -> String;
}

pub trait SystemOpsPort: Send + Sync {
    fn health(&self, include_paths: bool) -> BoxFuture<'_, Value>;
    fn schemas(&self) -> Value;
    fn capabilities(&self, include_binary_path: bool) -> BoxFuture<'_, Value>;
    fn launch(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value>;
    fn overview(&self, limit: i64, params: Value, include_gates: bool) -> BoxFuture<'_, Value>;
    fn mission(&self, task_id: &str, include_gates: bool) -> BoxFuture<'_, Value>;
    fn resources(&self) -> BoxFuture<'_, Value>;
    fn new_subscription_id(&self) -> String;
    fn list_pool_slots(&self) -> BoxFuture<'_, Value>;
    fn import_pool_slots(
        &self,
        raw_paths: Vec<String>,
        labels: Vec<String>,
        reset_cmd: Option<String>,
        actor: &ActorContext,
    ) -> BoxFuture<'_, Value>;
    fn release_pool_slot(
        &self,
        slot_id: &str,
        task_id: &str,
        quarantine: bool,
    ) -> BoxFuture<'_, ()>;
    fn worktree_remove(&self, params: Value) -> BoxFuture<'_, Value>;
    fn worktree_prune(&self, params: Value) -> BoxFuture<'_, Value>;
    fn list_devices(&self) -> BoxFuture<'_, Value>;
    fn acquire_device(&self, device_id: &str, task_id: &str, ttl_ms: i64) -> BoxFuture<'_, Value>;
    fn release_device(&self, device_id: &str, task_id: &str) -> BoxFuture<'_, ()>;
    fn get_verify_task(&self, task_id: &str) -> BoxFuture<'_, Option<VerifyTaskInfo>>;
    fn check_remote_verify_commands(
        &self,
        commands: &[String],
        cwd: &str,
        autonomy_profile: &str,
    ) -> Result<(), AppError>;
    fn effective_verify_policy_profile(&self, task_id: &str, default_profile: &str) -> String;
    fn execute_verify(&self, task: &VerifyTaskInfo, policy_profile: &str) -> BoxFuture<'_, Value>;
    fn analyze_command(
        &self,
        command: &str,
        cwd: &str,
        autonomy_profile: &str,
    ) -> BoxFuture<'_, Value>;
    fn list_policy_rules(
        &self,
        scope: Option<String>,
        workspace_root: Option<String>,
    ) -> BoxFuture<'_, Value>;
    fn add_policy_rule(&self, params: Value, created_by: &str) -> BoxFuture<'_, Value>;
    fn delete_policy_rule(&self, id: &str) -> BoxFuture<'_, ()>;
    fn list_drivers(&self, include_binary_path: bool) -> Value;
    fn doctor(&self, include_paths: bool) -> BoxFuture<'_, Value>;
    fn create_token(
        &self,
        principal_id: &str,
        scopes: Vec<String>,
        ttl_ms: Option<i64>,
        jwk: Option<Value>,
        kind: &str,
    ) -> BoxFuture<'_, Value>;
    fn step_up(&self, params: Value, actor: &ActorContext, peer: &str) -> BoxFuture<'_, Value>;
    fn setting_get(&self, key: &str) -> BoxFuture<'_, Option<String>>;
    fn setting_set(&self, key: &str, value: &str) -> BoxFuture<'_, ()>;
    fn mcp_list(&self, params: Value) -> BoxFuture<'_, Value>;
    fn mcp_upsert(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value>;
    fn mcp_delete(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value>;
}
