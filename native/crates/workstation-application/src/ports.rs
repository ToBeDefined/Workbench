use crate::error::AppError;
use serde_json::Value;
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::Duration;
use workstation_domain::planner::{NodeRowWrite, NodeRuntimeInfo};
use workstation_protocol::{DeviceLease, EventEnvelope, MobileRunResult, TemplateInput};

pub trait Clock: Send + Sync {
    fn now_ms(&self) -> i64;
}

pub trait EventBroadcaster: Send + Sync {
    fn broadcast(&self, ev: &EventEnvelope);
}

#[derive(Debug, Clone, PartialEq)]
pub struct TaskHeader {
    pub id: String,
    pub mode: String,
    pub status: String,
    pub objective: String,
    pub graph_version: i64,
}

#[derive(Debug, Clone)]
pub struct OutboxEvent {
    pub task_id: Option<String>,
    pub run_id: Option<String>,
    pub kind: String,
    pub payload: Value,
}

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, AppError>> + Send + 'a>>;

pub trait UnitOfWorkTx {
    fn idempotency_lookup(
        &mut self,
        scope: &str,
        task_id: &str,
        key: &str,
    ) -> Result<Option<String>, AppError>;
    fn idempotency_record(
        &mut self,
        scope: &str,
        task_id: &str,
        key: &str,
        response_json: &str,
        now_ms: i64,
    ) -> Result<(), AppError>;

    fn task_header(&mut self, task_id: &str) -> Result<Option<TaskHeader>, AppError>;
    fn load_spec_and_layout(
        &mut self,
        task_id: &str,
    ) -> Result<(Option<String>, Option<String>), AppError>;
    fn graph_version_spec(
        &mut self,
        task_id: &str,
        graph_version: i64,
        current_version: i64,
    ) -> Result<Option<Value>, AppError>;
    fn graph_version_entry(
        &mut self,
        task_id: &str,
        graph_version: i64,
    ) -> Result<Option<Value>, AppError>;
    fn runtime_states(
        &mut self,
        task_id: &str,
    ) -> Result<HashMap<String, NodeRuntimeInfo>, AppError>;

    fn save_layout(
        &mut self,
        task_id: &str,
        layout_json: &str,
        now_ms: i64,
    ) -> Result<(), AppError>;
    fn save_graph_spec(
        &mut self,
        task_id: &str,
        spec_json: &str,
        layout_json: Option<&str>,
        next_version: i64,
        now_ms: i64,
    ) -> Result<(), AppError>;
    fn write_node_rows(
        &mut self,
        task_id: &str,
        writes: &[NodeRowWrite],
        now_ms: i64,
    ) -> Result<(), AppError>;
    fn cancel_open_gates_for_nodes(
        &mut self,
        task_id: &str,
        node_ids: &[String],
        now_ms: i64,
    ) -> Result<Vec<String>, AppError>;
    fn prune_graph_history(
        &mut self,
        task_id: &str,
        keep_from_version: i64,
        now_ms: i64,
    ) -> Result<(), AppError>;
    fn insert_graph_version(&mut self, record: GraphVersionInsert<'_>) -> Result<(), AppError>;
    fn revive_task_to_ready(&mut self, task_id: &str) -> Result<(), AppError>;
    fn clear_waiting_gate_if_no_open_gates(&mut self, task_id: &str) -> Result<(), AppError>;
}

pub struct GraphVersionInsert<'a> {
    pub task_id: &'a str,
    pub graph_version: i64,
    pub previous_version: i64,
    pub spec_json: &'a str,
    pub ops_json: &'a str,
    pub actor: &'a str,
    pub reason: &'a str,
    pub idem_key: Option<&'a str>,
    pub now_ms: i64,
}

pub type UnitOfWorkFn<T> = Box<
    dyn FnOnce(&mut dyn UnitOfWorkTx, &mut Vec<OutboxEvent>) -> Result<T, AppError>
        + Send
        + 'static,
>;

pub trait UnitOfWork: Send + Sync {
    fn run<T: Send + 'static>(
        &self,
        work: UnitOfWorkFn<T>,
    ) -> Pin<Box<dyn Future<Output = Result<T, AppError>> + Send>>;
}

pub trait IdempotencyRepository: Send + Sync {
    fn prune_expired(&self, cutoff_ms: i64) -> BoxFuture<'_, u64>;
}

pub trait TemplateGateway: Send + Sync {
    fn create_template(&self, input: TemplateInput) -> BoxFuture<'_, Value>;
    fn save_draft(&self, input: TemplateInput) -> BoxFuture<'_, Value>;
    fn publish_template(&self, input: TemplateInput) -> BoxFuture<'_, Value>;
    fn rollback_template(&self, input: TemplateInput) -> BoxFuture<'_, Value>;
}

pub trait EngineControlPort: Send + Sync {
    fn notify_graph_changed(&self, task_id: &str);
}

pub type PortFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Raw output from executing an external mobile CLI tool:
/// `(exit_code, stdout_bytes, stderr_text, timed_out)`.
pub type ToolRawOutput = (i64, Vec<u8>, String, bool);

/// Text output from executing an external mobile CLI tool:
/// `(exit_code, stdout_text, stderr_text, timed_out)`.
pub type ToolTextOutput = (i64, String, String, bool);

#[derive(Debug, Clone)]
pub struct CommandOutcome {
    pub command: String,
    pub exit_code: i64,
    pub timed_out: bool,
    pub cancelled: bool,
    pub duration_ms: i64,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Debug, Clone, Default)]
pub struct MobileToolBins {
    pub baguette: Option<String>,
    pub xcrun: Option<String>,
    pub adb: Option<String>,
    pub emulator: Option<String>,
}

/// Abstracts policy-checked shell command execution for mobile build commands.
pub trait MobileShellRunner: Send + Sync {
    fn run_shell_with_policy<'a>(
        &'a self,
        command: &'a str,
        cwd: &'a Path,
        timeout_ms: u64,
        autonomy_profile: &'a str,
    ) -> PortFuture<'a, CommandOutcome>;
}

/// Abstracts subprocess execution, background emulator spawning, and process-group teardown.
pub trait MobileCommandRunner: Send + Sync {
    fn run_tool_raw<'a>(
        &'a self,
        program: &'a str,
        args: &'a [String],
        timeout_ms: u64,
        cwd: Option<&'a Path>,
    ) -> PortFuture<'a, ToolRawOutput>;

    fn run_shell_with_policy<'a>(
        &'a self,
        command: &'a str,
        cwd: &'a Path,
        timeout_ms: u64,
        autonomy_profile: &'a str,
    ) -> PortFuture<'a, CommandOutcome>;

    fn spawn_background(&self, program: &str, args: &[String]) -> Result<i32, String>;

    fn kill_process_group(&self, pgid: i32, force: bool);
}

/// Abstracts environment variable lookups and filesystem path existence checks
/// for mobile tool binary and SDK path discovery.
pub trait MobileEnv: Send + Sync {
    fn var(&self, key: &str) -> Option<String>;

    fn is_file(&self, path: &Path) -> bool {
        path.is_file()
    }

    fn is_dir(&self, path: &Path) -> bool {
        path.is_dir()
    }
}

/// Abstracts wall-clock timestamps, monotonic deadlines, and async sleeps.
pub trait MobileClock: Send + Sync {
    fn now_epoch_ms(&self) -> i64;
    fn now_monotonic_ms(&self) -> u64;
    fn sleep(&self, duration: Duration) -> PortFuture<'_, ()>;

    fn deadline_after(&self, timeout_ms: u64) -> u64 {
        self.now_monotonic_ms().saturating_add(timeout_ms)
    }

    fn is_past_deadline(&self, deadline_ms: u64) -> bool {
        self.now_monotonic_ms() >= deadline_ms
    }

    fn elapsed_ms(&self, start_monotonic_ms: u64) -> i64 {
        self.now_monotonic_ms().saturating_sub(start_monotonic_ms) as i64
    }
}

/// Abstracts device lease queries and lease acquisition/release.
pub trait MobileDeviceLeaseStore: Send + Sync {
    fn list_devices(&self) -> PortFuture<'_, Vec<DeviceLease>>;
    fn acquire_device<'a>(
        &'a self,
        device_id: &'a str,
        task_id: &'a str,
        ttl_ms: i64,
    ) -> BoxFuture<'a, DeviceLease>;
    fn release_device<'a>(&'a self, device_id: &'a str, task_id: &'a str) -> BoxFuture<'a, ()>;
    fn upsert_devices(&self, devices: Vec<DeviceLease>) -> BoxFuture<'_, Vec<DeviceLease>>;
}

/// Abstracts mobile verification artifact directory, run persistence, and event emission.
pub trait MobileRunPersistence: Send + Sync {
    fn artifacts_dir(&self) -> PathBuf;
    fn insert_mobile_run<'a>(
        &'a self,
        run: &'a MobileRunResult,
        evidence: &'a Value,
    ) -> BoxFuture<'a, ()>;
    fn append_mobile_event<'a>(
        &'a self,
        task_id: Option<String>,
        run_id: Option<String>,
        kind: &'a str,
        payload: Value,
    ) -> BoxFuture<'a, ()>;
}

/// Combined store capability required by the end-to-end mobile verification runner.
pub trait MobileStore: MobileDeviceLeaseStore + MobileRunPersistence {}
impl<T: MobileDeviceLeaseStore + MobileRunPersistence + ?Sized> MobileStore for T {}
