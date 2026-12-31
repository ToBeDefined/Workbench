use crate::types::TaskSummary;
use serde_json::Value;

#[derive(Debug, Default, PartialEq)]
pub struct PushBatchOutcome {
    pub text_delta: String,
    pub clear_stream: bool,
    pub dirty_overview: bool,
    pub dirty_mission: bool,
    pub status_conn: Option<bool>,
    pub conn_error: Option<String>,
    pub opened: bool,
    pub any_events: bool,
}

pub fn reduce_push_batch(
    events: Vec<(String, Value)>,
    selected_id: &str,
    last_seen_seq: &mut i64,
) -> PushBatchOutcome {
    let mut out = PushBatchOutcome {
        any_events: !events.is_empty(),
        ..Default::default()
    };
    for (channel, data) in events {
        match channel.as_str() {
            "workstation_nsh_status" => {
                out.status_conn = data
                    .get("connected")
                    .and_then(Value::as_bool)
                    .or(out.status_conn);
            }
            "workstation_nsh_error" => {
                if let Some(err) = data.get("error").and_then(Value::as_str) {
                    out.conn_error = Some(err.to_string());
                }
            }
            "workstation_nsh_open" => {
                out.opened = true;
                out.conn_error = Some(String::new());
                out.dirty_overview = true;
                out.dirty_mission = true;
            }
            "workstation_domain_events" => {
                if let Some(seq) = data.get("seq").and_then(Value::as_i64) {
                    if seq > *last_seen_seq {
                        *last_seen_seq = seq;
                    }
                }
                out.dirty_overview = true;
                out.dirty_mission = true;
                let kind = data
                    .get("type")
                    .and_then(Value::as_str)
                    .or_else(|| data.get("kind").and_then(Value::as_str))
                    .unwrap_or("");
                let tid = data.get("taskId").and_then(Value::as_str).unwrap_or("");
                if !selected_id.is_empty()
                    && tid == selected_id
                    && matches!(
                        kind,
                        "agent_message"
                            | "task_done"
                            | "task_failed"
                            | "task_cancelled"
                            | "task_canceled"
                            | "workspace_failed"
                    )
                {
                    out.text_delta.clear();
                    out.clear_stream = true;
                }
            }
            "workstation_hub_push" => {
                if let Some(topic) = data.get("_topic").and_then(Value::as_str) {
                    if let Some(tid) = topic.strip_prefix("task_stream:") {
                        if tid == selected_id && !selected_id.is_empty() {
                            match data.get("kind").and_then(Value::as_str) {
                                Some("text_delta") => {
                                    if let Some(txt) = data.get("text").and_then(Value::as_str) {
                                        out.text_delta.push_str(txt);
                                    }
                                }
                                Some(
                                    "stream_end"
                                    | "turn_end"
                                    | "turn_settled"
                                    | "turn_completed"
                                    | "turn_error",
                                ) => {
                                    out.text_delta.clear();
                                    out.clear_stream = true;
                                }
                                _ => {}
                            }
                        }
                        continue;
                    }
                }
                out.dirty_overview = true;
            }
            ch if ch.starts_with("workstation_stream:") => {
                let ch_tid = ch.trim_start_matches("workstation_stream:");
                if ch_tid == selected_id && !selected_id.is_empty() {
                    match data.get("kind").and_then(Value::as_str) {
                        Some("text_delta") => {
                            if let Some(txt) = data.get("text").and_then(Value::as_str) {
                                out.text_delta.push_str(txt);
                            }
                        }
                        Some(
                            "stream_end"
                            | "turn_end"
                            | "turn_settled"
                            | "turn_completed"
                            | "turn_error",
                        ) => {
                            out.text_delta.clear();
                            out.clear_stream = true;
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    out
}

pub fn mission_status_rank(status: &str) -> u8 {
    match status {
        "waiting_gate" => 0,
        "running" | "repairing" | "verifying" => 1,
        "ready" | "queued" | "queued_lease" | "paused" => 2,
        "failed" | "stagnated" => 3,
        "done" | "succeeded" | "completed" | "cancelled" | "canceled" => 4,
        _ => 2,
    }
}

pub fn sort_missions_for_sidebar(mut missions: Vec<TaskSummary>) -> Vec<TaskSummary> {
    missions.sort_by(|a, b| {
        mission_status_rank(&a.status)
            .cmp(&mission_status_rank(&b.status))
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| b.attempt.cmp(&a.attempt))
    });
    missions
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnterAction {
    OmniLaunch,
    ComposerLaunch,
    SteerSubmit,
    None,
}

pub fn resolve_mod_enter_action(
    omni_open: bool,
    composer_open: bool,
    active_tab: &str,
    has_task: bool,
) -> EnterAction {
    if omni_open {
        EnterAction::OmniLaunch
    } else if composer_open {
        EnterAction::ComposerLaunch
    } else if active_tab == "task" && has_task {
        EnterAction::SteerSubmit
    } else {
        EnterAction::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn push_reducer_routes_stream_by_channel_task_and_never_mixes_tasks() {
        let mut last_seq = 10;
        let out = reduce_push_batch(
            vec![
                (
                    "workstation_stream:task_B".to_string(),
                    json!({"kind": "text_delta", "text": "SHOULD_NOT_APPEAR"}),
                ),
                (
                    "workstation_stream:task_A".to_string(),
                    json!({"kind": "text_delta", "text": "你好"}),
                ),
                (
                    "workstation_stream:task_A".to_string(),
                    json!({"kind": "text_delta", "text": "世界"}),
                ),
            ],
            "task_A",
            &mut last_seq,
        );
        assert_eq!(out.text_delta, "你好世界");
        assert!(
            !out.dirty_mission,
            "streaming delta updates bubble without refetching timeline"
        );
    }

    #[test]
    fn push_reducer_routes_hub_push_topic_task_stream_and_overview() {
        let mut last_seq = 0;
        let out = reduce_push_batch(
            vec![
                (
                    "workstation_hub_push".to_string(),
                    json!({"_topic": "task_stream:task_B", "kind": "text_delta", "text": "IGNORE"}),
                ),
                (
                    "workstation_hub_push".to_string(),
                    json!({"_topic": "task_stream:task_A", "kind": "text_delta", "text": "chunk1"}),
                ),
                (
                    "workstation_hub_push".to_string(),
                    json!({"_topic": "overview", "reason": "gate_opened"}),
                ),
            ],
            "task_A",
            &mut last_seq,
        );
        assert_eq!(out.text_delta, "chunk1");
        assert!(out.dirty_overview);
        assert!(!out.dirty_mission);
    }

    #[test]
    fn persisted_agent_message_clears_live_stream_bubble_and_handles_type_or_kind() {
        let mut seq = 0;
        let catchup = reduce_push_batch(
            vec![(
                "workstation_domain_events".to_string(),
                json!({"seq": 99, "taskId": "task_A", "type": "agent_message"}),
            )],
            "task_A",
            &mut seq,
        );
        assert_eq!(seq, 99);
        assert!(catchup.clear_stream);
        assert!(catchup.dirty_overview && catchup.dirty_mission);

        let other_task = reduce_push_batch(
            vec![(
                "workstation_domain_events".to_string(),
                json!({"seq": 100, "taskId": "task_B", "kind": "agent_message"}),
            )],
            "task_A",
            &mut seq,
        );
        assert!(!other_task.clear_stream);
    }

    #[test]
    fn stream_end_on_task_stream_clears_stream_and_respects_batch_order() {
        let mut seq = 0;
        let ended = reduce_push_batch(
            vec![
                (
                    "workstation_stream:task_A".to_string(),
                    json!({"kind": "text_delta", "text": "stale chunk"}),
                ),
                (
                    "workstation_stream:task_A".to_string(),
                    json!({"kind": "stream_end", "reason": "turn_settled"}),
                ),
            ],
            "task_A",
            &mut seq,
        );
        assert!(ended.clear_stream);
        assert!(ended.text_delta.is_empty());

        let next_turn = reduce_push_batch(
            vec![
                (
                    "workstation_hub_push".to_string(),
                    json!({"_topic": "task_stream:task_A", "kind": "stream_end", "reason": "turn_settled"}),
                ),
                (
                    "workstation_hub_push".to_string(),
                    json!({"_topic": "task_stream:task_A", "kind": "text_delta", "text": "fresh"}),
                ),
            ],
            "task_A",
            &mut seq,
        );
        assert!(next_turn.clear_stream);
        assert_eq!(next_turn.text_delta, "fresh");
    }

    #[test]
    fn sidebar_sort_puts_pending_gates_first_then_active_then_ready_then_done() {
        let mk = |id: &str, status: &str, updated: i64| TaskSummary {
            id: id.to_string(),
            status: status.to_string(),
            updated_at: updated,
            ..Default::default()
        };
        let input = vec![
            mk("done1", "done", 900),
            mk("ready1", "ready", 500),
            mk("run1", "running", 100),
            mk("gate1", "waiting_gate", 50),
            mk("gate2", "waiting_gate", 200),
        ];
        let sorted: Vec<String> = sort_missions_for_sidebar(input)
            .into_iter()
            .map(|m| m.id)
            .collect();
        assert_eq!(sorted, vec!["gate2", "gate1", "run1", "ready1", "done1"]);
    }

    #[test]
    fn mod_enter_action_prioritizes_open_modals_over_steer() {
        assert_eq!(
            resolve_mod_enter_action(true, true, "task", true),
            EnterAction::OmniLaunch
        );
        assert_eq!(
            resolve_mod_enter_action(false, true, "task", true),
            EnterAction::ComposerLaunch
        );
        assert_eq!(
            resolve_mod_enter_action(false, false, "task", true),
            EnterAction::SteerSubmit
        );
        assert_eq!(
            resolve_mod_enter_action(false, false, "settings", true),
            EnterAction::None
        );
        assert_eq!(
            resolve_mod_enter_action(false, false, "task", false),
            EnterAction::None
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageState {
    Pending,
    Active,
    Done,
    Blocked,
    Failed,
}

pub const PIPELINE_STAGE_LABELS: [&str; 4] = ["方案设计", "编码实现", "独立验证", "交付发布"];

fn pipeline_hint_stage(h: &str) -> Option<usize> {
    if [
        "验证",
        "测试",
        "验收",
        "verify",
        "xcodebuild",
        "gradlew",
        "test -",
    ]
    .iter()
    .any(|k| h.contains(k))
    {
        return Some(2);
    }
    if [
        "git push",
        "推送",
        "门禁",
        "merge",
        "合并到",
        "交付",
        "draft mr",
    ]
    .iter()
    .any(|k| h.contains(k))
    {
        return Some(3);
    }
    if [
        "设计", "方案", "规划", "分析", "调研", "拆解", "plan", "design",
    ]
    .iter()
    .any(|k| h.contains(k))
    {
        return Some(0);
    }
    if [
        "实现",
        "编码",
        "重构",
        "自修复",
        "implement",
        "self-heal",
        "repair",
    ]
    .iter()
    .any(|k| h.contains(k))
    {
        return Some(1);
    }
    None
}

pub fn mission_pipeline(status: &str, hint: &str) -> [StageState; 4] {
    use StageState::*;
    let h = hint.to_lowercase();
    let idx = pipeline_hint_stage(&h);
    match status {
        "done" | "succeeded" | "completed" => [Done, Done, Done, Done],
        "verifying" => [Done, Done, Active, Pending],
        "repairing" => [Done, Active, Pending, Pending],
        "ready" => [Active, Pending, Pending, Pending],
        "queued" | "queued_lease" | "pending" | "" => [Pending, Pending, Pending, Pending],
        "failed" | "error" => {
            let i = idx.unwrap_or(1);
            std::array::from_fn(|s| {
                if s < i {
                    Done
                } else if s == i {
                    Failed
                } else {
                    Pending
                }
            })
        }
        "waiting_gate" | "paused" | "stagnated" => {
            let i = idx.unwrap_or(1);
            std::array::from_fn(|s| {
                if s < i {
                    Done
                } else if s == i {
                    Blocked
                } else {
                    Pending
                }
            })
        }
        _ => {
            let i = idx.unwrap_or(1);
            std::array::from_fn(|s| {
                if s < i {
                    Done
                } else if s == i {
                    Active
                } else {
                    Pending
                }
            })
        }
    }
}

#[cfg(test)]
mod pipeline_tests {
    use super::*;

    #[test]
    fn pipeline_done_completes_all_stages() {
        assert_eq!(
            mission_pipeline("done", ""),
            [
                StageState::Done,
                StageState::Done,
                StageState::Done,
                StageState::Done
            ]
        );
    }

    #[test]
    fn pipeline_running_and_repair_and_verify_stages() {
        assert_eq!(
            mission_pipeline("running", "正在编码实现 SwiftUI 页面"),
            [
                StageState::Done,
                StageState::Active,
                StageState::Pending,
                StageState::Pending
            ]
        );
        assert_eq!(
            mission_pipeline("verifying", "运行独立验收"),
            [
                StageState::Done,
                StageState::Done,
                StageState::Active,
                StageState::Pending
            ]
        );
        assert_eq!(
            mission_pipeline("repairing", "自修复第 2 轮"),
            [
                StageState::Done,
                StageState::Active,
                StageState::Pending,
                StageState::Pending
            ]
        );
    }

    #[test]
    fn pipeline_gate_delivery_and_verify_block_at_right_node() {
        let push_gate = mission_pipeline("waiting_gate", "允许推送 git push origin release/v2.4");
        assert_eq!(push_gate[3], StageState::Blocked);
        assert_eq!(push_gate[2], StageState::Done);

        let test_gate = mission_pipeline("waiting_gate", "xcodebuild test -scheme Pay");
        assert_eq!(test_gate[2], StageState::Blocked);
        assert_eq!(test_gate[1], StageState::Done);
    }

    #[test]
    fn pipeline_failed_marks_failed_node_and_queued_all_pending() {
        let failed = mission_pipeline("failed", "独立验证未通过 ./verify.sh");
        assert_eq!(failed[2], StageState::Failed);
        assert_eq!(failed[1], StageState::Done);
        assert_eq!(
            mission_pipeline("queued", ""),
            [
                StageState::Pending,
                StageState::Pending,
                StageState::Pending,
                StageState::Pending
            ]
        );
    }
}
