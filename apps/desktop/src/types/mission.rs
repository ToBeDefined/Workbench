use super::{Checkpoint, GateChoice, MobileRun, WorkflowNode, null_to_default as nd};
use serde::{Deserialize, Serialize};
use serde_json::Value;

fn default_true() -> bool {
    true
}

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
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default, deserialize_with = "nd")]
    pub autonomy_profile: String,
    #[serde(default)]
    pub spent_usd: f64,
    #[serde(default)]
    pub cost_known: bool,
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
}

impl workstation_desktop_core::SidebarMissionSortKey for TaskSummary {
    fn sort_status(&self) -> &str {
        &self.status
    }
    fn sort_updated_at(&self) -> i64 {
        self.updated_at
    }
    fn sort_attempt(&self) -> i64 {
        self.attempt
    }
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
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default, deserialize_with = "nd")]
    pub cwd: String,
    #[serde(default, deserialize_with = "nd")]
    pub effective_cwd: String,
    #[serde(default, deserialize_with = "nd")]
    pub workspace_mode: String,
    #[serde(default, deserialize_with = "nd")]
    pub isolation_mode: String,
    #[serde(default)]
    pub worktree_repo_root: Option<String>,
    #[serde(default)]
    pub worktree_path: Option<String>,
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
    #[serde(default)]
    pub total_tokens: i64,
    #[serde(default)]
    pub cost_known: bool,
    #[serde(default)]
    pub context_used: Option<i64>,
    #[serde(default)]
    pub context_size: Option<i64>,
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
pub struct TimelineItem {
    #[serde(default, deserialize_with = "nd")]
    pub kind: String,
    #[serde(default, deserialize_with = "nd")]
    pub title: String,
    #[serde(default, deserialize_with = "nd")]
    pub text: String,
    #[serde(default, deserialize_with = "nd")]
    pub output: String,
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
