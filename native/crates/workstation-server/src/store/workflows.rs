use super::Store;
use crate::types::*;
use serde_json::Value;

impl Store {
    pub async fn child_runtime_map(
        &self,
        parent_id: &str,
    ) -> std::collections::HashMap<String, (String, i64)> {
        self.workflows
            .child_runtime_map(parent_id)
            .await
            .unwrap_or_default()
    }

    pub async fn set_task_mobile_spec(&self, task_id: &str, spec_json: &str) -> RpcResult<()> {
        self.workflows
            .set_task_mobile_spec(task_id, spec_json)
            .await
            .map_err(RpcError::from)
    }

    pub async fn get_task_mobile_spec(
        &self,
        task_id: &str,
    ) -> Option<crate::mobile::MobileVerifySpec> {
        self.workflows
            .get_task_mobile_spec(task_id)
            .await
            .ok()
            .flatten()
    }

    pub async fn set_task_workflow_spec(&self, task_id: &str, spec_json: &str) -> RpcResult<()> {
        self.workflows
            .set_task_workflow_spec(task_id, spec_json)
            .await
            .map_err(RpcError::from)
    }

    pub async fn get_workflow_spec(&self, task_id: &str) -> Option<Value> {
        self.workflows
            .get_workflow_spec(task_id)
            .await
            .ok()
            .flatten()
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn insert_mobile_run(
        &self,
        id: &str,
        task_id: &str,
        platform: &str,
        device_id: &str,
        status: &str,
        summary: &str,
        evidence: &Value,
    ) -> RpcResult<()> {
        self.workflows
            .insert_mobile_run(
                id,
                task_id,
                platform,
                device_id,
                status,
                summary,
                evidence.clone(),
            )
            .await
            .map_err(RpcError::from)
    }

    pub async fn list_mobile_runs(&self, task_id: Option<String>, limit: i64) -> Vec<Value> {
        self.workflows
            .list_mobile_runs(task_id, limit)
            .await
            .unwrap_or_default()
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_workflow_node(
        &self,
        parent_id: &str,
        node_id: &str,
        title: &str,
        kind: &str,
        status: &str,
        child_task_id: Option<&str>,
        summary: &str,
        attempt: Option<i64>,
    ) -> RpcResult<()> {
        self.workflows
            .upsert_workflow_node(
                parent_id,
                node_id,
                title,
                kind,
                status,
                child_task_id.map(str::to_string),
                summary,
                attempt,
            )
            .await
            .map_err(RpcError::from)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn complete_workflow_node_ok(
        &self,
        parent_id: &str,
        node_id: &str,
        title: &str,
        kind: &str,
        child_task_id: Option<&str>,
        summary: &str,
        attempt: i64,
    ) -> RpcResult<Vec<Value>> {
        self.workflows
            .complete_workflow_node_ok(
                parent_id,
                node_id,
                title,
                kind,
                child_task_id.map(str::to_string),
                summary,
                attempt,
            )
            .await
            .map_err(RpcError::from)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn create_workflow_child_task(
        &self,
        req: &LaunchRequest,
        parent_id: &str,
        node_id: &str,
        node_title: &str,
        node_kind: &str,
        attempt: i64,
        mark_local_trusted: bool,
    ) -> RpcResult<(TaskRecord, bool)> {
        self.workflows
            .create_workflow_child_task(
                req.clone(),
                parent_id,
                node_id,
                node_title,
                node_kind,
                attempt,
                mark_local_trusted,
            )
            .await
            .map_err(RpcError::from)
    }

    pub async fn list_workflow_nodes(&self, parent_id: &str) -> Vec<Value> {
        self.workflows
            .list_workflow_nodes(parent_id)
            .await
            .unwrap_or_default()
    }

    pub async fn list_child_open_gates(&self, parent_id: &str) -> Vec<GateRecord> {
        self.workflows
            .list_child_open_gates(parent_id)
            .await
            .unwrap_or_default()
    }

    pub(crate) async fn sum_child_spent(&self, parent_id: &str) -> f64 {
        self.workflows
            .sum_child_spent(parent_id)
            .await
            .unwrap_or(0.0)
    }

    pub(crate) async fn list_child_paused_tasks(&self, parent_id: &str) -> Vec<String> {
        self.workflows
            .list_child_paused_tasks(parent_id)
            .await
            .unwrap_or_default()
    }

    pub async fn get_workflow_graph_version(&self, task_id: &str) -> i64 {
        self.workflows
            .get_workflow_graph_version(task_id)
            .await
            .unwrap_or(1)
    }

    #[cfg(test)]
    pub(crate) async fn save_workflow_layout(
        &self,
        task_id: &str,
        layout: &Value,
    ) -> RpcResult<i64> {
        self.workflows
            .save_workflow_layout(task_id, layout.clone())
            .await
            .map_err(RpcError::from)
    }

    pub async fn get_workflow_layout_and_origin(
        &self,
        task_id: &str,
    ) -> (Value, Option<String>, Option<i64>) {
        self.workflows
            .get_workflow_layout_and_origin(task_id)
            .await
            .unwrap_or_else(|_| (serde_json::json!({}), None, None))
    }

    pub async fn set_task_workflow_origin_and_layout(
        &self,
        task_id: &str,
        template_id: Option<&str>,
        template_version: Option<i64>,
        layout: Option<&Value>,
    ) -> RpcResult<()> {
        self.workflows
            .set_task_workflow_origin_and_layout(
                task_id,
                template_id.map(str::to_string),
                template_version,
                layout.cloned(),
            )
            .await
            .map_err(RpcError::from)
    }
}

#[cfg(test)]
mod tests {
    use crate::store::{test_launch_req, test_store};
    use serde_json::json;

    #[tokio::test]
    async fn specs_mobile_runs_workflow_nodes_and_layout_round_trip() {
        let (dir, store) = test_store().await;
        let (parent, _) = store
            .create_task(&test_launch_req("workflow parent", dir.path()), "workflow")
            .await
            .unwrap();

        let mobile_spec = json!({
            "platform": "ios",
            "appBundleId": "com.example.app",
            "checks": ["launch"]
        });
        store
            .set_task_mobile_spec(&parent.id, &mobile_spec.to_string())
            .await
            .unwrap();
        let loaded_mobile = store.get_task_mobile_spec(&parent.id).await.unwrap();
        assert_eq!(loaded_mobile.platform, "ios");

        let wf_spec = json!({ "name": "CI", "nodes": [] });
        store
            .set_task_workflow_spec(&parent.id, &wf_spec.to_string())
            .await
            .unwrap();
        assert_eq!(
            store.get_workflow_spec(&parent.id).await.unwrap()["name"],
            "CI"
        );

        store
            .insert_mobile_run(
                "mrun-1",
                &parent.id,
                "ios",
                "sim-1",
                "passed",
                "verified",
                &json!({ "id": "mrun-1", "screenshots": [] }),
            )
            .await
            .unwrap();
        let mruns = store.list_mobile_runs(Some(parent.id.clone()), 10).await;
        assert_eq!(mruns.len(), 1);
        assert_eq!(mruns[0]["id"], "mrun-1");

        store
            .upsert_workflow_node(
                &parent.id,
                "n1",
                "Build",
                "agent",
                "running",
                None,
                "starting",
                Some(1),
            )
            .await
            .unwrap();
        store
            .upsert_workflow_node(
                &parent.id,
                "n1",
                "Build",
                "agent",
                "done",
                None,
                "finished",
                Some(1),
            )
            .await
            .unwrap();
        let nodes = store.list_workflow_nodes(&parent.id).await;
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0]["status"], "done");
        assert_eq!(nodes[0]["summary"], "finished");

        let layout = json!({ "nodes": { "n1": { "x": 10, "y": 20 } } });
        store
            .save_workflow_layout(&parent.id, &layout)
            .await
            .unwrap();
        store
            .set_task_workflow_origin_and_layout(&parent.id, Some("tpl-ci"), Some(2), None)
            .await
            .unwrap();
        let (loaded_layout, tpl_id, tpl_ver) =
            store.get_workflow_layout_and_origin(&parent.id).await;
        assert_eq!(loaded_layout["nodes"]["n1"]["x"], 10);
        assert_eq!(tpl_id.as_deref(), Some("tpl-ci"));
        assert_eq!(tpl_ver, Some(2));
        assert_eq!(store.get_workflow_graph_version(&parent.id).await, 1);
    }

    #[tokio::test]
    async fn child_runtime_map_gates_spent_and_paused_queries_work() {
        let (dir, store) = test_store().await;
        let (parent, _) = store
            .create_task(&test_launch_req("parent", dir.path()), "workflow")
            .await
            .unwrap();

        let mut c1_req = test_launch_req("child 1", dir.path());
        c1_req.parent_task_id = Some(parent.id.clone());
        let (c1, _) = store.create_task(&c1_req, "autonomy").await.unwrap();
        store
            .patch_task(&c1.id, json!({ "status": "paused", "spentUsd": 1.5 }))
            .await
            .unwrap();

        let mut c2_req = test_launch_req("child 2", dir.path());
        c2_req.parent_task_id = Some(parent.id.clone());
        let (c2, _) = store.create_task(&c2_req, "autonomy").await.unwrap();
        store
            .patch_task(&c2.id, json!({ "status": "running", "spentUsd": 2.25 }))
            .await
            .unwrap();
        store
            .create_gate(
                Some(c2.id.clone()),
                "permission",
                "Child gate",
                "Approve",
                "low",
                &json!({}),
                vec![],
                None,
                json!({}),
                None,
            )
            .await
            .unwrap();

        let map = store.child_runtime_map(&parent.id).await;
        assert_eq!(map.get(&c1.id), Some(&("paused".to_string(), 0)));
        assert_eq!(map.get(&c2.id), Some(&("waiting_gate".to_string(), 1)));

        let child_gates = store.list_child_open_gates(&parent.id).await;
        assert_eq!(child_gates.len(), 1);
        assert_eq!(child_gates[0].task_id.as_deref(), Some(c2.id.as_str()));

        let total_spent = store.sum_child_spent(&parent.id).await;
        assert!((total_spent - 3.75).abs() < 1e-6);

        let paused = store.list_child_paused_tasks(&parent.id).await;
        assert_eq!(paused.len(), 2);
    }
}
