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
