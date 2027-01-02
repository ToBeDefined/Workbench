use crate::DomainError;
use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TaskStatus {
    Ready,
    QueuedLease,
    Running,
    Repairing,
    Verifying,
    WaitingGate,
    Paused,
    Stagnated,
    BudgetExhausted,
    Done,
    Failed,
    Cancelled,
}

impl TaskStatus {
    pub const ALL: [TaskStatus; 12] = [
        Self::Ready,
        Self::QueuedLease,
        Self::Running,
        Self::Repairing,
        Self::Verifying,
        Self::WaitingGate,
        Self::Paused,
        Self::Stagnated,
        Self::BudgetExhausted,
        Self::Done,
        Self::Failed,
        Self::Cancelled,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::QueuedLease => "queued_lease",
            Self::Running => "running",
            Self::Repairing => "repairing",
            Self::Verifying => "verifying",
            Self::WaitingGate => "waiting_gate",
            Self::Paused => "paused",
            Self::Stagnated => "stagnated",
            Self::BudgetExhausted => "budget_exhausted",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Result<Self, DomainError> {
        match s {
            "ready" => Ok(Self::Ready),
            "queued_lease" => Ok(Self::QueuedLease),
            "running" => Ok(Self::Running),
            "repairing" => Ok(Self::Repairing),
            "verifying" => Ok(Self::Verifying),
            "waiting_gate" => Ok(Self::WaitingGate),
            "paused" => Ok(Self::Paused),
            "stagnated" => Ok(Self::Stagnated),
            "budget_exhausted" => Ok(Self::BudgetExhausted),
            "done" => Ok(Self::Done),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            other => Err(DomainError::field_invalid(
                "status",
                format!("unknown task status: {other}"),
            )),
        }
    }

    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::Cancelled)
    }

    pub fn is_active(&self) -> bool {
        matches!(
            self,
            Self::QueuedLease
                | Self::Running
                | Self::Repairing
                | Self::Verifying
                | Self::WaitingGate
        )
    }

    pub fn clears_active_run_id(&self) -> bool {
        matches!(
            self,
            Self::Cancelled
                | Self::Done
                | Self::Failed
                | Self::Paused
                | Self::Stagnated
                | Self::BudgetExhausted
        )
    }
}

impl FromStr for TaskStatus {
    type Err = DomainError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl fmt::Display for TaskStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Explicit state machine transition table for all 12 runtime `TaskStatus` states.
///
/// Self-transitions (`from == to`) are idempotent no-ops and always permitted.
/// Terminal states (`Done`, `Failed`, `Cancelled`) cannot jump directly into
/// active execution states (`Running`, `Repairing`, `Verifying`, etc.) — they
/// must be reactivated through `Ready` first (e.g. via retry, follow-up prompt,
/// workflow mutation, or driver handoff).
pub fn can_transition_task_status(from: TaskStatus, to: TaskStatus) -> bool {
    if from == to {
        return true;
    }
    use TaskStatus::*;
    match from {
        Ready => matches!(
            to,
            QueuedLease
                | Running
                | Repairing
                | WaitingGate
                | Paused
                | Stagnated
                | BudgetExhausted
                | Failed
                | Cancelled
        ),
        QueuedLease => matches!(to, Ready | Paused | Stagnated | Failed | Cancelled),
        Running => matches!(
            to,
            Ready
                | Repairing
                | Verifying
                | WaitingGate
                | Paused
                | Stagnated
                | BudgetExhausted
                | Done
                | Failed
                | Cancelled
        ),
        Repairing => matches!(
            to,
            Ready
                | Running
                | Verifying
                | WaitingGate
                | Paused
                | Stagnated
                | BudgetExhausted
                | Failed
                | Cancelled
        ),
        Verifying => matches!(
            to,
            Ready
                | Repairing
                | WaitingGate
                | Paused
                | Stagnated
                | BudgetExhausted
                | Done
                | Failed
                | Cancelled
        ),
        WaitingGate => matches!(
            to,
            Ready
                | Running
                | Repairing
                | Verifying
                | Paused
                | Stagnated
                | Done
                | Failed
                | Cancelled
        ),
        Paused => matches!(to, Ready | WaitingGate | Cancelled),
        Stagnated => matches!(to, Ready | WaitingGate | Paused | Failed | Cancelled),
        BudgetExhausted => matches!(to, Ready | Paused | Failed | Cancelled),
        Done => matches!(to, Ready),
        Failed => matches!(to, Ready | Cancelled),
        Cancelled => matches!(to, Ready),
    }
}

pub fn validate_task_status_transition(
    from: TaskStatus,
    to: TaskStatus,
) -> Result<TaskStatus, DomainError> {
    if can_transition_task_status(from, to) {
        Ok(to)
    } else {
        Err(DomainError::InvalidTransition {
            from: from.as_str().to_string(),
            to: to.as_str().to_string(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SingleTaskFacts {
    pub cancel_requested: bool,
    pub failed: bool,
    pub verified_done: bool,
    pub waiting_gate: bool,
    pub paused: bool,
    pub stagnated: bool,
    pub budget_exhausted: bool,
    pub verifying: bool,
    pub queued_lease: bool,
    pub attempt: i64,
    pub loop_running: bool,
}

pub fn derive_single_task_status(f: &SingleTaskFacts) -> TaskStatus {
    if f.cancel_requested {
        return TaskStatus::Cancelled;
    }
    if f.failed {
        return TaskStatus::Failed;
    }
    if f.verified_done {
        return TaskStatus::Done;
    }
    if f.waiting_gate {
        return TaskStatus::WaitingGate;
    }
    if f.paused {
        return TaskStatus::Paused;
    }
    if f.stagnated {
        return TaskStatus::Stagnated;
    }
    if f.budget_exhausted {
        return TaskStatus::BudgetExhausted;
    }
    if f.verifying {
        return TaskStatus::Verifying;
    }
    if f.queued_lease {
        return TaskStatus::QueuedLease;
    }
    if f.loop_running {
        if f.attempt > 1 {
            TaskStatus::Repairing
        } else {
            TaskStatus::Running
        }
    } else {
        TaskStatus::Ready
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskStatusFacts {
    Workflow(WorkflowFacts),
    SingleTask(SingleTaskFacts),
}

pub fn derive_task_status(facts: &TaskStatusFacts) -> TaskStatus {
    match facts {
        TaskStatusFacts::Workflow(wf) => derive_workflow_status(wf),
        TaskStatusFacts::SingleTask(st) => derive_single_task_status(st),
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
        assert_eq!(TaskStatus::QueuedLease.as_str(), "queued_lease");
        assert_eq!(TaskStatus::Running.as_str(), "running");
        assert_eq!(TaskStatus::Repairing.as_str(), "repairing");
        assert_eq!(TaskStatus::Verifying.as_str(), "verifying");
        assert_eq!(TaskStatus::WaitingGate.as_str(), "waiting_gate");
        assert_eq!(TaskStatus::Paused.as_str(), "paused");
        assert_eq!(TaskStatus::Stagnated.as_str(), "stagnated");
        assert_eq!(TaskStatus::BudgetExhausted.as_str(), "budget_exhausted");
        assert_eq!(TaskStatus::Done.as_str(), "done");
        assert_eq!(TaskStatus::Failed.as_str(), "failed");
        assert_eq!(TaskStatus::Cancelled.as_str(), "cancelled");

        for st in TaskStatus::ALL {
            assert_eq!(TaskStatus::parse(st.as_str()).unwrap(), st);
            assert_eq!(st.to_string().parse::<TaskStatus>().unwrap(), st);
        }
        assert!(matches!(
            TaskStatus::parse("bogus"),
            Err(DomainError::InvalidInput { field: Some(f), .. }) if f == "status"
        ));
    }

    #[test]
    fn task_status_classification_helpers_cover_all_12_states() {
        for st in TaskStatus::ALL {
            let expected_terminal = matches!(
                st,
                TaskStatus::Done | TaskStatus::Failed | TaskStatus::Cancelled
            );
            assert_eq!(st.is_terminal(), expected_terminal, "{st:?}");

            let expected_active = matches!(
                st,
                TaskStatus::QueuedLease
                    | TaskStatus::Running
                    | TaskStatus::Repairing
                    | TaskStatus::Verifying
                    | TaskStatus::WaitingGate
            );
            assert_eq!(st.is_active(), expected_active, "{st:?}");

            let expected_clears_run = matches!(
                st,
                TaskStatus::Cancelled
                    | TaskStatus::Done
                    | TaskStatus::Failed
                    | TaskStatus::Paused
                    | TaskStatus::Stagnated
                    | TaskStatus::BudgetExhausted
            );
            assert_eq!(st.clears_active_run_id(), expected_clears_run, "{st:?}");
        }
    }

    #[test]
    fn transition_matrix_verifies_every_allowed_and_rejected_pair() {
        use TaskStatus::*;
        let allowed_non_self: &[(TaskStatus, &[TaskStatus])] = &[
            (
                Ready,
                &[
                    QueuedLease,
                    Running,
                    Repairing,
                    WaitingGate,
                    Paused,
                    Stagnated,
                    BudgetExhausted,
                    Failed,
                    Cancelled,
                ],
            ),
            (QueuedLease, &[Ready, Paused, Stagnated, Failed, Cancelled]),
            (
                Running,
                &[
                    Ready,
                    Repairing,
                    Verifying,
                    WaitingGate,
                    Paused,
                    Stagnated,
                    BudgetExhausted,
                    Done,
                    Failed,
                    Cancelled,
                ],
            ),
            (
                Repairing,
                &[
                    Ready,
                    Running,
                    Verifying,
                    WaitingGate,
                    Paused,
                    Stagnated,
                    BudgetExhausted,
                    Failed,
                    Cancelled,
                ],
            ),
            (
                Verifying,
                &[
                    Ready,
                    Repairing,
                    WaitingGate,
                    Paused,
                    Stagnated,
                    BudgetExhausted,
                    Done,
                    Failed,
                    Cancelled,
                ],
            ),
            (
                WaitingGate,
                &[
                    Ready, Running, Repairing, Verifying, Paused, Stagnated, Done, Failed,
                    Cancelled,
                ],
            ),
            (Paused, &[Ready, WaitingGate, Cancelled]),
            (Stagnated, &[Ready, WaitingGate, Paused, Failed, Cancelled]),
            (BudgetExhausted, &[Ready, Paused, Failed, Cancelled]),
            (Done, &[Ready]),
            (Failed, &[Ready, Cancelled]),
            (Cancelled, &[Ready]),
        ];

        assert_eq!(allowed_non_self.len(), TaskStatus::ALL.len());
        let mut checked = 0usize;
        for &(from, targets) in allowed_non_self {
            for to in TaskStatus::ALL {
                checked += 1;
                let expected = from == to || targets.contains(&to);
                assert_eq!(
                    can_transition_task_status(from, to),
                    expected,
                    "transition {from} -> {to}"
                );
                let res = validate_task_status_transition(from, to);
                if expected {
                    assert_eq!(res, Ok(to), "expected Ok for {from} -> {to}");
                } else {
                    assert_eq!(
                        res,
                        Err(DomainError::InvalidTransition {
                            from: from.as_str().to_string(),
                            to: to.as_str().to_string(),
                        }),
                        "expected InvalidTransition for {from} -> {to}"
                    );
                }
            }
        }
        assert_eq!(checked, 144);
    }

    #[test]
    fn derive_single_task_and_unified_status_respect_precedence() {
        let f = SingleTaskFacts {
            cancel_requested: true,
            failed: true,
            verified_done: true,
            waiting_gate: true,
            paused: true,
            stagnated: true,
            budget_exhausted: true,
            verifying: true,
            queued_lease: true,
            attempt: 3,
            loop_running: true,
        };
        assert_eq!(
            derive_task_status(&TaskStatusFacts::SingleTask(f)),
            TaskStatus::Cancelled
        );

        let f = SingleTaskFacts {
            cancel_requested: false,
            ..f
        };
        assert_eq!(derive_single_task_status(&f), TaskStatus::Failed);

        let f = SingleTaskFacts { failed: false, ..f };
        assert_eq!(derive_single_task_status(&f), TaskStatus::Done);

        let f = SingleTaskFacts {
            verified_done: false,
            ..f
        };
        assert_eq!(derive_single_task_status(&f), TaskStatus::WaitingGate);

        let f = SingleTaskFacts {
            waiting_gate: false,
            ..f
        };
        assert_eq!(derive_single_task_status(&f), TaskStatus::Paused);

        let f = SingleTaskFacts { paused: false, ..f };
        assert_eq!(derive_single_task_status(&f), TaskStatus::Stagnated);

        let f = SingleTaskFacts {
            stagnated: false,
            ..f
        };
        assert_eq!(derive_single_task_status(&f), TaskStatus::BudgetExhausted);

        let f = SingleTaskFacts {
            budget_exhausted: false,
            ..f
        };
        assert_eq!(derive_single_task_status(&f), TaskStatus::Verifying);

        let f = SingleTaskFacts {
            verifying: false,
            ..f
        };
        assert_eq!(derive_single_task_status(&f), TaskStatus::QueuedLease);

        let f = SingleTaskFacts {
            queued_lease: false,
            ..f
        };
        assert_eq!(derive_single_task_status(&f), TaskStatus::Repairing);

        let f = SingleTaskFacts { attempt: 1, ..f };
        assert_eq!(derive_single_task_status(&f), TaskStatus::Running);

        let f = SingleTaskFacts {
            loop_running: false,
            ..f
        };
        assert_eq!(derive_single_task_status(&f), TaskStatus::Ready);

        // Unified entry point delegates workflow facts identically.
        let wf = WorkflowFacts {
            open_gate_count: 1,
            ..Default::default()
        };
        assert_eq!(
            derive_task_status(&TaskStatusFacts::Workflow(wf)),
            TaskStatus::WaitingGate
        );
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
