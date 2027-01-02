use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use workstation_domain::model::truncate_chars;
use workstation_domain::{
    NodeRunState, TaskStatus, WorkflowFacts, WorkflowNodeSpec, WorkflowSpec,
    derive_workflow_status, resolve_cwd_lexical, topo_layers, valid_node_id, valid_node_kind,
};
use workstation_protocol::{
    GateChoice, NodeViewDto, NodeViewRuntime, ValidationIssue, WorkflowStats, WorkflowValidation,
    build_node_view_dto,
};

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

#[derive(Debug, Clone)]
pub struct ValidateContext {
    pub mode: String,
    pub base_cwd: Option<String>,
    pub verify_commands: Vec<String>,
    pub detected_commands: Vec<String>,
    pub has_parent_mobile: bool,
}

impl Default for ValidateContext {
    fn default() -> Self {
        Self {
            mode: "instance".into(),
            base_cwd: None,
            verify_commands: Vec::new(),
            detected_commands: Vec::new(),
            has_parent_mobile: false,
        }
    }
}

fn val_issue(code: &str, node_id: Option<&str>, message: impl Into<String>) -> ValidationIssue {
    ValidationIssue {
        code: code.to_string(),
        node_id: node_id.map(|s| s.to_string()),
        message: message.into(),
    }
}

fn dedup_nonempty(list: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for x in list {
        let t = x.trim();
        if !t.is_empty() && !out.iter().any(|y| y == t) {
            out.push(t.to_string());
        }
    }
    out
}

fn uf_find(root: &mut [usize], mut i: usize) -> usize {
    while root[i] != i {
        root[i] = root[root[i]];
        i = root[i];
    }
    i
}

pub fn validate_workflow_spec_with_cwd<F>(
    spec: &WorkflowSpec,
    ctx: &ValidateContext,
    resolve_cwd: F,
) -> WorkflowValidation
where
    F: Fn(Option<&str>, &str) -> String,
{
    let mut errors: Vec<ValidationIssue> = Vec::new();
    let mut warnings: Vec<ValidationIssue> = Vec::new();
    let mut hints: Vec<ValidationIssue> = Vec::new();

    if spec.nodes.is_empty() {
        errors.push(val_issue(
            "empty_graph",
            None,
            "工作流至少需要一个节点（空图不可发布或启动）",
        ));
    }
    if spec.nodes.len() > 64 {
        errors.push(val_issue(
            "too_many_nodes",
            None,
            format!("单个工作流最多 64 个节点（当前 {} 个）", spec.nodes.len()),
        ));
    }

    let mp = spec.max_parallel.unwrap_or(3);
    if mp == 0 || mp > 16 {
        errors.push(val_issue(
            "invalid_max_parallel",
            None,
            format!("maxParallel 必须在 1..=16 之间（当前 {}）", mp),
        ));
    } else if mp > 8 {
        warnings.push(val_issue(
            "high_parallelism",
            None,
            format!(
                "maxParallel={} 较高，同时启动多个子 Agent 与构建任务可能争抢 CPU/内存/设备资源",
                mp
            ),
        ));
    }

    let mut seen_ids: HashSet<&str> = HashSet::new();
    for n in &spec.nodes {
        if !valid_node_id(&n.id) {
            errors.push(val_issue(
                "invalid_node_id",
                Some(&n.id),
                format!(
                    "节点 id 非法（仅允许 1..=64 位字母、数字与 _.-）：「{}」",
                    n.id
                ),
            ));
        }
        if !seen_ids.insert(n.id.as_str()) {
            errors.push(val_issue(
                "duplicate_node_id",
                Some(&n.id),
                format!("节点 id 重复: {}", n.id),
            ));
        }
        if !valid_node_kind(&n.kind) {
            errors.push(val_issue(
                "invalid_kind",
                Some(&n.id),
                format!(
                    "节点 {} kind 必须是 agent/command/mobile/gate，收到 {}",
                    n.id, n.kind
                ),
            ));
        }
        if n.title.chars().count() > 300 {
            errors.push(val_issue(
                "invalid_title",
                Some(&n.id),
                format!("节点 {} 标题超过 300 字符上限", n.id),
            ));
        }
        if let Some(t) = n.timeout_sec
            && !(10..=14_400).contains(&t)
        {
            errors.push(val_issue(
                "invalid_timeout",
                Some(&n.id),
                format!(
                    "节点 {} timeoutSec 必须在 10..=14400 秒之间（当前 {}）",
                    n.id, t
                ),
            ));
        }
        if let Some(r) = n.auto_retry
            && r > 5
        {
            errors.push(val_issue(
                "invalid_auto_retry",
                Some(&n.id),
                format!("节点 {} autoRetry 必须在 0..=5 之间（当前 {}）", n.id, r),
            ));
        }
        if let Some(of) = n.on_failure.as_deref()
            && !matches!(of, "gate" | "skip" | "fail")
        {
            errors.push(val_issue(
                "invalid_on_failure",
                Some(&n.id),
                format!(
                    "节点 {} onFailure 必须是 gate/skip/fail（当前 {}）",
                    n.id, of
                ),
            ));
        }
    }

    let known_ids: HashSet<&str> = spec.nodes.iter().map(|n| n.id.as_str()).collect();
    let mut edge_count = 0usize;
    for n in &spec.nodes {
        let mut local_seen: HashSet<&str> = HashSet::new();
        for d in &n.depends_on {
            if !local_seen.insert(d.as_str()) {
                hints.push(val_issue(
                    "duplicate_dependency",
                    Some(&n.id),
                    format!("节点 {} 重复声明了依赖 {}（已自动去重）", n.id, d),
                ));
                continue;
            }
            if d == &n.id {
                errors.push(val_issue(
                    "self_dependency",
                    Some(&n.id),
                    format!("节点 {} 不能依赖自身", n.id),
                ));
                continue;
            }
            if !known_ids.contains(d.as_str()) {
                errors.push(val_issue(
                    "dangling_dependency",
                    Some(&n.id),
                    format!("节点 {} 依赖了不存在的节点 {}", n.id, d),
                ));
                continue;
            }
            edge_count += 1;
        }
    }

    let mut indeg: HashMap<&str, usize> = HashMap::new();
    for n in &spec.nodes {
        if !seen_ids.contains(n.id.as_str()) {
            continue;
        }
        let uniq: HashSet<&str> = n
            .depends_on
            .iter()
            .map(|s| s.as_str())
            .filter(|d| known_ids.contains(d) && *d != n.id.as_str())
            .collect();
        indeg.entry(n.id.as_str()).or_insert(uniq.len());
    }
    let mut q: VecDeque<&str> = indeg
        .iter()
        .filter(|(_, d)| **d == 0)
        .map(|(k, _)| *k)
        .collect();
    let mut seen_topo = 0usize;
    while let Some(cur) = q.pop_front() {
        seen_topo += 1;
        for n in &spec.nodes {
            if n.depends_on.iter().any(|d| d == cur)
                && let Some(e) = indeg.get_mut(n.id.as_str())
            {
                if *e > 0 {
                    *e -= 1;
                }
                if *e == 0 {
                    q.push_back(n.id.as_str());
                }
            }
        }
    }
    let has_cycle = seen_topo < indeg.len();
    if has_cycle {
        let cyclic: Vec<&str> = indeg
            .iter()
            .filter(|(_, d)| **d > 0)
            .map(|(k, _)| *k)
            .collect();
        let first = cyclic.first().copied();
        errors.push(val_issue(
            "cycle_dependency",
            first,
            format!("工作流 DAG 存在循环依赖，涉及节点: {}", cyclic.join(", ")),
        ));
    }

    for n in &spec.nodes {
        match n.kind.as_str() {
            "command" => {
                let has_direct = n
                    .command
                    .as_deref()
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(false)
                    || !n.verify_commands.is_empty();
                let has_parent =
                    !ctx.verify_commands.is_empty() || !ctx.detected_commands.is_empty();
                if !has_direct && !has_parent {
                    if ctx.mode == "template" {
                        hints.push(val_issue("command_inherits_verify", Some(&n.id), format!("命令节点「{}」未配置固定命令：运行时将优先继承父任务验收命令，若父级未配置且目录无法探测命令则可能失败；如需开箱即用建议补充 command", n.title)));
                    } else {
                        errors.push(val_issue("command_missing_command", Some(&n.id), format!("命令节点「{}」未配置 command / verifyCommands，且父任务验收命令与目录自动探测均为空，执行时必然失败", n.title)));
                    }
                } else if !has_direct && has_parent {
                    hints.push(val_issue(
                        "command_inherits_verify",
                        Some(&n.id),
                        format!(
                            "命令节点「{}」未指定固定 command，将继承父级验收命令或目录探测命令",
                            n.title
                        ),
                    ));
                }
            }
            "agent" => {
                if n.goal.as_deref().unwrap_or("").trim().is_empty() {
                    hints.push(val_issue("agent_goal_default", Some(&n.id), format!("智能体节点「{}」未填写 goal，将使用节点标题生成默认目标；建议明确交付物与边界", n.title)));
                }
            }
            "mobile" => {
                if let Some(ms) = &n.mobile {
                    if ms.steps.is_empty() {
                        hints.push(val_issue("mobile_no_steps", Some(&n.id), format!("移动端验收节点「{}」未配置 steps 断言步骤，将只验证构建/安装/启动链路；如需 UI 回归请补充断言步骤", n.title)));
                    }
                } else if !ctx.has_parent_mobile {
                    hints.push(val_issue("mobile_default_platform", Some(&n.id), format!("移动端节点「{}」未单独配置 mobile 参数，默认使用 platform=ios 与父级默认配置", n.title)));
                }
            }
            "gate" if n.goal.as_deref().unwrap_or("").trim().is_empty() => {
                hints.push(val_issue(
                    "approval_no_notes",
                    Some(&n.id),
                    format!(
                        "人工审批节点「{}」未填写审批要点 goal，建议写明放行标准、风险与验收证据",
                        n.title
                    ),
                ));
            }
            _ => {}
        }
    }

    let verify_anchors = spec
        .nodes
        .iter()
        .filter(|n| matches!(n.kind.as_str(), "command" | "mobile") && !n.optional.unwrap_or(false))
        .count();
    if !spec.nodes.is_empty() && verify_anchors == 0 {
        warnings.push(val_issue("no_independent_verify", None, "图中没有非可选的 command/mobile 独立验收锚点节点，交付质量主要依赖 Agent 自报；建议至少保留一个独立命令或移动端复验节点"));
    }

    let uniq_nodes: Vec<&str> = {
        let mut v: Vec<&str> = Vec::new();
        let mut s: HashSet<&str> = HashSet::new();
        for n in &spec.nodes {
            if s.insert(n.id.as_str()) {
                v.push(n.id.as_str());
            }
        }
        v
    };
    let idx_of: HashMap<&str, usize> = uniq_nodes
        .iter()
        .enumerate()
        .map(|(i, id)| (*id, i))
        .collect();
    let mut parent_uf: Vec<usize> = (0..uniq_nodes.len()).collect();
    for n in &spec.nodes {
        if let Some(&ui) = idx_of.get(n.id.as_str()) {
            for d in dedup_nonempty(&n.depends_on) {
                if let Some(&di) = idx_of.get(d.as_str()) {
                    let (ra, rb) = (uf_find(&mut parent_uf, ui), uf_find(&mut parent_uf, di));
                    if ra != rb {
                        parent_uf[ra] = rb;
                    }
                }
            }
        }
    }
    let mut roots: HashSet<usize> = HashSet::new();
    for i in 0..uniq_nodes.len() {
        let r = uf_find(&mut parent_uf, i);
        roots.insert(r);
    }
    let components = roots.len().max(if spec.nodes.is_empty() { 0 } else { 1 });
    if components > 1 {
        warnings.push(val_issue("disconnected_graph", None, format!("当前 DAG 包含 {} 个互不相连的独立子图，请确认这是有意安排的完全独立并行组（若期望最终汇合请补充汇聚节点）", components)));
    }

    let mut estimated_timeout_sec = 0u64;
    let layers = topo_layers(spec);
    if !has_cycle {
        let mut weight: HashMap<&str, u64> = HashMap::new();
        for layer in &layers {
            for id in layer {
                let Some(n) = spec.nodes.iter().find(|x| x.id == *id) else {
                    continue;
                };
                let dur = n.timeout_sec.unwrap_or(45 * 60);
                let mut best_up = 0u64;
                for d in dedup_nonempty(&n.depends_on) {
                    if let Some(&w) = weight.get(d.as_str())
                        && w > best_up
                    {
                        best_up = w;
                    }
                }
                let w = best_up.saturating_add(dur);
                if w > estimated_timeout_sec {
                    estimated_timeout_sec = w;
                }
                weight.insert(n.id.as_str(), w);
            }
        }

        let mut desc: HashMap<&str, HashSet<&str>> = HashMap::new();
        for n in &spec.nodes {
            let mut set: HashSet<&str> = HashSet::new();
            let mut st = vec![n.id.as_str()];
            while let Some(cur) = st.pop() {
                for m in &spec.nodes {
                    if m.depends_on.iter().any(|d| d == cur) && set.insert(m.id.as_str()) {
                        st.push(m.id.as_str());
                    }
                }
            }
            desc.insert(n.id.as_str(), set);
        }
        let base_cwd_str = ctx.base_cwd.clone().unwrap_or_else(|| ".".into());
        let mut cwd_pairs = 0usize;
        for i in 0..spec.nodes.len() {
            for j in (i + 1)..spec.nodes.len() {
                if cwd_pairs >= 8 {
                    break;
                }
                let (a, b) = (&spec.nodes[i], &spec.nodes[j]);
                if a.id == b.id {
                    continue;
                }
                let independent = !desc
                    .get(a.id.as_str())
                    .map(|s| s.contains(b.id.as_str()))
                    .unwrap_or(false)
                    && !desc
                        .get(b.id.as_str())
                        .map(|s| s.contains(a.id.as_str()))
                        .unwrap_or(false);
                if independent
                    && resolve_cwd(a.cwd.as_deref(), &base_cwd_str)
                        == resolve_cwd(b.cwd.as_deref(), &base_cwd_str)
                {
                    cwd_pairs += 1;
                    warnings.push(val_issue("parallel_cwd_contention", Some(&b.id), format!("节点「{}」与「{}」无先后依赖但目标工作目录相同，运行时会按目录互斥串行执行以避免文件冲突（如需真正并行请分配不同 cwd）", a.title, b.title)));
                }
            }
        }
    }

    for n in &spec.nodes {
        if matches!(n.isolation_mode.as_deref(), Some("worktree") | Some("pool")) {
            warnings.push(val_issue("isolated_child_workspace", Some(&n.id), format!("节点「{}」配置了 {} 隔离模式，子任务代码改动不会自动回流父集成工作区；仅建议用于只读扫描或独立审查类节点", n.title, n.isolation_mode.as_deref().unwrap_or(""))));
        }
    }

    let layer_count = if has_cycle { 0 } else { layers.len() };
    WorkflowValidation {
        ok: errors.is_empty(),
        errors,
        warnings,
        hints,
        stats: WorkflowStats {
            node_count: spec.nodes.len(),
            edge_count,
            layer_count,
            critical_path_length: layer_count,
            components,
            max_parallel: mp.clamp(1, 16),
            estimated_timeout_sec,
        },
    }
}

pub fn preflight_template_errors(spec: &WorkflowSpec) -> Result<WorkflowValidation, String> {
    let v = validate_workflow_spec_with_cwd(
        spec,
        &ValidateContext {
            mode: "template".into(),
            base_cwd: None,
            verify_commands: Vec::new(),
            detected_commands: Vec::new(),
            has_parent_mobile: spec
                .nodes
                .iter()
                .any(|n| n.kind == "mobile" && n.mobile.is_some()),
        },
        resolve_cwd_lexical,
    );
    if !v.ok {
        let msgs: Vec<String> = v.errors.iter().take(4).map(|e| e.message.clone()).collect();
        return Err(format!(
            "模板预检存在 {} 个错误：{}",
            v.errors.len(),
            msgs.join("；")
        ));
    }
    Ok(v)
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
