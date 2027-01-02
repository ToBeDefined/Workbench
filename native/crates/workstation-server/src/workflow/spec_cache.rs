use super::loop_runner::ensure_spec_node_rows;
use super::scheduler::sync_plan;
use super::{ParentContext, builtin_workflow_with_verify, validate_dag};
use crate::supervisor::LoopCtx;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use workstation_domain::{TaskStatus, WorkflowNodeSpec, WorkflowSpec};

pub(super) async fn initialize_workflow_run(
    state: &Arc<LoopCtx>,
    task_id: &str,
    base_cwd: &str,
    first_prompt: Option<&str>,
) -> anyhow::Result<
    Option<(
        crate::types::TaskRecord,
        Option<workstation_domain::MobileVerifySpec>,
        WorkflowSpec,
        i64,
    )>,
> {
    let task = state
        .store
        .repos
        .tasks
        .get_task(task_id)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .ok_or_else(|| anyhow::anyhow!("workflow task not found"))?;
    let parent_mobile = state
        .store
        .repos
        .workflows
        .get_task_mobile_spec(task_id)
        .await
        .ok()
        .flatten();

    if state
        .store
        .repos
        .workflows
        .get_workflow_spec(task_id)
        .await
        .ok()
        .flatten()
        .and_then(|s| serde_json::from_str::<WorkflowSpec>(&s).ok())
        .is_none()
    {
        let s = builtin_workflow_with_verify(
            first_prompt.unwrap_or(&task.objective),
            parent_mobile.clone(),
            &task.verify_commands,
        );
        state
            .store
            .repos
            .workflows
            .set_task_workflow_spec(task_id, &serde_json::to_string(&s)?)
            .await
            .ok();
    }

    let initial_spec = load_spec(state, task_id).await.unwrap_or_else(|| {
        builtin_workflow_with_verify(
            &task.objective,
            parent_mobile.clone(),
            &task.verify_commands,
        )
    });
    if let Err(e) = validate_dag(&initial_spec) {
        state
            .store
            .transition_task_status(task_id, TaskStatus::Failed, None)
            .await
            .ok();
        state
            .store
            .repos
            .record_task_event(task_id, None, "workflow_invalid", json!({ "error": e }))
            .await
            .ok();
        return Ok(None);
    }

    // Initialize rows ONLY for nodes that do not yet have a runtime row: never reset done/skipped/waiting_gate.
    ensure_spec_node_rows(state, task_id, &initial_spec).await;
    let rows_sync = state
        .store
        .repos
        .workflows
        .list_workflow_nodes(task_id)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|row| row.to_value())
        .collect::<Vec<Value>>();
    sync_plan(&state.store, task_id, &initial_spec, &rows_sync).await;
    state
        .store
        .transition_task_status(task_id, TaskStatus::Running, None)
        .await
        .ok();
    let initial_gv = state
        .store
        .repos
        .workflows
        .get_workflow_graph_version(task_id)
        .await
        .unwrap_or(1);
    state
        .store
        .repos
        .record_task_event(
            task_id,
            None,
            "workflow_started",
            json!({
                "name": initial_spec.name,
                "nodeCount": initial_spec.nodes.len(),
                "graphVersion": initial_gv,
                "integrationCwd": base_cwd
            }),
        )
        .await
        .ok();
    Ok(Some((task, parent_mobile, initial_spec, initial_gv)))
}

pub(super) async fn refresh_cached_spec(
    state: &Arc<LoopCtx>,
    task_id: &str,
    cached_graph_version: &mut i64,
    cached_spec: &mut WorkflowSpec,
    cached_spec_by_id: &mut HashMap<String, WorkflowNodeSpec>,
) -> bool {
    let cur_gv = state
        .store
        .repos
        .workflows
        .get_workflow_graph_version(task_id)
        .await
        .unwrap_or(1);
    if cur_gv == *cached_graph_version {
        return true;
    }
    let Some(new_spec) = load_spec(state, task_id).await else {
        state
            .store
            .transition_task_status(task_id, TaskStatus::Failed, None)
            .await
            .ok();
        state
            .store
            .repos
            .record_task_event(
                task_id,
                None,
                "task_failed",
                json!({ "error": "工作流 spec 丢失或解析失败" }),
            )
            .await
            .ok();
        return false;
    };
    if let Err(e) = validate_dag(&new_spec) {
        state
            .store
            .transition_task_status(task_id, TaskStatus::Failed, None)
            .await
            .ok();
        state
            .store
            .repos
            .record_task_event(
                task_id,
                None,
                "task_failed",
                json!({ "error": format!("动态图拓扑校验失败: {}", e) }),
            )
            .await
            .ok();
        return false;
    }
    *cached_spec_by_id = new_spec
        .nodes
        .iter()
        .map(|n| (n.id.clone(), n.clone()))
        .collect();
    *cached_spec = new_spec;
    *cached_graph_version = cur_gv;
    true
}

pub(super) fn build_parent_context(
    parent_task_now: Option<&crate::types::TaskRecord>,
    parent_mobile: &Option<workstation_domain::MobileVerifySpec>,
    fallback_objective: &str,
    base_cwd: &str,
) -> ParentContext {
    ParentContext {
        verify_commands: parent_task_now
            .map(|t| t.verify_commands.clone())
            .unwrap_or_default(),
        protected_paths: parent_task_now
            .map(|t| t.protected_paths.clone())
            .unwrap_or_default(),
        autonomy_profile: parent_task_now
            .map(|t| t.autonomy_profile.clone())
            .unwrap_or_else(|| "A2".into()),
        driver_kind: parent_task_now
            .map(|t| t.driver_kind.clone())
            .unwrap_or_else(|| "omp-rpc".into()),
        max_attempts: parent_task_now.map(|t| t.max_attempts).unwrap_or(4),
        mobile: parent_mobile.clone(),
        objective: parent_task_now
            .map(|t| t.objective.clone())
            .unwrap_or_else(|| fallback_objective.to_string()),
        base_cwd: base_cwd.to_string(),
    }
}

async fn load_spec(state: &Arc<LoopCtx>, task_id: &str) -> Option<WorkflowSpec> {
    state
        .store
        .repos
        .workflows
        .get_workflow_spec(task_id)
        .await
        .ok()
        .flatten()
        .and_then(|s| serde_json::from_str::<WorkflowSpec>(&s).ok())
}
