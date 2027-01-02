use super::{
    Checkpoint, DecisionRecord, GateChoice, GateRecord, HypothesisRecord, MobileRun, NodeViewDto,
    PolicyRuleRecord, TaskRecord, VerificationRecord, WorkUnitRecord,
};
use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PolicyRulesResp {
    #[serde(default)]
    pub rules: Vec<PolicyRuleRecord>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AttentionItem {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub severity: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub gate_id: Option<String>,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub action_digest: Option<String>,
    #[serde(default)]
    pub revision: i64,
    #[serde(default)]
    pub choices: Vec<GateChoice>,
    #[serde(default)]
    pub risk_class: Option<String>,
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
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub task_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub objective: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub driver_kind: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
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
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub effective_cwd: String,
    #[serde(default)]
    pub pool_slot_id: Option<String>,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub plan_mode: bool,
    #[serde(default)]
    pub plan_phase: Option<String>,
    #[serde(default)]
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
    pub open_gates: Vec<GateRecord>,
    #[serde(default)]
    pub stats: OverviewStats,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PlanStep {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub status: String,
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
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub phase_text: String,
    #[serde(default = "default_true")]
    pub is_git_repo: bool,
    #[serde(default)]
    pub checkpoints: Vec<Checkpoint>,
    #[serde(default)]
    pub open_gates: Vec<GateRecord>,
    #[serde(default)]
    pub child_open_gates: Vec<GateRecord>,
    #[serde(default)]
    pub hypotheses: Vec<HypothesisRecord>,
    #[serde(default)]
    pub decisions: Vec<DecisionRecord>,
    #[serde(default)]
    pub work_units: Vec<WorkUnitRecord>,
    #[serde(default)]
    pub verifications: Vec<VerificationRecord>,
    #[serde(default)]
    pub plan: Vec<PlanStep>,
    #[serde(default)]
    pub active_run_id: Option<String>,
    #[serde(default)]
    pub budget: Budget,
    #[serde(default)]
    pub steer_queue: SteerQueue,
    #[serde(default)]
    pub workflow_nodes: Vec<NodeViewDto>,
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
    #[serde(default)]
    pub task_id: String,
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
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
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub tone: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub ts: i64,
    #[serde(default)]
    pub seq: i64,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub checkpoint_id: String,
    #[serde(default)]
    pub attempt: i64,
    #[serde(default)]
    pub tree_hash: String,
}
