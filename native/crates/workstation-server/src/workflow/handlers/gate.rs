use super::{NodeScheduleContext, NodeScheduleHook, ScheduleHookEffect};
use crate::types::GateChoice;
use serde_json::json;
use workstation_application::workflow_policy::interpolate_text;

/// Schedule-time hook for `gate` nodes：建审批门并进入 `waiting_gate`，不走 execute 路径。
pub struct GateScheduleHook;

impl NodeScheduleHook for GateScheduleHook {
    fn kind(&self) -> &'static str {
        "gate"
    }

    fn schedule<'a>(
        &'a self,
        ctx: NodeScheduleContext<'a>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ScheduleHookEffect> + Send + 'a>> {
        Box::pin(async move {
            let NodeScheduleContext {
                store,
                hub,
                task_id,
                node,
                previous_attempt,
                base_cwd,
                parent_context,
            } = ctx;
            let new_attempt = previous_attempt + 1;
            let goal_txt = node.goal.clone().unwrap_or_default();
            let summary_txt = if goal_txt.trim().is_empty() {
                format!(
                    "请审阅「{}」前置成果后决定是否放行下游。批准后本节点完成并继续；知情跳过将记录审计；驳回将终止工作流并标记失败。",
                    node.title
                )
            } else {
                interpolate_text(
                    &goal_txt,
                    &parent_context.objective,
                    base_cwd,
                    &node.id,
                    &node.title,
                )
            };
            // 先写入 waiting_gate，避免并发读者看到开放门禁时节点仍为 pending。
            store
                .repos
                .workflows
                .upsert_workflow_node(
                    task_id,
                    &node.id,
                    &node.title,
                    &node.kind,
                    "waiting_gate",
                    None,
                    "等待人工审批门禁裁决",
                    Some(new_attempt),
                )
                .await
                .ok();
            let created = store
                .create_gate(
                    Some(task_id.to_string()),
                    "workflow_approval",
                    &format!("审批门禁：{}", node.title),
                    &summary_txt,
                    "medium",
                    &json!({ "kind": "workflow_approval", "nodeId": node.id }),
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
                    json!({ "nodeId": node.id, "nodeAttempt": new_attempt, "workflowApproval": true }),
                    Some(format!("wfap:{}:{}:a{}", task_id, node.id, new_attempt)),
                )
                .await;
            match created {
                Ok((g, _)) => {
                    store
                        .repos
                        .record_task_event(
                            task_id,
                            None,
                            "workflow_approval_requested",
                            json!({ "nodeId": node.id, "gateId": g.id, "attempt": new_attempt }),
                        )
                        .await
                        .ok();
                    hub.publish_push(
                        "overview",
                        json!({
                            "reason": "workflow_approval_gate",
                            "gateId": g.id,
                            "taskId": task_id,
                            "nodeId": node.id
                        }),
                    );
                    ScheduleHookEffect {
                        created_open_gate: true,
                        rows_dirty: true,
                        status: Some((node.id.clone(), ("waiting_gate".into(), new_attempt))),
                    }
                }
                Err(e) => {
                    store
                        .repos
                        .workflows
                        .upsert_workflow_node(
                            task_id,
                            &node.id,
                            &node.title,
                            &node.kind,
                            "pending",
                            None,
                            "",
                            Some(previous_attempt),
                        )
                        .await
                        .ok();
                    eprintln!("workflow approval gate create failed: {}", e.message);
                    ScheduleHookEffect {
                        created_open_gate: false,
                        rows_dirty: false,
                        status: None,
                    }
                }
            }
        })
    }
}
