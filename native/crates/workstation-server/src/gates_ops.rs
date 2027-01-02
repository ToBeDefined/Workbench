//! 门禁创建编排（已迁出 store/）。
//!
//! 持久化走 `store.repos.gates`；若仓储标记需进入 waiting_gate，
//! 经 Store 注入的 TaskStatusPublisher 旁路发布状态。

use serde_json::Value;
use workstation_protocol::CreateGateInput;

use crate::store::Store;
use crate::types::*;

impl Store {
    /// 创建门禁：持久化走 repos.gates，waiting_gate 状态旁路仍经 Store.status_publisher。
    #[allow(clippy::too_many_arguments)]
    pub async fn create_gate(
        &self,
        task_id: Option<String>,
        kind: &str,
        title: &str,
        summary: &str,
        risk_class: &str,
        action: &Value,
        choices: Vec<GateChoice>,
        recommended: Option<String>,
        context: Value,
        idempotency_key: Option<String>,
    ) -> RpcResult<(GateRecord, bool)> {
        let input = CreateGateInput {
            task_id,
            kind: kind.to_string(),
            title: title.to_string(),
            summary: summary.to_string(),
            risk_class: risk_class.to_string(),
            action: action.clone(),
            choices,
            recommended,
            context,
            idempotency_key,
        };
        let (g, deduped, updated_waiting_gate) = self
            .repos
            .gates
            .create_gate(input)
            .await
            .map_err(RpcError::from)?;
        if updated_waiting_gate && let Some(tid) = g.task_id.as_deref() {
            self.notify_status_change(tid, "waiting_gate");
        }
        Ok((g, deduped))
    }
}
