use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

use super::repository::WorkflowNodeRowData;
use super::{ValidationIssue, WorkflowStats, WorkflowValidation};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowNodeSnapshotItem {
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
    pub verify_commands: Vec<String>,
    pub optional: bool,
    pub locked: bool,
    pub protected_paths: Vec<String>,
}

impl From<WorkflowNodeRowData> for WorkflowNodeSnapshotItem {
    fn from(row: WorkflowNodeRowData) -> Self {
        // 丢弃 flatten extra：RPC snapshot 契约只暴露稳定字段。
        Self {
            node_id: row.node_id,
            id: row.id,
            title: row.title,
            kind: row.kind,
            kind_label: row.kind_label,
            status: row.status,
            child_task_id: row.child_task_id,
            child_status: row.child_status,
            child_open_gates: row.child_open_gates,
            blocked_by_child_gate: row.blocked_by_child_gate,
            attempt: row.attempt,
            summary: row.summary,
            updated_at: row.updated_at,
            depends_on: row.depends_on,
            verify_commands: row.verify_commands,
            optional: row.optional,
            locked: row.locked,
            protected_paths: row.protected_paths,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowNodesSnapshotResponse {
    pub nodes: Vec<WorkflowNodeSnapshotItem>,
    pub spec: Option<Value>,
    pub graph_version: i64,
}

/// 工作流图变更（apply/mutate/rollback）统一结果。
///
/// 核心控制字段已提升为具名字段；diff/mutation/nodes/preflight 等扩展
/// 仍走 `extra` flatten，避免一次性膨胀协议面。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowMutationResponse {
    /// 幂等快照可能缺省；反序列化后由调用方补齐。
    #[serde(default)]
    pub task_id: String,
    #[serde(default)]
    pub graph_version: i64,
    #[serde(default)]
    pub previous_version: i64,
    #[serde(default)]
    pub spec: Value,
    #[serde(default)]
    pub layout: Value,
    #[serde(default)]
    pub idempotent_replay: bool,
    #[serde(default)]
    pub parent_should_run: bool,
    #[serde(default)]
    pub should_start_loop: bool,
    #[serde(default)]
    pub rewired_edges: Vec<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub cancel_running_node_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub noop: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied: Option<bool>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowTemplateSummary {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: String,
    pub tags: Vec<String>,
    pub builtin: bool,
    pub head_version: i64,
    pub node_count: i64,
    pub has_draft: bool,
    pub archived: bool,
    pub use_count: i64,
    pub last_used_at: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowTemplateListResponse {
    pub templates: Vec<WorkflowTemplateSummary>,
    pub total: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowTemplateVersionMeta {
    pub version: i64,
    pub note: String,
    pub created_at: i64,
    pub node_count: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowTemplateDetail {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: String,
    pub tags: Vec<String>,
    pub builtin: bool,
    pub head_version: i64,
    pub published_spec: Value,
    pub layout: Value,
    pub draft: Value,
    pub has_draft: bool,
    pub archived: bool,
    pub use_count: i64,
    pub last_used_at: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowTemplateDetailResponse {
    pub template: WorkflowTemplateDetail,
    pub versions: Vec<WorkflowTemplateVersionMeta>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowTemplateVersionListResponse {
    pub template_id: String,
    pub versions: Vec<WorkflowTemplateVersionMeta>,
    pub total: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowTemplateVersionResponse {
    pub template_id: String,
    pub version: i64,
    pub spec: Value,
    pub layout: Value,
    pub note: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowArchiveTemplateResponse {
    pub id: String,
    pub archived: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowValidateResponse {
    pub ok: bool,
    pub errors: Vec<ValidationIssue>,
    pub warnings: Vec<ValidationIssue>,
    pub hints: Vec<ValidationIssue>,
    pub stats: WorkflowStats,
    pub detected_commands: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowHistoryEntry {
    pub graph_version: i64,
    pub previous_version: i64,
    pub actor: String,
    pub reason: String,
    pub ops_count: i64,
    pub node_count: i64,
    pub created_at: i64,
    pub has_snapshot: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowHistoryResponse {
    pub task_id: String,
    pub current_graph_version: i64,
    pub versions: Vec<WorkflowHistoryEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateDraftSaveResponse {
    pub id: String,
    pub saved_at: i64,
    pub updated_at: i64,
    pub head_version: i64,
    pub has_draft: bool,
    pub draft: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplatePublishResponse {
    pub id: String,
    pub version: i64,
    pub head_version: i64,
    pub spec: Value,
    pub layout: Value,
    pub saved_at: i64,
    pub updated_at: i64,
    pub note: String,
    pub validation: WorkflowValidation,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphVersionEntry {
    pub task_id: String,
    pub graph_version: i64,
    pub previous_version: i64,
    pub spec: Value,
    pub actor: String,
    pub reason: String,
    pub created_at: i64,
}
