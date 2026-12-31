use crate::error::AppError;
use serde_json::Value;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use workstation_domain::planner::{NodeRowWrite, NodeRuntimeInfo};
use workstation_protocol::{EventEnvelope, TemplateInput};

pub trait Clock: Send + Sync {
    fn now_ms(&self) -> i64;
}

pub trait EventBroadcaster: Send + Sync {
    fn broadcast(&self, ev: &EventEnvelope);
}

#[derive(Debug, Clone, PartialEq)]
pub struct TaskHeader {
    pub id: String,
    pub mode: String,
    pub status: String,
    pub objective: String,
    pub graph_version: i64,
}

#[derive(Debug, Clone)]
pub struct OutboxEvent {
    pub task_id: Option<String>,
    pub run_id: Option<String>,
    pub kind: String,
    pub payload: Value,
}

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, AppError>> + Send + 'a>>;

pub trait UnitOfWorkTx {
    fn idempotency_lookup(&mut self, scope: &str, task_id: &str, key: &str) -> Result<Option<String>, AppError>;
    fn idempotency_record(&mut self, scope: &str, task_id: &str, key: &str, response_json: &str, now_ms: i64) -> Result<(), AppError>;

    fn task_header(&mut self, task_id: &str) -> Result<Option<TaskHeader>, AppError>;
    fn load_spec_and_layout(&mut self, task_id: &str) -> Result<(Option<String>, Option<String>), AppError>;
    fn graph_version_spec(&mut self, task_id: &str, graph_version: i64, current_version: i64) -> Result<Option<Value>, AppError>;
    fn runtime_states(&mut self, task_id: &str) -> Result<HashMap<String, NodeRuntimeInfo>, AppError>;

    fn save_graph_spec(&mut self, task_id: &str, spec_json: &str, layout_json: Option<&str>, next_version: i64, now_ms: i64) -> Result<(), AppError>;
    fn write_node_rows(&mut self, task_id: &str, writes: &[NodeRowWrite], now_ms: i64) -> Result<(), AppError>;
    fn cancel_open_gates_for_nodes(&mut self, task_id: &str, node_ids: &[String], now_ms: i64) -> Result<Vec<String>, AppError>;
    fn prune_graph_history(&mut self, task_id: &str, keep_from_version: i64, now_ms: i64) -> Result<(), AppError>;
    fn insert_graph_version(
        &mut self,
        task_id: &str,
        graph_version: i64,
        previous_version: i64,
        spec_json: &str,
        ops_json: &str,
        actor: &str,
        reason: &str,
        idem_key: Option<&str>,
        now_ms: i64,
    ) -> Result<(), AppError>;
    fn revive_task_to_ready(&mut self, task_id: &str) -> Result<(), AppError>;
    fn clear_waiting_gate_if_no_open_gates(&mut self, task_id: &str) -> Result<(), AppError>;
}

pub trait UnitOfWork: Send + Sync {
    fn run<T: Send + 'static>(
        &self,
        work: Box<dyn FnOnce(&mut dyn UnitOfWorkTx, &mut Vec<OutboxEvent>) -> Result<T, AppError> + Send + 'static>,
    ) -> Pin<Box<dyn Future<Output = Result<T, AppError>> + Send>>;
}

pub trait IdempotencyRepository: Send + Sync {
    fn prune_expired(&self, cutoff_ms: i64) -> BoxFuture<'_, u64>;
}

pub trait TemplateGateway: Send + Sync {
    fn create_template(&self, input: TemplateInput) -> BoxFuture<'_, Value>;
    fn save_draft(&self, input: TemplateInput) -> BoxFuture<'_, Value>;
    fn publish_template(&self, input: TemplateInput) -> BoxFuture<'_, Value>;
    fn rollback_template(&self, input: TemplateInput) -> BoxFuture<'_, Value>;
}

pub trait EngineControlPort: Send + Sync {
    fn notify_graph_changed(&self, task_id: &str);
}
