use super::executor::{
    CANCEL_MIRROR_WAKEUPS, NodeExecutionRequest, NodeOutcome, ParentContext, WorkflowNodeExecutor,
    resolve_node_cwd,
};
use crate::AppState;
use crate::types::{GateChoice, truncate_chars};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::mpsc;
use workstation_application::workflow_policy::{
    NodeFailureDecision, build_plan_work_units, decide_node_failure_policy, interpolate_text,
    is_node_ready_to_schedule, should_mark_workflow_done,
};
use workstation_domain::{TaskStatus, WorkflowNodeSpec, WorkflowSpec};

pub(super) struct RunningNode {
    pub target_cwd: String,
}

pub(super) enum DrainOutcome {
    Continue,
    TerminatedFailed,
}

pub(super) enum CompletionCheck {
    Completed,
    NeedsReloop,
    InProgress,
}

enum FailureOutcome {
    Handled,
    TerminateWorkflow(String),
}

pub(super) async fn sync_plan(
    store: &crate::store::Store,
    parent_id: &str,
    spec: &WorkflowSpec,
    rows: &[Value],
) {
    let units = build_plan_work_units(spec, rows);
    store.upsert_work_units_batch(parent_id, units).await.ok();
}

pub(super) async fn handle_workflow_cancellation(
    state: &Arc<AppState>,
    task_id: &str,
    rt: &Arc<crate::supervisor::TaskRuntime>,
) {
    rt.set_cancel(true);
    for r in state.store.list_workflow_nodes(task_id).await.iter() {
        if r.get("status").and_then(Value::as_str) == Some("running") {
            if let Some(cid) = r.get("childTaskId").and_then(Value::as_str) {
                state.supervisor.cancel_task(state, cid).await.ok();
            }
            let nid = r.get("nodeId").and_then(Value::as_str).unwrap_or("");
            let nt = r.get("title").and_then(Value::as_str).unwrap_or(nid);
            let nk = r.get("kind").and_then(Value::as_str).unwrap_or("agent");
            if !nid.is_empty() {
                state
                    .store
                    .upsert_workflow_node(
                        task_id,
                        nid,
                        nt,
                        nk,
                        "cancelled",
                        None,
                        "工作流已取消",
                        None,
                    )
                    .await
                    .ok();
            }
        }
    }
    state
        .store
        .cancel_open_workflow_gates(task_id, "工作流已取消")
        .await
        .ok();
    state
        .store
        .transition_task_status(task_id, TaskStatus::Cancelled, Some("task_cancelled"))
        .await
        .ok();
    state.hub.publish_push(
        "overview",
        json!({ "reason": "task_cancelled", "taskId": task_id }),
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn drain_and_apply_outcomes(
    state: &Arc<AppState>,
    task_id: &str,
    spec: &WorkflowSpec,
    spec_by_id: &HashMap<String, WorkflowNodeSpec>,
    rt: &Arc<crate::supervisor::TaskRuntime>,
    running: &mut HashMap<String, RunningNode>,
    pending_outcome: &mut Option<NodeOutcome>,
    out_rx: &mut mpsc::UnboundedReceiver<NodeOutcome>,
    rows: &mut Vec<Value>,
    rows_dirty: &mut bool,
) -> DrainOutcome {
    // Drain node outcomes; ignore stale outcomes (node retried, cancelled or removed meanwhile).
    let mut outcomes = Vec::new();
    if let Some(first) = pending_outcome.take() {
        outcomes.push(first);
    }
    while let Ok(out) = out_rx.try_recv() {
        outcomes.push(out);
    }
    for out in outcomes {
        running.remove(&out.node_id);
        rt.node_cancels.lock().remove(&out.node_id);
        let Some(node) = spec_by_id.get(&out.node_id) else {
            continue;
        };
        if *rows_dirty {
            *rows = state.store.list_workflow_nodes(task_id).await;
            *rows_dirty = false;
        }
        let cur_row = rows
            .iter()
            .find(|r| r.get("nodeId").and_then(Value::as_str) == Some(out.node_id.as_str()));
        let (cur_st, cur_att) = cur_row
            .as_ref()
            .map(|r| {
                (
                    r.get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    r.get("attempt").and_then(Value::as_i64).unwrap_or(0),
                )
            })
            .unwrap_or_default();
        if cur_st != "running" || cur_att != out.attempt {
            state
                .store
                .append_event(
                    Some(task_id.to_string()),
                    None,
                    "workflow_stale_outcome_ignored",
                    json!({
                        "nodeId": out.node_id,
                        "outcomeAttempt": out.attempt,
                        "currentStatus": cur_st,
                        "currentAttempt": cur_att
                    }),
                )
                .await
                .ok();
            continue;
        }

        let mut updated_rows: Option<Vec<Value>> = None;
        if out.cancelled {
            state
                .store
                .upsert_workflow_node(
                    task_id,
                    &out.node_id,
                    &node.title,
                    &node.kind,
                    "cancelled",
                    out.child_task_id.as_deref(),
                    &out.summary,
                    None,
                )
                .await
                .ok();
            state
                .store
                .append_event(
                    Some(task_id.to_string()),
                    None,
                    "workflow_node_cancelled",
                    json!({ "nodeId": out.node_id, "summary": out.summary }),
                )
                .await
                .ok();
        } else if out.ok {
            if let Ok(r) = state
                .store
                .complete_workflow_node_ok(
                    task_id,
                    &out.node_id,
                    &node.title,
                    &node.kind,
                    out.child_task_id.as_deref(),
                    &out.summary,
                    out.attempt,
                )
                .await
            {
                updated_rows = Some(r);
            }
        } else {
            state
                .store
                .upsert_hypothesis(
                    task_id,
                    &format!("wf_{}", out.node_id),
                    &format!("工作流节点「{}」本轮尝试可达成", node.title),
                    "rejected",
                    &out.summary,
                )
                .await
                .ok();
            state
                .store
                .append_event(
                    Some(task_id.to_string()),
                    None,
                    "workflow_node_failed",
                    json!({
                        "nodeId": out.node_id,
                        "infraBusy": out.infra_busy,
                        "attempt": out.attempt,
                        "summary": out.summary
                    }),
                )
                .await
                .ok();
            match apply_node_failure_policy(
                state,
                task_id,
                node,
                out.attempt,
                out.child_task_id.as_deref(),
                &out.summary,
                out.infra_busy,
            )
            .await
            {
                FailureOutcome::Handled => {}
                FailureOutcome::TerminateWorkflow(reason) => {
                    finalize_workflow_failed(state, task_id, spec, &node.id, &reason, rt).await;
                    return DrainOutcome::TerminatedFailed;
                }
            }
        }
        *rows = match updated_rows {
            Some(r) => r,
            None => state.store.list_workflow_nodes(task_id).await,
        };
        *rows_dirty = false;
        sync_plan(&state.store, task_id, spec, rows).await;
        state.hub.publish_push(
            "overview",
            json!({ "reason": "workflow_progress", "taskId": task_id }),
        );
    }
    DrainOutcome::Continue
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn schedule_ready_nodes(
    state: &Arc<AppState>,
    task_id: &str,
    spec: &WorkflowSpec,
    rt: &Arc<crate::supervisor::TaskRuntime>,
    executor: &Arc<dyn WorkflowNodeExecutor>,
    out_tx: &mpsc::UnboundedSender<NodeOutcome>,
    base_cwd: &str,
    pctx: &ParentContext,
    max_parallel: usize,
    rows: &[Value],
    rows_dirty: &mut bool,
    status_map: &mut HashMap<String, (String, i64)>,
    running: &mut HashMap<String, RunningNode>,
    directives_md: &str,
    queued_attachments: &[crate::types::PromptAttachment],
    queued_steer_ids: &[String],
    delivered_steer_ids: &mut Vec<String>,
) -> bool {
    let mut created_open_gate = false;
    for n in &spec.nodes {
        if !is_node_ready_to_schedule(n, running.contains_key(&n.id), status_map) {
            continue;
        }
        let att = status_map.get(&n.id).map(|x| x.1).unwrap_or(0);

        if n.kind == "gate" {
            let new_attempt = att + 1;
            let goal_txt = n.goal.clone().unwrap_or_default();
            let summary_txt = if goal_txt.trim().is_empty() {
                format!(
                    "请审阅「{}」前置成果后决定是否放行下游。批准后本节点完成并继续；知情跳过将记录审计；驳回将终止工作流并标记失败。",
                    n.title
                )
            } else {
                interpolate_text(&goal_txt, &pctx.objective, base_cwd, &n.id, &n.title)
            };
            // Persist waiting_gate before creating the open gate so concurrent readers
            // never observe an open workflow_approval gate while the node is still pending.
            state
                .store
                .upsert_workflow_node(
                    task_id,
                    &n.id,
                    &n.title,
                    &n.kind,
                    "waiting_gate",
                    None,
                    "等待人工审批门禁裁决",
                    Some(new_attempt),
                )
                .await
                .ok();
            let created = state
                .store
                .create_gate(
                    Some(task_id.to_string()),
                    "workflow_approval",
                    &format!("审批门禁：{}", n.title),
                    &summary_txt,
                    "medium",
                    &json!({ "kind": "workflow_approval", "nodeId": n.id }),
                    vec![
                        GateChoice {
                            id: "approve".into(),
                            label: "批准通过，继续下游".into(),
                            rule_prefixes: Vec::new(),
                        },
                        GateChoice {
                            id: "skip_node".into(),
                            label: "知情跳过此审批并继续".into(),
                            rule_prefixes: Vec::new(),
                        },
                        GateChoice {
                            id: "reject".into(),
                            label: "驳回并终止工作流（标记失败）".into(),
                            rule_prefixes: Vec::new(),
                        },
                    ],
                    Some("approve".into()),
                    json!({ "nodeId": n.id, "nodeAttempt": new_attempt, "workflowApproval": true }),
                    Some(format!("wfap:{}:{}:a{}", task_id, n.id, new_attempt)),
                )
                .await;
            match created {
                Ok((g, _)) => {
                    created_open_gate = true;
                    *rows_dirty = true;
                    status_map.insert(n.id.clone(), ("waiting_gate".into(), new_attempt));
                    state
                        .store
                        .append_event(
                            Some(task_id.to_string()),
                            None,
                            "workflow_approval_requested",
                            json!({ "nodeId": n.id, "gateId": g.id, "attempt": new_attempt }),
                        )
                        .await
                        .ok();
                    state.hub.publish_push(
                        "overview",
                        json!({
                            "reason": "workflow_approval_gate",
                            "gateId": g.id,
                            "taskId": task_id,
                            "nodeId": n.id
                        }),
                    );
                }
                Err(e) => {
                    state
                        .store
                        .upsert_workflow_node(
                            task_id,
                            &n.id,
                            &n.title,
                            &n.kind,
                            "pending",
                            None,
                            "",
                            Some(att),
                        )
                        .await
                        .ok();
                    eprintln!("workflow approval gate create failed: {}", e.message);
                }
            }
            continue;
        }

        if running.len() >= max_parallel {
            continue;
        }
        let target_cwd_s = match resolve_node_cwd(n.cwd.as_deref(), base_cwd) {
            Ok(p) => p.to_string_lossy().into_owned(),
            Err(e) => {
                let new_attempt = att + 1;
                state
                    .store
                    .upsert_workflow_node(
                        task_id,
                        &n.id,
                        &n.title,
                        &n.kind,
                        "failed",
                        None,
                        &e,
                        Some(new_attempt),
                    )
                    .await
                    .ok();
                status_map.insert(n.id.clone(), ("failed".into(), new_attempt));
                state
                    .store
                    .append_event(
                        Some(task_id.to_string()),
                        None,
                        "workflow_node_finished",
                        json!({
                            "nodeId": n.id,
                            "ok": false,
                            "summary": e,
                            "attempt": new_attempt
                        }),
                    )
                    .await
                    .ok();
                continue;
            }
        };
        if running.values().any(|r| r.target_cwd == target_cwd_s) {
            // Conflict domain: two concurrently executing nodes must not mutate the same target directory.
            continue;
        }

        let mut ups: Vec<String> = Vec::new();
        for d in &n.depends_on {
            if let Some(r) = rows
                .iter()
                .find(|r| r.get("nodeId").and_then(Value::as_str) == Some(d.as_str()))
                && let Some(sm) = r
                    .get("summary")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
            {
                ups.push(format!("- {}: {}", d, truncate_chars(sm, 1600)));
            }
        }
        let upstream_md = ups.join("\n");
        let prev_summary = rows
            .iter()
            .find(|r| r.get("nodeId").and_then(Value::as_str) == Some(n.id.as_str()))
            .and_then(|r| r.get("summary").and_then(Value::as_str))
            .unwrap_or("")
            .to_string();

        let new_attempt = att + 1;
        state
            .store
            .upsert_workflow_node(
                task_id,
                &n.id,
                &n.title,
                &n.kind,
                "running",
                None,
                "",
                Some(new_attempt),
            )
            .await
            .ok();
        *rows_dirty = true;
        running.insert(
            n.id.clone(),
            RunningNode {
                target_cwd: target_cwd_s,
            },
        );

        let exec_c = executor.clone();
        let n_clone = n.clone();
        let bcwd = base_cwd.to_string();
        let pctx_c = pctx.clone();
        let (dirs_c, atts_c) =
            if n.kind == "agent" && (!directives_md.is_empty() || !queued_attachments.is_empty()) {
                if delivered_steer_ids.is_empty() {
                    *delivered_steer_ids = queued_steer_ids.to_vec();
                }
                (directives_md.to_string(), queued_attachments.to_vec())
            } else {
                (String::new(), Vec::new())
            };
        let tx_c = out_tx.clone();
        let tid_c = task_id.to_string();
        let (node_cancel_tx, mut node_cancel_rx) = tokio::sync::watch::channel(false);
        rt.node_cancels.lock().insert(n.id.clone(), node_cancel_tx);
        let mut parent_cancel_rx = rt.cancel_tx.subscribe();
        let initial_cancel = rt.cancel_signal.load(Ordering::SeqCst);
        let eff_cancel = Arc::new(AtomicBool::new(initial_cancel));
        let (eff_cancel_tx, eff_cancel_rx) = tokio::sync::watch::channel(initial_cancel);
        let eff_c_rel = eff_cancel.clone();
        let (done_tx, mut done_rx) = tokio::sync::oneshot::channel::<()>();
        tokio::spawn(async move {
            if eff_c_rel.load(Ordering::SeqCst) {
                return;
            }
            tokio::select! {
                _ = &mut done_rx => {}
                _ = crate::wait_for_true(&mut parent_cancel_rx) => {
                    CANCEL_MIRROR_WAKEUPS.fetch_add(1, Ordering::Relaxed);
                    eff_c_rel.store(true, Ordering::SeqCst);
                    let _ = eff_cancel_tx.send(true);
                }
                _ = crate::wait_for_true(&mut node_cancel_rx) => {
                    CANCEL_MIRROR_WAKEUPS.fetch_add(1, Ordering::Relaxed);
                    eff_c_rel.store(true, Ordering::SeqCst);
                    let _ = eff_cancel_tx.send(true);
                }
            }
        });
        tokio::spawn(async move {
            let out = exec_c
                .execute_node(NodeExecutionRequest {
                    parent_task_id: tid_c,
                    node: n_clone,
                    attempt: new_attempt,
                    base_cwd: bcwd,
                    upstream_md,
                    prev_summary,
                    directives_md: dirs_c,
                    attachments: atts_c,
                    parent_context: pctx_c,
                    cancel: eff_cancel,
                    cancel_rx: eff_cancel_rx,
                })
                .await;
            let _ = done_tx.send(());
            let _ = tx_c.send(out);
        });
    }
    created_open_gate
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn try_complete_workflow(
    state: &Arc<AppState>,
    task_id: &str,
    spec: &WorkflowSpec,
    rows_now: &[Value],
    running_len: usize,
    has_open_now: bool,
    cached_graph_version: i64,
    rt: &Arc<crate::supervisor::TaskRuntime>,
) -> CompletionCheck {
    if !should_mark_workflow_done(spec, rows_now, running_len, has_open_now) {
        return CompletionCheck::InProgress;
    }
    // Re-check graph version and pending reactivation before persisting terminal `done`
    // so a concurrent workflow.mutate/apply landing during completion evaluation is
    // executed immediately rather than overwritten with `done`.
    let latest_gv = state.store.get_workflow_graph_version(task_id).await;
    if latest_gv != cached_graph_version || rt.has_pending_restart() {
        return CompletionCheck::NeedsReloop;
    }
    sync_plan(&state.store, task_id, spec, rows_now).await;
    let done_cnt = rows_now
        .iter()
        .filter(|r| r.get("status").and_then(Value::as_str) == Some("done"))
        .count();
    state
        .store
        .upsert_work_unit(
            task_id,
            &format!("wf_{}", task_id),
            "工作流编排完成",
            "done",
        )
        .await
        .ok();
    state
        .store
        .transition_task_status_with_patch(
            task_id,
            TaskStatus::Done,
            json!({ "activeRunId": Value::Null }),
            None,
        )
        .await
        .ok();
    let summary = format!(
        "工作流「{}」（图 v{}）已完成：{} 个节点完成，{} 个跳过",
        spec.name.clone().unwrap_or_default(),
        spec.graph_version,
        done_cnt,
        spec.nodes.len().saturating_sub(done_cnt)
    );
    state
        .store
        .append_task_done(
            task_id,
            None,
            workstation_protocol::TaskDonePayload::new(summary)
                .with_graph_version(spec.graph_version),
        )
        .await
        .ok();
    state.hub.publish_push(
        "overview",
        json!({ "reason": workstation_protocol::event::TASK_DONE_KIND, "taskId": task_id }),
    );
    CompletionCheck::Completed
}

async fn apply_node_failure_policy(
    state: &Arc<AppState>,
    task_id: &str,
    node: &WorkflowNodeSpec,
    attempt: i64,
    child_task_id: Option<&str>,
    summary: &str,
    infra_busy: bool,
) -> FailureOutcome {
    match decide_node_failure_policy(node, attempt, summary, infra_busy) {
        NodeFailureDecision::AutoRetry {
            max_auto_retry,
            message,
        } => {
            state
                .store
                .upsert_workflow_node(
                    task_id,
                    &node.id,
                    &node.title,
                    &node.kind,
                    "pending",
                    child_task_id,
                    &message,
                    None,
                )
                .await
                .ok();
            state
                .store
                .append_event(
                    Some(task_id.to_string()),
                    None,
                    "workflow_node_auto_retry",
                    json!({
                        "nodeId": node.id,
                        "failedAttempt": attempt,
                        "autoRetryIndex": attempt,
                        "maxAutoRetry": max_auto_retry,
                        "summary": summary,
                    }),
                )
                .await
                .ok();
            FailureOutcome::Handled
        }
        NodeFailureDecision::SkipByPolicy { optional, message } => {
            state
                .store
                .upsert_workflow_node(
                    task_id,
                    &node.id,
                    &node.title,
                    &node.kind,
                    "skipped",
                    child_task_id,
                    &message,
                    None,
                )
                .await
                .ok();
            state
                .store
                .append_event(
                    Some(task_id.to_string()),
                    None,
                    "workflow_node_skipped_by_policy",
                    json!({ "nodeId": node.id, "attempt": attempt, "optional": optional }),
                )
                .await
                .ok();
            FailureOutcome::Handled
        }
        NodeFailureDecision::TerminateWorkflow { reason } => {
            FailureOutcome::TerminateWorkflow(reason)
        }
        NodeFailureDecision::OpenFailureGate {
            title,
            risk_class,
            choices,
        } => {
            // Persist waiting_gate before creating the open gate so any concurrent reader
            // observing the gate immediately sees the node in waiting_gate status.
            state
                .store
                .upsert_workflow_node(
                    task_id,
                    &node.id,
                    &node.title,
                    &node.kind,
                    "waiting_gate",
                    child_task_id,
                    summary,
                    None,
                )
                .await
                .ok();
            let created = state
                .store
                .create_gate(
                    Some(task_id.to_string()),
                    "workflow_node_failed",
                    &title,
                    summary,
                    risk_class,
                    &json!({ "kind": "workflow_node_failed", "nodeId": node.id, "attempt": attempt }),
                    choices,
                    Some("retry_node".into()),
                    json!({ "nodeId": node.id, "nodeAttempt": attempt }),
                    Some(format!("wfnf:{}:{}:a{}", task_id, node.id, attempt)),
                )
                .await;
            if let Ok((g, _)) = created {
                state.hub.publish_push(
                    "overview",
                    json!({ "reason": "workflow_node_failed", "gateId": g.id, "taskId": task_id }),
                );
            }
            FailureOutcome::Handled
        }
    }
}

pub(super) async fn finalize_workflow_failed(
    state: &Arc<AppState>,
    task_id: &str,
    spec: &WorkflowSpec,
    failed_node_id: &str,
    reason: &str,
    rt: &Arc<crate::supervisor::TaskRuntime>,
) {
    rt.set_cancel(true);
    let rows = state.store.list_workflow_nodes(task_id).await;
    for r in &rows {
        let nid = r.get("nodeId").and_then(Value::as_str).unwrap_or("");
        let st = r.get("status").and_then(Value::as_str).unwrap_or("");
        if nid.is_empty() || matches!(st, "done" | "skipped" | "removed") {
            continue;
        }
        let title = r.get("title").and_then(Value::as_str).unwrap_or(nid);
        let kind = r.get("kind").and_then(Value::as_str).unwrap_or("command");
        if nid == failed_node_id {
            state
                .store
                .upsert_workflow_node(
                    task_id,
                    nid,
                    title,
                    kind,
                    "failed",
                    None,
                    &truncate_chars(reason, 1400),
                    None,
                )
                .await
                .ok();
        } else {
            if st == "running"
                && let Some(cid) = r.get("childTaskId").and_then(Value::as_str)
            {
                state.supervisor.cancel_task(state, cid).await.ok();
            }
            state
                .store
                .upsert_workflow_node(
                    task_id,
                    nid,
                    title,
                    kind,
                    "skipped",
                    None,
                    &format!("因工作流失败终止而未执行：{}", truncate_chars(reason, 200)),
                    None,
                )
                .await
                .ok();
        }
    }
    state
        .store
        .cancel_open_workflow_gates(task_id, "工作流已失败终止")
        .await
        .ok();
    let summary = format!("工作流未通过终止：{}", reason);
    state
        .store
        .transition_task_status_with_patch(
            task_id,
            TaskStatus::Failed,
            json!({ "activeRunId": Value::Null }),
            None,
        )
        .await
        .ok();
    state
        .store
        .append_event(
            Some(task_id.to_string()),
            None,
            "task_failed",
            json!({
                "summary": summary,
                "failedNodeId": failed_node_id,
                "graphVersion": spec.graph_version,
            }),
        )
        .await
        .ok();
    state.hub.publish_push(
        "overview",
        json!({ "reason": "task_failed", "taskId": task_id }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::supervisor::Supervisor;
    use crate::supervisor::test_support::{create_test_task, make_test_state_with};

    #[tokio::test]
    async fn finalize_workflow_failed_marks_parent_failed_and_skips_pending_nodes() {
        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let supervisor = Arc::new(Supervisor::new(dir.path().to_path_buf(), None));
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;
        let task = create_test_task(&state, "workflow", &ws_dir, "omp-rpc").await;
        state
            .store
            .transition_task_status(&task.id, TaskStatus::Running, None)
            .await
            .unwrap();
        state
            .store
            .upsert_workflow_node(&task.id, "a", "A", "command", "running", None, "", Some(1))
            .await
            .unwrap();
        state
            .store
            .upsert_workflow_node(&task.id, "b", "B", "command", "pending", None, "", Some(0))
            .await
            .unwrap();

        let rt = supervisor.get_or_create_rt(&task.id).await;
        let spec = WorkflowSpec {
            name: Some("fail-test".into()),
            max_parallel: Some(2),
            nodes: Vec::new(),
            graph_version: 1,
        };

        finalize_workflow_failed(&state, &task.id, &spec, "a", "boom", &rt).await;

        let updated = state.store.get_task(&task.id).await.unwrap().unwrap();
        assert_eq!(updated.status, "failed");
        let rows = state.store.list_workflow_nodes(&task.id).await;
        let status_of = |id: &str| {
            rows.iter()
                .find(|r| r.get("nodeId").and_then(Value::as_str) == Some(id))
                .and_then(|r| r.get("status").and_then(Value::as_str))
                .unwrap_or("")
                .to_string()
        };
        assert_eq!(status_of("a"), "failed");
        assert_eq!(status_of("b"), "skipped");
    }
}
