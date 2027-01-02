use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use workstation_domain::{GraphOp, MobileVerifySpec, WorkflowNodeSpec, WorkflowSpec};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NodeViewRuntime {
    pub status: String,
    pub child_task_id: Option<String>,
    pub child_status: Option<String>,
    pub child_open_gates: i64,
    pub blocked_by_child_gate: bool,
    pub attempt: i64,
    pub summary: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NodeViewDto {
    pub node_id: String,
    pub id: String,
    pub title: String,
    pub kind: String,
    pub kind_label: String,
    pub status: String,
    pub child_task_id: Option<String>,
    pub child_status: Option<String>,
    pub child_open_gates: i64,
    pub blocked_by_child_gate: bool,
    pub attempt: i64,
    pub summary: String,
    pub updated_at: i64,
    pub depends_on: Vec<String>,
    pub goal: Option<String>,
    pub command: Option<String>,
    pub cwd: Option<String>,
    pub verify_commands: Vec<String>,
    pub optional: bool,
    pub timeout_sec: Option<u64>,
    pub locked: bool,
    pub origin: Option<String>,
    pub driver_kind: Option<String>,
    pub isolation_mode: Option<String>,
    pub autonomy_profile: Option<String>,
    pub protected_paths: Vec<String>,
    pub mobile: Option<MobileVerifySpec>,
    pub notes: Option<String>,
    pub auto_retry: Option<u32>,
    pub on_failure: Option<String>,
}

pub fn build_node_view_dto(
    n: &WorkflowNodeSpec,
    kind_label: &str,
    rt: NodeViewRuntime,
) -> NodeViewDto {
    NodeViewDto {
        node_id: n.id.clone(),
        id: n.id.clone(),
        title: n.title.clone(),
        kind: n.kind.clone(),
        kind_label: kind_label.to_string(),
        status: rt.status,
        child_task_id: rt.child_task_id,
        child_status: rt.child_status,
        child_open_gates: rt.child_open_gates,
        blocked_by_child_gate: rt.blocked_by_child_gate,
        attempt: rt.attempt,
        summary: rt.summary,
        updated_at: rt.updated_at,
        depends_on: n.depends_on.clone(),
        goal: n.goal.clone(),
        command: n.command.clone(),
        cwd: n.cwd.clone(),
        verify_commands: n.verify_commands.clone(),
        optional: n.optional.unwrap_or(false),
        timeout_sec: n.timeout_sec,
        locked: n.locked.unwrap_or(false),
        origin: n.origin.clone(),
        driver_kind: n.driver_kind.clone(),
        isolation_mode: n.isolation_mode.clone(),
        autonomy_profile: n.autonomy_profile.clone(),
        protected_paths: n.protected_paths.clone(),
        mobile: n.mobile.clone(),
        notes: n.notes.clone(),
        auto_retry: n.auto_retry,
        on_failure: n.on_failure.clone(),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GetGraphResp {
    pub task_id: String,
    pub mode: String,
    pub supported: bool,
    pub graph_version: i64,
    pub max_parallel: usize,
    pub name: String,
    pub verify_commands: Vec<String>,
    pub cwd: String,
    pub has_parent_mobile: bool,
    pub spec: Option<WorkflowSpec>,
    pub layout: Value,
    pub source_template_id: Option<String>,
    pub source_template_version: Option<i64>,
    pub layers: Vec<Vec<String>>,
    pub nodes: Vec<NodeViewDto>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ApplyGraphRequest {
    #[serde(alias = "id")]
    pub task_id: String,
    pub spec: WorkflowSpec,
    #[serde(default)]
    pub expected_graph_version: Option<i64>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub actor: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub layout: Option<Value>,
    #[serde(default = "default_true")]
    pub start: bool,
    #[serde(default)]
    pub reset_done_node_ids: Vec<String>,
    #[serde(default)]
    pub reset_changed_done: bool,
    #[serde(default)]
    pub force_locked: bool,
    #[serde(default)]
    pub cancel_node_ids: Vec<String>,
    #[serde(default)]
    pub detach_removed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowMutateRequest {
    #[serde(alias = "id")]
    pub task_id: String,
    #[serde(default)]
    pub ops: Vec<GraphOp>,
    #[serde(default)]
    pub expected_graph_version: Option<i64>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub actor: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowValidateRequest {
    pub spec: WorkflowSpec,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub verify_commands: Option<Vec<String>>,
    #[serde(default)]
    pub has_parent_mobile: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SaveLayoutRequest {
    pub task_id: String,
    pub layout: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SaveLayoutResponse {
    pub ok: bool,
    pub saved_at: i64,
    pub graph_version: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TemplateListQuery {
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub include_archived: bool,
    #[serde(default = "default_tpl_limit")]
    pub limit: i64,
    #[serde(default)]
    pub offset: i64,
}

fn default_tpl_limit() -> i64 {
    50
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TemplateInput {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub template_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(default)]
    pub spec: Option<WorkflowSpec>,
    #[serde(default)]
    pub layout: Option<Value>,
    #[serde(default)]
    pub publish: Option<bool>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub expected_updated_at: Option<i64>,
    #[serde(default)]
    pub expected_head_version: Option<i64>,
    #[serde(default)]
    pub force: Option<bool>,
    #[serde(default)]
    pub version: Option<i64>,
    #[serde(default)]
    pub archived: Option<bool>,
}

impl TemplateInput {
    pub fn resolved_id(&self) -> Option<String> {
        self.id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                self.template_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .map(str::to_string)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowDiffRequest {
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub base_spec: Option<WorkflowSpec>,
    #[serde(default)]
    pub target_spec: Option<WorkflowSpec>,
    #[serde(default)]
    pub base_graph_version: Option<i64>,
    #[serde(default)]
    pub target_graph_version: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ValidationIssue {
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowStats {
    pub node_count: usize,
    pub edge_count: usize,
    pub layer_count: usize,
    pub critical_path_length: usize,
    pub components: usize,
    pub max_parallel: usize,
    pub estimated_timeout_sec: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowValidation {
    pub ok: bool,
    pub errors: Vec<ValidationIssue>,
    pub warnings: Vec<ValidationIssue>,
    pub hints: Vec<ValidationIssue>,
    pub stats: WorkflowStats,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GateChoice {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rule_prefixes: Vec<String>,
}

impl GateChoice {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            rule_prefixes: Vec::new(),
        }
    }

    pub fn with_rule_prefixes(mut self, rule_prefixes: Vec<String>) -> Self {
        self.rule_prefixes = rule_prefixes;
        self
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointRecord {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub task_id: String,
    #[serde(default)]
    pub run_id: String,
    #[serde(default)]
    pub attempt: i64,
    #[serde(default)]
    pub tree_oid: String,
    #[serde(default)]
    pub tree_hash: String,
    #[serde(default)]
    pub ref_name: String,
    #[serde(default)]
    pub created_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TaskRecord {
    pub id: String,
    pub title: String,
    pub objective: String,
    pub status: String,
    pub mode: String,
    pub driver_kind: String,
    pub cwd: String,
    pub effective_cwd: String,
    pub workspace_mode: String,
    pub isolation_mode: String,
    pub autonomy_profile: String,
    pub verify_commands: Vec<String>,
    pub protected_paths: Vec<String>,
    pub budget_usd: Option<f64>,
    pub spent_usd: f64,
    pub attempt: i64,
    pub max_attempts: i64,
    pub thread_id: Option<String>,
    pub active_run_id: Option<String>,
    pub pool_slot_id: Option<String>,
    pub parent_task_id: Option<String>,
    pub last_seq: i64,
    pub created_at: i64,
    pub updated_at: i64,
    pub failure_sig: String,
    pub repeat_fail_count: i64,
    #[serde(default)]
    pub archived_at: Option<i64>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub plan_mode: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_phase: Option<String>,
    #[serde(default)]
    pub worktree_repo_root: Option<String>,
    #[serde(default)]
    pub worktree_path: Option<String>,
    #[serde(default)]
    pub pr_provider: Option<String>,
    #[serde(default)]
    pub pr_url: Option<String>,
    #[serde(default)]
    pub pr_number: Option<i64>,
    #[serde(default)]
    pub pr_head_sha: Option<String>,
    #[serde(default)]
    pub ci_status: Option<String>,
    #[serde(default)]
    pub forked_from_task_id: Option<String>,
    #[serde(default)]
    pub forked_from_checkpoint_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PolicyRuleRecord {
    pub id: String,
    pub scope: String,
    pub workspace_root: String,
    pub program: String,
    pub prefix_tokens: Vec<String>,
    pub max_risk_class: String,
    pub created_at: i64,
    pub created_by: String,
}

impl PolicyRuleRecord {
    pub fn command_prefix_display(&self) -> String {
        if self.prefix_tokens.is_empty() {
            self.program.clone()
        } else {
            format!("{} {}", self.program, self.prefix_tokens.join(" "))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TaskSearchTaskHit {
    pub task_id: String,
    pub title: String,
    pub objective: String,
    pub status: String,
    pub cwd: String,
    pub updated_at: i64,
    #[serde(default)]
    pub snippet: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TaskSearchEventHit {
    pub task_id: String,
    #[serde(default)]
    pub task_title: String,
    pub seq: i64,
    #[serde(default)]
    pub task_seq: i64,
    pub kind: String,
    pub ts: i64,
    pub snippet: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TaskSearchResponse {
    pub query: String,
    #[serde(default)]
    pub tasks: Vec<TaskSearchTaskHit>,
    #[serde(default)]
    pub events: Vec<TaskSearchEventHit>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunRecord {
    pub id: String,
    pub task_id: String,
    pub attempt: i64,
    pub kind: String,
    pub status: String,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub exit_code: Option<i64>,
    pub failure_sig: String,
    pub verify_status: Option<String>,
    pub tree_hash: String,
    pub cost_usd: f64,
    pub tokens: i64,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum PromptAttachment {
    #[serde(rename_all = "camelCase")]
    File {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uri: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mime_type: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Diff {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        patch: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Image {
        data: String,
        mime_type: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        byte_size: Option<usize>,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HypothesisRecord {
    pub id: String,
    pub task_id: String,
    pub statement: String,
    pub status: String,
    pub evidence: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DecisionRecord {
    pub id: String,
    pub task_id: String,
    pub title: String,
    pub rationale: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkUnitRecord {
    pub id: String,
    pub task_id: String,
    pub title: String,
    pub status: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct VerificationRecord {
    pub id: String,
    pub task_id: String,
    pub run_id: Option<String>,
    pub attempt: i64,
    pub status: String,
    pub commands: Vec<String>,
    pub tree_hash: String,
    pub baseline_tree_hash: String,
    pub protected_violations: Vec<String>,
    pub log_digest: Value,
    pub log_artifact_id: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GateRecord {
    pub id: String,
    pub task_id: Option<String>,
    pub kind: String,
    pub status: String,
    pub title: String,
    pub summary: String,
    pub risk_class: String,
    pub action_digest: String,
    pub choices: Vec<GateChoice>,
    pub recommended: Option<String>,
    pub revision: i64,
    pub choice: Option<String>,
    pub created_at: i64,
    pub resolved_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_secret: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefill: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multiline: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PoolSlot {
    pub id: String,
    pub root_path: String,
    pub label: String,
    pub state: String,
    pub holder_task_id: Option<String>,
    pub lease_expires_at: Option<i64>,
    pub project_mode: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceLease {
    pub device_id: String,
    pub platform: String,
    pub name: String,
    pub state: String,
    pub holder_task_id: Option<String>,
    pub lease_expires_at: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DiffFileEntry {
    pub path: String,
    pub old_path: Option<String>,
    pub status: String,
    pub old_content: String,
    pub new_content: String,
    pub additions: i64,
    pub deletions: i64,
    #[serde(default)]
    pub staged: bool,
    #[serde(default)]
    pub unstaged: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RepoBranchInfo {
    pub is_git_repo: bool,
    pub branch: Option<String>,
    pub detached: bool,
    pub default_target_branch: String,
    pub dirty_count: i64,
    pub staged_count: i64,
    pub unstaged_count: i64,
    pub ahead: i64,
    pub behind: i64,
    pub remote_name: Option<String>,
    pub remote_url: Option<String>,
    pub provider: String,
    pub repo_slug: Option<String>,
    pub suggested_branch: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LaunchRequest {
    pub goal: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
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
    pub acceptance_contract: Option<Value>,
    #[serde(default)]
    pub budget_usd: Option<f64>,
    #[serde(default)]
    pub max_attempts: Option<i64>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default = "default_true")]
    pub auto_start: bool,
    #[serde(default)]
    pub parent_task_id: Option<String>,
    #[serde(default)]
    pub pool_slot_id: Option<String>,
    #[serde(default)]
    pub driver_command: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub mobile: Option<MobileVerifySpec>,
    #[serde(default)]
    pub workflow_spec: Option<Value>,
    #[serde(default)]
    pub template_id: Option<String>,
    #[serde(default)]
    pub mcp_servers: Vec<Value>,
    #[serde(default)]
    pub template_version: Option<i64>,
    #[serde(default)]
    pub workflow_layout: Option<Value>,
    #[serde(default)]
    pub plan_mode: bool,
    #[serde(default)]
    pub attachments: Vec<PromptAttachment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedSteerItem {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<PromptAttachment>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GateResolveRequest {
    pub gate_id: String,
    pub choice: String,
    #[serde(default, alias = "inputText", alias = "value", alias = "text")]
    pub note: Option<String>,
    #[serde(default)]
    pub expected_revision: Option<i64>,
    #[serde(default)]
    pub action_digest: Option<String>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveFilter {
    ActiveOnly,
    IncludeAll,
    ArchivedOnly,
}

impl ArchiveFilter {
    pub fn from_rpc_params(params: &Value) -> Self {
        if params
            .get("archivedOnly")
            .or_else(|| params.get("archived"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            Self::ArchivedOnly
        } else if params
            .get("includeArchived")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            Self::IncludeAll
        } else {
            Self::ActiveOnly
        }
    }
}

#[derive(Debug, Clone)]
pub struct OverviewSnapshot {
    pub tasks: Vec<TaskRecord>,
    pub open_gates: Vec<GateRecord>,
    pub cost_known_tasks: std::collections::HashSet<String>,
}

#[derive(Debug, Clone)]
pub struct MissionSnapshot {
    pub task: TaskRecord,
    pub hypotheses: Vec<HypothesisRecord>,
    pub decisions: Vec<DecisionRecord>,
    pub work_units: Vec<WorkUnitRecord>,
    pub verifications: Vec<VerificationRecord>,
    pub runs: Vec<RunRecord>,
    pub open_gates: Vec<GateRecord>,
    pub queued_steer_count: i64,
    pub checkpoints: Vec<CheckpointRecord>,
    pub child_open_gates: Vec<GateRecord>,
    pub workflow_nodes: Vec<Value>,
    pub mobile_runs: Vec<Value>,
    pub total_tokens: i64,
    pub cost_known: bool,
    pub context_used: Option<i64>,
    pub context_size: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct WorkflowGraphSnapshot {
    pub task: TaskRecord,
    pub graph_version: i64,
    pub workflow_spec: Option<Value>,
    pub runtime_nodes: Vec<Value>,
    pub child_runtime_map: std::collections::HashMap<String, (String, i64)>,
    pub raw_layout: Value,
    pub source_template_id: Option<String>,
    pub source_template_version: Option<i64>,
    pub has_parent_mobile: bool,
}

#[derive(Debug, Clone)]
pub struct WorkflowNodesSnapshot {
    pub nodes: Vec<Value>,
    pub spec: Option<Value>,
    pub graph_version: i64,
}

#[derive(Debug, Clone)]
pub struct CapsuleInputs {
    pub hypotheses: Vec<HypothesisRecord>,
    pub decisions: Vec<DecisionRecord>,
    pub work_units: Vec<WorkUnitRecord>,
    pub verifications: Vec<VerificationRecord>,
    pub runs: Vec<RunRecord>,
    pub event_count: i64,
}

#[derive(Debug, Clone)]
pub enum PoolSlotReleaseCheck {
    NotFound,
    NotLeased,
    WrongHolder,
    Transitioned {
        root_path: String,
        reset_cmd: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub struct CreateGateInput {
    pub task_id: Option<String>,
    pub kind: String,
    pub title: String,
    pub summary: String,
    pub risk_class: String,
    pub action: Value,
    pub choices: Vec<GateChoice>,
    pub recommended: Option<String>,
    pub context: Value,
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedAuthToken {
    pub scopes: Vec<String>,
    pub principal_id: String,
    pub jwk_thumbprint: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TemplateSeedOwned {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: String,
    pub tags: Vec<String>,
    pub spec: WorkflowSpec,
    pub note: String,
}

#[derive(Debug, Clone)]
pub struct LaunchWorkflowNodeSeed {
    pub node_id: String,
    pub title: String,
    pub kind: String,
}

#[derive(Debug, Clone)]
pub struct LaunchTaskBundle {
    pub req: LaunchRequest,
    pub mode: String,
    pub origin: String,
    pub mobile_spec_json: Option<String>,
    pub workflow_spec_json: Option<String>,
    pub source_template_id: Option<String>,
    pub source_template_version: Option<i64>,
    pub layout_json: Option<String>,
    pub workflow_nodes: Vec<LaunchWorkflowNodeSeed>,
    pub initial_graph_version_spec_json: Option<String>,
    pub initial_graph_version_actor: Option<String>,
    pub initial_graph_version_reason: Option<String>,
    pub touch_template_id: Option<String>,
    pub work_units: Vec<(String, String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MobileStepResult {
    pub index: usize,
    pub action: String,
    pub label: String,
    pub status: String, // passed | failed | skipped
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screenshot_path: Option<String>,
    pub duration_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MobileRunResult {
    pub id: String,
    pub task_id: String,
    pub platform: String,
    pub device_id: String,
    pub status: String, // passed | failed | infra_busy
    pub passed: bool,
    pub summary: String,
    pub steps: Vec<MobileStepResult>,
    pub screenshots: Vec<String>,
    pub duration_ms: i64,
    pub created_at: i64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_node(id: &str) -> WorkflowNodeSpec {
        WorkflowNodeSpec {
            id: id.into(),
            title: "Build".into(),
            kind: "command".into(),
            goal: Some("compile crate".into()),
            cwd: Some("/workspace".into()),
            driver_kind: Some("omp-rpc".into()),
            isolation_mode: Some("worktree".into()),
            verify_commands: vec!["cargo test".into()],
            command: Some("cargo build".into()),
            mobile: None,
            depends_on: vec!["init".into()],
            optional: None,
            timeout_sec: Some(120),
            autonomy_profile: Some("balanced".into()),
            protected_paths: vec!["Cargo.lock".into()],
            locked: None,
            origin: Some("user".into()),
            notes: Some("note".into()),
            auto_retry: Some(2),
            on_failure: Some("gate".into()),
        }
    }

    #[test]
    fn apply_graph_request_supports_id_alias_and_default_start_true() {
        let raw = json!({
            "id": "task-42",
            "spec": {
                "nodes": [
                    { "id": "n1", "title": "Step 1", "kind": "command", "command": "echo ok" }
                ]
            }
        });
        let req: ApplyGraphRequest = serde_json::from_value(raw).unwrap();
        assert_eq!(req.task_id, "task-42");
        assert!(req.start);
        assert!(!req.reset_changed_done);
        assert!(!req.force_locked);
        assert!(!req.detach_removed);
        assert!(req.reset_done_node_ids.is_empty());
        assert!(req.cancel_node_ids.is_empty());
        assert_eq!(req.expected_graph_version, None);

        let serialized = serde_json::to_value(&req).unwrap();
        assert_eq!(serialized["taskId"], json!("task-42"));
        assert_eq!(serialized["start"], json!(true));

        let with_task_id: ApplyGraphRequest = serde_json::from_value(json!({
            "taskId": "task-99",
            "spec": { "nodes": [] },
            "start": false,
            "forceLocked": true,
            "expectedGraphVersion": 3
        }))
        .unwrap();
        assert_eq!(with_task_id.task_id, "task-99");
        assert!(!with_task_id.start);
        assert!(with_task_id.force_locked);
        assert_eq!(with_task_id.expected_graph_version, Some(3));
    }

    #[test]
    fn workflow_mutate_request_supports_id_alias_and_defaults() {
        let req: WorkflowMutateRequest = serde_json::from_value(json!({
            "id": "task-7",
            "expectedGraphVersion": 2,
            "idempotencyKey": "idem-1"
        }))
        .unwrap();
        assert_eq!(req.task_id, "task-7");
        assert!(req.ops.is_empty());
        assert_eq!(req.expected_graph_version, Some(2));
        assert_eq!(req.idempotency_key.as_deref(), Some("idem-1"));

        let serialized = serde_json::to_value(&req).unwrap();
        assert_eq!(serialized["taskId"], json!("task-7"));
        assert_eq!(serialized["expectedGraphVersion"], json!(2));
        assert_eq!(serialized["idempotencyKey"], json!("idem-1"));
    }

    #[test]
    fn template_list_query_defaults_limit_to_fifty() {
        let query: TemplateListQuery = serde_json::from_value(json!({})).unwrap();
        assert_eq!(query.category, None);
        assert_eq!(query.query, None);
        assert!(!query.include_archived);
        assert_eq!(query.limit, 50);
        assert_eq!(query.offset, 0);
    }

    #[test]
    fn build_node_view_dto_maps_spec_and_runtime_with_bool_defaults() {
        let mut node = sample_node("build");
        let rt = NodeViewRuntime {
            status: "running".into(),
            child_task_id: Some("child-1".into()),
            child_status: Some("waiting_gate".into()),
            child_open_gates: 2,
            blocked_by_child_gate: true,
            attempt: 3,
            summary: "running tests".into(),
            updated_at: 1_700_000_000,
        };
        let dto = build_node_view_dto(&node, "Command", rt);
        assert_eq!(dto.node_id, "build");
        assert_eq!(dto.id, "build");
        assert_eq!(dto.title, "Build");
        assert_eq!(dto.kind, "command");
        assert_eq!(dto.kind_label, "Command");
        assert_eq!(dto.status, "running");
        assert_eq!(dto.child_task_id.as_deref(), Some("child-1"));
        assert_eq!(dto.child_status.as_deref(), Some("waiting_gate"));
        assert_eq!(dto.child_open_gates, 2);
        assert!(dto.blocked_by_child_gate);
        assert_eq!(dto.attempt, 3);
        assert_eq!(dto.summary, "running tests");
        assert_eq!(dto.updated_at, 1_700_000_000);
        assert_eq!(dto.depends_on, vec!["init"]);
        assert!(!dto.optional);
        assert!(!dto.locked);
        assert_eq!(dto.timeout_sec, Some(120));
        assert_eq!(dto.auto_retry, Some(2));
        assert_eq!(dto.on_failure.as_deref(), Some("gate"));

        node.optional = Some(true);
        node.locked = Some(true);
        let dto2 = build_node_view_dto(
            &node,
            "Command",
            NodeViewRuntime {
                status: "done".into(),
                child_task_id: None,
                child_status: None,
                child_open_gates: 0,
                blocked_by_child_gate: false,
                attempt: 1,
                summary: String::new(),
                updated_at: 10,
            },
        );
        assert!(dto2.optional);
        assert!(dto2.locked);
    }

    #[test]
    fn template_input_resolved_id_trims_and_falls_back_past_whitespace_id() {
        let fallback = TemplateInput {
            id: Some("   ".into()),
            template_id: Some(" tpl-1 ".into()),
            ..Default::default()
        };
        assert_eq!(fallback.resolved_id().as_deref(), Some("tpl-1"));

        let primary = TemplateInput {
            id: Some("  id-primary  ".into()),
            template_id: Some("tpl-secondary".into()),
            ..Default::default()
        };
        assert_eq!(primary.resolved_id().as_deref(), Some("id-primary"));

        let both_blank = TemplateInput {
            id: Some(" \t\n ".into()),
            template_id: Some("   ".into()),
            ..Default::default()
        };
        assert_eq!(both_blank.resolved_id(), None);

        let none = TemplateInput::default();
        assert_eq!(none.resolved_id(), None);
    }

    #[test]
    fn promoted_records_round_trip_reject_missing_required_and_preserve_nulls() {
        let diff: DiffFileEntry = serde_json::from_value(json!({
            "path": "src/new.rs",
            "oldPath": null,
            "status": "added",
            "oldContent": "",
            "newContent": "fn main() {}",
            "additions": 1,
            "deletions": 0
        }))
        .unwrap();
        assert_eq!(diff.old_path, None);
        assert!(!diff.staged);
        assert!(!diff.unstaged);
        let diff_rt: DiffFileEntry =
            serde_json::from_value(serde_json::to_value(&diff).unwrap()).unwrap();
        assert_eq!(diff_rt, diff);

        // Missing required field must be rejected instead of silently defaulted
        let missing_path = serde_json::from_value::<DiffFileEntry>(json!({
            "oldPath": null,
            "status": "modified",
            "oldContent": "",
            "newContent": "",
            "additions": 0,
            "deletions": 0
        }));
        assert!(missing_path.is_err());

        // Unexpected null on required String field must be rejected
        let null_path = serde_json::from_value::<DiffFileEntry>(json!({
            "path": null,
            "oldPath": null,
            "status": "modified",
            "oldContent": "",
            "newContent": "",
            "additions": 0,
            "deletions": 0
        }));
        assert!(null_path.is_err());

        let ver: VerificationRecord = serde_json::from_value(json!({
            "id": "ver_1",
            "taskId": "task_1",
            "runId": null,
            "attempt": 2,
            "status": "passed",
            "commands": ["cargo test"],
            "treeHash": "abc123",
            "baselineTreeHash": "def456",
            "protectedViolations": [],
            "logDigest": { "summary": "ok" },
            "logArtifactId": null,
            "createdAt": 1700000000
        }))
        .unwrap();
        assert_eq!(ver.run_id, None);
        assert_eq!(ver.log_artifact_id, None);
        assert_eq!(ver.baseline_tree_hash, "def456");
        assert!(
            serde_json::from_value::<VerificationRecord>(json!({
                "id": "ver_1",
                "attempt": 1,
                "status": "passed"
            }))
            .is_err()
        );

        let gate: GateRecord = serde_json::from_value(json!({
            "id": "gate_1",
            "taskId": null,
            "kind": "permission",
            "status": "open",
            "title": "Approve",
            "summary": "Run command",
            "riskClass": "medium",
            "actionDigest": "sha256:abc",
            "choices": [{ "id": "allow", "label": "Allow" }],
            "recommended": null,
            "revision": 1,
            "choice": null,
            "createdAt": 100,
            "resolvedAt": null
        }))
        .unwrap();
        assert_eq!(gate.task_id, None);
        assert_eq!(gate.resolved_at, None);
        assert_eq!(gate.is_secret, None);

        let slot: PoolSlot = serde_json::from_value(json!({
            "id": "slot_1",
            "rootPath": "/tmp/ws",
            "label": "slot-a",
            "state": "idle",
            "holderTaskId": null,
            "leaseExpiresAt": null,
            "projectMode": "git"
        }))
        .unwrap();
        assert_eq!(slot.holder_task_id, None);
        assert_eq!(slot.lease_expires_at, None);

        let lease: DeviceLease = serde_json::from_value(json!({
            "deviceId": "dev_1",
            "platform": "ios",
            "name": "iPhone 16",
            "state": "free",
            "holderTaskId": null,
            "leaseExpiresAt": null
        }))
        .unwrap();
        assert_eq!(lease.lease_expires_at, None);

        let rule = PolicyRuleRecord {
            program: "cargo".into(),
            prefix_tokens: vec!["test".into(), "--workspace".into()],
            ..Default::default()
        };
        assert_eq!(rule.command_prefix_display(), "cargo test --workspace");
        let bare_rule = PolicyRuleRecord {
            program: "git".into(),
            ..Default::default()
        };
        assert_eq!(bare_rule.command_prefix_display(), "git");

        // NodeViewDto rejects null on required fields and preserves Option<String> childStatus
        assert!(
            serde_json::from_value::<NodeViewDto>(json!({
                "nodeId": "n1",
                "title": null,
                "childStatus": null
            }))
            .is_err()
        );
        let node = build_node_view_dto(
            &sample_node("n1"),
            "Command",
            NodeViewRuntime {
                status: "pending".into(),
                child_task_id: None,
                child_status: None,
                child_open_gates: 0,
                blocked_by_child_gate: false,
                attempt: 0,
                summary: String::new(),
                updated_at: 42,
            },
        );
        let node_val = serde_json::to_value(&node).unwrap();
        assert_eq!(node_val["childStatus"], Value::Null);
        let node_rt: NodeViewDto = serde_json::from_value(node_val).unwrap();
        assert_eq!(node_rt.child_status, None);
        assert_eq!(node_rt, node);

        let hyp = HypothesisRecord {
            id: "hyp_1".into(),
            task_id: "task_1".into(),
            statement: "Cache key collision".into(),
            status: "open".into(),
            evidence: "logs".into(),
            created_at: 100,
            updated_at: 200,
        };
        let hyp_rt: HypothesisRecord =
            serde_json::from_value(serde_json::to_value(&hyp).unwrap()).unwrap();
        assert_eq!(hyp_rt, hyp);
        assert_eq!(HypothesisRecord::default().id, "");

        let dec = DecisionRecord {
            id: "dec_1".into(),
            task_id: "task_1".into(),
            title: "Promote DTOs".into(),
            rationale: "Single wire contract".into(),
            created_at: 150,
        };
        let dec_rt: DecisionRecord =
            serde_json::from_value(serde_json::to_value(&dec).unwrap()).unwrap();
        assert_eq!(dec_rt, dec);
        assert_eq!(DecisionRecord::default().title, "");

        let wu = WorkUnitRecord {
            id: "wu_1".into(),
            task_id: "task_1".into(),
            title: "Update views".into(),
            status: "done".into(),
            updated_at: 300,
        };
        let wu_rt: WorkUnitRecord =
            serde_json::from_value(serde_json::to_value(&wu).unwrap()).unwrap();
        assert_eq!(wu_rt, wu);
        assert_eq!(WorkUnitRecord::default().status, "");

        let branch: RepoBranchInfo = serde_json::from_value(json!({
            "isGitRepo": true,
            "branch": "main",
            "detached": false,
            "defaultTargetBranch": "main",
            "dirtyCount": 0,
            "stagedCount": 0,
            "unstagedCount": 0,
            "ahead": 1,
            "behind": 0,
            "remoteName": "origin",
            "remoteUrl": null,
            "provider": "github",
            "repoSlug": "ToBeDefined/Workstation",
            "suggestedBranch": null
        }))
        .unwrap();
        assert_eq!(branch.remote_url, None);
        let branch_rt: RepoBranchInfo =
            serde_json::from_value(serde_json::to_value(&branch).unwrap()).unwrap();
        assert_eq!(branch_rt, branch);
        assert!(!RepoBranchInfo::default().is_git_repo);

        let graph = GetGraphResp {
            task_id: "task_1".into(),
            mode: "dag".into(),
            supported: true,
            graph_version: 2,
            max_parallel: 4,
            name: "Main".into(),
            nodes: vec![node],
            ..Default::default()
        };
        let graph_rt: GetGraphResp =
            serde_json::from_value(serde_json::to_value(&graph).unwrap()).unwrap();
        assert_eq!(graph_rt, graph);
        assert_eq!(GetGraphResp::default().max_parallel, 0);
        assert_eq!(NodeViewDto::default().node_id, "");
        assert_eq!(VerificationRecord::default().attempt, 0);
        assert_eq!(GateRecord::default().revision, 0);
        assert_eq!(PoolSlot::default().id, "");
        assert_eq!(DeviceLease::default().device_id, "");
        assert_eq!(DiffFileEntry::default().path, "");
    }

    #[test]
    fn gate_choice_builders_and_rule_prefixes_serde_roundtrip() {
        let plain = GateChoice::new("allow_once", "批准一次");
        assert_eq!(plain.id, "allow_once");
        assert_eq!(plain.label, "批准一次");
        assert!(plain.rule_prefixes.is_empty());

        let plain_json = serde_json::to_value(&plain).unwrap();
        assert!(plain_json.get("rulePrefixes").is_none());

        let with_prefixes = GateChoice::new("allow_workspace", "当前工作区始终允许")
            .with_rule_prefixes(vec!["cargo test".into()]);
        let with_json = serde_json::to_value(&with_prefixes).unwrap();
        assert_eq!(with_json["rulePrefixes"], json!(["cargo test"]));

        let decoded: GateChoice = serde_json::from_value(with_json).unwrap();
        assert_eq!(decoded, with_prefixes);
    }
}
