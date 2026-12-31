use super::null_to_default as nd;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Wire-tolerant desktop projection of `workstation_protocol::NodeViewDto`.
///
/// Kept distinct from `NodeViewDto` because desktop callers rely on `Default`,
/// `#[serde(default)]` / `null_to_default` coercion (e.g. `childStatus: null`
/// -> `String`), and `mobile: Option<Value>`.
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

/// Wire-tolerant desktop projection of `workstation_protocol::GetGraphResp`.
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
