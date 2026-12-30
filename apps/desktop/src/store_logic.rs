use crate::types::TaskSummary;
use serde_json::Value;

#[derive(Debug, Default, PartialEq)]
pub struct PushBatchOutcome {
    pub text_delta: String,
    pub clear_stream: bool,
    pub dirty_overview: bool,
    pub dirty_mission: bool,
    pub status_conn: Option<bool>,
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
            "wb_nsh_status" => {
                out.status_conn = data
                    .get("connected")
                    .and_then(Value::as_bool)
                    .or(out.status_conn);
            }
            "wb_nsh_open" => {
                out.opened = true;
                out.dirty_overview = true;
                out.dirty_mission = true;
            }
            "wb_domain_events" => {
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
                    && matches!(kind, "agent_message" | "task_done" | "task_failed")
                {
                    out.clear_stream = true;
                }
            }
            "wb_hub_push" => {
                out.dirty_overview = true;
            }
            ch if ch.starts_with("wb_stream:") => {
                let ch_tid = ch.trim_start_matches("wb_stream:");
                if ch_tid == selected_id
                    && !selected_id.is_empty()
                    && data.get("kind").and_then(Value::as_str) == Some("text_delta")
                {
                    if let Some(txt) = data.get("text").and_then(Value::as_str) {
                        out.text_delta.push_str(txt);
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
                    "wb_stream:task_B".to_string(),
                    json!({"kind": "text_delta", "text": "SHOULD_NOT_APPEAR"}),
                ),
                (
                    "wb_stream:task_A".to_string(),
                    json!({"kind": "text_delta", "text": "你好"}),
                ),
                (
                    "wb_stream:task_A".to_string(),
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
    fn persisted_agent_message_clears_live_stream_bubble_and_handles_type_or_kind() {
        let mut seq = 0;
        let catchup = reduce_push_batch(
            vec![(
                "wb_domain_events".to_string(),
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
                "wb_domain_events".to_string(),
                json!({"seq": 100, "taskId": "task_B", "kind": "agent_message"}),
            )],
            "task_A",
            &mut seq,
        );
        assert!(!other_task.clear_stream);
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
