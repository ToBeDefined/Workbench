//! 任务循环与生命周期路径的细粒度依赖上下文。
//!
//! 将 spawn/ensure/run_loop 及 workflow executor 从 `Arc<AppState>` 解耦到
//! store/hub/supervisor/config，便于 Port 层消除 AppState 过渡桥。

use crate::ServerConfig;
use crate::hub::Hub;
use crate::store::Store;
use crate::supervisor::Supervisor;
use std::sync::Arc;

/// 循环/生命周期热路径所需的最小依赖集（clone 仅为 Arc 递增）。
#[derive(Clone)]
pub struct LoopCtx {
    pub store: Store,
    pub hub: Arc<Hub>,
    pub supervisor: Arc<Supervisor>,
    pub config: ServerConfig,
}

impl LoopCtx {
    pub fn from_state(state: &crate::AppState) -> Self {
        Self {
            store: state.store.clone(),
            hub: state.hub.clone(),
            supervisor: state.supervisor.clone(),
            config: state.config.clone(),
        }
    }

    pub async fn acceptance_criteria(&self, task_id: &str) -> Vec<String> {
        let wus = self
            .store
            .list_work_units(task_id)
            .await
            .unwrap_or_default();
        wus.into_iter().map(|w| w.title).collect()
    }

    pub async fn max_attempts(&self, store: &Store, task_id: &str) -> Option<i64> {
        store
            .get_task(task_id)
            .await
            .ok()
            .flatten()
            .map(|t| t.max_attempts)
    }
}
