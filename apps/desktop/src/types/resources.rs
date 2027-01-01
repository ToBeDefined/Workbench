use super::null_to_default as nd;
use serde::{Deserialize, Serialize};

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
pub struct WorktreeEntry {
    #[serde(default, deserialize_with = "nd")]
    pub path: String,
    #[serde(default)]
    pub repo_root: Option<String>,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub task_title: Option<String>,
    #[serde(default)]
    pub task_status: Option<String>,
    #[serde(default)]
    pub orphan: bool,
    #[serde(default)]
    pub exists: bool,
    #[serde(default)]
    pub dirty_count: i64,
    #[serde(default)]
    pub untracked_count: i64,
    #[serde(default)]
    pub ahead_of_repo_head: i64,
    #[serde(default)]
    pub clean: bool,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub detached: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Resources {
    #[serde(default)]
    pub pool_slots: Vec<PoolSlot>,
    #[serde(default)]
    pub devices: Vec<DeviceLease>,
    #[serde(default)]
    pub worktrees: Vec<WorktreeEntry>,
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
pub struct McpServerEntry {
    #[serde(default, deserialize_with = "nd")]
    pub id: String,
    #[serde(default, deserialize_with = "nd")]
    pub name: String,
    #[serde(default, deserialize_with = "nd")]
    pub transport: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub workspace_root: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub headers: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub has_secrets: bool,
    #[serde(default)]
    pub secret_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct McpServerListResp {
    #[serde(default)]
    pub servers: Vec<McpServerEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct McpServerSummaryItem {
    #[serde(default, deserialize_with = "nd")]
    pub id: String,
    #[serde(default, deserialize_with = "nd")]
    pub name: String,
    #[serde(default, deserialize_with = "nd")]
    pub transport: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub workspace_root: Option<String>,
    #[serde(default, deserialize_with = "nd")]
    pub target: String,
    #[serde(default)]
    pub secret_count: usize,
    #[serde(default, deserialize_with = "nd")]
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct InstructionFileItem {
    #[serde(default, deserialize_with = "nd")]
    pub relative_path: String,
    #[serde(default, deserialize_with = "nd")]
    pub kind: String,
    #[serde(default)]
    pub size_bytes: u64,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default, deserialize_with = "nd")]
    pub preview: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TaskInstructionsResp {
    #[serde(default, deserialize_with = "nd")]
    pub task_id: String,
    #[serde(default, deserialize_with = "nd")]
    pub effective_cwd: String,
    #[serde(default)]
    pub files: Vec<InstructionFileItem>,
    #[serde(default)]
    pub mcp_servers: Vec<McpServerSummaryItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TaskCommandsResp {
    #[serde(default, deserialize_with = "nd")]
    pub task_id: String,
    #[serde(default)]
    pub commands: Vec<workstation_desktop_core::SlashCommandMeta>,
}
