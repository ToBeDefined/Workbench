use crate::supervisor::LoopCtx;
use crate::types::{GateChoice, GateRecord, TaskRecord};
use serde_json::json;
use std::sync::Arc;

pub(in crate::workflow) async fn maybe_open_budget_gate(
    state: &Arc<LoopCtx>,
    task_id: &str,
    parent_task_now: Option<&TaskRecord>,
    child_spent: f64,
    open_parent_gates: &[GateRecord],
) -> (bool, bool) {
    let budget_exceeded = parent_task_now
        .and_then(|t| t.budget_usd)
        .map(|b| child_spent >= b)
        .unwrap_or(false);
    let has_open_budget_gate = open_parent_gates.iter().any(|g| g.kind == "budget");
    let mut created_open_gate = false;
    if budget_exceeded && !has_open_budget_gate {
        let b = parent_task_now.and_then(|t| t.budget_usd).unwrap_or(0.0);
        let last_base = state
            .store
            .repos
            .gates
            .last_workflow_budget_gate_base(task_id)
            .await
            .ok()
            .flatten();
        let already_asked_for_b = last_base.map(|lb| (lb - b).abs() < 1e-9).unwrap_or(false);
        if !already_asked_for_b {
            let g_res = state
                .store
                .create_gate(
                    Some(task_id.to_string()),
                    "budget",
                    "工作流累计成本已达预算上限",
                    &format!(
                        "当前子任务累计花费 ${:.4}，父工作流预算上限 ${:.4}。已暂停调度新的待执行节点（执行中节点不受影响）。可选择追加预算或终止工作流。",
                        child_spent, b
                    ),
                    "medium",
                    &json!({ "kind": "workflow_budget", "spentUsd": child_spent, "budgetUsd": b }),
                    vec![
                        GateChoice {
                            id: "continue_more".into(),
                            label: "追加一倍预算继续".into(),
                            rule_prefixes: Vec::new(),
                        },
                        GateChoice {
                            id: "abort".into(),
                            label: "终止整个工作流".into(),
                            rule_prefixes: Vec::new(),
                        },
                    ],
                    Some("continue_more".into()),
                    json!({ "workflowBudget": true, "budgetBase": b }),
                    Some(format!("wf-budget:{}:{:x}", task_id, b.to_bits())),
                )
                .await;
            if let Ok((g, _)) = g_res {
                created_open_gate = true;
                state.hub.publish_push(
                    "overview",
                    json!({
                        "reason": "workflow_budget_gate",
                        "gateId": g.id,
                        "taskId": task_id
                    }),
                );
            }
        }
    }
    (budget_exceeded, created_open_gate)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::supervisor::Supervisor;
    use crate::supervisor::test_support::{create_test_task, make_test_state_with};

    #[tokio::test]
    async fn maybe_open_budget_gate_opens_once_when_spent_reaches_budget() {
        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let supervisor = Arc::new(Supervisor::new(dir.path().to_path_buf(), None));
        let state = make_test_state_with(dir.path(), supervisor).await;
        let ctx = LoopCtx::from_state(&state);
        let mut task = create_test_task(&ctx, "workflow", &ws_dir, "omp-rpc").await;
        task.budget_usd = Some(5.0);
        // 复用已派生的 LoopCtx，避免同测例反复 from_state。
        let ctx_arc = Arc::new(ctx.clone());

        let (exceeded, created) =
            maybe_open_budget_gate(&ctx_arc, &task.id, Some(&task), 5.5, &[]).await;
        assert!(exceeded);
        assert!(created);

        let open = state
            .store
            .repos
            .gates
            .list_gates(Some("open".into()), Some(task.id.clone()), 10)
            .await
            .unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].kind, "budget");

        let (exceeded2, created2) =
            maybe_open_budget_gate(&ctx_arc, &task.id, Some(&task), 5.5, &open).await;
        assert!(exceeded2);
        assert!(!created2);
    }
}
