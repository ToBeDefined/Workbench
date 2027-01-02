use crate::AppState;
use crate::ServerConfig;
use crate::hub::Hub;
use crate::server::ConnAuth;
use crate::store::Store;
use crate::types::*;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use workstation_application::{
    ActorContext, AppError, BackgroundJob, BackgroundJobPort, BoxFuture, CommandOutcome,
    EventBroadcaster, GitOpsAppService, InstanceGraphAppService, MobileDeviceLeaseStore,
    MobileRunPersistence, MobileShellRunner, MobileToolBins, MobileVerifyAppService, PortFuture,
    SystemOpsAppService, TaskGateAppService, TemplateAppService, WorkflowAppService,
};
use workstation_domain::MobileVerifySpec;
use workstation_infrastructure::mobile::{self as infra_mobile, MobileToolBinsExt};
use workstation_infrastructure::{SqliteUnitOfWork, SystemClock};
use workstation_protocol::{DeviceLease, EventEnvelope, MobileRunResult};

mod gitops_port;
mod launch_ops;
mod mobile_port;
mod system_port;
mod task_gate_port;
mod workflow_port;

#[cfg(test)]
pub(crate) use launch_ops::doctor_payload;

pub struct HubEventBroadcaster(pub Arc<Hub>);

impl EventBroadcaster for HubEventBroadcaster {
    fn broadcast(&self, ev: &EventEnvelope) {
        self.0.publish_event(ev.clone());
    }
}

pub struct TokioBackgroundJobPort;

impl BackgroundJobPort for TokioBackgroundJobPort {
    fn spawn(&self, _name: &'static str, job: BackgroundJob) {
        tokio::spawn(job);
    }
}

pub struct AppRuntime {
    pub graph: InstanceGraphAppService<SqliteUnitOfWork>,
    pub templates: Arc<TemplateAppService>,
    pub mobile: MobileVerifyAppService,
    pub gitops: GitOpsAppService,
}

impl AppRuntime {
    pub fn new(
        config: &ServerConfig,
        gitlab: &crate::gitlab::GitlabClient,
        roots: Arc<crate::workspace::WorkspaceRootsCache>,
        store: Store,
    ) -> Self {
        let graph = InstanceGraphAppService::new(store.repos.uow.clone(), Arc::new(SystemClock));
        let templates = Arc::new(TemplateAppService::new(store.repos.templates.clone()));
        let jobs: Arc<dyn BackgroundJobPort> = Arc::new(TokioBackgroundJobPort);

        let mobile = MobileVerifyAppService::new(
            Arc::new(mobile_port::ServerMobileVerifyPort {
                store: store.clone(),
                roots: roots.clone(),
                tools: mobile_tool_bins(config),
                home: config.home.clone(),
            }),
            jobs,
        );
        let gitops = GitOpsAppService::new(Arc::new(gitops_port::ServerGitOpsPort {
            store,
            roots,
            gitlab: gitlab.clone(),
            home: config.home.clone(),
            allow_hooks: config.git_allow_hooks,
            allow_custom_ssh_command: config.git_allow_custom_ssh_command,
        }));

        Self {
            graph,
            templates,
            mobile,
            gitops,
        }
    }
}

/// These adapters borrow the request's server handle. They cannot be retained
/// by the long-lived runtime or outlive the dispatch that created them.
pub(crate) struct RequestPorts<'a> {
    state: &'a Arc<AppState>,
}

impl<'a> RequestPorts<'a> {
    pub(crate) fn new(state: &'a Arc<AppState>) -> Self {
        Self { state }
    }

    pub(crate) fn system(&self) -> SystemOpsAppService<'_> {
        SystemOpsAppService::new(self)
    }

    pub(crate) fn task_gate(&self) -> TaskGateAppService<'_> {
        TaskGateAppService::new(self)
    }

    pub(crate) fn workflow(&self) -> WorkflowAppService<'_> {
        WorkflowAppService::new(self, self.state.app_runtime.templates.clone())
    }
}

pub(super) fn auth_from_actor(actor: &ActorContext) -> ConnAuth {
    ConnAuth {
        scopes: actor.scopes.clone(),
        full: actor.is_local_full(),
        principal: actor.actor_id.clone(),
        peer: String::new(),
    }
}

pub(crate) fn app_err_from_rpc(e: RpcError) -> AppError {
    AppError::Wire {
        code: e.code,
        domain_code: e.domain_code,
        message: e.message,
        reason_code: e.reason_code,
        retryable: e.retryable,
        http_status: e.http_status,
        details: e.details,
    }
}

pub(super) fn check_remote_verify_commands_app(
    commands: &[String],
    cwd: &str,
    autonomy_profile: &str,
) -> Result<(), AppError> {
    for cmd in commands {
        let (decision, analysis) = workstation_application::policy::evaluate_shell_with_analysis(
            cmd,
            cwd,
            autonomy_profile,
        );
        if !decision.allowed_without_gate || !analysis.parse_ok {
            return Err(AppError::forbidden_with_reason(
                format!(
                    "command '{}' blocked by shell policy on remote session (risk={}): {}",
                    cmd, decision.risk_class, decision.reason
                ),
                "command_policy_denied",
            ));
        }
    }
    Ok(())
}

pub struct StoreMobileAdapter {
    pub store: Store,
}

impl MobileDeviceLeaseStore for StoreMobileAdapter {
    fn list_devices(&self) -> PortFuture<'_, Vec<DeviceLease>> {
        let store = self.store.clone();
        Box::pin(async move { store.list_devices().await })
    }

    fn acquire_device<'a>(
        &'a self,
        device_id: &'a str,
        task_id: &'a str,
        ttl_ms: i64,
    ) -> BoxFuture<'a, DeviceLease> {
        let store = self.store.clone();
        let did = device_id.to_string();
        let tid = task_id.to_string();
        Box::pin(async move {
            store
                .acquire_device(&did, &tid, ttl_ms)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn release_device<'a>(&'a self, device_id: &'a str, task_id: &'a str) -> BoxFuture<'a, ()> {
        let store = self.store.clone();
        let did = device_id.to_string();
        let tid = task_id.to_string();
        Box::pin(async move {
            store
                .release_device(&did, &tid)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn upsert_devices(&self, devices: Vec<DeviceLease>) -> BoxFuture<'_, Vec<DeviceLease>> {
        let store = self.store.clone();
        Box::pin(async move {
            store
                .upsert_devices(devices)
                .await
                .map_err(app_err_from_rpc)
        })
    }
}

impl MobileRunPersistence for StoreMobileAdapter {
    fn artifacts_dir(&self) -> PathBuf {
        self.store.artifacts_dir()
    }

    fn insert_mobile_run<'a>(
        &'a self,
        run: &'a MobileRunResult,
        evidence: &'a Value,
    ) -> BoxFuture<'a, ()> {
        let store = self.store.clone();
        let id = run.id.clone();
        let task_id = run.task_id.clone();
        let platform = run.platform.clone();
        let device_id = run.device_id.clone();
        let status = run.status.clone();
        let summary = run.summary.clone();
        let evidence = evidence.clone();
        Box::pin(async move {
            store
                .insert_mobile_run(
                    &id, &task_id, &platform, &device_id, &status, &summary, &evidence,
                )
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn append_mobile_event<'a>(
        &'a self,
        task_id: Option<String>,
        run_id: Option<String>,
        kind: &'a str,
        payload: Value,
    ) -> BoxFuture<'a, ()> {
        let store = self.store.clone();
        let kind = kind.to_string();
        Box::pin(async move {
            store
                .record_domain_event(task_id, run_id, &kind, payload)
                .await
                .map(|_| ())
                .map_err(app_err_from_rpc)
        })
    }
}

pub struct VerifyMobileShellRunner;

impl MobileShellRunner for VerifyMobileShellRunner {
    fn run_shell_with_policy<'a>(
        &'a self,
        command: &'a str,
        cwd: &'a Path,
        timeout_ms: u64,
        autonomy_profile: &'a str,
    ) -> PortFuture<'a, CommandOutcome> {
        Box::pin(crate::verify::run_shell_capture_with_policy(
            command,
            cwd,
            timeout_ms,
            None,
            autonomy_profile,
        ))
    }
}

pub fn mobile_tool_bins(cfg: &ServerConfig) -> MobileToolBins {
    MobileToolBins {
        baguette: cfg.baguette_bin.clone(),
        xcrun: cfg.xcrun_bin.clone(),
        adb: cfg.adb_bin.clone(),
        emulator: None,
    }
}

pub fn mobile_resolve_xcrun_bin(tools: &MobileToolBins) -> String {
    tools.xcrun_bin()
}

pub fn mobile_resolve_adb_bin(tools: &MobileToolBins) -> String {
    tools.adb_bin()
}

pub async fn mobile_run_tool(
    program: &str,
    args: &[String],
    timeout_ms: u64,
) -> (i64, String, String, bool) {
    infra_mobile::run_tool(program, args, timeout_ms).await
}

pub async fn mobile_list_devices(
    store: &Store,
    platform: Option<&str>,
    tools: &MobileToolBins,
    include_host_details: bool,
) -> Value {
    let adapter = StoreMobileAdapter {
        store: store.clone(),
    };
    infra_mobile::list_mobile_devices(&adapter, platform, tools, include_host_details).await
}

pub async fn mobile_boot_device(device_key: &str, tools: &MobileToolBins) -> RpcResult<bool> {
    infra_mobile::boot_mobile_device(device_key, tools)
        .await
        .map_err(Into::into)
}

pub async fn mobile_shutdown_device(device_key: &str, tools: &MobileToolBins) -> RpcResult<bool> {
    infra_mobile::shutdown_mobile_device(device_key, tools)
        .await
        .map_err(Into::into)
}

pub async fn mobile_run_verify(
    store: &Store,
    task_id: &str,
    cwd: &Path,
    spec: &MobileVerifySpec,
    tools: &MobileToolBins,
) -> MobileRunResult {
    let adapter = StoreMobileAdapter {
        store: store.clone(),
    };
    infra_mobile::run_mobile_verify(
        &adapter,
        Arc::new(VerifyMobileShellRunner),
        task_id,
        cwd,
        spec,
        tools,
    )
    .await
}

pub async fn mobile_run_verify_with_policy(
    store: &Store,
    task_id: &str,
    cwd: &Path,
    spec: &MobileVerifySpec,
    tools: &MobileToolBins,
    autonomy_profile: &str,
) -> MobileRunResult {
    let adapter = StoreMobileAdapter {
        store: store.clone(),
    };
    infra_mobile::run_mobile_verify_with_policy(
        &adapter,
        Arc::new(VerifyMobileShellRunner),
        task_id,
        cwd,
        spec,
        tools,
        autonomy_profile,
    )
    .await
}

pub fn mobile_to_value(r: &MobileRunResult) -> Value {
    infra_mobile::to_value(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn runtime_shares_repositories_without_retaining_server_state() {
        let (_dir, state) = AppState::for_test().await;
        let store = state.store.clone();
        assert!(Arc::ptr_eq(&store.repos, &state.store.repos));
        let runtime = state.app_runtime.clone();
        let handle = Arc::downgrade(&state);
        drop(state);
        assert!(handle.upgrade().is_none());
        let result = runtime.mobile.runs(None, 10).await.unwrap();
        assert_eq!(result["runs"], serde_json::json!([]));
    }
}
