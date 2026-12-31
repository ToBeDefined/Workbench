use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DomainIssue {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "code", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum DomainError {
    ValidationFailed {
        issues: Vec<DomainIssue>,
    },
    InvalidInput {
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field: Option<String>,
    },
    VersionConflict {
        expected: i64,
        actual: i64,
    },
    DraftVersionConflict {
        expected: i64,
        actual: i64,
    },
    NotFound {
        entity: String,
        id: String,
    },
    SnapshotNotFound {
        task_id: String,
        graph_version: i64,
    },
    NodeLocked {
        node_id: String,
    },
    NodeRunningProtected {
        node_id: String,
    },
    PolicyDenied {
        rule: String,
    },
    InvalidTransition {
        from: String,
        to: String,
    },
    StorageBusy {
        #[serde(default = "default_backoff_ms")]
        backoff_ms: u64,
    },
    Internal {
        safe_message: String,
    },
}

fn default_backoff_ms() -> u64 {
    200
}

impl DomainError {
    pub fn invalid(msg: impl Into<String>) -> Self {
        Self::InvalidInput {
            message: msg.into(),
            field: None,
        }
    }

    pub fn field_invalid(field: &str, msg: impl Into<String>) -> Self {
        Self::InvalidInput {
            message: msg.into(),
            field: Some(field.to_string()),
        }
    }

    pub fn not_found(entity: &str, id: &str) -> Self {
        Self::NotFound {
            entity: entity.to_string(),
            id: id.to_string(),
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::ValidationFailed { .. } => "VALIDATION_FAILED",
            Self::InvalidInput { .. } => "INVALID_INPUT",
            Self::VersionConflict { .. } => "VERSION_CONFLICT",
            Self::DraftVersionConflict { .. } => "VERSION_CONFLICT",
            Self::NotFound { .. } => "NOT_FOUND",
            Self::SnapshotNotFound { .. } => "SNAPSHOT_NOT_FOUND",
            Self::NodeLocked { .. } => "NODE_LOCKED",
            Self::NodeRunningProtected { .. } => "NODE_RUNNING_PROTECTED",
            Self::PolicyDenied { .. } => "POLICY_DENIED",
            Self::InvalidTransition { .. } => "INVALID_TRANSITION",
            Self::StorageBusy { .. } => "STORAGE_BUSY",
            Self::Internal { .. } => "INTERNAL",
        }
    }

    pub fn rpc_code(&self) -> &'static str {
        match self {
            Self::ValidationFailed { .. } | Self::InvalidInput { .. } => "INVALID_INPUT",
            Self::VersionConflict { .. } => "VERSION_CONFLICT",
            Self::DraftVersionConflict { .. } => "VERSION_CONFLICT",
            Self::NotFound { .. } => "NOT_FOUND",
            Self::SnapshotNotFound { .. } => "NOT_FOUND",
            Self::NodeLocked { .. }
            | Self::NodeRunningProtected { .. }
            | Self::InvalidTransition { .. } => "INVALID_INPUT",
            Self::PolicyDenied { .. } => "POLICY_DENIED",
            Self::StorageBusy { .. } => "STORAGE_BUSY",
            Self::Internal { .. } => "INTERNAL_ERROR",
        }
    }

    pub fn retryable(&self) -> bool {
        matches!(self, Self::StorageBusy { .. })
    }

    pub fn http_status(&self) -> u16 {
        match self {
            Self::NotFound { .. } | Self::SnapshotNotFound { .. } => 404,
            Self::VersionConflict { .. } | Self::DraftVersionConflict { .. } => 409,
            Self::StorageBusy { .. } => 503,
            Self::PolicyDenied { .. } => 403,
            Self::Internal { .. } => 500,
            _ => 400,
        }
    }

    pub fn safe_message(&self) -> String {
        match self {
            Self::ValidationFailed { issues } => {
                let first = issues
                    .first()
                    .map(|i| i.message.as_str())
                    .unwrap_or("参数校验未通过");
                format!("校验失败（{} 项）: {}", issues.len(), first)
            }
            Self::InvalidInput { message, .. } => message.clone(),
            Self::VersionConflict { expected, actual } => {
                format!("版本冲突：期望 v{}，当前线上 v{}", expected, actual)
            }
            Self::DraftVersionConflict { expected, actual } => {
                format!(
                    "模板草稿已被其他窗口修改（期望 updatedAt={}，当前 {}），请重新加载或强制保存",
                    expected, actual
                )
            }
            Self::NotFound { entity, id } => format!("{} 不存在: {}", entity, id),
            Self::SnapshotNotFound { graph_version, .. } => {
                format!("图版本 v{} 快照不存在", graph_version)
            }
            Self::NodeLocked { node_id } => {
                format!("节点 {} 已锁定，受保护不可删除或绕过", node_id)
            }
            Self::NodeRunningProtected { node_id } => {
                format!("节点 {} 正在运行或处于受保护状态，不能执行该变更", node_id)
            }
            Self::PolicyDenied { rule } => format!("策略拒绝：{}", rule),
            Self::InvalidTransition { from, to } => format!("非法状态迁移：{} -> {}", from, to),
            Self::StorageBusy { .. } => "存储引擎繁忙，请稍后重试".to_string(),
            Self::Internal { safe_message } => safe_message.clone(),
        }
    }

    pub fn details_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or_else(|_| json!({ "code": self.code() }))
    }
}

impl std::fmt::Display for DomainError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.rpc_code(), self.safe_message())
    }
}

impl std::error::Error for DomainError {}
