use serde_json::{Value, json};
use std::collections::HashMap;
use workstation_domain::model::truncate_chars;
use workstation_domain::{
    NodeRunState, TaskStatus, WorkflowFacts, WorkflowNodeSpec, WorkflowSpec,
    derive_workflow_status, topo_layers,
};
use workstation_protocol::{GateChoice, NodeViewDto, NodeViewRuntime, build_node_view_dto};

fn finite_num(val: Option<&Value>, fallback: f64, min: f64, max: f64) -> f64 {
    val.and_then(Value::as_f64)
        .filter(|n| n.is_finite())
        .map(|n| n.clamp(min, max))
        .unwrap_or(fallback)
}

/// Build a complete layout JSON: keeps existing coordinates for surviving nodes, fills sensible
/// layer-based coordinates for nodes without saved positions, and drops stale node keys.
pub fn complete_layout(layout: Option<&Value>, spec: &WorkflowSpec) -> Value {
    let layers = topo_layers(spec);
    let mut nodes_obj = serde_json::Map::new();
    let empty_nodes = Value::Object(serde_json::Map::new());
    let saved_nodes = layout.and_then(|l| l.get("nodes")).unwrap_or(&empty_nodes);

    for (li, layer_ids) in layers.iter().enumerate() {
        for (ii, id) in layer_ids.iter().enumerate() {
            let default_x = 40.0 + (li as f64) * 276.0;
            let default_y = 48.0 + (ii as f64) * 150.0;
            let pos = saved_nodes.get(id);
            let x = finite_num(pos.and_then(|p| p.get("x")), default_x, -20000.0, 20000.0);
            let y = finite_num(pos.and_then(|p| p.get("y")), default_y, -20000.0, 20000.0);
            nodes_obj.insert(id.clone(), json!({ "x": x, "y": y }));
        }
    }

    let pan_x = finite_num(
        layout.and_then(|l| l.get("panX")),
        24.0,
        -1_000_000.0,
        1_000_000.0,
    );
    let pan_y = finite_num(
        layout.and_then(|l| l.get("panY")),
        24.0,
        -1_000_000.0,
        1_000_000.0,
    );
    let zoom = finite_num(layout.and_then(|l| l.get("zoom")), 1.0, 0.5, 2.0);
    json!({ "nodes": nodes_obj, "panX": pan_x, "panY": pan_y, "zoom": zoom })
}

pub fn node_kind_label(kind: &str) -> &'static str {
    match kind {
        "agent" => "智能体实现",
        "command" => "命令验证",
        "mobile" => "移动端验收",
        "gate" => "人工审批门禁",
        _ => "节点",
    }
}

pub fn interpolate_text(
    text: &str,
    goal: &str,
    cwd: &str,
    node_id: &str,
    node_title: &str,
) -> String {
    text.replace("{{goal}}", goal)
        .replace("{{task.goal}}", goal)
        .replace("{{task.cwd}}", cwd)
        .replace("{{node.id}}", node_id)
        .replace("{{node.title}}", node_title)
}

pub fn union_strings(a: &[String], b: &[String]) -> Vec<String> {
    let mut out = a.to_vec();
    for x in b {
        if !x.trim().is_empty() && !out.contains(x) {
            out.push(x.clone());
        }
    }
    out
}

pub fn merge_workflow_nodes(spec: &WorkflowSpec, runtime_rows: &[Value]) -> Vec<Value> {
    merge_workflow_nodes_with_children(spec, runtime_rows, &HashMap::new())
}

pub fn merge_workflow_nodes_dtos(
    spec: &WorkflowSpec,
    runtime_rows: &[Value],
    child_map: &HashMap<String, (String, i64)>,
) -> Vec<NodeViewDto> {
    spec.nodes
        .iter()
        .map(|n| {
            let row = runtime_rows
                .iter()
                .find(|r| r.get("nodeId").and_then(Value::as_str) == Some(n.id.as_str()));
            let status = row
                .and_then(|r| r.get("status").and_then(Value::as_str))
                .unwrap_or("pending")
                .to_string();
            let child_tid: Option<String> = row
                .and_then(|r| r.get("childTaskId").and_then(Value::as_str))
                .map(|s| s.to_string());
            let child_info = child_tid.as_deref().and_then(|cid| child_map.get(cid));
            let child_status = child_info.map(|c| c.0.clone());
            let child_open_gates = child_info.map(|c| c.1).unwrap_or(0);
            let blocked_by_child_gate = status == "running"
                && (child_status.as_deref() == Some("waiting_gate") || child_open_gates > 0);
            build_node_view_dto(
                n,
                node_kind_label(&n.kind),
                NodeViewRuntime {
                    status,
                    child_task_id: child_tid,
                    child_status,
                    child_open_gates,
                    blocked_by_child_gate,
                    attempt: row
                        .and_then(|r| r.get("attempt").and_then(Value::as_i64))
                        .unwrap_or(0),
                    summary: row
                        .and_then(|r| r.get("summary").and_then(Value::as_str))
                        .unwrap_or("")
                        .to_string(),
                    updated_at: row
                        .and_then(|r| r.get("updatedAt").and_then(Value::as_i64))
                        .unwrap_or(0),
                },
            )
        })
        .collect()
}

pub fn merge_workflow_nodes_with_children(
    spec: &WorkflowSpec,
    runtime_rows: &[Value],
    child_map: &HashMap<String, (String, i64)>,
) -> Vec<Value> {
    merge_workflow_nodes_dtos(spec, runtime_rows, child_map)
        .into_iter()
        .filter_map(|d| serde_json::to_value(d).ok())
        .collect()
}

pub fn is_child_hold_status(status: &str) -> bool {
    matches!(
        status,
        "waiting_gate" | "budget_exhausted" | "stagnated" | "paused"
    )
}

pub fn row_is_terminal(rows: &[Value], node_id: &str) -> bool {
    rows.iter()
        .find(|r| r.get("nodeId").and_then(Value::as_str) == Some(node_id))
        .and_then(|r| r.get("status").and_then(Value::as_str))
        .map(|s| matches!(s, "done" | "skipped"))
        .unwrap_or(false)
}

pub fn build_plan_work_units(spec: &WorkflowSpec, rows: &[Value]) -> Vec<(String, String, String)> {
    spec.nodes
        .iter()
        .map(|n| {
            let st = rows
                .iter()
                .find(|r| r.get("nodeId").and_then(Value::as_str) == Some(n.id.as_str()))
                .and_then(|r| r.get("status").and_then(Value::as_str))
                .unwrap_or("pending");
            let mapped = match st {
                "done" | "skipped" => "done",
                "running" | "waiting_gate" => "running",
                _ => "pending",
            };
            (
                format!("wfnode_{}", n.id),
                format!("{} [{}]", n.title, node_kind_label(&n.kind)),
                mapped.to_string(),
            )
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub fn build_agent_node_goal(
    node: &WorkflowNodeSpec,
    parent_objective: &str,
    base_cwd: &str,
    attempt: i64,
    prev_summary: &str,
    upstream_md: &str,
    directives_md: &str,
) -> String {
    let raw_goal = if node.goal.as_deref().unwrap_or("").trim().is_empty() {
        format!(
            "完成工作流节点「{}」\n\n请基于当前工作区最新代码状态推进实现并完成交付。",
            node.title
        )
    } else {
        node.goal.clone().unwrap()
    };
    let mut base_goal =
        interpolate_text(&raw_goal, parent_objective, base_cwd, &node.id, &node.title);
    if !parent_objective.trim().is_empty() && !base_goal.contains(parent_objective.trim()) {
        base_goal.push_str(&format!(
            "\n\n## 父工作流总目标（本节点是其组成部分，交付需服务于整体目标）\n{}",
            truncate_chars(parent_objective, 1500)
        ));
    }
    if let Some(notes) = node.notes.as_deref().filter(|s| !s.trim().is_empty()) {
        let interpolated_notes =
            interpolate_text(notes, parent_objective, base_cwd, &node.id, &node.title);
        base_goal.push_str(&format!(
            "\n\n## 本节点编排备注与验收要点\n{}",
            truncate_chars(&interpolated_notes, 2000)
        ));
    }
    if attempt > 1 && !prev_summary.trim().is_empty() {
        base_goal.push_str(&format!(
            "\n\n## 上一轮本节点尝试未通过原因（请务必分析并避免重蹈覆辙）\n{}",
            truncate_chars(prev_summary, 2500)
        ));
    }
    if !upstream_md.trim().is_empty() {
        base_goal.push_str(&format!(
            "\n\n## 上游节点交付摘要（已验证结论，避免重复摸索）\n{}",
            truncate_chars(upstream_md, 7000)
        ));
    }
    if !directives_md.trim().is_empty() {
        base_goal.push_str(&format!(
            "\n\n## 用户在编排过程中的补充指令（优先参考）\n{}",
            truncate_chars(directives_md, 3000)
        ));
    }
    base_goal.push_str(
        "\n\n(注：你是父工作流的子任务节点，与同一集成工作区的上下游节点共享代码成果；只负责本节点职责并通过独立验收。)",
    );
    base_goal
}

#[derive(Debug, Clone, PartialEq)]
pub enum NodeFailureDecision {
    AutoRetry {
        max_auto_retry: i64,
        message: String,
    },
    SkipByPolicy {
        optional: bool,
        message: String,
    },
    TerminateWorkflow {
        reason: String,
    },
    OpenFailureGate {
        title: String,
        risk_class: &'static str,
        choices: Vec<GateChoice>,
    },
}

pub fn decide_node_failure_policy(
    node: &WorkflowNodeSpec,
    attempt: i64,
    summary: &str,
    infra_busy: bool,
) -> NodeFailureDecision {
    let auto_retry = node.auto_retry.unwrap_or(0).min(5) as i64;
    if auto_retry > 0 && attempt <= auto_retry {
        let message = format!(
            "自动重试 {}/{}（上次未通过）：{}",
            attempt,
            auto_retry,
            truncate_chars(summary, 700)
        );
        return NodeFailureDecision::AutoRetry {
            max_auto_retry: auto_retry,
            message,
        };
    }

    let policy = node
        .on_failure
        .as_deref()
        .unwrap_or(if node.optional.unwrap_or(false) {
            "skip"
        } else {
            "gate"
        });
    match policy {
        "skip" => {
            let label = if node.optional.unwrap_or(false) && node.on_failure.is_none() {
                format!("可选节点未通过已跳过: {}", summary)
            } else {
                format!("按失败策略跳过未通过节点: {}", summary)
            };
            NodeFailureDecision::SkipByPolicy {
                optional: node.optional.unwrap_or(false),
                message: truncate_chars(&label, 1400),
            }
        }
        "fail" => NodeFailureDecision::TerminateWorkflow {
            reason: format!(
                "节点「{}」未通过（onFailure=fail）：{}",
                node.title,
                truncate_chars(summary, 800)
            ),
        },
        _ => {
            let title = if infra_busy {
                format!("节点「{}」因资源占用暂停", node.title)
            } else {
                format!("节点「{}」执行失败", node.title)
            };
            let choices = vec![
                GateChoice {
                    id: "retry_node".into(),
                    label: "重试此节点".into(),
                    rule_prefixes: Vec::new(),
                },
                GateChoice {
                    id: "skip_node".into(),
                    label: "人工跳过并继续下游".into(),
                    rule_prefixes: Vec::new(),
                },
                GateChoice {
                    id: "fail_workflow".into(),
                    label: "标记失败并终止工作流".into(),
                    rule_prefixes: Vec::new(),
                },
                GateChoice {
                    id: "abort".into(),
                    label: "取消整个工作流".into(),
                    rule_prefixes: Vec::new(),
                },
            ];
            NodeFailureDecision::OpenFailureGate {
                title,
                risk_class: if infra_busy { "medium" } else { "high" },
                choices,
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum WorkflowGateAction {
    ApproveNode,
    SkipApprovalNode,
    RejectApprovalNode {
        node_summary: String,
        workflow_reason: String,
    },
    RetryFailedNode,
    SkipFailedNode,
    FailWorkflowFromNode {
        workflow_reason: String,
    },
    AbortWorkflow {
        record_consumed_event: bool,
    },
    IncreaseBudget {
        next_budget_usd: f64,
    },
    Ignore,
}

pub fn decide_workflow_gate_resolution(
    gate_kind: &str,
    choice: &str,
    node_title: &str,
    prev_summary: &str,
    current_budget: f64,
) -> WorkflowGateAction {
    match gate_kind {
        "workflow_approval" => match choice {
            "approve" => WorkflowGateAction::ApproveNode,
            "skip_node" => WorkflowGateAction::SkipApprovalNode,
            "reject" => WorkflowGateAction::RejectApprovalNode {
                node_summary: format!(
                    "审批被驳回（原说明：{}）",
                    truncate_chars(prev_summary, 200)
                ),
                workflow_reason: format!("审批门禁「{}」被人工驳回", node_title),
            },
            _ => WorkflowGateAction::Ignore,
        },
        "workflow_node_failed" => match choice {
            "retry_node" => WorkflowGateAction::RetryFailedNode,
            "skip_node" => WorkflowGateAction::SkipFailedNode,
            "fail_workflow" => WorkflowGateAction::FailWorkflowFromNode {
                workflow_reason: format!(
                    "节点「{}」未通过，人工选择标记失败并终止工作流",
                    node_title
                ),
            },
            "abort" => WorkflowGateAction::AbortWorkflow {
                record_consumed_event: true,
            },
            _ => WorkflowGateAction::Ignore,
        },
        "budget" => match choice {
            "continue_more" => {
                let next_budget_usd = (current_budget
                    + if current_budget > 0.0 {
                        current_budget
                    } else {
                        5.0
                    })
                .max(1.0);
                WorkflowGateAction::IncreaseBudget { next_budget_usd }
            }
            "abort" => WorkflowGateAction::AbortWorkflow {
                record_consumed_event: false,
            },
            _ => WorkflowGateAction::Ignore,
        },
        _ => WorkflowGateAction::Ignore,
    }
}

pub fn compute_parent_workflow_status(
    current_status: &str,
    has_open_gates: bool,
) -> Option<&'static str> {
    compute_parent_workflow_task_status(current_status, has_open_gates).map(|st| st.as_str())
}

pub fn compute_parent_workflow_task_status(
    current_status: &str,
    has_open_gates: bool,
) -> Option<TaskStatus> {
    if has_open_gates
        && current_status != "waiting_gate"
        && !matches!(current_status, "cancelled" | "done" | "failed")
    {
        Some(TaskStatus::WaitingGate)
    } else if !has_open_gates && matches!(current_status, "waiting_gate" | "ready") {
        Some(TaskStatus::Running)
    } else {
        None
    }
}

pub fn is_node_ready_to_schedule(
    node: &WorkflowNodeSpec,
    is_running: bool,
    status_map: &HashMap<String, (String, i64)>,
) -> bool {
    if is_running {
        return false;
    }
    let cur_st = status_map
        .get(&node.id)
        .map(|x| x.0.as_str())
        .unwrap_or("pending");
    if cur_st != "pending" {
        return false;
    }
    node.depends_on.iter().all(|d| {
        matches!(
            status_map.get(d).map(|x| x.0.as_str()),
            Some("done") | Some("skipped")
        )
    })
}

pub fn build_workflow_facts(
    spec: &WorkflowSpec,
    rows: &[Value],
    running_count: usize,
    has_open_gate: bool,
) -> WorkflowFacts {
    let mut facts = WorkflowFacts {
        active_executing_nodes: running_count,
        open_gate_count: if has_open_gate { 1 } else { 0 },
        loop_running: true,
        ..Default::default()
    };
    for n in &spec.nodes {
        let st_str = rows
            .iter()
            .find(|r| r.get("nodeId").and_then(Value::as_str) == Some(n.id.as_str()))
            .and_then(|r| r.get("status").and_then(Value::as_str))
            .unwrap_or("pending");
        facts
            .node_states
            .insert(n.id.clone(), NodeRunState::from_status(st_str));
    }
    facts
}

pub fn should_mark_workflow_done(
    spec: &WorkflowSpec,
    rows: &[Value],
    running_count: usize,
    has_open_gate: bool,
) -> bool {
    let all_nodes_terminal =
        !spec.nodes.is_empty() && spec.nodes.iter().all(|n| row_is_terminal(rows, &n.id));
    if !all_nodes_terminal {
        return false;
    }
    let facts = build_workflow_facts(spec, rows, running_count, has_open_gate);
    derive_workflow_status(&facts) == TaskStatus::Done
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_node(id: &str, kind: &str) -> WorkflowNodeSpec {
        WorkflowNodeSpec {
            id: id.into(),
            title: format!("Node {}", id),
            kind: kind.into(),
            goal: None,
            cwd: None,
            driver_kind: None,
            isolation_mode: None,
            verify_commands: Vec::new(),
            command: None,
            mobile: None,
            depends_on: Vec::new(),
            optional: None,
            timeout_sec: None,
            autonomy_profile: None,
            protected_paths: Vec::new(),
            locked: None,
            origin: None,
            notes: None,
            auto_retry: None,
            on_failure: None,
        }
    }

    #[test]
    fn failure_policy_handles_auto_retry_skip_fail_and_gate() {
        let mut n = sample_node("n1", "command");
        n.auto_retry = Some(2);
        assert!(matches!(
            decide_node_failure_policy(&n, 1, "flaky", false),
            NodeFailureDecision::AutoRetry {
                max_auto_retry: 2,
                ..
            }
        ));
        assert!(matches!(
            decide_node_failure_policy(&n, 3, "still failing", false),
            NodeFailureDecision::OpenFailureGate {
                risk_class: "high",
                ..
            }
        ));

        n.auto_retry = None;
        n.optional = Some(true);
        assert!(matches!(
            decide_node_failure_policy(&n, 1, "opt fail", false),
            NodeFailureDecision::SkipByPolicy { optional: true, .. }
        ));

        n.on_failure = Some("fail".into());
        assert!(matches!(
            decide_node_failure_policy(&n, 1, "fatal", false),
            NodeFailureDecision::TerminateWorkflow { .. }
        ));

        n.on_failure = Some("gate".into());
        assert!(matches!(
            decide_node_failure_policy(&n, 1, "busy", true),
            NodeFailureDecision::OpenFailureGate {
                risk_class: "medium",
                ..
            }
        ));
    }

    #[test]
    fn gate_resolution_decisions_cover_approval_failure_and_budget() {
        assert_eq!(
            decide_workflow_gate_resolution("workflow_approval", "approve", "A", "", 0.0),
            WorkflowGateAction::ApproveNode
        );
        assert_eq!(
            decide_workflow_gate_resolution("workflow_approval", "skip_node", "A", "", 0.0),
            WorkflowGateAction::SkipApprovalNode
        );
        assert!(matches!(
            decide_workflow_gate_resolution("workflow_approval", "reject", "A", "prev", 0.0),
            WorkflowGateAction::RejectApprovalNode { .. }
        ));
        assert_eq!(
            decide_workflow_gate_resolution("workflow_node_failed", "retry_node", "A", "", 0.0),
            WorkflowGateAction::RetryFailedNode
        );
        assert_eq!(
            decide_workflow_gate_resolution("workflow_node_failed", "abort", "A", "", 0.0),
            WorkflowGateAction::AbortWorkflow {
                record_consumed_event: true
            }
        );
        assert_eq!(
            decide_workflow_gate_resolution("budget", "continue_more", "", "", 10.0),
            WorkflowGateAction::IncreaseBudget {
                next_budget_usd: 20.0
            }
        );
        assert_eq!(
            decide_workflow_gate_resolution("budget", "continue_more", "", "", 0.0),
            WorkflowGateAction::IncreaseBudget {
                next_budget_usd: 5.0
            }
        );
    }

    #[test]
    fn scheduling_readiness_and_completion_check_work() {
        let a = sample_node("a", "command");
        let mut b = sample_node("b", "command");
        b.depends_on = vec!["a".into()];
        let spec = WorkflowSpec {
            name: Some("s".into()),
            max_parallel: Some(2),
            nodes: vec![a.clone(), b.clone()],
            graph_version: 1,
        };

        let mut status_map = HashMap::new();
        status_map.insert("a".into(), ("pending".into(), 0));
        status_map.insert("b".into(), ("pending".into(), 0));
        assert!(is_node_ready_to_schedule(&a, false, &status_map));
        assert!(!is_node_ready_to_schedule(&a, true, &status_map));
        assert!(!is_node_ready_to_schedule(&b, false, &status_map));

        status_map.insert("a".into(), ("done".into(), 1));
        assert!(is_node_ready_to_schedule(&b, false, &status_map));

        let rows_done = vec![
            json!({ "nodeId": "a", "status": "done" }),
            json!({ "nodeId": "b", "status": "skipped" }),
        ];
        assert!(should_mark_workflow_done(&spec, &rows_done, 0, false));
        assert!(!should_mark_workflow_done(&spec, &rows_done, 1, false));
        assert!(!should_mark_workflow_done(&spec, &rows_done, 0, true));
    }

    #[test]
    fn parent_workflow_status_transitions() {
        assert_eq!(
            compute_parent_workflow_status("running", true),
            Some("waiting_gate")
        );
        assert_eq!(compute_parent_workflow_status("done", true), None);
        assert_eq!(
            compute_parent_workflow_status("waiting_gate", false),
            Some("running")
        );
        assert_eq!(
            compute_parent_workflow_status("ready", false),
            Some("running")
        );
        assert_eq!(compute_parent_workflow_status("running", false), None);
    }

    #[test]
    fn build_agent_node_goal_includes_sections_and_interpolation() {
        let mut n = sample_node("n1", "agent");
        n.goal = Some("Implement {{node.id}} in {{task.cwd}}".into());
        n.notes = Some("Verify {{node.title}}".into());
        let out =
            build_agent_node_goal(&n, "Ship v2", "/repo", 2, "prev err", "- up: ok", "be fast");
        assert!(out.contains("Implement n1 in /repo"));
        assert!(out.contains("Ship v2"));
        assert!(out.contains("Verify Node n1"));
        assert!(out.contains("prev err"));
        assert!(out.contains("- up: ok"));
        assert!(out.contains("be fast"));
    }
}
