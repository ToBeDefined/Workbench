use super::Supervisor;
use crate::AppState;
use crate::types::*;
use serde_json::{Value, json};
use std::sync::Arc;

impl Supervisor {
    pub async fn cancel_running_workflow_nodes(&self, task_id: &str, node_ids: &[String]) {
        if node_ids.is_empty() {
            return;
        }
        let rt = self.get_or_create_rt(task_id).await;
        {
            let map = rt.node_cancels.lock();
            for nid in node_ids {
                if let Some(tx) = map.get(nid) {
                    let _ = tx.send(true);
                }
            }
        }
        rt.wf_notify.notify_waiters();
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn apply_workflow_mutation(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        task_id: &str,
        expected_graph_version: Option<i64>,
        idempotency_key: Option<String>,
        actor: &str,
        reason: &str,
        ops: Vec<crate::workflow_edit::GraphOp>,
    ) -> RpcResult<Value> {
        self.mutate_workflow_request(
            state,
            workstation_protocol::WorkflowMutateRequest {
                task_id: task_id.to_string(),
                ops,
                expected_graph_version,
                idempotency_key,
                actor: Some(actor.to_string()),
                reason: Some(reason.to_string()),
            },
        )
        .await
    }

    pub async fn mutate_workflow_request(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        req: workstation_protocol::WorkflowMutateRequest,
    ) -> RpcResult<Value> {
        let task_id = req.task_id.clone();
        let actor = workstation_application::ActorContext::from_actor_id(
            req.actor.as_deref().unwrap_or("local-user"),
        );
        let svc = crate::app_runtime::graph_app_service(state);
        let out = svc.mutate(req, &actor).await.map_err(RpcError::from)?;
        let mut res = out.result;
        let cancel_child_task_ids = out.cancel_child_task_ids;
        let should_spawn = out.should_spawn;

        let cancel_node_ids: Vec<String> = res
            .get("cancelRunningNodeIds")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(|s| s.to_string())
                    .collect()
            })
            .unwrap_or_default();
        self.cancel_running_workflow_nodes(&task_id, &cancel_node_ids)
            .await;
        for cid in &cancel_child_task_ids {
            self.cancel_task(state, cid).await.ok();
        }

        let rt = self.get_or_create_rt(&task_id).await;
        rt.wf_notify.notify_waiters();
        if should_spawn {
            let t = state
                .store
                .get_task(&task_id)
                .await?
                .map(|t| t.status)
                .unwrap_or_default();
            if !matches!(t.as_str(), "running" | "verifying" | "repairing") {
                state
                    .store
                    .transition_task_status(&task_id, workstation_domain::TaskStatus::Ready, None)
                    .await
                    .ok();
            }
            self.ensure_loop_running(state.clone(), &task_id, None)
                .await
                .ok();
        }
        let runtime_rows = state.store.list_workflow_nodes(&task_id).await;
        let child_map = state.store.child_runtime_map(&task_id).await;
        let merged_nodes = res
            .get("spec")
            .cloned()
            .and_then(|sv| serde_json::from_value::<crate::workflow::WorkflowSpec>(sv).ok())
            .map(|sp| {
                crate::workflow::merge_workflow_nodes_with_children(&sp, &runtime_rows, &child_map)
            })
            .unwrap_or(runtime_rows);
        if let Some(obj) = res.as_object_mut() {
            obj.insert("nodes".into(), Value::Array(merged_nodes));
        }
        state.hub.publish_push("overview", json!({ "reason": "workflow_graph_mutated", "taskId": task_id, "graphVersion": res.get("graphVersion") }));
        Ok(res)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn apply_workflow_spec(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        task_id: &str,
        expected_graph_version: Option<i64>,
        idempotency_key: Option<String>,
        actor: &str,
        reason: &str,
        target_spec: crate::workflow::WorkflowSpec,
        layout: Option<Value>,
        opts: crate::workflow_edit::ApplySpecOptions,
        start: bool,
    ) -> RpcResult<Value> {
        self.apply_workflow_request(
            state,
            workstation_protocol::ApplyGraphRequest {
                task_id: task_id.to_string(),
                spec: target_spec,
                expected_graph_version,
                idempotency_key,
                actor: Some(actor.to_string()),
                reason: Some(reason.to_string()),
                layout,
                start,
                reset_done_node_ids: opts.reset_done_ids,
                reset_changed_done: opts.reset_changed_done,
                force_locked: opts.force_locked,
                cancel_node_ids: opts.cancel_node_ids,
                detach_removed: opts.detach_removed,
            },
        )
        .await
    }

    pub async fn apply_workflow_request(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        cmd: workstation_protocol::ApplyGraphRequest,
    ) -> RpcResult<Value> {
        let task_id = cmd.task_id.clone();
        let start = cmd.start;
        let fallback_spec = cmd.spec.clone();
        let actor = workstation_application::ActorContext::from_actor_id(
            cmd.actor.as_deref().unwrap_or("local-user"),
        );
        let svc = crate::app_runtime::graph_app_service(state);
        let out = svc.apply_spec(cmd, &actor).await.map_err(RpcError::from)?;
        let mut res = out.result;
        let cancel_child_task_ids = out.cancel_child_task_ids;
        let should_start_loop = out.should_spawn;

        let cancel_node_ids: Vec<String> = res
            .get("cancelRunningNodeIds")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(|s| s.to_string())
                    .collect()
            })
            .unwrap_or_default();
        self.cancel_running_workflow_nodes(&task_id, &cancel_node_ids)
            .await;
        for cid in &cancel_child_task_ids {
            self.cancel_task(state, cid).await.ok();
        }

        let rt = self.get_or_create_rt(&task_id).await;
        rt.wf_notify.notify_waiters();

        let task_now = state
            .store
            .get_task(&task_id)
            .await?
            .ok_or_else(|| RpcError::not_found("task not found"))?;
        let detected = crate::verify::detect_verify_commands_async(std::path::Path::new(
            &task_now.effective_cwd,
        ))
        .await;
        let preflight_spec = res
            .get("spec")
            .cloned()
            .and_then(|v| serde_json::from_value::<crate::workflow::WorkflowSpec>(v).ok())
            .unwrap_or(fallback_spec);
        let preflight = crate::workflow_validate::validate_workflow_spec(
            &preflight_spec,
            &crate::workflow_validate::ValidateContext {
                mode: "instance".into(),
                base_cwd: Some(task_now.effective_cwd.clone()),
                verify_commands: task_now.verify_commands.clone(),
                detected_commands: detected,
                has_parent_mobile: task_now.mode == "workflow"
                    && state.store.get_task_mobile_spec(&task_id).await.is_some(),
            },
        );

        if start {
            let has_pending = should_start_loop
                || state
                    .store
                    .list_workflow_nodes(&task_id)
                    .await
                    .iter()
                    .any(|r| r.get("status").and_then(Value::as_str) == Some("pending"));
            if has_pending {
                if !matches!(
                    task_now.status.as_str(),
                    "running" | "verifying" | "repairing"
                ) {
                    state
                        .store
                        .transition_task_status(
                            &task_id,
                            workstation_domain::TaskStatus::Ready,
                            None,
                        )
                        .await
                        .ok();
                }
                self.ensure_loop_running(state.clone(), &task_id, None)
                    .await
                    .ok();
            }
        }

        let runtime_rows = state.store.list_workflow_nodes(&task_id).await;
        let child_map = state.store.child_runtime_map(&task_id).await;
        let merged_nodes = res
            .get("spec")
            .cloned()
            .and_then(|sv| serde_json::from_value::<crate::workflow::WorkflowSpec>(sv).ok())
            .map(|sp| {
                crate::workflow::merge_workflow_nodes_with_children(&sp, &runtime_rows, &child_map)
            })
            .unwrap_or(runtime_rows);
        if let Some(obj) = res.as_object_mut() {
            obj.insert("nodes".into(), Value::Array(merged_nodes));
            obj.insert(
                "preflight".into(),
                serde_json::to_value(&preflight).unwrap_or(Value::Null),
            );
        }
        state.hub.publish_push("overview", json!({ "reason": "workflow_graph_mutated", "taskId": task_id, "graphVersion": res.get("graphVersion") }));
        Ok(res)
    }
}
