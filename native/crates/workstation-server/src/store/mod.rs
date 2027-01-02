pub use workstation_protocol::{
    ArchiveFilter, CapsuleInputs, LaunchTaskBundle, LaunchWorkflowNodeSeed, MissionSnapshot,
    OverviewSnapshot, RestartRecoverySummary, WorkflowGraphSnapshot, WorkflowNodesSnapshot,
};

use crate::db::Db;
use crate::hub::{Hub, HubEventBroadcaster};
use crate::pool_reset::{SharedPoolResetRunner, noop_pool_reset_runner};
use crate::types::*;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use workstation_application::{EventBroadcaster, NoopTaskStatusPublisher, TaskStatusPublisher};
use workstation_infrastructure::SqliteRepositories;

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::{test_launch_req, test_store};
/// 测试经装配层再导出，避免 `store/tests.rs` 直接触碰 infrastructure allowlist。
#[cfg(test)]
pub(crate) use workstation_infrastructure::extract_input_gate_metadata;

#[derive(Clone)]
pub struct Store {
    pub db: Db,
    /// 直连 infrastructure 仓储；只读/meta/checkpoint/policy/mission/维护类调用方应优先走 repos，避免再叠 Store 薄门面。
    pub repos: Arc<SqliteRepositories>,
    /// 构造期注入的任务状态发布 Port（测试默认 noop）。
    status_publisher: Arc<dyn TaskStatusPublisher>,
    pool_roots_generation: Arc<AtomicU64>,
    /// 池槽位 reset 命令执行器（生产为 verify；测试默认 noop）。
    /// 导入/释放编排见 `crate::pool_reset::{import_pool_slots, release_pool_slot}`。
    pub(crate) pool_reset: SharedPoolResetRunner,
}

impl Store {
    /// 由装配层注入 EventBroadcaster（通常为 HubEventBroadcaster）；Store 不再持有 Hub。
    /// 状态发布默认 noop，生产装配应再链式 `with_status_publisher`。
    pub fn with_broadcaster(db: Db, broadcaster: Arc<dyn EventBroadcaster>) -> Self {
        Self {
            repos: Arc::new(SqliteRepositories::new(db.clone(), broadcaster)),
            db,
            status_publisher: Arc::new(NoopTaskStatusPublisher),
            pool_roots_generation: Arc::new(AtomicU64::new(0)),
            pool_reset: noop_pool_reset_runner(),
        }
    }

    /// 测试与装配便捷入口：瞬时包装 Hub 为 broadcaster，不把 Hub 留在 Store 上。
    pub fn new(db: Db, hub: Arc<Hub>) -> Self {
        Self::with_broadcaster(db, Arc::new(HubEventBroadcaster(hub)))
    }

    /// 覆盖任务状态发布 Port（服务端启动时接入 SupervisorStatusPublisher）。
    pub fn with_status_publisher(mut self, publisher: Arc<dyn TaskStatusPublisher>) -> Self {
        self.status_publisher = publisher;
        self
    }

    /// 覆盖池槽位 reset 执行器（服务端启动时接入 verify 实现）。
    pub fn with_pool_reset_runner(mut self, runner: SharedPoolResetRunner) -> Self {
        self.pool_reset = runner;
        self
    }

    pub fn pool_roots_generation(&self) -> u64 {
        self.pool_roots_generation.load(Ordering::Acquire)
    }

    pub(crate) fn bump_pool_roots_generation(&self) {
        self.pool_roots_generation.fetch_add(1, Ordering::Release);
    }

    /// 经构造期注入的 TaskStatusPublisher 旁路发布任务状态。
    pub(crate) fn notify_status_change(&self, task_id: &str, status: &str) {
        self.status_publisher.publish_task_status(task_id, status);
    }

    /// 纯 DB 恢复：Hub overview 推送与状态发布由装配层在接线后应用。
    pub async fn recover_after_restart(&self) -> RpcResult<RestartRecoverySummary> {
        self.repos
            .recover_after_restart()
            .await
            .map_err(RpcError::from)
    }

    pub fn artifacts_dir(&self) -> PathBuf {
        SqliteRepositories::artifacts_dir(self.db.path())
    }
}

#[allow(dead_code)] // Retained for Guard 4 DomainError downcast contract verification.
pub(crate) fn map_anyhow_err(e: anyhow::Error) -> RpcError {
    if let Some(d) = e.downcast_ref::<workstation_domain::DomainError>() {
        return RpcError::from_domain(d);
    }
    if let Some(a) = e.downcast_ref::<workstation_application::AppError>() {
        return RpcError::from(a.clone());
    }
    let s = e.to_string();
    if let Some((code, msg)) = s.split_once(':') {
        match code {
            "INVALID_INPUT" => return RpcError::invalid(msg),
            "NOT_FOUND" => return RpcError::not_found(msg),
            "GATE_NOT_FOUND" => return RpcError::not_found(msg).with_reason("gate_not_found"),
            "GATE_ALREADY_RESOLVED" => return RpcError::conflict("GATE_ALREADY_RESOLVED", msg),
            "VERSION_CONFLICT" => return RpcError::conflict("VERSION_CONFLICT", msg),
            "WORKSPACE_BUSY" => return RpcError::conflict("WORKSPACE_BUSY", msg),
            _ => {}
        }
    }
    RpcError::internal(s)
}
