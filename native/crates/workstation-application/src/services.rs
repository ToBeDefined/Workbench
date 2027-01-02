mod graph;
mod query;
mod template;
mod tx;

#[cfg(test)]
mod tests;

pub use template::TemplateAppService;

use crate::ports::{Clock, UnitOfWork};
use std::sync::Arc;
use workstation_domain::WorkflowSpec;
use workstation_protocol::WorkflowMutationResponse;

/// 应用层图变更结果：`result` 已 typed，不再透传裸 `serde_json::Value`。
#[derive(Debug)]
pub struct ApplyGraphOutcome {
    pub result: WorkflowMutationResponse,
    pub cancel_child_task_ids: Vec<String>,
    pub should_spawn: bool,
}

pub struct DiffGraphQuery {
    pub task_id: Option<String>,
    pub base_spec: Option<WorkflowSpec>,
    pub target_spec: Option<WorkflowSpec>,
    pub base_graph_version: Option<i64>,
    pub target_graph_version: Option<i64>,
}

pub struct InstanceGraphAppService<U: UnitOfWork> {
    pub uow: Arc<U>,
    pub clock: Arc<dyn Clock>,
}

impl<U: UnitOfWork> Clone for InstanceGraphAppService<U> {
    fn clone(&self) -> Self {
        // 仅递增 Arc；不要求 U: Clone。
        Self {
            uow: Arc::clone(&self.uow),
            clock: Arc::clone(&self.clock),
        }
    }
}

fn truncate_str(s: &str, max: usize) -> String {
    workstation_domain::model::truncate_chars(s, max).to_string()
}
