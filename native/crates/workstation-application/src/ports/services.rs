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
