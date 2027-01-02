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
        "skipped" => "已跳过",
        "queued_lease" => "排队等锁",
        "stagnated" => "已停滞",
        "budget_exhausted" => "预算耗尽",
        "busy" | "leased" => "占用中",
        "idle" | "free" => "空闲",
        "" => "未知",
        other => other,
    }
    .to_string()
}

pub fn status_tone(status: &str) -> &'static str {
    match status {
        "running" | "verifying" | "repairing" | "busy" => "accent",
        "waiting_gate" | "queued" | "pending" | "queued_lease" | "paused" | "stagnated"
        | "budget_exhausted" => "warn",
        "done" | "succeeded" | "passed" | "completed" | "idle" | "free" => "ok",
        "failed" | "error" | "cancelled" | "canceled" => "bad",
        "skipped" => "muted",
        _ => "muted",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{
        DiffFileEntry, MRListResponse, Mission, NodeViewDto, PolicyRuleRecord, VerificationRecord,
        is_terminal_task_status, task_matches_filter,
    };

    #[test]
    fn reexported_filter_and_terminal_helpers_work() {
        assert!(task_matches_filter("running", "active"));
        assert!(!task_matches_filter("done", "active"));
        assert!(is_terminal_task_status("done"));
        assert!(!is_terminal_task_status("running"));
    }

    #[test]
    fn status_labels_and_tones_cover_core_states() {
        assert_eq!(status_label_zh("running"), "运行中");
        assert_eq!(status_label_zh(""), "未知");
        assert_eq!(status_label_zh("custom"), "custom");

        assert_eq!(status_tone("running"), "accent");
        assert_eq!(status_tone("waiting_gate"), "warn");
        assert_eq!(status_tone("done"), "ok");
        assert_eq!(status_tone("failed"), "bad");
        assert_eq!(status_tone("unknown"), "muted");
    }

    #[test]
    fn dto_deserialization_enforces_required_fields_and_preserves_optional_nulls() {
        // Shared protocol DTOs reject missing/null required fields instead of coercing them.
        assert!(
            serde_json::from_value::<NodeViewDto>(serde_json::json!({
                "nodeId": "n1",
                "title": null,
                "childStatus": null
            }))
            .is_err(),
            "NodeViewDto must reject null required fields"
        );

        let full_node: NodeViewDto = serde_json::from_value(serde_json::json!({
            "nodeId": "n1",
            "id": "n1",
            "title": "Build",
            "kind": "command",
            "kindLabel": "Command",
            "status": "pending",
            "childTaskId": null,
            "childStatus": null,
            "childOpenGates": 0,
            "blockedByChildGate": false,
            "attempt": 0,
            "summary": "",
            "updatedAt": 100,
            "dependsOn": [],
            "verifyCommands": [],
            "optional": false,
            "locked": false,
            "protectedPaths": []
        }))
        .expect("complete NodeViewDto payload should deserialize");
        assert_eq!(full_node.node_id, "n1");
        assert_eq!(full_node.child_status, None);

        let diff: DiffFileEntry = serde_json::from_value(serde_json::json!({
            "path": "src/new.rs",
            "oldPath": null,
            "status": "added",
            "oldContent": "",
            "newContent": "fn main() {}",
            "additions": 1,
            "deletions": 0
        }))
        .expect("DiffFileEntry should preserve null oldPath as None");
        assert_eq!(diff.old_path, None);
        assert!(
            serde_json::from_value::<DiffFileEntry>(serde_json::json!({
                "oldPath": null,
                "status": "modified"
            }))
            .is_err(),
            "DiffFileEntry must reject missing required fields"
        );

        let ver: VerificationRecord = serde_json::from_value(serde_json::json!({
            "id": "ver_1",
            "taskId": "task_1",
            "runId": null,
            "attempt": 1,
            "status": "passed",
            "commands": ["cargo test"],
            "treeHash": "abc",
            "baselineTreeHash": "def",
            "protectedViolations": [],
            "logDigest": { "summary": "all passed" },
            "logArtifactId": null,
            "createdAt": 1234
        }))
        .expect("VerificationRecord should decode flat server fields");
        assert_eq!(ver.status, "passed");
        assert_eq!(ver.run_id, None);

        let mission_default = Mission::default();
        assert!(mission_default.is_git_repo);
        let mission_empty: Mission = serde_json::from_str("{}").unwrap();
        assert!(mission_empty.is_git_repo);

        let from_mrs: MRListResponse =
            serde_json::from_value(serde_json::json!({ "mrs": [{ "iid": 7, "title": "A" }] }))
                .unwrap();
        assert_eq!(from_mrs.mrs.len(), 1);
        assert_eq!(from_mrs.mrs[0].iid, 7);

        let from_items: MRListResponse =
            serde_json::from_value(serde_json::json!({ "items": [{ "iid": 9, "title": "B" }] }))
                .unwrap();
        assert_eq!(from_items.mrs.len(), 1);
        assert_eq!(from_items.mrs[0].iid, 9);

        let rule_bare = PolicyRuleRecord {
            program: "cargo".into(),
            ..Default::default()
        };
        assert_eq!(rule_bare.command_prefix_display(), "cargo");
        let rule_with_prefix = PolicyRuleRecord {
            program: "cargo".into(),
            prefix_tokens: vec!["test".into(), "--workspace".into()],
            ..Default::default()
        };
        assert_eq!(
            rule_with_prefix.command_prefix_display(),
            "cargo test --workspace"
        );
    }
}
