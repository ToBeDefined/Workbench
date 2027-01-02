use super::LoopCtx;
use super::Supervisor;
use crate::types::*;
use serde_json::{Value, json};
use std::sync::Arc;

impl Supervisor {
    pub(crate) async fn cancel_running_workflow_nodes(&self, task_id: &str, node_ids: &[String]) {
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

    pub(crate) async fn mutate_workflow_request(
        self: &Arc<Self>,
        state: &LoopCtx,
        graph: &crate::app_runtime::GraphService,
        req: workstation_protocol::WorkflowMutateRequest,
    ) -> RpcResult<Value> {
        let task_id = req.task_id.clone();
        let actor = workstation_application::ActorContext::from_actor_id(
            req.actor.as_deref().unwrap_or("local-user"),
        );
        let out = graph.mutate(req, &actor).await.map_err(RpcError::from)?;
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
            self.cancel_task(&state.store, &state.hub, cid).await.ok();
        }

        let rt = self.get_or_create_rt(&task_id).await;
        rt.wf_notify.notify_waiters();
        if should_spawn {
            let t = state
                .store
                .repos
                .tasks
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
            self.ensure_loop_running(state, &task_id, None).await.ok();
        }
        let runtime_rows = state
            .store
            .repos
            .workflows
            .list_workflow_nodes(&task_id)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|row| row.to_value())
            .collect::<Vec<Value>>();
        let child_map = state
            .store
            .repos
            .workflows
            .child_runtime_map(&task_id)
            .await
            .unwrap_or_default();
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

    pub(crate) async fn apply_workflow_request(
        self: &Arc<Self>,
        state: &LoopCtx,
        graph: &crate::app_runtime::GraphService,
        cmd: workstation_protocol::ApplyGraphRequest,
    ) -> RpcResult<Value> {
        let task_id = cmd.task_id.clone();
        let start = cmd.start;
        let fallback_spec = Some(cmd.spec.clone());
        let actor = workstation_application::ActorContext::from_actor_id(
            cmd.actor.as_deref().unwrap_or("local-user"),
        );
        let out = graph
            .apply_spec(cmd, &actor)
            .await
            .map_err(RpcError::from)?;
        self.finish_apply_workflow_effects(state, &task_id, start, fallback_spec, out)
            .await
    }

    pub async fn rollback_workflow_request(
        self: &Arc<Self>,
        state: &LoopCtx,
        graph: &crate::app_runtime::GraphService,
        req: workstation_application::WorkflowRollbackRequest,
        actor: &workstation_application::ActorContext,
    ) -> RpcResult<Value> {
        let task_id = req.task_id.clone();
        let start = req.start;
        let out = graph.rollback(req, actor).await.map_err(RpcError::from)?;
        self.finish_apply_workflow_effects(state, &task_id, start, None, out)
            .await
    }

    async fn finish_apply_workflow_effects(
        self: &Arc<Self>,
        state: &LoopCtx,
        task_id: &str,
        start: bool,
        fallback_spec: Option<crate::workflow::WorkflowSpec>,
        out: workstation_application::ApplyGraphOutcome,
    ) -> RpcResult<Value> {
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
        self.cancel_running_workflow_nodes(task_id, &cancel_node_ids)
            .await;
        for cid in &cancel_child_task_ids {
            self.cancel_task(&state.store, &state.hub, cid).await.ok();
        }

        let rt = self.get_or_create_rt(task_id).await;
        rt.wf_notify.notify_waiters();

        let task_now = state
            .store
            .repos
            .tasks
            .get_task(task_id)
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
            .or(fallback_spec)
            .unwrap_or(crate::workflow::WorkflowSpec {
                name: None,
                max_parallel: None,
                graph_version: 0,
                nodes: vec![],
            });
        let preflight = crate::workflow_validate::validate_workflow_spec(
            &preflight_spec,
            &crate::workflow_validate::ValidateContext {
                mode: "instance".into(),
                base_cwd: Some(task_now.effective_cwd.clone()),
                verify_commands: task_now.verify_commands.clone(),
                detected_commands: detected,
                has_parent_mobile: task_now.mode == "workflow"
                    && state
                        .store
                        .repos
                        .workflows
                        .get_task_mobile_spec(task_id)
                        .await
                        .ok()
                        .flatten()
                        .is_some(),
            },
        );

        if start {
            let has_pending = should_start_loop
                || state
                    .store
                    .repos
                    .workflows
                    .list_workflow_nodes(task_id)
                    .await
                    .unwrap_or_default()
                    .iter()
                    .any(|r| r.status == "pending");
            if has_pending {
                if !matches!(
                    task_now.status.as_str(),
                    "running" | "verifying" | "repairing"
                ) {
                    state
                        .store
                        .transition_task_status(
                            task_id,
                            workstation_domain::TaskStatus::Ready,
                            None,
                        )
                        .await
                        .ok();
                }
                self.ensure_loop_running(state, task_id, None).await.ok();
            }
        }

        let runtime_rows = state
            .store
            .repos
            .workflows
            .list_workflow_nodes(task_id)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|row| row.to_value())
            .collect::<Vec<Value>>();
        let child_map = state
            .store
            .repos
            .workflows
            .child_runtime_map(task_id)
            .await
            .unwrap_or_default();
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
