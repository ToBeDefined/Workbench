//! 任务状态迁移 / 补丁编排（已迁出 store/）。
//!
//! 持久化走 `store.repos.tasks`；transition 成功后经 Store 注入的
//! TaskStatusPublisher 旁路发布。`patch_task` 不含 status 旁路。

use workstation_application::ports::TaskPatch;
use workstation_domain::TaskStatus;

use crate::store::Store;
use crate::types::*;

impl Store {
    /// 任务状态迁移：持久化走 repos.tasks，成功后经 TaskStatusPublisher 旁路发布。
    pub async fn transition_task_status(
        &self,
        id: &str,
        to: TaskStatus,
        emit_kind: Option<&str>,
    ) -> RpcResult<TaskRecord> {
        let res = self
            .repos
            .tasks
            .transition_task_status(id, to, emit_kind.map(str::to_string))
            .await
            .map_err(RpcError::from)?;
        self.notify_status_change(&res.id, &res.status);
        Ok(res)
    }

    /// 带 typed TaskPatch 的状态迁移；成功后旁路发布任务状态。
    pub async fn transition_task_status_with_patch(
        &self,
        id: &str,
        to: TaskStatus,
        patch: TaskPatch,
        emit_kind: Option<&str>,
    ) -> RpcResult<TaskRecord> {
        let res = self
            .repos
            .tasks
            .transition_task_status_with_patch(id, to, patch, emit_kind.map(str::to_string))
            .await
            .map_err(RpcError::from)?;
        self.notify_status_change(&res.id, &res.status);
        Ok(res)
    }

    /// 元数据补丁：直接转发 repos.tasks（不含 status 旁路；status 只能走 transition_*）。
    pub(crate) async fn patch_task(&self, id: &str, patch: TaskPatch) -> RpcResult<TaskRecord> {
        self.repos
            .tasks
            .patch_task(id, patch)
            .await
            .map_err(RpcError::from)
    }
}
