#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskCandidate {
    pub id: String,
    pub status: String,
    pub archived: bool,
}

pub fn select_auto_task(
    missions: &[TaskCandidate],
    selected_id: &str,
    active_tab: &str,
    task_filter: &str,
) -> Option<String> {
    let has_sel = !selected_id.is_empty();
    let sel_exists = has_sel && missions.iter().any(|m| m.id == selected_id);
    if has_sel && (sel_exists || active_tab != "task") {
        return None;
    }
    let show_archived = task_filter == "archived";
    missions
        .iter()
        .filter(|m| m.archived == show_archived)
        .find(|m| {
            matches!(
                m.status.as_str(),
                "waiting_gate" | "running" | "repairing" | "verifying"
            )
        })
        .or_else(|| missions.iter().find(|m| m.archived == show_archived))
        .or_else(|| missions.first())
        .map(|m| m.id.clone())
}

pub fn select_first_pending_gate_task(
    missions: &[TaskCandidate],
    open_gate_task_ids: &[Option<String>],
) -> Option<String> {
    missions
        .iter()
        .find(|m| m.status == "waiting_gate")
        .map(|m| m.id.clone())
        .or_else(|| {
            open_gate_task_ids
                .iter()
                .find_map(|id| id.as_ref().filter(|s| !s.is_empty()).cloned())
        })
}

pub fn should_clear_stream(task_status: &str, turn_in_flight: bool) -> bool {
    let is_terminal = matches!(
        task_status,
        "done"
            | "succeeded"
            | "completed"
            | "failed"
            | "cancelled"
            | "canceled"
            | "paused"
            | "stagnated"
    );
    let is_non_streaming = !task_status.is_empty()
        && !matches!(task_status, "running" | "repairing" | "verifying")
        && !turn_in_flight;
    is_terminal || is_non_streaming
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(id: &str, status: &str, archived: bool) -> TaskCandidate {
        TaskCandidate {
            id: id.into(),
            status: status.into(),
            archived,
        }
    }

    #[test]
    fn select_auto_task_preserves_existing_selection_or_non_task_tab() {
        let missions = vec![cand("t1", "done", false), cand("t2", "running", false)];
        assert_eq!(select_auto_task(&missions, "t1", "task", "all"), None);
        // Missing selection on another tab does not auto-switch
        assert_eq!(
            select_auto_task(&missions, "missing", "settings", "all"),
            None
        );
        // Missing selection on task tab re-selects highest-priority active task
        assert_eq!(
            select_auto_task(&missions, "missing", "task", "all"),
            Some("t2".into())
        );
    }

    #[test]
    fn select_auto_task_prioritizes_active_statuses_and_respects_archived_filter() {
        let missions = vec![
            cand("t_done", "done", false),
            cand("t_arch_run", "running", true),
            cand("t_gate", "waiting_gate", false),
        ];
        assert_eq!(
            select_auto_task(&missions, "", "task", "active"),
            Some("t_gate".into())
        );
        assert_eq!(
            select_auto_task(&missions, "", "task", "archived"),
            Some("t_arch_run".into())
        );

        // Fallback to first matching archive flag, then first overall
        let only_done = vec![cand("t_arch", "done", true), cand("t_act", "done", false)];
        assert_eq!(
            select_auto_task(&only_done, "", "task", "active"),
            Some("t_act".into())
        );
        let only_archived = vec![cand("t_arch", "done", true)];
        assert_eq!(
            select_auto_task(&only_archived, "", "task", "active"),
            Some("t_arch".into())
        );
        assert_eq!(select_auto_task(&[], "", "task", "active"), None);
    }

    #[test]
    fn select_first_pending_gate_task_prefers_waiting_gate_mission_then_open_gates() {
        let missions = vec![
            cand("t1", "running", false),
            cand("t2", "waiting_gate", false),
        ];
        assert_eq!(
            select_first_pending_gate_task(&missions, &[Some("t3".into())]),
            Some("t2".into())
        );

        let no_waiting = vec![cand("t1", "running", false)];
        assert_eq!(
            select_first_pending_gate_task(
                &no_waiting,
                &[None, Some("".into()), Some("t9".into())]
            ),
            Some("t9".into())
        );
        assert_eq!(select_first_pending_gate_task(&no_waiting, &[None]), None);
    }

    #[test]
    fn should_clear_stream_handles_terminal_active_and_turn_in_flight() {
        for status in [
            "done",
            "succeeded",
            "completed",
            "failed",
            "cancelled",
            "canceled",
            "paused",
            "stagnated",
        ] {
            assert!(
                should_clear_stream(status, true),
                "terminal status {status} should always clear stream"
            );
            assert!(should_clear_stream(status, false));
        }

        for status in ["running", "repairing", "verifying"] {
            assert!(!should_clear_stream(status, false));
            assert!(!should_clear_stream(status, true));
        }

        // Non-streaming non-terminal status clears only when turn_in_flight is false
        assert!(should_clear_stream("waiting_gate", false));
        assert!(!should_clear_stream("waiting_gate", true));

        // Empty status does not clear
        assert!(!should_clear_stream("", false));
    }
}
