//! Pure DAG mutation planner. Computes a new WorkflowSpec and runtime row writes from a batch of
//! GraphOp commands without performing I/O. Persistence wraps the result in one SQLite transaction
//! guarded by optimistic graph version CAS and an idempotency key.

mod diff;
mod plan_apply;
mod plan_mutate;
#[cfg(test)]
mod tests;

pub use diff::{changed_node_fields, diff_workflow_specs};
pub use plan_apply::plan_apply_spec;
pub use plan_mutate::{NodePatch, plan_graph_mutation};

use crate::{DomainError, WorkflowSpec};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Default)]
pub struct NodeRuntimeInfo {
    pub status: String,
    pub attempt: i64,
    pub summary: String,
    pub child_task_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeRowWrite {
    pub node_id: String,
    pub title: String,
    pub kind: String,
    pub status: String,
    pub summary: String,
    pub attempt: Option<i64>,
    pub mark_removed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedMutation {
    pub next_spec: WorkflowSpec,
    pub node_writes: Vec<NodeRowWrite>,
    pub cancel_gate_node_ids: Vec<String>,
    pub cancel_child_task_ids: Vec<String>,
    pub cancel_running_node_ids: Vec<String>,
    pub rewired_edges: Vec<String>,
    pub warnings: Vec<String>,
    pub parent_should_run: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ApplySpecOptions {
    pub reset_done_ids: Vec<String>,
    pub reset_changed_done: bool,
    pub force_locked: bool,
    pub cancel_node_ids: Vec<String>,
    pub detach_removed: bool,
}

pub(super) fn invalid(msg: impl Into<String>) -> DomainError {
    DomainError::invalid(msg)
}

pub(super) fn dedup(list: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for x in list {
        let t = x.trim().to_string();
        if !t.is_empty() && seen.insert(t.clone()) {
            out.push(t);
        }
    }
    out
}

pub(super) fn pos_of(spec: &WorkflowSpec, id: &str) -> Option<usize> {
    spec.nodes.iter().position(|n| n.id == id)
}

pub(super) fn status_of(states: &HashMap<String, NodeRuntimeInfo>, id: &str) -> String {
    states
        .get(id)
        .map(|s| s.status.as_str())
        .unwrap_or("pending")
        .to_string()
}
