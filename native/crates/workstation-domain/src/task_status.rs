use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeRunState {
    Pending,
    Running,
    Done,
    Skipped,
    Failed,
    Cancelled,
    WaitingGate,
}

impl NodeRunState {
    pub fn from_status(s: &str) -> Self {
        match s {
            "done" => Self::Done,
            "skipped" => Self::Skipped,
            "failed" => Self::Failed,
            "cancelled" | "removed" => Self::Cancelled,
            "running" | "repairing" | "verifying" => Self::Running,
            "waiting_gate" => Self::WaitingGate,
            _ => Self::Pending,
        }
    }

    pub fn is_success_terminal(&self) -> bool {
        matches!(self, Self::Done | Self::Skipped)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LifecycleIntent {
    Running,
    PausedByUser,
    Completed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowFacts {
    pub node_states: BTreeMap<String, NodeRunState>,
    pub active_executing_nodes: usize,
    pub open_gate_count: u32,
    pub cancel_requested: bool,
    pub failure_summary: Option<String>,
    pub lifecycle: LifecycleIntent,
    pub loop_running: bool,
}

impl Default for WorkflowFacts {
    fn default() -> Self {
        Self {
            node_states: BTreeMap::new(),
            active_executing_nodes: 0,
            open_gate_count: 0,
            cancel_requested: false,
            failure_summary: None,
            lifecycle: LifecycleIntent::Running,
            loop_running: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    Ready,
    Running,
    WaitingGate,
    Paused,
    Done,
    Failed,
    Cancelled,
}

impl TaskStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Running => "running",
            Self::WaitingGate => "waiting_gate",
            Self::Paused => "paused",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

pub fn derive_workflow_status(f: &WorkflowFacts) -> TaskStatus {
    if f.cancel_requested {
        return TaskStatus::Cancelled;
    }
    if f.failure_summary.is_some() {
        return TaskStatus::Failed;
    }
    if f.open_gate_count > 0 {
        return TaskStatus::WaitingGate;
    }
    let all_success_terminal =
        !f.node_states.is_empty() && f.node_states.values().all(|s| s.is_success_terminal());
    if all_success_terminal && f.active_executing_nodes == 0 {
        return TaskStatus::Done;
    }
    if f.lifecycle == LifecycleIntent::PausedByUser {
        return TaskStatus::Paused;
    }
    if f.loop_running {
        TaskStatus::Running
    } else {
        TaskStatus::Ready
    }
}

pub fn can_mark_workflow_done(f: &WorkflowFacts) -> bool {
    if f.cancel_requested || f.failure_summary.is_some() || f.open_gate_count > 0 {
        return false;
    }
    !f.node_states.is_empty()
        && f.node_states.values().all(|s| s.is_success_terminal())
        && f.active_executing_nodes == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn states(pairs: &[(&str, NodeRunState)]) -> BTreeMap<String, NodeRunState> {
        pairs.iter().map(|(k, v)| ((*k).to_string(), *v)).collect()
    }

    #[test]
    fn node_run_state_from_status_maps_all_known_and_unknown_values() {
        assert_eq!(NodeRunState::from_status("done"), NodeRunState::Done);
        assert_eq!(NodeRunState::from_status("skipped"), NodeRunState::Skipped);
        assert_eq!(NodeRunState::from_status("failed"), NodeRunState::Failed);
        assert_eq!(
            NodeRunState::from_status("cancelled"),
            NodeRunState::Cancelled
        );
        assert_eq!(
            NodeRunState::from_status("removed"),
            NodeRunState::Cancelled
        );
        assert_eq!(NodeRunState::from_status("running"), NodeRunState::Running);
        assert_eq!(
            NodeRunState::from_status("repairing"),
            NodeRunState::Running
        );
        assert_eq!(
            NodeRunState::from_status("verifying"),
            NodeRunState::Running
        );
        assert_eq!(
            NodeRunState::from_status("waiting_gate"),
            NodeRunState::WaitingGate
        );
        assert_eq!(NodeRunState::from_status("pending"), NodeRunState::Pending);
        assert_eq!(NodeRunState::from_status(""), NodeRunState::Pending);
        assert_eq!(
            NodeRunState::from_status("unexpected"),
            NodeRunState::Pending
        );
    }

    #[test]
    fn node_run_state_is_success_terminal_only_for_done_and_skipped() {
        assert!(NodeRunState::Done.is_success_terminal());
        assert!(NodeRunState::Skipped.is_success_terminal());
        for state in [
            NodeRunState::Pending,
            NodeRunState::Running,
            NodeRunState::Failed,
            NodeRunState::Cancelled,
            NodeRunState::WaitingGate,
        ] {
            assert!(!state.is_success_terminal());
        }
    }

    #[test]
    fn task_status_as_str_matches_protocol_strings() {
        assert_eq!(TaskStatus::Ready.as_str(), "ready");
        assert_eq!(TaskStatus::Running.as_str(), "running");
        assert_eq!(TaskStatus::WaitingGate.as_str(), "waiting_gate");
        assert_eq!(TaskStatus::Paused.as_str(), "paused");
        assert_eq!(TaskStatus::Done.as_str(), "done");
        assert_eq!(TaskStatus::Failed.as_str(), "failed");
        assert_eq!(TaskStatus::Cancelled.as_str(), "cancelled");
    }

    #[test]
    fn derive_workflow_status_respects_full_precedence_order() {
        let all_done = states(&[("a", NodeRunState::Done), ("b", NodeRunState::Skipped)]);

        // 1. cancel_requested beats everything.
        let f = WorkflowFacts {
            node_states: all_done.clone(),
            active_executing_nodes: 0,
            open_gate_count: 2,
            cancel_requested: true,
            failure_summary: Some("boom".into()),
            lifecycle: LifecycleIntent::PausedByUser,
            loop_running: true,
        };
        assert_eq!(derive_workflow_status(&f), TaskStatus::Cancelled);

        // 2. failure_summary beats open_gate_count, all_success_terminal, paused, and loop_running.
        let f = WorkflowFacts {
            cancel_requested: false,
            ..f
        };
        assert_eq!(derive_workflow_status(&f), TaskStatus::Failed);

        // 3. open_gate_count beats all_success_terminal, paused, and loop_running.
        let f = WorkflowFacts {
            failure_summary: None,
            ..f
        };
        assert_eq!(derive_workflow_status(&f), TaskStatus::WaitingGate);

        // 4. all_success_terminal with active_executing_nodes == 0 beats paused and loop_running.
        let f = WorkflowFacts {
            open_gate_count: 0,
            ..f
        };
        assert_eq!(derive_workflow_status(&f), TaskStatus::Done);

        // 4b. active_executing_nodes > 0 blocks Done and falls through to PausedByUser.
        let f_active = WorkflowFacts {
            active_executing_nodes: 1,
            ..f.clone()
        };
        assert_eq!(derive_workflow_status(&f_active), TaskStatus::Paused);

        // 5. PausedByUser beats loop_running == true and loop_running == false.
        let pending = states(&[("a", NodeRunState::Pending)]);
        let f_paused_loop = WorkflowFacts {
            node_states: pending.clone(),
            lifecycle: LifecycleIntent::PausedByUser,
            loop_running: true,
            ..Default::default()
        };
        assert_eq!(derive_workflow_status(&f_paused_loop), TaskStatus::Paused);
        let f_paused_idle = WorkflowFacts {
            loop_running: false,
            ..f_paused_loop
        };
        assert_eq!(derive_workflow_status(&f_paused_idle), TaskStatus::Paused);

        // 6. loop_running == true -> Running; loop_running == false -> Ready.
        let f_running = WorkflowFacts {
            node_states: pending.clone(),
            lifecycle: LifecycleIntent::Running,
            loop_running: true,
            ..Default::default()
        };
        assert_eq!(derive_workflow_status(&f_running), TaskStatus::Running);
        let f_ready = WorkflowFacts {
            lifecycle: LifecycleIntent::Completed,
            loop_running: false,
            ..f_running
        };
        assert_eq!(derive_workflow_status(&f_ready), TaskStatus::Ready);
    }

    #[test]
    fn empty_node_states_never_marks_workflow_done() {
        let f = WorkflowFacts::default();
        assert_eq!(derive_workflow_status(&f), TaskStatus::Running);
        assert!(!can_mark_workflow_done(&f));

        let f_idle = WorkflowFacts {
            loop_running: false,
            ..f
        };
        assert_eq!(derive_workflow_status(&f_idle), TaskStatus::Ready);
        assert!(!can_mark_workflow_done(&f_idle));
    }

    #[test]
    fn can_mark_workflow_done_checks_all_preconditions() {
        let base = WorkflowFacts {
            node_states: states(&[("a", NodeRunState::Done), ("b", NodeRunState::Skipped)]),
            active_executing_nodes: 0,
            open_gate_count: 0,
            cancel_requested: false,
            failure_summary: None,
            lifecycle: LifecycleIntent::PausedByUser,
            loop_running: false,
        };
        assert!(can_mark_workflow_done(&base));

        assert!(!can_mark_workflow_done(&WorkflowFacts {
            cancel_requested: true,
            ..base.clone()
        }));
        assert!(!can_mark_workflow_done(&WorkflowFacts {
            failure_summary: Some("err".into()),
            ..base.clone()
        }));
        assert!(!can_mark_workflow_done(&WorkflowFacts {
            open_gate_count: 1,
            ..base.clone()
        }));
        assert!(!can_mark_workflow_done(&WorkflowFacts {
            active_executing_nodes: 1,
            ..base.clone()
        }));
        assert!(!can_mark_workflow_done(&WorkflowFacts {
            node_states: BTreeMap::new(),
            ..base.clone()
        }));
        for non_terminal in [
            NodeRunState::Pending,
            NodeRunState::Running,
            NodeRunState::Failed,
            NodeRunState::Cancelled,
            NodeRunState::WaitingGate,
        ] {
            assert!(!can_mark_workflow_done(&WorkflowFacts {
                node_states: states(&[("a", NodeRunState::Done), ("b", non_terminal)]),
                ..base.clone()
            }));
        }
    }
}
