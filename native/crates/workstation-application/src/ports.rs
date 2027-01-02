use crate::error::AppError;
use crate::policy::ActorContext;
use serde_json::Value;
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::Duration;
use workstation_domain::MobileVerifySpec;
use workstation_domain::planner::{NodeRowWrite, NodeRuntimeInfo};
use workstation_protocol::{
    ApplyGraphRequest, DeviceLease, EventEnvelope, MobileRunResult, TemplateInput,
    TemplateListQuery, WorkflowMutateRequest, WorkflowValidateRequest,
};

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

pub type BackgroundJob = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

pub trait BackgroundJobPort: Send + Sync {
    fn spawn(&self, name: &'static str, job: BackgroundJob);
}

#[derive(Debug, Clone)]
pub struct WorkflowRollbackRequest {
    pub task_id: String,
    pub target_graph_version: i64,
    pub expected_graph_version: Option<i64>,
    pub start: bool,
    pub reset_done_node_ids: Vec<String>,
    pub force_locked: bool,
}

#[derive(Debug, Clone)]
pub struct GateInfo {
    pub id: String,
    pub kind: String,
    pub status: String,
    pub risk_class: String,
    pub is_secret: Option<bool>,
    pub prefill: Option<String>,
}

#[derive(Debug, Clone)]
pub struct GateResolveInput {
    pub gate_id: String,
    pub choice: String,
    pub note: Option<String>,
    pub expected_revision: Option<i64>,
    pub idempotency_key: Option<String>,
    pub action_digest: Option<String>,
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

pub trait WorkflowPort: Send + Sync {
    fn get_nodes_snapshot(&self, task_id: &str) -> BoxFuture<'_, Value>;
    fn get_graph(&self, task_id: &str) -> BoxFuture<'_, Value>;
    fn mutate_workflow(&self, req: WorkflowMutateRequest) -> BoxFuture<'_, Value>;
    fn apply_workflow_spec(&self, req: ApplyGraphRequest) -> BoxFuture<'_, Value>;
    fn rollback_workflow(
        &self,
        req: WorkflowRollbackRequest,
        actor: &ActorContext,
    ) -> BoxFuture<'_, Value>;
    fn list_templates(&self, query: TemplateListQuery) -> BoxFuture<'_, Value>;
    fn get_template(&self, id: &str) -> BoxFuture<'_, Option<Value>>;
    fn list_template_versions(
        &self,
        template_id: &str,
        limit: i64,
        offset: i64,
    ) -> BoxFuture<'_, Value>;
    fn get_template_version(&self, template_id: &str, version: i64)
    -> BoxFuture<'_, Option<Value>>;
    fn duplicate_template(
        &self,
        id: &str,
        name: Option<String>,
        version: Option<i64>,
    ) -> BoxFuture<'_, Value>;
    fn archive_template(&self, id: &str, archived: bool) -> BoxFuture<'_, Value>;
    fn validate_workflow(
        &self,
        req: WorkflowValidateRequest,
        actor: &ActorContext,
    ) -> BoxFuture<'_, Value>;
    fn list_history(&self, task_id: &str, limit: i64) -> BoxFuture<'_, Value>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct WorktreeCleanupInput {
    pub force: bool,
    pub keep_worktree: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ForkTaskInput {
    pub title: Option<String>,
    pub prompt: Option<String>,
    pub driver_kind: Option<String>,
    pub authorize_local: bool,
}

pub trait TaskGatePort: Send + Sync {
    fn list_tasks(&self, params: Value, include_gates: bool) -> BoxFuture<'_, Value>;
    fn list_threads(&self, task_id: Option<String>, limit: i64) -> BoxFuture<'_, Value>;
    fn get_mission(&self, task_id: &str, include_gates: bool) -> BoxFuture<'_, Value>;
    fn interrupt_turn(&self, task_id: &str) -> BoxFuture<'_, Value>;
    fn cancel_task(&self, task_id: &str) -> BoxFuture<'_, Value>;
    fn pause_task(&self, task_id: &str) -> BoxFuture<'_, Value>;
    fn resume_task(&self, task_id: &str) -> BoxFuture<'_, Value>;
    fn retry_task(&self, task_id: &str) -> BoxFuture<'_, Value>;
    fn list_checkpoints(&self, task_id: &str, limit: i64) -> BoxFuture<'_, Value>;
    fn rewind_task(&self, task_id: &str, checkpoint_id: &str) -> BoxFuture<'_, Value>;
    fn fork_task(
        &self,
        task_id: &str,
        checkpoint_id: &str,
        input: ForkTaskInput,
    ) -> BoxFuture<'_, Value>;
    fn archive_task(
        &self,
        task_id: &str,
        archived: bool,
        cleanup: WorktreeCleanupInput,
    ) -> BoxFuture<'_, Value>;
    fn delete_task(&self, task_id: &str, cleanup: WorktreeCleanupInput) -> BoxFuture<'_, Value>;
    fn submit_prompt(&self, params: Value) -> BoxFuture<'_, Value>;
    fn list_gates(
        &self,
        status: Option<String>,
        task_id: Option<String>,
        limit: i64,
    ) -> BoxFuture<'_, Value>;
    fn get_gate(&self, gate_id: &str) -> BoxFuture<'_, Option<GateInfo>>;
    fn store_ephemeral_secret_input(&self, gate_id: &str, note: String);
    fn take_ephemeral_secret_input(&self, gate_id: &str);
    fn resolve_gate_with_transition(&self, req: &GateResolveInput) -> BoxFuture<'_, (Value, bool)>;
    fn handle_gate_resolved_followup(
        &self,
        gate_json: Value,
        transitioned: bool,
    ) -> BoxFuture<'_, ()>;
    fn publish_overview_push(&self, payload: Value);
    fn preview_context(
        &self,
        task_id: Option<String>,
        thread_id: Option<String>,
        target_driver: &str,
    ) -> BoxFuture<'_, Value>;
    fn context_instructions(
        &self,
        task_id: Option<String>,
        thread_id: Option<String>,
    ) -> BoxFuture<'_, Value>;
    fn context_commands(
        &self,
        task_id: Option<String>,
        thread_id: Option<String>,
    ) -> BoxFuture<'_, Value>;
    fn resolve_task_id_by_thread(&self, thread_id: &str) -> BoxFuture<'_, Option<String>>;
    fn recent_events_page(
        &self,
        task_id: Option<String>,
        before: Option<i64>,
        limit: i64,
    ) -> BoxFuture<'_, (Vec<EventEnvelope>, bool)>;
    fn events_after_page(
        &self,
        task_id: Option<String>,
        after: i64,
        limit: i64,
    ) -> BoxFuture<'_, (Vec<EventEnvelope>, bool)>;
    fn events_after(
        &self,
        task_id: Option<String>,
        after: i64,
        limit: i64,
    ) -> BoxFuture<'_, Vec<EventEnvelope>>;
    fn switch_driver(
        &self,
        task_id: Option<String>,
        thread_id: Option<String>,
        target_driver: &str,
        driver_command: Option<String>,
        allow_full: bool,
    ) -> BoxFuture<'_, Value>;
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

pub trait GitOpsPort: Send + Sync {
    fn repo_diff(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value>;
    fn repo_diff_file(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value>;
    fn repo_branch_info(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value>;
    fn repo_commit(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value>;
    fn repo_push(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value>;
    fn repo_apply_to_base(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value>;
    fn github_create_draft_pr(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value>;
    fn github_list_prs(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value>;
    fn github_get_pr(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value>;
    fn github_get_pr_diff(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value>;
    fn github_get_pr_checks(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value>;
    fn github_get_pr_comments(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value>;
    fn repo_stage(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value>;
    fn repo_unstage(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value>;
    fn repo_discard(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value>;
    fn repo_stage_hunk(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value>;
    fn repo_unstage_hunk(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value>;
    fn repo_discard_hunk(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value>;
    fn repo_tree(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value>;
    fn repo_file(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value>;
    fn gitlab_list_mrs(&self, project_id: &str, state: Option<String>) -> BoxFuture<'_, Value>;
    fn gitlab_get_mr_diff(&self, project_id: &str, iid: i64) -> BoxFuture<'_, Value>;
    fn gitlab_create_draft_mr(
        &self,
        project_id: &str,
        source_branch: &str,
        target_branch: &str,
        title: &str,
        description: &str,
        task_id: Option<String>,
    ) -> BoxFuture<'_, Value>;
    fn gitlab_get_config(&self) -> BoxFuture<'_, Value>;
    fn gitlab_set_config(
        &self,
        base_url: Option<String>,
        token: Option<String>,
    ) -> BoxFuture<'_, Value>;
    fn gitlab_test_connection(&self) -> BoxFuture<'_, Value>;
    fn gitlab_list_projects(&self, search: Option<String>) -> BoxFuture<'_, Value>;
    fn gitlab_get_mr(&self, project_id: &str, iid: i64) -> BoxFuture<'_, Value>;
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
