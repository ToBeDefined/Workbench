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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constructors_build_expected_variants() {
        assert_eq!(
            DomainError::invalid("bad request"),
            DomainError::InvalidInput {
                message: "bad request".into(),
                field: None,
            }
        );
        assert_eq!(
            DomainError::field_invalid("timeoutSec", "out of range"),
            DomainError::InvalidInput {
                message: "out of range".into(),
                field: Some("timeoutSec".into()),
            }
        );
        assert_eq!(
            DomainError::not_found("task", "t-1"),
            DomainError::NotFound {
                entity: "task".into(),
                id: "t-1".into(),
            }
        );
    }

    #[test]
    fn all_domain_error_variants_map_codes_status_messages_and_round_trip() {
        struct Case {
            err: DomainError,
            code: &'static str,
            rpc_code: &'static str,
            retryable: bool,
            http_status: u16,
            safe_message: &'static str,
            serde_tag: &'static str,
        }

        let cases = vec![
            Case {
                err: DomainError::ValidationFailed {
                    issues: vec![
                        DomainIssue {
                            code: "bad_id".into(),
                            message: "first problem".into(),
                            node_id: Some("n1".into()),
                            field: Some("id".into()),
                        },
                        DomainIssue {
                            code: "bad_kind".into(),
                            message: "second problem".into(),
                            node_id: None,
                            field: None,
                        },
                    ],
                },
                code: "VALIDATION_FAILED",
                rpc_code: "INVALID_INPUT",
                retryable: false,
                http_status: 400,
                safe_message: "校验失败（2 项）: first problem",
                serde_tag: "VALIDATION_FAILED",
            },
            Case {
                err: DomainError::ValidationFailed { issues: vec![] },
                code: "VALIDATION_FAILED",
                rpc_code: "INVALID_INPUT",
                retryable: false,
                http_status: 400,
                safe_message: "校验失败（0 项）: 参数校验未通过",
                serde_tag: "VALIDATION_FAILED",
            },
            Case {
                err: DomainError::field_invalid("maxParallel", "must be 1..=16"),
                code: "INVALID_INPUT",
                rpc_code: "INVALID_INPUT",
                retryable: false,
                http_status: 400,
                safe_message: "must be 1..=16",
                serde_tag: "INVALID_INPUT",
            },
            Case {
                err: DomainError::VersionConflict {
                    expected: 2,
                    actual: 5,
                },
                code: "VERSION_CONFLICT",
                rpc_code: "VERSION_CONFLICT",
                retryable: false,
                http_status: 409,
                safe_message: "版本冲突：期望 v2，当前线上 v5",
                serde_tag: "VERSION_CONFLICT",
            },
            Case {
                err: DomainError::DraftVersionConflict {
                    expected: 100,
                    actual: 200,
                },
                code: "VERSION_CONFLICT",
                rpc_code: "VERSION_CONFLICT",
                retryable: false,
                http_status: 409,
                safe_message: "模板草稿已被其他窗口修改（期望 updatedAt=100，当前 200），请重新加载或强制保存",
                serde_tag: "DRAFT_VERSION_CONFLICT",
            },
            Case {
                err: DomainError::not_found("node", "n9"),
                code: "NOT_FOUND",
                rpc_code: "NOT_FOUND",
                retryable: false,
                http_status: 404,
                safe_message: "node 不存在: n9",
                serde_tag: "NOT_FOUND",
            },
            Case {
                err: DomainError::SnapshotNotFound {
                    task_id: "t-42".into(),
                    graph_version: 3,
                },
                code: "SNAPSHOT_NOT_FOUND",
                rpc_code: "NOT_FOUND",
                retryable: false,
                http_status: 404,
                safe_message: "图版本 v3 快照不存在",
                serde_tag: "SNAPSHOT_NOT_FOUND",
            },
            Case {
                err: DomainError::NodeLocked {
                    node_id: "impl".into(),
                },
                code: "NODE_LOCKED",
                rpc_code: "INVALID_INPUT",
                retryable: false,
                http_status: 400,
                safe_message: "节点 impl 已锁定，受保护不可删除或绕过",
                serde_tag: "NODE_LOCKED",
            },
            Case {
                err: DomainError::NodeRunningProtected {
                    node_id: "check".into(),
                },
                code: "NODE_RUNNING_PROTECTED",
                rpc_code: "INVALID_INPUT",
                retryable: false,
                http_status: 400,
                safe_message: "节点 check 正在运行或处于受保护状态，不能执行该变更",
                serde_tag: "NODE_RUNNING_PROTECTED",
            },
            Case {
                err: DomainError::PolicyDenied {
                    rule: "protected_path".into(),
                },
                code: "POLICY_DENIED",
                rpc_code: "POLICY_DENIED",
                retryable: false,
                http_status: 403,
                safe_message: "策略拒绝：protected_path",
                serde_tag: "POLICY_DENIED",
            },
            Case {
                err: DomainError::InvalidTransition {
                    from: "done".into(),
                    to: "running".into(),
                },
                code: "INVALID_TRANSITION",
                rpc_code: "INVALID_INPUT",
                retryable: false,
                http_status: 400,
                safe_message: "非法状态迁移：done -> running",
                serde_tag: "INVALID_TRANSITION",
            },
            Case {
                err: DomainError::StorageBusy { backoff_ms: 500 },
                code: "STORAGE_BUSY",
                rpc_code: "STORAGE_BUSY",
                retryable: true,
                http_status: 503,
                safe_message: "存储引擎繁忙，请稍后重试",
                serde_tag: "STORAGE_BUSY",
            },
            Case {
                err: DomainError::Internal {
                    safe_message: "unexpected failure".into(),
                },
                code: "INTERNAL",
                rpc_code: "INTERNAL_ERROR",
                retryable: false,
                http_status: 500,
                safe_message: "unexpected failure",
                serde_tag: "INTERNAL",
            },
        ];

        for c in cases {
            assert_eq!(c.err.code(), c.code);
            assert_eq!(c.err.rpc_code(), c.rpc_code);
            assert_eq!(c.err.retryable(), c.retryable);
            assert_eq!(c.err.http_status(), c.http_status);
            assert_eq!(c.err.safe_message(), c.safe_message);
            assert_eq!(
                c.err.to_string(),
                format!("{}: {}", c.rpc_code, c.safe_message)
            );

            let details = c.err.details_value();
            assert_eq!(details["code"], json!(c.serde_tag));

            let json_str = serde_json::to_string(&c.err).unwrap();
            let round_trip: DomainError = serde_json::from_str(&json_str).unwrap();
            assert_eq!(round_trip, c.err);
        }
    }

    #[test]
    fn storage_busy_defaults_backoff_ms_and_optional_fields_skip_none() {
        let busy: DomainError = serde_json::from_value(json!({
            "code": "STORAGE_BUSY"
        }))
        .unwrap();
        assert_eq!(busy, DomainError::StorageBusy { backoff_ms: 200 });

        let no_field = serde_json::to_value(DomainError::invalid("oops")).unwrap();
        assert!(no_field.get("field").is_none());

        let issue = DomainIssue {
            code: "c".into(),
            message: "m".into(),
            node_id: None,
            field: None,
        };
        let issue_val = serde_json::to_value(&issue).unwrap();
        assert!(issue_val.get("nodeId").is_none());
        assert!(issue_val.get("field").is_none());
    }
}
