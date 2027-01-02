//! 任务 mission 附属物门面：假设/决策/工作单元/验证/胶囊。
use super::Store;
use crate::types::*;
use serde_json::Value;

impl Store {
    pub async fn upsert_hypothesis(
        &self,
        task_id: &str,
        id: &str,
        statement: &str,
        status: &str,
        evidence: &str,
    ) -> RpcResult<()> {
        self.repos
            .tasks
            .upsert_hypothesis(task_id, id, statement, status, evidence)
            .await
            .map_err(RpcError::from)
    }

    pub async fn add_decision(&self, task_id: &str, title: &str, rationale: &str) -> RpcResult<()> {
        self.repos
            .tasks
            .add_decision(task_id, title, rationale)
            .await
            .map_err(RpcError::from)
    }

    pub async fn upsert_work_unit(
        &self,
        task_id: &str,
        id: &str,
        title: &str,
        status: &str,
    ) -> RpcResult<()> {
        self.repos
            .tasks
            .upsert_work_unit(task_id, id, title, status)
            .await
            .map_err(RpcError::from)
    }

    pub(crate) async fn upsert_work_units_batch(
        &self,
        task_id: &str,
        units: Vec<(String, String, String)>,
    ) -> RpcResult<()> {
        self.repos
            .tasks
            .upsert_work_units_batch(task_id, units)
            .await
            .map_err(RpcError::from)
    }

    pub async fn save_verification(&self, v: &VerificationRecord) -> RpcResult<()> {
        self.repos
            .tasks
            .save_verification(v.clone())
            .await
            .map_err(RpcError::from)
    }

    pub async fn list_verifications(
        &self,
        task_id: &str,
        limit: i64,
    ) -> RpcResult<Vec<VerificationRecord>> {
        self.repos
            .tasks
            .list_verifications(task_id, limit)
            .await
            .map_err(RpcError::from)
    }

    pub(crate) async fn list_hypotheses(&self, task_id: &str) -> RpcResult<Vec<HypothesisRecord>> {
        self.repos
            .tasks
            .list_hypotheses(task_id)
            .await
            .map_err(RpcError::from)
    }

    pub async fn list_decisions(&self, task_id: &str) -> RpcResult<Vec<DecisionRecord>> {
        self.repos
            .tasks
            .list_decisions(task_id)
            .await
            .map_err(RpcError::from)
    }

    pub async fn list_work_units(&self, task_id: &str) -> RpcResult<Vec<WorkUnitRecord>> {
        self.repos
            .tasks
            .list_work_units(task_id)
            .await
            .map_err(RpcError::from)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn save_capsule(
        &self,
        task_id: &str,
        from_driver: &str,
        to_driver: &str,
        summary_md: &str,
        est_tokens: i64,
        omitted: i64,
        capsule: &Value,
    ) -> RpcResult<String> {
        self.repos
            .tasks
            .save_capsule(
                task_id,
                from_driver,
                to_driver,
                summary_md,
                est_tokens,
                omitted,
                capsule.into(),
            )
            .await
            .map_err(RpcError::from)
    }
}
