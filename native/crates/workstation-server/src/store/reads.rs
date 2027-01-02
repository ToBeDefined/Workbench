//! 只读快照、meta 与维护类薄门面：经 Store.repos 转发，不直接接线 infrastructure。

use super::Store;
use crate::types::*;
use serde_json::{Value, json};
use workstation_protocol::{
    ArchiveFilter, CapsuleInputs, MissionSnapshot, OverviewSnapshot, WorkflowGraphSnapshot,
    WorkflowNodesSnapshot,
};

impl Store {
    pub async fn get_overview_snapshot(&self, limit: i64) -> RpcResult<OverviewSnapshot> {
        self.get_overview_snapshot_with_filter(limit, ArchiveFilter::ActiveOnly)
            .await
    }

    pub(crate) async fn get_overview_snapshot_with_filter(
        &self,
        limit: i64,
        archive_filter: ArchiveFilter,
    ) -> RpcResult<OverviewSnapshot> {
        self.repos
            .tasks
            .get_overview_snapshot(limit, archive_filter)
            .await
            .map_err(RpcError::from)
    }

    pub(crate) async fn get_mission_snapshot(
        &self,
        task_id: &str,
    ) -> RpcResult<Option<MissionSnapshot>> {
        self.repos
            .tasks
            .get_mission_snapshot(task_id)
            .await
            .map_err(RpcError::from)
    }

    pub async fn get_workflow_graph_snapshot(
        &self,
        task_id: &str,
    ) -> RpcResult<Option<WorkflowGraphSnapshot>> {
        self.repos
            .tasks
            .get_workflow_graph_snapshot(task_id)
            .await
            .map_err(RpcError::from)
    }

    pub(crate) async fn get_workflow_nodes_snapshot(
        &self,
        task_id: &str,
    ) -> RpcResult<WorkflowNodesSnapshot> {
        self.repos
            .tasks
            .get_workflow_nodes_snapshot(task_id)
            .await
            .map_err(RpcError::from)
    }

    pub(crate) async fn get_capsule_inputs(&self, task_id: &str) -> RpcResult<CapsuleInputs> {
        self.repos
            .tasks
            .get_capsule_inputs(task_id)
            .await
            .map_err(RpcError::from)
    }

    pub async fn sweep_storage(&self, max_events_per_task: i64) -> RpcResult<u64> {
        self.repos
            .sweep_storage_and_unlink(max_events_per_task)
            .await
            .map_err(RpcError::from)
    }

    pub async fn db_stats(&self) -> Value {
        self.repos
            .maintenance
            .db_stats()
            .await
            .map(|stats| stats.to_value())
            .unwrap_or_else(|_| json!({}))
    }

    pub async fn meta_get(&self, key: &str) -> Option<String> {
        self.repos.meta.meta_get(key).await.ok().flatten()
    }

    pub async fn meta_set(&self, key: &str, value: &str) -> RpcResult<()> {
        self.repos
            .meta
            .meta_set(key, value)
            .await
            .map_err(RpcError::from)
    }

    pub(crate) async fn list_local_trusted_task_ids(&self) -> Vec<String> {
        self.repos
            .meta
            .list_local_trusted_task_ids()
            .await
            .unwrap_or_default()
    }
}
