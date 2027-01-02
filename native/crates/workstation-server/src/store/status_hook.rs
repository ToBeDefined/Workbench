//! 任务状态变更回调槽：将 Supervisor 推送接线从 Store 编排字段中解耦。

use std::sync::Arc;

/// 任务状态变化时的旁路通知（通常接到 Supervisor::publish_task_status）。
pub type StatusChangeHook = Arc<dyn Fn(&str, &str) + Send + Sync>;

/// 可在装配期注入、在仓储路径上触发的状态钩子槽。
#[derive(Clone, Default)]
pub struct StatusHookSlot {
    inner: Arc<parking_lot::Mutex<Option<StatusChangeHook>>>,
}

impl StatusHookSlot {
    pub fn set(&self, hook: StatusChangeHook) {
        *self.inner.lock() = Some(hook);
    }

    pub fn notify(&self, task_id: &str, status: &str) {
        let hook = self.inner.lock().clone();
        if let Some(cb) = hook {
            cb(task_id, status);
        }
    }
}
