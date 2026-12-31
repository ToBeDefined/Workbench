use self::null_to_default as nd;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

pub fn null_to_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

fn default_true() -> bool {
    true
}

pub use workstation_protocol::{
    ApplyGraphRequest, CapabilityDescriptor, CapabilityManifest, CheckpointRecord as Checkpoint,
    DriverDescriptor, GateChoice, GetGraphResp, NodeViewDto, SaveLayoutRequest, SaveLayoutResponse,
    TemplateInput, TemplateListQuery, ValidationIssue, WireErrorPayload, WorkflowDiffRequest,
    WorkflowMutateRequest, WorkflowStats, WorkflowValidateRequest, WorkflowValidation,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Gate {
    #[serde(default, deserialize_with = "nd")]
    pub id: String,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default, deserialize_with = "nd")]
    pub kind: String,
    #[serde(default, deserialize_with = "nd")]
    pub status: String,
    #[serde(default, deserialize_with = "nd")]
    pub title: String,
    #[serde(default, deserialize_with = "nd")]
    pub summary: String,
    #[serde(default, deserialize_with = "nd")]
    pub risk_class: String,
    #[serde(default, deserialize_with = "nd")]
    pub action_digest: String,
    #[serde(default)]
    pub choices: Vec<GateChoice>,
    #[serde(default)]
    pub recommended: Option<String>,
    #[serde(default)]
    pub revision: i64,
    #[serde(default)]
    pub choice: Option<String>,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub is_secret: Option<bool>,
    #[serde(default)]
    pub prefill: Option<String>,
    #[serde(default)]
    pub multiline: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PolicyRule {
    #[serde(default, deserialize_with = "nd")]
    pub id: String,
    #[serde(default, deserialize_with = "nd")]
    pub scope: String,
    #[serde(default, deserialize_with = "nd")]
    pub workspace_root: String,
    #[serde(default, deserialize_with = "nd")]
    pub program: String,
    #[serde(default)]
    pub prefix_tokens: Vec<String>,
    #[serde(default, deserialize_with = "nd")]
    pub max_risk_class: String,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default, deserialize_with = "nd")]
    pub created_by: String,
}

impl PolicyRule {
    pub fn command_prefix_display(&self) -> String {
        if self.prefix_tokens.is_empty() {
            self.program.clone()
        } else {
            format!("{} {}", self.program, self.prefix_tokens.join(" "))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PolicyRulesResp {
    #[serde(default)]
    pub rules: Vec<PolicyRule>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AttentionItem {
    #[serde(default, deserialize_with = "nd")]
    pub id: String,
    #[serde(default, deserialize_with = "nd")]
    pub kind: String,
    #[serde(default, deserialize_with = "nd")]
    pub severity: String,
    #[serde(default, deserialize_with = "nd")]
    pub title: String,
    #[serde(default, deserialize_with = "nd")]
    pub summary: String,
    #[serde(default, deserialize_with = "nd")]
    pub gate_id: String,
    #[serde(default, deserialize_with = "nd")]
    pub task_id: String,
    #[serde(default, deserialize_with = "nd")]
    pub action_digest: String,
    #[serde(default)]
    pub revision: i64,
    #[serde(default)]
    pub choices: Vec<GateChoice>,
    #[serde(default, deserialize_with = "nd")]
    pub risk_class: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct OverviewStats {
    #[serde(default)]
    pub active_tasks: i64,
    #[serde(default)]
    pub open_gates: i64,
    #[serde(default)]
    pub done_tasks: i64,
    #[serde(default)]
    pub failed_tasks: i64,
    #[serde(default)]
    pub attention_count: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TaskSummary {
    #[serde(default, deserialize_with = "nd")]
    pub id: String,
    #[serde(default, deserialize_with = "nd")]
    pub task_id: String,
    #[serde(default, deserialize_with = "nd")]
    pub title: String,
    #[serde(default, deserialize_with = "nd")]
    pub objective: String,
    #[serde(default, deserialize_with = "nd")]
    pub status: String,
    #[serde(default, deserialize_with = "nd")]
    pub mode: String,
    #[serde(default, deserialize_with = "nd")]
    pub driver_kind: String,
    #[serde(default, deserialize_with = "nd")]
    pub autonomy_profile: String,
    #[serde(default)]
    pub spent_usd: f64,
    #[serde(default)]
    pub attempt: i64,
    #[serde(default)]
    pub max_attempts: i64,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub archived_at: Option<i64>,
    #[serde(default, deserialize_with = "nd")]
    pub cwd: String,
    #[serde(default, deserialize_with = "nd")]
    pub effective_cwd: String,
    #[serde(default)]
    pub pool_slot_id: Option<String>,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default, deserialize_with = "nd")]
    pub phase_text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AttentionBlock {
    #[serde(default)]
    pub total: i64,
    #[serde(default)]
    pub items: Vec<AttentionItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    #[serde(default)]
    pub attention: AttentionBlock,
    #[serde(default)]
    pub missions: Vec<TaskSummary>,
    #[serde(default)]
    pub open_gates: Vec<Gate>,
    #[serde(default)]
    pub stats: OverviewStats,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TaskRecord {
    #[serde(default, deserialize_with = "nd")]
    pub id: String,
    #[serde(default, deserialize_with = "nd")]
    pub title: String,
    #[serde(default, deserialize_with = "nd")]
    pub objective: String,
    #[serde(default, deserialize_with = "nd")]
    pub status: String,
    #[serde(default, deserialize_with = "nd")]
    pub mode: String,
    #[serde(default, deserialize_with = "nd")]
    pub driver_kind: String,
    #[serde(default, deserialize_with = "nd")]
    pub cwd: String,
    #[serde(default, deserialize_with = "nd")]
    pub effective_cwd: String,
    #[serde(default, deserialize_with = "nd")]
    pub isolation_mode: String,
    #[serde(default, deserialize_with = "nd")]
    pub autonomy_profile: String,
    #[serde(default)]
    pub verify_commands: Vec<String>,
    #[serde(default)]
    pub protected_paths: Vec<String>,
    #[serde(default)]
    pub budget_usd: Option<f64>,
    #[serde(default)]
    pub spent_usd: f64,
    #[serde(default)]
    pub attempt: i64,
    #[serde(default)]
    pub max_attempts: i64,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub pool_slot_id: Option<String>,
    #[serde(default)]
    pub archived_at: Option<i64>,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Hypothesis {
    #[serde(default, deserialize_with = "nd")]
    pub id: String,
    #[serde(default, deserialize_with = "nd")]
    pub statement: String,
    #[serde(default, deserialize_with = "nd")]
    pub status: String,
    #[serde(default, deserialize_with = "nd")]
    pub evidence: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    #[serde(default, deserialize_with = "nd")]
    pub id: String,
    #[serde(default, deserialize_with = "nd")]
    pub title: String,
    #[serde(default, deserialize_with = "nd")]
    pub rationale: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct WorkUnit {
    #[serde(default, deserialize_with = "nd")]
    pub id: String,
    #[serde(default, deserialize_with = "nd")]
    pub title: String,
    #[serde(default, deserialize_with = "nd")]
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PlanStep {
    #[serde(default, deserialize_with = "nd")]
    pub id: String,
    #[serde(default, deserialize_with = "nd")]
    pub title: String,
    #[serde(default, deserialize_with = "nd")]
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct VerificationInner {
    #[serde(default, deserialize_with = "nd")]
    pub status: String,
    #[serde(default, deserialize_with = "nd")]
    pub tree_hash: String,
    #[serde(default, deserialize_with = "nd")]
    pub summary: String,
    #[serde(default)]
    pub protected_violations: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Verification {
    #[serde(default, deserialize_with = "nd")]
    pub id: String,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub attempt: i64,
    #[serde(default, deserialize_with = "nd")]
    pub status: String,
    #[serde(default)]
    pub commands: Vec<String>,
    #[serde(default, deserialize_with = "nd")]
    pub tree_hash: String,
    #[serde(default)]
    pub log_digest: Value,
    #[serde(default)]
    pub log_artifact_id: Option<String>,
    #[serde(default)]
    pub verification: VerificationInner,
    #[serde(default)]
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SteerQueue {
    #[serde(default)]
    pub queued_count: i64,
    #[serde(default)]
    pub turn_in_flight: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Budget {
    #[serde(default)]
    pub budget_usd: Option<f64>,
    #[serde(default)]
    pub spent_usd: f64,
    #[serde(default)]
    pub attempt: i64,
    #[serde(default)]
    pub max_attempts: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mission {
    #[serde(default)]
    pub task: TaskRecord,
    #[serde(default, deserialize_with = "nd")]
    pub mode: String,
    #[serde(default, deserialize_with = "nd")]
    pub phase_text: String,
    #[serde(default = "default_true")]
    pub is_git_repo: bool,
    #[serde(default)]
    pub checkpoints: Vec<Checkpoint>,
    #[serde(default)]
    pub open_gates: Vec<Gate>,
    #[serde(default)]
    pub child_open_gates: Vec<Gate>,
    #[serde(default)]
    pub hypotheses: Vec<Hypothesis>,
    #[serde(default)]
    pub decisions: Vec<Decision>,
    #[serde(default)]
    pub work_units: Vec<WorkUnit>,
    #[serde(default)]
    pub verifications: Vec<Verification>,
    #[serde(default)]
    pub plan: Vec<PlanStep>,
    #[serde(default)]
    pub active_run_id: Option<String>,
    #[serde(default)]
    pub budget: Budget,
    #[serde(default)]
    pub steer_queue: SteerQueue,
    #[serde(default)]
    pub workflow_nodes: Vec<WorkflowNode>,
    #[serde(default)]
    pub mobile_runs: Vec<MobileRun>,
}

impl Default for Mission {
    fn default() -> Self {
        Self {
            task: TaskRecord::default(),
            mode: String::new(),
            phase_text: String::new(),
            is_git_repo: true,
            checkpoints: Vec::new(),
            open_gates: Vec::new(),
            child_open_gates: Vec::new(),
            hypotheses: Vec::new(),
            decisions: Vec::new(),
            work_units: Vec::new(),
            verifications: Vec::new(),
            plan: Vec::new(),
            active_run_id: None,
            budget: Budget::default(),
            steer_queue: SteerQueue::default(),
            workflow_nodes: Vec::new(),
            mobile_runs: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PoolSlot {
    #[serde(default, deserialize_with = "nd")]
    pub id: String,
    #[serde(default, deserialize_with = "nd")]
    pub root_path: String,
    #[serde(default, deserialize_with = "nd")]
    pub label: String,
    #[serde(default, deserialize_with = "nd")]
    pub state: String,
    #[serde(default)]
    pub holder_task_id: Option<String>,
    #[serde(default, deserialize_with = "nd")]
    pub project_mode: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DeviceLease {
    #[serde(default, deserialize_with = "nd")]
    pub device_id: String,
    #[serde(default, deserialize_with = "nd")]
    pub platform: String,
    #[serde(default, deserialize_with = "nd")]
    pub name: String,
    #[serde(default, deserialize_with = "nd")]
    pub state: String,
    #[serde(default)]
    pub holder_task_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Resources {
    #[serde(default)]
    pub pool_slots: Vec<PoolSlot>,
    #[serde(default)]
    pub devices: Vec<DeviceLease>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DiffFile {
    #[serde(default, deserialize_with = "nd")]
    pub path: String,
    #[serde(default, deserialize_with = "nd")]
    pub old_path: String,
    #[serde(default, deserialize_with = "nd")]
    pub status: String,
    #[serde(default, deserialize_with = "nd")]
    pub old_content: String,
    #[serde(default, deserialize_with = "nd")]
    pub new_content: String,
    #[serde(default)]
    pub additions: i64,
    #[serde(default)]
    pub deletions: i64,
    #[serde(default)]
    pub staged: bool,
    #[serde(default)]
    pub unstaged: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DiffReviewComment {
    #[serde(default, deserialize_with = "nd")]
    pub id: String,
    #[serde(default, deserialize_with = "nd")]
    pub path: String,
    #[serde(default, deserialize_with = "nd")]
    pub line_range: String,
    #[serde(default, deserialize_with = "nd")]
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DiffSummary {
    #[serde(default)]
    pub additions: i64,
    #[serde(default)]
    pub deletions: i64,
    #[serde(default)]
    pub files: i64,
    #[serde(default)]
    pub is_git_repo: bool,
    #[serde(default, deserialize_with = "nd")]
    pub cwd: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DiffResponse {
    #[serde(default)]
    pub files: Vec<DiffFile>,
    #[serde(default, deserialize_with = "nd")]
    pub patch: String,
    #[serde(default)]
    pub summary: DiffSummary,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct LaunchResult {
    #[serde(default, deserialize_with = "nd")]
    pub task_id: String,
    #[serde(default, deserialize_with = "nd")]
    pub mode: String,
    #[serde(default, deserialize_with = "nd")]
    pub status: String,
    #[serde(default)]
    pub reused: bool,
    #[serde(default)]
    pub started: bool,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub verify_commands: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowNode {
    #[serde(default, deserialize_with = "nd")]
    pub node_id: String,
    #[serde(default, deserialize_with = "nd")]
    pub id: String,
    #[serde(default, deserialize_with = "nd")]
    pub title: String,
    #[serde(default, deserialize_with = "nd")]
    pub kind: String,
    #[serde(default, deserialize_with = "nd")]
    pub kind_label: String,
    #[serde(default, deserialize_with = "nd")]
    pub status: String,
    #[serde(default)]
    pub child_task_id: Option<String>,
    #[serde(default)]
    pub attempt: i64,
    #[serde(default, deserialize_with = "nd")]
    pub summary: String,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub goal: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub optional: bool,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub driver_kind: Option<String>,
    #[serde(default)]
    pub isolation_mode: Option<String>,
    #[serde(default)]
    pub autonomy_profile: Option<String>,
    #[serde(default)]
    pub verify_commands: Vec<String>,
    #[serde(default)]
    pub protected_paths: Vec<String>,
    #[serde(default)]
    pub timeout_sec: Option<u64>,
    #[serde(default)]
    pub origin: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub auto_retry: Option<u32>,
    #[serde(default)]
    pub on_failure: Option<String>,
    #[serde(default)]
    pub mobile: Option<Value>,
    #[serde(default, deserialize_with = "nd")]
    pub child_status: String,
    #[serde(default)]
    pub child_open_gates: i64,
    #[serde(default)]
    pub blocked_by_child_gate: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct WfGraphResp {
    #[serde(default, deserialize_with = "nd")]
    pub task_id: String,
    #[serde(default, deserialize_with = "nd")]
    pub mode: String,
    #[serde(default)]
    pub supported: bool,
    #[serde(default)]
    pub graph_version: i64,
    #[serde(default)]
    pub max_parallel: i64,
    #[serde(default, deserialize_with = "nd")]
    pub name: String,
    #[serde(default)]
    pub nodes: Vec<WorkflowNode>,
    #[serde(default)]
    pub layers: Vec<Vec<String>>,
    #[serde(default)]
    pub layout: Value,
    #[serde(default)]
    pub source_template_id: Option<String>,
    #[serde(default)]
    pub source_template_version: Option<i64>,
    #[serde(default)]
    pub verify_commands: Vec<String>,
    #[serde(default, deserialize_with = "nd")]
    pub cwd: String,
    #[serde(default)]
    pub has_parent_mobile: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowTemplateSummary {
    #[serde(default, deserialize_with = "nd")]
    pub id: String,
    #[serde(default, deserialize_with = "nd")]
    pub name: String,
    #[serde(default, deserialize_with = "nd")]
    pub description: String,
    #[serde(default, deserialize_with = "nd")]
    pub category: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub builtin: bool,
    #[serde(default)]
    pub head_version: i64,
    #[serde(default)]
    pub node_count: i64,
    #[serde(default)]
    pub has_draft: bool,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub use_count: i64,
    #[serde(default)]
    pub last_used_at: i64,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TemplateListResp {
    #[serde(default)]
    pub templates: Vec<WorkflowTemplateSummary>,
    #[serde(default)]
    pub total: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowTemplateDetail {
    #[serde(default, deserialize_with = "nd")]
    pub id: String,
    #[serde(default, deserialize_with = "nd")]
    pub name: String,
    #[serde(default, deserialize_with = "nd")]
    pub description: String,
    #[serde(default, deserialize_with = "nd")]
    pub category: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub builtin: bool,
    #[serde(default)]
    pub head_version: i64,
    #[serde(default)]
    pub published_spec: Option<Value>,
    #[serde(default)]
    pub layout: Value,
    #[serde(default)]
    pub draft: Option<Value>,
    #[serde(default)]
    pub has_draft: bool,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub use_count: i64,
    #[serde(default)]
    pub last_used_at: i64,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowTemplateVersionMeta {
    #[serde(default)]
    pub version: i64,
    #[serde(default, deserialize_with = "nd")]
    pub note: String,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub node_count: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TemplateDetailResp {
    #[serde(default)]
    pub template: WorkflowTemplateDetail,
    #[serde(default)]
    pub versions: Vec<WorkflowTemplateVersionMeta>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TemplateVersionsResp {
    #[serde(default)]
    pub versions: Vec<WorkflowTemplateVersionMeta>,
    #[serde(default)]
    pub total: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct HistoryVersionItem {
    #[serde(default)]
    pub graph_version: i64,
    #[serde(default)]
    pub previous_version: i64,
    #[serde(default, deserialize_with = "nd")]
    pub actor: String,
    #[serde(default, deserialize_with = "nd")]
    pub reason: String,
    #[serde(default)]
    pub ops_count: i64,
    #[serde(default)]
    pub node_count: i64,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub has_snapshot: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GraphHistoryResp {
    #[serde(default)]
    pub current_graph_version: i64,
    #[serde(default)]
    pub versions: Vec<HistoryVersionItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MobileStepResult {
    #[serde(default)]
    pub index: i64,
    #[serde(default, deserialize_with = "nd")]
    pub action: String,
    #[serde(default, deserialize_with = "nd")]
    pub label: String,
    #[serde(default, deserialize_with = "nd")]
    pub status: String,
    #[serde(default, deserialize_with = "nd")]
    pub detail: String,
    #[serde(default, deserialize_with = "nd")]
    pub screenshot_path: String,
    #[serde(default)]
    pub duration_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MobileRun {
    #[serde(default, deserialize_with = "nd")]
    pub id: String,
    #[serde(default, deserialize_with = "nd")]
    pub task_id: String,
    #[serde(default, deserialize_with = "nd")]
    pub platform: String,
    #[serde(default, deserialize_with = "nd")]
    pub device_id: String,
    #[serde(default, deserialize_with = "nd")]
    pub status: String,
    #[serde(default)]
    pub passed: bool,
    #[serde(default, deserialize_with = "nd")]
    pub summary: String,
    #[serde(default)]
    pub steps: Vec<MobileStepResult>,
    #[serde(default)]
    pub screenshots: Vec<String>,
    #[serde(default)]
    pub duration_ms: i64,
    #[serde(default)]
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MobileDevice {
    #[serde(default, deserialize_with = "nd")]
    pub id: String,
    #[serde(default, deserialize_with = "nd")]
    pub udid: String,
    #[serde(default, deserialize_with = "nd")]
    pub serial: String,
    #[serde(default, deserialize_with = "nd")]
    pub avd_name: String,
    #[serde(default, deserialize_with = "nd")]
    pub name: String,
    #[serde(default, deserialize_with = "nd")]
    pub platform: String,
    #[serde(default, deserialize_with = "nd")]
    pub runtime: String,
    #[serde(default, deserialize_with = "nd")]
    pub state: String,
    #[serde(default, deserialize_with = "nd")]
    pub lease_key: String,
    #[serde(default, deserialize_with = "nd")]
    pub lease_state: String,
    #[serde(default)]
    pub holder_task_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MobileDevicesResponse {
    #[serde(default)]
    pub devices: Vec<MobileDevice>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MobileRunsResponse {
    #[serde(default)]
    pub runs: Vec<MobileRun>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RepoEntry {
    #[serde(default, deserialize_with = "nd")]
    pub name: String,
    #[serde(default, deserialize_with = "nd")]
    pub path: String,
    #[serde(default)]
    pub is_dir: bool,
    #[serde(default)]
    pub size: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RepoTree {
    #[serde(default, deserialize_with = "nd")]
    pub cwd: String,
    #[serde(default, deserialize_with = "nd")]
    pub subdir: String,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub entries: Vec<RepoEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RepoFile {
    #[serde(default, deserialize_with = "nd")]
    pub path: String,
    #[serde(default, deserialize_with = "nd")]
    pub content: String,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub total_bytes: i64,
    #[serde(default)]
    pub lines: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MRItem {
    #[serde(default)]
    pub iid: i64,
    #[serde(default, deserialize_with = "nd")]
    pub title: String,
    #[serde(default, deserialize_with = "nd")]
    pub state: String,
    #[serde(default, deserialize_with = "nd")]
    pub source_branch: String,
    #[serde(default, deserialize_with = "nd")]
    pub target_branch: String,
    #[serde(default, deserialize_with = "nd")]
    pub web_url: String,
    #[serde(default, deserialize_with = "nd")]
    pub author: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default, deserialize_with = "nd")]
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MRListResponse {
    #[serde(default, alias = "mrs", alias = "items")]
    pub mrs: Vec<MRItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GitLabProject {
    #[serde(default)]
    pub id: i64,
    #[serde(default, deserialize_with = "nd")]
    pub name: String,
    #[serde(default, deserialize_with = "nd")]
    pub path_with_namespace: String,
    #[serde(default, deserialize_with = "nd")]
    pub web_url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GitLabProjectsResponse {
    #[serde(default)]
    pub projects: Vec<GitLabProject>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GitLabConfig {
    #[serde(default, deserialize_with = "nd")]
    pub base_url: String,
    #[serde(default)]
    pub has_token: bool,
    #[serde(default, deserialize_with = "nd")]
    pub token_source: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TimelineItem {
    #[serde(default, deserialize_with = "nd")]
    pub kind: String,
    #[serde(default, deserialize_with = "nd")]
    pub title: String,
    #[serde(default, deserialize_with = "nd")]
    pub text: String,
    #[serde(default, deserialize_with = "nd")]
    pub tone: String,
    #[serde(default, deserialize_with = "nd")]
    pub icon: String,
    #[serde(default)]
    pub ts: i64,
    #[serde(default)]
    pub seq: i64,
    #[serde(default, deserialize_with = "nd")]
    pub state: String,
    #[serde(default, deserialize_with = "nd")]
    pub checkpoint_id: String,
    #[serde(default)]
    pub attempt: i64,
    #[serde(default, deserialize_with = "nd")]
    pub tree_hash: String,
}

impl TimelineItem {
    pub fn key(&self, index: usize) -> String {
        format!("{}-{}-{}", self.seq, self.ts, index)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DoctorCheck {
    #[serde(default, deserialize_with = "nd")]
    pub name: String,
    #[serde(default)]
    pub ok: bool,
    #[serde(default, deserialize_with = "nd")]
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DoctorReport {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub checks: Vec<DoctorCheck>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SystemHealth {
    #[serde(default)]
    pub ok: bool,
    #[serde(default, deserialize_with = "nd")]
    pub engine: String,
    #[serde(default, deserialize_with = "nd")]
    pub version: String,
    #[serde(default)]
    pub pid: u64,
    #[serde(default)]
    pub uptime_ms: i64,
    #[serde(default)]
    pub connected_clients: i64,
    #[serde(default, deserialize_with = "nd")]
    pub socket_path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RepoBranchInfo {
    #[serde(default)]
    pub is_git_repo: bool,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub detached: bool,
    #[serde(default, deserialize_with = "nd")]
    pub default_target_branch: String,
    #[serde(default)]
    pub dirty_count: i64,
    #[serde(default)]
    pub staged_count: i64,
    #[serde(default)]
    pub unstaged_count: i64,
    #[serde(default)]
    pub ahead: i64,
    #[serde(default)]
    pub behind: i64,
    #[serde(default)]
    pub remote_name: Option<String>,
    #[serde(default)]
    pub remote_url: Option<String>,
    #[serde(default, deserialize_with = "nd")]
    pub provider: String,
    #[serde(default)]
    pub repo_slug: Option<String>,
    #[serde(default)]
    pub suggested_branch: Option<String>,
}

pub fn status_label_zh(status: &str) -> String {
    match status {
        "running" => "运行中",
        "ready" => "待启动",
        "waiting_gate" => "待审批",
        "verifying" => "验收中",
        "repairing" => "自修复中",
        "done" | "succeeded" | "passed" | "completed" => "已完成",
        "failed" => "失败",
        "cancelled" | "canceled" => "已取消",
        "paused" => "已暂停",
        "queued" | "pending" => "排队中",
        "skipped" => "已跳过",
        "queued_lease" => "排队等锁",
        "stagnated" => "已停滞",
        "budget_exhausted" => "预算耗尽",
        "busy" | "leased" => "占用中",
        "idle" | "free" => "空闲",
        "" => "未知",
        other => other,
    }
    .to_string()
}

pub fn status_tone(status: &str) -> &'static str {
    match status {
        "running" | "verifying" | "repairing" | "busy" => "accent",
        "waiting_gate" | "queued" | "pending" | "queued_lease" | "paused" | "stagnated"
        | "budget_exhausted" => "warn",
        "done" | "succeeded" | "passed" | "completed" | "idle" | "free" => "ok",
        "failed" | "error" | "cancelled" | "canceled" => "bad",
        "skipped" => "muted",
        _ => "muted",
    }
}

pub fn task_matches_filter(status: &str, filter: &str) -> bool {
    match filter {
        "active" => matches!(
            status,
            "running" | "repairing" | "verifying" | "waiting_gate" | "ready" | "queued_lease"
        ),
        "gates" | "waiting_gate" => status == "waiting_gate",
        "done" => matches!(status, "done" | "succeeded" | "completed"),
        "failed" => matches!(status, "failed" | "cancelled" | "canceled"),
        _ => true,
    }
}

pub fn is_terminal_task_status(status: &str) -> bool {
    matches!(
        status,
        "done" | "succeeded" | "passed" | "completed" | "failed" | "cancelled" | "canceled"
    )
}

#[cfg(test)]
mod filter_tests {
    use super::*;

    #[test]
    fn active_filter_matches_expected_statuses() {
        for s in ["running", "repairing", "verifying", "waiting_gate", "ready"] {
            assert!(
                task_matches_filter(s, "active"),
                "expected active to match {s}"
            );
        }
        for s in ["done", "failed", "cancelled", "paused"] {
            assert!(
                !task_matches_filter(s, "active"),
                "expected active not to match {s}"
            );
        }
    }

    #[test]
    fn other_filters_and_terminal_status() {
        assert!(task_matches_filter("waiting_gate", "waiting_gate"));
        assert!(!task_matches_filter("running", "waiting_gate"));
        assert!(task_matches_filter("done", "done"));
        assert!(task_matches_filter("failed", "failed"));
        assert!(task_matches_filter("cancelled", "failed"));
        assert!(task_matches_filter("canceled", "failed"));
        assert!(task_matches_filter("anything", "all"));

        assert!(is_terminal_task_status("done"));
        assert!(is_terminal_task_status("failed"));
        assert!(is_terminal_task_status("cancelled"));
        assert!(!is_terminal_task_status("running"));
        assert!(!is_terminal_task_status("paused"));
        assert!(!is_terminal_task_status("waiting_gate"));
    }
}
