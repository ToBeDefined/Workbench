use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowTemplateSummary {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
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
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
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
    #[serde(default)]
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
    #[serde(default)]
    pub actor: String,
    #[serde(default)]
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
