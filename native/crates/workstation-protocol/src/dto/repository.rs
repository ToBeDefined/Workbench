use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

macro_rules! json_payload_wrapper {
    ($name:ident) => {
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub Value);

        impl $name {
            pub fn as_value(&self) -> &Value {
                &self.0
            }

            pub fn to_value(&self) -> Value {
                self.0.clone()
            }

            pub fn into_value(self) -> Value {
                self.0
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self(json!({}))
            }
        }

        impl From<Value> for $name {
            fn from(value: Value) -> Self {
                Self(value)
            }
        }

        impl From<&Value> for $name {
            fn from(value: &Value) -> Self {
                Self(value.clone())
            }
        }

        impl From<$name> for Value {
            fn from(payload: $name) -> Self {
                payload.0
            }
        }

        impl PartialEq<Value> for $name {
            fn eq(&self, other: &Value) -> bool {
                &self.0 == other
            }
        }

        impl PartialEq<$name> for Value {
            fn eq(&self, other: &$name) -> bool {
                self == &other.0
            }
        }
    };
}

json_payload_wrapper!(CapsulePayload);
json_payload_wrapper!(GateContextPayload);
json_payload_wrapper!(WorkflowLayoutJson);

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowNodeRowData {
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
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl WorkflowNodeRowData {
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

impl From<WorkflowNodeRowData> for Value {
    fn from(row: WorkflowNodeRowData) -> Self {
        row.to_value()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DbStats {
    pub events_max_seq: i64,
    pub max_task_event_seq: i64,
    pub open_gates: i64,
    pub active_tasks: i64,
    pub db_file_bytes: u64,
}

impl DbStats {
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or_else(|_| Value::Object(Map::new()))
    }
}

/// 服务重启恢复摘要：事务阶段暂停任务后，再补开 interrupted gate。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestartRecoverySummary {
    pub interrupted_tasks: usize,
    pub recovery_gates_created: usize,
    /// 需要装配层在 Hub/Supervisor 接线后推送 overview 的 (taskId, gateId) 列表。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overview_pushes: Vec<RecoveryGateOpened>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryGateOpened {
    pub task_id: String,
    pub gate_id: String,
}

impl RestartRecoverySummary {
    /// 与历史 Store::recover_after_restart JSON 形状对齐（不含 overviewPushes）。
    pub fn to_value(&self) -> Value {
        json!({
            "interruptedTasks": self.interrupted_tasks,
            "recoveryGatesCreated": self.recovery_gates_created,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transparent_wrappers_roundtrip_json_losslessly() {
        let samples = [
            json!({"schemaVersion": 1, "nested": {"x": [1, null, true]}, "float": 1.25}),
            json!([]),
            json!("text"),
            Value::Null,
        ];
        for sample in samples {
            let cap = CapsulePayload::from(sample.clone());
            assert_eq!(serde_json::to_value(&cap).unwrap(), sample);
            assert_eq!(cap.into_value(), sample);

            let gate = GateContextPayload::from(sample.clone());
            assert_eq!(serde_json::to_value(&gate).unwrap(), sample);
            assert_eq!(gate.into_value(), sample);

            let layout = WorkflowLayoutJson::from(sample.clone());
            assert_eq!(serde_json::to_value(&layout).unwrap(), sample);
            assert_eq!(layout.into_value(), sample);
        }
        assert_eq!(WorkflowLayoutJson::default(), json!({}));
    }

    #[test]
    fn workflow_node_row_data_preserves_nulls_and_exact_keys() {
        let row = json!({
            "nodeId": "n1",
            "id": "n1",
            "title": "Build",
            "kind": "agent",
            "kindLabel": "Agent",
            "status": "done",
            "childTaskId": null,
            "childStatus": null,
            "childOpenGates": 0,
            "blockedByChildGate": false,
            "attempt": 2,
            "summary": "ok",
            "updatedAt": 12345,
            "dependsOn": [],
            "verifyCommands": [],
            "optional": false,
            "locked": false,
            "protectedPaths": []
        });
        let decoded: WorkflowNodeRowData = serde_json::from_value(row.clone()).unwrap();
        assert_eq!(decoded.to_value(), row);
        assert_eq!(Value::from(decoded), row);
    }

    #[test]
    fn db_stats_serializes_exact_wire_keys() {
        let stats = DbStats {
            events_max_seq: 11,
            max_task_event_seq: 7,
            open_gates: 2,
            active_tasks: 3,
            db_file_bytes: 4096,
        };
        assert_eq!(
            stats.to_value(),
            json!({
                "eventsMaxSeq": 11,
                "maxTaskEventSeq": 7,
                "openGates": 2,
                "activeTasks": 3,
                "dbFileBytes": 4096
            })
        );
    }
}
