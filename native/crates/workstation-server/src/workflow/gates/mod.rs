use super::scheduler::finalize_workflow_failed;
use crate::supervisor::LoopCtx;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use workstation_application::ports::TaskPatch;
use workstation_application::workflow_policy::{
    WorkflowGateAction, decide_workflow_gate_resolution,
};
use workstation_domain::{WorkflowNodeSpec, WorkflowSpec};

pub(super) enum GateProcessOutcome {
    Continue,
    AbortRequested,
    TerminatedFailed,
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn process_resolved_gates(
    state: &Arc<LoopCtx>,
    task_id: &str,
    spec: &WorkflowSpec,
    spec_by_id: &HashMap<String, WorkflowNodeSpec>,
    rt: &Arc<crate::supervisor::TaskRuntime>,
    rows: &mut Vec<Value>,
    rows_dirty: &mut bool,
) -> GateProcessOutcome {
    // Consume resolved unconsumed gates via SQL consumed_at IS NULL (no meta keys, no history scans).
    // 经 repos.gates 读取未消费已决议门禁；payload 转 Value 供下游 nodeId 解析。
    let resolved_gates = state
        .store
        .repos
        .gates
        .list_unconsumed_resolved_gates(
            task_id,
            vec![
                "workflow_node_failed".into(),
                "workflow_approval".into(),
                "budget".into(),
            ],
        )
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|(g, ctx)| (g, ctx.into_value()))
        .collect::<Vec<_>>();
    for (g, ctx) in resolved_gates {
        if rt.flags.cancel_requested.load(Ordering::SeqCst)
            || rt.cancel_signal.load(Ordering::SeqCst)
        {
            break;
        }
        match g.kind.as_str() {
            "workflow_node_failed" | "workflow_approval" => {
                let nid = ctx
                    .get("nodeId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let Some(n) = spec_by_id.get(&nid).cloned() else {
                    state
                        .store
                        .repos
                        .gates
                        .mark_gates_consumed(vec![g.id.clone()])
                        .await
                        .ok();
                    continue;
                };
                if *rows_dirty {
                    *rows = state
                        .store
                        .repos
                        .workflows
                        .list_workflow_nodes(task_id)
                        .await
                        .unwrap_or_default()
                        .into_iter()
                        .map(|row| row.to_value())
                        .collect::<Vec<Value>>();
                    *rows_dirty = false;
                }
                let Some(row) = rows
                    .iter()
                    .find(|r| r.get("nodeId").and_then(Value::as_str) == Some(nid.as_str()))
                else {
                    state
                        .store
                        .repos
                        .gates
                        .mark_gates_consumed(vec![g.id.clone()])
                        .await
                        .ok();
                    continue;
                };
                if row.get("status").and_then(Value::as_str) != Some("waiting_gate") {
                    state
                        .store
                        .repos
                        .gates
                        .mark_gates_consumed(vec![g.id.clone()])
                        .await
                        .ok();
                    continue;
                }
                let row_att = row.get("attempt").and_then(Value::as_i64).unwrap_or(0);
                let ctx_att = ctx
                    .get("nodeAttempt")
                    .and_then(Value::as_i64)
                    .unwrap_or(row_att);
                if ctx_att != row_att {
                    state
                        .store
                        .repos
                        .gates
                        .mark_gates_consumed(vec![g.id.clone()])
                        .await
                        .ok();
                    continue;
                }

                let prev = row.get("summary").and_then(Value::as_str).unwrap_or("");
                match decide_workflow_gate_resolution(
                    &g.kind,
                    g.choice.as_deref().unwrap_or(""),
                    &n.title,
                    prev,
                    0.0,
                ) {
                    WorkflowGateAction::ApproveNode => {
                        state
                            .store
                            .repos
                            .workflows
                            .upsert_workflow_node(
                                task_id,
                                &nid,
                                &n.title,
                                &n.kind,
                                "done",
                                None,
                                "人工审批门禁已通过，继续下游",
                                None,
                            )
                            .await
                            .ok();
                        state
                            .store
                            .repos
                            .tasks
                            .upsert_hypothesis(
                                task_id,
                                &format!("wf_{}", nid),
                                &format!("人工审批节点「{}」已获批准", n.title),
                                "supported",
                                "人工审批通过",
                            )
                            .await
                            .ok();
                        state
                            .store
                            .repos
                            .record_task_event(
                                task_id,
                                None,
                                "workflow_node_done",
                                json!({
                                    "nodeId": nid,
                                    "kind": n.kind,
                                    "attempt": row_att,
                                    "approval": true,
                                    "summary": "人工审批门禁已通过"
                                }),
                            )
                            .await
                            .ok();
                        state
                            .store
                            .repos
                            .record_task_event(
                                task_id,
                                None,
                                "workflow_gate_consumed",
                                json!({ "gateId": g.id, "nodeId": nid, "action": "approve" }),
                            )
                            .await
                            .ok();
                        state
                            .store
                            .repos
                            .gates
                            .mark_gates_consumed(vec![g.id.clone()])
                            .await
                            .ok();
                        *rows_dirty = true;
                    }
                    WorkflowGateAction::SkipApprovalNode => {
                        state
                            .store
                            .repos
                            .workflows
                            .upsert_workflow_node(
                                task_id,
                                &nid,
                                &n.title,
                                &n.kind,
                                "skipped",
                                None,
                                "人工知情跳过此审批门禁",
                                None,
                            )
                            .await
                            .ok();
                        state
                            .store
                            .repos
                            .record_task_event(
                                task_id,
                                None,
                                "workflow_gate_consumed",
                                json!({ "gateId": g.id, "nodeId": nid, "action": "skip_node" }),
                            )
                            .await
                            .ok();
                        state
                            .store
                            .repos
                            .gates
                            .mark_gates_consumed(vec![g.id.clone()])
                            .await
                            .ok();
                        *rows_dirty = true;
                    }
                    WorkflowGateAction::RejectApprovalNode {
                        node_summary,
                        workflow_reason,
                    } => {
                        state
                            .store
                            .repos
                            .gates
                            .mark_gates_consumed(vec![g.id.clone()])
                            .await
                            .ok();
                        state
                            .store
                            .repos
                            .workflows
                            .upsert_workflow_node(
                                task_id,
                                &nid,
                                &n.title,
                                &n.kind,
                                "failed",
                                None,
                                &node_summary,
                                None,
                            )
                            .await
                            .ok();
                        finalize_workflow_failed(state, task_id, spec, &nid, &workflow_reason, rt)
                            .await;
                        return GateProcessOutcome::TerminatedFailed;
                    }
                    WorkflowGateAction::RetryFailedNode => {
                        state
                            .store
                            .repos
                            .workflows
                            .upsert_workflow_node(
                                task_id,
                                &nid,
                                &n.title,
                                &n.kind,
                                "pending",
                                None,
                                "人工批准重试此节点",
                                None,
                            )
                            .await
                            .ok();
                        state
                            .store
                            .repos
                            .record_task_event(
                                task_id,
                                None,
                                "workflow_gate_consumed",
                                json!({ "gateId": g.id, "nodeId": nid, "action": "retry_node" }),
                            )
                            .await
                            .ok();
                        state
                            .store
                            .repos
                            .gates
                            .mark_gates_consumed(vec![g.id.clone()])
                            .await
                            .ok();
                        *rows_dirty = true;
                    }
                    WorkflowGateAction::SkipFailedNode => {
                        state
                            .store
                            .repos
                            .workflows
                            .upsert_workflow_node(
                                task_id,
                                &nid,
                                &n.title,
                                &n.kind,
                                "skipped",
                                None,
                                "人工批准跳过此节点继续下游",
                                None,
                            )
                            .await
                            .ok();
                        state
                            .store
                            .repos
                            .record_task_event(
                                task_id,
                                None,
                                "workflow_gate_consumed",
                                json!({ "gateId": g.id, "nodeId": nid, "action": "skip_node" }),
                            )
                            .await
                            .ok();
                        state
                            .store
                            .repos
                            .gates
                            .mark_gates_consumed(vec![g.id.clone()])
                            .await
                            .ok();
                        *rows_dirty = true;
                    }
                    WorkflowGateAction::FailWorkflowFromNode { workflow_reason } => {
                        state
                            .store
                            .repos
                            .gates
                            .mark_gates_consumed(vec![g.id.clone()])
                            .await
                            .ok();
                        state
                            .store
                            .repos
                            .workflows
                            .upsert_workflow_node(
                                task_id,
                                &nid,
                                &n.title,
                                &n.kind,
                                "failed",
                                None,
                                "人工裁决标记失败并终止工作流",
                                None,
                            )
                            .await
                            .ok();
                        finalize_workflow_failed(state, task_id, spec, &nid, &workflow_reason, rt)
                            .await;
                        return GateProcessOutcome::TerminatedFailed;
                    }
                    WorkflowGateAction::AbortWorkflow {
                        record_consumed_event,
                    } => {
                        state
                            .store
                            .repos
                            .gates
                            .mark_gates_consumed(vec![g.id.clone()])
                            .await
                            .ok();
                        if record_consumed_event {
                            state
                                .store
                                .repos
                                .record_task_event(
                                    task_id,
                                    None,
                                    "workflow_gate_consumed",
                                    json!({ "gateId": g.id, "nodeId": nid, "action": "abort" }),
                                )
                                .await
                                .ok();
                        }
                        rt.flags.cancel_requested.store(true, Ordering::SeqCst);
                        rt.set_cancel(true);
                        return GateProcessOutcome::AbortRequested;
                    }
                    _ => continue,
                }
            }
            "budget" => {
                if !ctx
                    .get("workflowBudget")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    state
                        .store
                        .repos
                        .gates
                        .mark_gates_consumed(vec![g.id.clone()])
                        .await
                        .ok();
                    continue;
                }
                let current_b = state
                    .store
                    .repos
                    .tasks
                    .get_task(task_id)
                    .await
                    .ok()
                    .flatten()
                    .and_then(|t| t.budget_usd)
                    .unwrap_or(0.0);
                match decide_workflow_gate_resolution(
                    "budget",
                    g.choice.as_deref().unwrap_or(""),
                    "",
                    "",
                    current_b,
                ) {
                    WorkflowGateAction::IncreaseBudget { next_budget_usd } => {
                        state
                            .store
                            .patch_task(
                                task_id,
                                TaskPatch {
                                    budget_usd: Some(Some(next_budget_usd)),
                                    ..Default::default()
                                },
                            )
                            .await
                            .ok();
                        state
                            .store
                            .repos
                            .gates
                            .mark_gates_consumed(vec![g.id.clone()])
                            .await
                            .ok();
                    }
                    WorkflowGateAction::AbortWorkflow { .. } => {
                        state
                            .store
                            .repos
                            .gates
                            .mark_gates_consumed(vec![g.id.clone()])
                            .await
                            .ok();
                        rt.flags.cancel_requested.store(true, Ordering::SeqCst);
                        rt.set_cancel(true);
                        return GateProcessOutcome::AbortRequested;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    GateProcessOutcome::Continue
}

pub(in crate::workflow) use budget::maybe_open_budget_gate;

mod budget;
