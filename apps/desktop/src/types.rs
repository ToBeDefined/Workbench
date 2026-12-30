use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

pub fn null_to_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GateChoice {
    #[serde(default, deserialize_with = "null_to_default")]
    pub id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Gate {
    #[serde(default, deserialize_with = "null_to_default")]
    pub id: String,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default, deserialize_with = "null_to_default")]
    pub kind: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub status: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub title: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub summary: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub risk_class: String,
    #[serde(default, deserialize_with = "null_to_default")]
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
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AttentionItem {
    #[serde(default, deserialize_with = "null_to_default")]
    pub id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub kind: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub severity: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub title: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub summary: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub gate_id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub task_id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub action_digest: String,
    #[serde(default)]
    pub revision: i64,
    #[serde(default)]
    pub choices: Vec<GateChoice>,
    #[serde(default, deserialize_with = "null_to_default")]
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
    #[serde(default, deserialize_with = "null_to_default")]
    pub id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub task_id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub title: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub objective: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub status: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub mode: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub driver_kind: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub autonomy_profile: String,
    #[serde(default)]
    pub spent_usd: f64,
    #[serde(default)]
    pub attempt: i64,
    #[serde(default)]
    pub max_attempts: i64,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default, deserialize_with = "null_to_default")]
    pub cwd: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub effective_cwd: String,
    #[serde(default)]
    pub pool_slot_id: Option<String>,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default, deserialize_with = "null_to_default")]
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
    #[serde(default, deserialize_with = "null_to_default")]
    pub id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub title: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub objective: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub status: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub mode: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub driver_kind: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub cwd: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub effective_cwd: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub isolation_mode: String,
    #[serde(default, deserialize_with = "null_to_default")]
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
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Hypothesis {
    #[serde(default, deserialize_with = "null_to_default")]
    pub id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub statement: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub status: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub evidence: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    #[serde(default, deserialize_with = "null_to_default")]
    pub id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub title: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub rationale: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct WorkUnit {
    #[serde(default, deserialize_with = "null_to_default")]
    pub id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub title: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PlanStep {
    #[serde(default, deserialize_with = "null_to_default")]
    pub id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub title: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct VerificationInner {
    #[serde(default, deserialize_with = "null_to_default")]
    pub status: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub tree_hash: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub summary: String,
    #[serde(default)]
    pub protected_violations: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Verification {
    #[serde(default, deserialize_with = "null_to_default")]
    pub id: String,
    #[serde(default)]
    pub attempt: i64,
    #[serde(default, deserialize_with = "null_to_default")]
    pub status: String,
    #[serde(default)]
    pub commands: Vec<String>,
    #[serde(default, deserialize_with = "null_to_default")]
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Mission {
    #[serde(default)]
    pub task: TaskRecord,
    #[serde(default, deserialize_with = "null_to_default")]
    pub mode: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub phase_text: String,
    #[serde(default)]
    pub open_gates: Vec<Gate>,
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PoolSlot {
    #[serde(default, deserialize_with = "null_to_default")]
    pub id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub root_path: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub label: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub state: String,
    #[serde(default)]
    pub holder_task_id: Option<String>,
    #[serde(default, deserialize_with = "null_to_default")]
    pub project_mode: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DeviceLease {
    #[serde(default, deserialize_with = "null_to_default")]
    pub device_id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub platform: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub name: String,
    #[serde(default, deserialize_with = "null_to_default")]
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
    #[serde(default, deserialize_with = "null_to_default")]
    pub path: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub old_path: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub status: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub old_content: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub new_content: String,
    #[serde(default)]
    pub additions: i64,
    #[serde(default)]
    pub deletions: i64,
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
    #[serde(default, deserialize_with = "null_to_default")]
    pub cwd: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DiffResponse {
    #[serde(default)]
    pub files: Vec<DiffFile>,
    #[serde(default, deserialize_with = "null_to_default")]
    pub patch: String,
    #[serde(default)]
    pub summary: DiffSummary,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct LaunchResult {
    #[serde(default, deserialize_with = "null_to_default")]
    pub task_id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub mode: String,
    #[serde(default, deserialize_with = "null_to_default")]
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
    #[serde(default, deserialize_with = "null_to_default")]
    pub node_id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub title: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub kind: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub kind_label: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub status: String,
    #[serde(default)]
    pub child_task_id: Option<String>,
    #[serde(default)]
    pub attempt: i64,
    #[serde(default, deserialize_with = "null_to_default")]
    pub summary: String,
    #[serde(default)]
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MobileStepResult {
    #[serde(default)]
    pub index: i64,
    #[serde(default, deserialize_with = "null_to_default")]
    pub action: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub label: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub status: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub detail: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub screenshot_path: String,
    #[serde(default)]
    pub duration_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MobileRun {
    #[serde(default, deserialize_with = "null_to_default")]
    pub id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub task_id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub platform: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub device_id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub status: String,
    #[serde(default)]
    pub passed: bool,
    #[serde(default, deserialize_with = "null_to_default")]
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
    #[serde(default, deserialize_with = "null_to_default")]
    pub id: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub udid: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub serial: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub avd_name: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub name: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub platform: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub runtime: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub state: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub lease_key: String,
    #[serde(default, deserialize_with = "null_to_default")]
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
    #[serde(default, deserialize_with = "null_to_default")]
    pub name: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub path: String,
    #[serde(default)]
    pub is_dir: bool,
    #[serde(default)]
    pub size: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RepoTree {
    #[serde(default, deserialize_with = "null_to_default")]
    pub cwd: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub subdir: String,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub entries: Vec<RepoEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RepoFile {
    #[serde(default, deserialize_with = "null_to_default")]
    pub path: String,
    #[serde(default, deserialize_with = "null_to_default")]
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
    #[serde(default, deserialize_with = "null_to_default")]
    pub title: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub state: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub source_branch: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub target_branch: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub web_url: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub author: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default, deserialize_with = "null_to_default")]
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
    #[serde(default, deserialize_with = "null_to_default")]
    pub name: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub path_with_namespace: String,
    #[serde(default, deserialize_with = "null_to_default")]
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
    #[serde(default, deserialize_with = "null_to_default")]
    pub base_url: String,
    #[serde(default)]
    pub has_token: bool,
    #[serde(default, deserialize_with = "null_to_default")]
    pub token_source: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TimelineItem {
    #[serde(default, deserialize_with = "null_to_default")]
    pub kind: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub title: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub text: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub tone: String,
    #[serde(default, deserialize_with = "null_to_default")]
    pub icon: String,
    #[serde(default)]
    pub ts: i64,
    #[serde(default)]
    pub seq: i64,
    #[serde(default, deserialize_with = "null_to_default")]
    pub state: String,
}

impl TimelineItem {
    pub fn key(&self, index: usize) -> String {
        format!("{}-{}-{}", self.seq, self.ts, index)
    }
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
        "queued_lease" => "排队等锁",
        "stagnated" => "已停滞",
        "busy" | "leased" => "占用中",
        "idle" | "free" => "空闲",
        other if other.is_empty() => "未知",
        other => other,
    }
    .to_string()
}

pub fn status_tone(status: &str) -> &'static str {
    match status {
        "running" | "verifying" | "repairing" | "busy" => "accent",
        "waiting_gate" | "queued" | "pending" | "queued_lease" | "paused" | "stagnated" => "warn",
        "done" | "succeeded" | "passed" | "completed" | "idle" | "free" => "ok",
        "failed" | "error" | "cancelled" | "canceled" => "bad",
        _ => "muted",
    }
}
