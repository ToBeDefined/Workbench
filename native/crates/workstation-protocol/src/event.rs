pub const TASK_DONE_KIND: &str = "task_done";

pub fn default_event_schema_version() -> i64 {
    1
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EventEnvelope {
    pub seq: i64,
    pub task_seq: i64,
    pub task_id: Option<String>,
    pub run_id: Option<String>,
    pub kind: String,
    pub ts: i64,
    #[serde(default = "default_event_schema_version")]
    pub schema_version: i64,
    pub payload: Value,
}
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TaskDonePayload {
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph_version: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<i64>,
}

impl TaskDonePayload {
    pub fn new(summary: impl Into<String>) -> Self {
        Self {
            summary: summary.into(),
            graph_version: None,
            verification_kind: None,
            tree_hash: None,
            attempt: None,
        }
    }

    pub fn with_graph_version(mut self, gv: i64) -> Self {
        self.graph_version = Some(gv);
        self
    }

    pub fn with_verification_kind(mut self, kind: impl Into<String>) -> Self {
        self.verification_kind = Some(kind.into());
        self
    }

    pub fn with_tree_hash(mut self, h: impl Into<String>) -> Self {
        self.tree_hash = Some(h.into());
        self
    }

    pub fn with_attempt(mut self, attempt: i64) -> Self {
        self.attempt = Some(attempt);
        self
    }

    pub fn to_value(&self) -> Value {
        serde_json::to_value(self)
            .unwrap_or_else(|_| serde_json::json!({ "summary": self.summary }))
    }
}
