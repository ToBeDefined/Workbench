use crate::AppState;
use crate::ServerConfig;
use crate::hub::Hub;
use crate::store::Store;
use crate::types::RpcResult;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use workstation_application::{
    AppError, BoxFuture, CommandOutcome, EventBroadcaster, InstanceGraphAppService,
    MobileDeviceLeaseStore, MobileRunPersistence, MobileShellRunner, MobileToolBins, PortFuture,
    TemplateAppService, TemplateGateway,
};
use workstation_domain::MobileVerifySpec;
use workstation_infrastructure::mobile::{self as infra_mobile, MobileToolBinsExt};
use workstation_infrastructure::{SqliteUnitOfWork, SystemClock};
use workstation_protocol::{DeviceLease, EventEnvelope, MobileRunResult, TemplateInput};

pub struct HubEventBroadcaster(pub Arc<Hub>);
impl EventBroadcaster for HubEventBroadcaster {
    fn broadcast(&self, ev: &EventEnvelope) {
        self.0.publish_event(ev.clone());
    }
}

pub fn graph_app_service(state: &AppState) -> InstanceGraphAppService<SqliteUnitOfWork> {
    let uow = SqliteUnitOfWork::new(
        state.store.db.clone(),
        Arc::new(HubEventBroadcaster(state.hub.clone())),
    );
    InstanceGraphAppService::new(uow, Arc::new(SystemClock))
}

pub struct StoreTemplateGateway {
    pub store: Store,
}

impl TemplateGateway for StoreTemplateGateway {
    fn create_template(&self, input: TemplateInput) -> BoxFuture<'_, serde_json::Value> {
        let store = self.store.clone();
        Box::pin(async move { store.create_template(input).await.map_err(app_err_from_rpc) })
    }
    fn save_draft(&self, input: TemplateInput) -> BoxFuture<'_, serde_json::Value> {
        let store = self.store.clone();
        Box::pin(async move {
            store
                .save_template_draft(input)
                .await
                .map_err(app_err_from_rpc)
        })
    }
    fn publish_template(&self, input: TemplateInput) -> BoxFuture<'_, serde_json::Value> {
        let store = self.store.clone();
        Box::pin(async move {
            store
                .publish_template(input)
                .await
                .map_err(app_err_from_rpc)
        })
    }
    fn rollback_template(&self, input: TemplateInput) -> BoxFuture<'_, serde_json::Value> {
        let store = self.store.clone();
        Box::pin(async move {
            let id = input.resolved_id().unwrap_or_default();
            let ver = input.version.unwrap_or(0);
            store
                .rollback_template(&id, ver, input.note, input.expected_head_version)
                .await
                .map_err(app_err_from_rpc)
        })
    }
}

fn app_err_from_rpc(e: crate::types::RpcError) -> AppError {
    AppError::Wire {
        code: e.code,
        domain_code: e.domain_code,
        message: e.message,
        retryable: e.retryable,
        http_status: e.http_status,
        details: e.details.map(|v| *v),
    }
}

pub fn template_app_service(state: &AppState) -> TemplateAppService {
    TemplateAppService::new(Arc::new(StoreTemplateGateway {
        store: state.store.clone(),
    }))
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
                .append_event(task_id, run_id, &kind, payload)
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
