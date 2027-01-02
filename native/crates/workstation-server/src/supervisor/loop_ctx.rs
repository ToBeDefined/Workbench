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
///
/// 热路径优先传递 `&LoopCtx`：`spawn_loop` / `ensure_loop_running` 仅在真正拉起
/// 后台任务时 clone；避免调用方反复 `LoopCtx::from_state(&app_state)`。
#[derive(Clone)]
pub struct LoopCtx {
    pub store: Store,
    pub hub: Arc<Hub>,
    pub supervisor: Arc<Supervisor>,
    pub config: ServerConfig,
}

impl LoopCtx {
    /// 装配/测试边界：从 AppState 一次派生；热路径应继续传递 `&LoopCtx`。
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
            .repos
            .tasks
            .list_work_units(task_id)
            .await
            .unwrap_or_default();
        wus.into_iter().map(|w| w.title).collect()
    }

    /// 读取任务 max_attempts；直接走本上下文 store，无需再传入冗余 Store。
    pub async fn max_attempts(&self, task_id: &str) -> Option<i64> {
        self.store
            .repos
            .tasks
            .get_task(task_id)
            .await
            .ok()
            .flatten()
            .map(|t| t.max_attempts)
    }
}
