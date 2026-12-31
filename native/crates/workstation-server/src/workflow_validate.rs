//! Pure workflow preflight validation and topology statistics.
//! Zero I/O: callers supply verification command context (parent verify commands, cwd auto-detected
//! commands, parent mobile presence) so the same function is deterministic and unit-testable.

use crate::workflow::{topo_layers, WorkflowSpec};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ValidationIssue {
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowStats {
    pub node_count: usize,
    pub edge_count: usize,
    pub layer_count: usize,
    pub critical_path_length: usize,
    pub components: usize,
    pub max_parallel: usize,
    pub estimated_timeout_sec: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowValidation {
    pub ok: bool,
    pub errors: Vec<ValidationIssue>,
    pub warnings: Vec<ValidationIssue>,
    pub hints: Vec<ValidationIssue>,
    pub stats: WorkflowStats,
}

#[derive(Debug, Clone)]
pub struct ValidateContext {
    /// "template" (reusable blueprint) or "instance" (concrete runnable graph).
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

pub use workstation_domain::{valid_node_id, valid_node_kind};

fn issue(code: &str, node_id: Option<&str>, message: impl Into<String>) -> ValidationIssue {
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

pub fn node_exec_cwd(node_cwd: Option<&str>, base_cwd: &str) -> String {
    let raw = node_cwd.map(str::trim).filter(|s| !s.is_empty());
    let p = match raw {
        Some(c) => {
            let pb = std::path::PathBuf::from(c);
            if pb.is_absolute() {
                pb
            } else {
                std::path::PathBuf::from(base_cwd).join(pb)
            }
        }
        None => std::path::PathBuf::from(base_cwd),
    };
    std::fs::canonicalize(&p)
        .unwrap_or(p)
        .to_string_lossy()
        .into_owned()
}

fn find(root: &mut [usize], mut i: usize) -> usize {
    while root[i] != i {
        root[i] = root[root[i]];
        i = root[i];
    }
    i
}

pub fn validate_workflow_spec(spec: &WorkflowSpec, ctx: &ValidateContext) -> WorkflowValidation {
    let mut errors: Vec<ValidationIssue> = Vec::new();
    let mut warnings: Vec<ValidationIssue> = Vec::new();
    let mut hints: Vec<ValidationIssue> = Vec::new();

    if spec.nodes.is_empty() {
        errors.push(issue(
            "empty_graph",
            None,
            "工作流至少需要一个节点（空图不可发布或启动）",
        ));
    }
    if spec.nodes.len() > 64 {
        errors.push(issue(
            "too_many_nodes",
            None,
            format!("单个工作流最多 64 个节点（当前 {} 个）", spec.nodes.len()),
        ));
    }

    let mp = spec.max_parallel.unwrap_or(3);
    if mp == 0 || mp > 16 {
        errors.push(issue(
            "invalid_max_parallel",
            None,
            format!("maxParallel 必须在 1..=16 之间（当前 {}）", mp),
        ));
    } else if mp > 8 {
        warnings.push(issue(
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
            errors.push(issue(
                "invalid_node_id",
                Some(&n.id),
                format!(
                    "节点 id 非法（仅允许 1..=64 位字母、数字与 _.-）：「{}」",
                    n.id
                ),
            ));
        }
        if !seen_ids.insert(n.id.as_str()) {
            errors.push(issue(
                "duplicate_node_id",
                Some(&n.id),
                format!("节点 id 重复: {}", n.id),
            ));
        }
        if !valid_node_kind(&n.kind) {
            errors.push(issue(
                "invalid_kind",
                Some(&n.id),
                format!(
                    "节点 {} kind 必须是 agent/command/mobile/gate，收到 {}",
                    n.id, n.kind
                ),
            ));
        }
        if n.title.chars().count() > 300 {
            errors.push(issue(
                "invalid_title",
                Some(&n.id),
                format!("节点 {} 标题超过 300 字符上限", n.id),
            ));
        }
        if let Some(t) = n.timeout_sec {
            if !(10..=14_400).contains(&t) {
                errors.push(issue(
                    "invalid_timeout",
                    Some(&n.id),
                    format!(
                        "节点 {} timeoutSec 必须在 10..=14400 秒之间（当前 {}）",
                        n.id, t
                    ),
                ));
            }
        }
        if let Some(r) = n.auto_retry {
            if r > 5 {
                errors.push(issue(
                    "invalid_auto_retry",
                    Some(&n.id),
                    format!("节点 {} autoRetry 必须在 0..=5 之间（当前 {}）", n.id, r),
                ));
            }
        }
        if let Some(of) = n.on_failure.as_deref() {
            if !matches!(of, "gate" | "skip" | "fail") {
                errors.push(issue(
                    "invalid_on_failure",
                    Some(&n.id),
                    format!(
                        "节点 {} onFailure 必须是 gate/skip/fail（当前 {}）",
                        n.id, of
                    ),
                ));
            }
        }
    }

    let known_ids: HashSet<&str> = spec.nodes.iter().map(|n| n.id.as_str()).collect();
    let mut edge_count = 0usize;
    for n in &spec.nodes {
        let mut local_seen: HashSet<&str> = HashSet::new();
        for d in &n.depends_on {
            if !local_seen.insert(d.as_str()) {
                hints.push(issue(
                    "duplicate_dependency",
                    Some(&n.id),
                    format!("节点 {} 重复声明了依赖 {}（已自动去重）", n.id, d),
                ));
                continue;
            }
            if d == &n.id {
                errors.push(issue(
                    "self_dependency",
                    Some(&n.id),
                    format!("节点 {} 不能依赖自身", n.id),
                ));
                continue;
            }
            if !known_ids.contains(d.as_str()) {
                errors.push(issue(
                    "dangling_dependency",
                    Some(&n.id),
                    format!("节点 {} 依赖了不存在的节点 {}", n.id, d),
                ));
                continue;
            }
            edge_count += 1;
        }
    }

    // Kahn topological check on valid unique edges.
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
    let mut topo_order: Vec<&str> = Vec::new();
    while let Some(cur) = q.pop_front() {
        seen_topo += 1;
        topo_order.push(cur);
        for n in &spec.nodes {
            if n.depends_on.iter().any(|d| d == cur) {
                if let Some(e) = indeg.get_mut(n.id.as_str()) {
                    if *e > 0 {
                        *e -= 1;
                    }
                    if *e == 0 {
                        q.push_back(n.id.as_str());
                    }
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
        errors.push(issue(
            "cycle_dependency",
            first,
            format!("工作流 DAG 存在循环依赖，涉及节点: {}", cyclic.join(", ")),
        ));
    }

    // Per-kind checks.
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
                        hints.push(issue("command_inherits_verify", Some(&n.id), format!("命令节点「{}」未配置固定命令：运行时将优先继承父任务验收命令，若父级未配置且目录无法探测命令则可能失败；如需开箱即用建议补充 command", n.title)));
                    } else {
                        errors.push(issue("command_missing_command", Some(&n.id), format!("命令节点「{}」未配置 command / verifyCommands，且父任务验收命令与目录自动探测均为空，执行时必然失败", n.title)));
                    }
                } else if !has_direct && has_parent {
                    hints.push(issue(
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
                    hints.push(issue("agent_goal_default", Some(&n.id), format!("智能体节点「{}」未填写 goal，将使用节点标题生成默认目标；建议明确交付物与边界", n.title)));
                }
            }
            "mobile" => {
                if let Some(ms) = &n.mobile {
                    if ms.steps.is_empty() {
                        hints.push(issue("mobile_no_steps", Some(&n.id), format!("移动端验收节点「{}」未配置 steps 断言步骤，将只验证构建/安装/启动链路；如需 UI 回归请补充断言步骤", n.title)));
                    }
                } else if !ctx.has_parent_mobile {
                    hints.push(issue("mobile_default_platform", Some(&n.id), format!("移动端节点「{}」未单独配置 mobile 参数，默认使用 platform=ios 与父级默认配置", n.title)));
                }
            }
            "gate" if n.goal.as_deref().unwrap_or("").trim().is_empty() => {
                hints.push(issue(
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

    // Graph-level quality warnings.
    let verify_anchors = spec
        .nodes
        .iter()
        .filter(|n| matches!(n.kind.as_str(), "command" | "mobile") && !n.optional.unwrap_or(false))
        .count();
    if !spec.nodes.is_empty() && verify_anchors == 0 {
        warnings.push(issue("no_independent_verify", None, "图中没有非可选的 command/mobile 独立验收锚点节点，交付质量主要依赖 Agent 自报；建议至少保留一个独立命令或移动端复验节点"));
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
                    let (ra, rb) = (find(&mut parent_uf, ui), find(&mut parent_uf, di));
                    if ra != rb {
                        parent_uf[ra] = rb;
                    }
                }
            }
        }
    }
    let mut roots: HashSet<usize> = HashSet::new();
    for i in 0..uniq_nodes.len() {
        let r = find(&mut parent_uf, i);
        roots.insert(r);
    }
    let components = roots.len().max(if spec.nodes.is_empty() { 0 } else { 1 });
    if components > 1 {
        warnings.push(issue("disconnected_graph", None, format!("当前 DAG 包含 {} 个互不相连的独立子图，请确认这是有意安排的完全独立并行组（若期望最终汇合请补充汇聚节点）", components)));
    }

    // Critical-path & parallel cwd contention analysis (skip on invalid/cyclic graph).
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
                    if let Some(&w) = weight.get(d.as_str()) {
                        if w > best_up {
                            best_up = w;
                        }
                    }
                }
                let w = best_up.saturating_add(dur);
                if w > estimated_timeout_sec {
                    estimated_timeout_sec = w;
                }
                weight.insert(n.id.as_str(), w);
            }
        }

        // Descendant sets for concurrency/cwd conflict check (bounded at 64 nodes).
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
                    && node_exec_cwd(a.cwd.as_deref(), &base_cwd_str)
                        == node_exec_cwd(b.cwd.as_deref(), &base_cwd_str)
                {
                    cwd_pairs += 1;
                    warnings.push(issue("parallel_cwd_contention", Some(&b.id), format!("节点「{}」与「{}」无先后依赖但目标工作目录相同，运行时会按目录互斥串行执行以避免文件冲突（如需真正并行请分配不同 cwd）", a.title, b.title)));
                }
            }
        }
    }

    for n in &spec.nodes {
        if matches!(n.isolation_mode.as_deref(), Some("worktree") | Some("pool")) {
            warnings.push(issue("isolated_child_workspace", Some(&n.id), format!("节点「{}」配置了 {} 隔离模式，子任务代码改动不会自动回流父集成工作区；仅建议用于只读扫描或独立审查类节点", n.title, n.isolation_mode.as_deref().unwrap_or(""))));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::{interpolate_text, validate_dag};
    use serde_json::json;

    fn spec(v: serde_json::Value) -> WorkflowSpec {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn gate_kind_and_node_constraints_validate() {
        let s = spec(json!({ "nodes": [
            { "id": "a", "title": "A", "kind": "agent", "goal": "do {{goal}}" },
            { "id": "g", "title": "审批", "kind": "gate", "goal": "确认上线", "dependsOn": ["a"] },
            { "id": "c", "title": "验收", "kind": "command", "command": "true", "dependsOn": ["g"], "autoRetry": 2, "onFailure": "skip" }
        ]}));
        assert!(validate_dag(&s).is_ok());
        let bad_id = spec(
            json!({ "nodes": [{ "id": "has space", "title": "A", "kind": "command", "command": "true" }] }),
        );
        assert!(validate_dag(&bad_id).is_err());
        let bad_retry = spec(
            json!({ "nodes": [{ "id": "a", "title": "A", "kind": "command", "command": "true", "autoRetry": 9 }] }),
        );
        assert!(validate_dag(&bad_retry).is_err());
        let bad_of = spec(
            json!({ "nodes": [{ "id": "a", "title": "A", "kind": "command", "command": "true", "onFailure": "explode" }] }),
        );
        assert!(validate_dag(&bad_of).is_err());
    }

    #[test]
    fn command_missing_command_is_error_in_instance_and_hint_in_template() {
        let s = spec(json!({ "nodes": [{ "id": "c", "title": "复验", "kind": "command" }] }));
        let mut ctx = ValidateContext::default();
        let v_inst = validate_workflow_spec(&s, &ctx);
        assert!(!v_inst.ok);
        assert!(v_inst
            .errors
            .iter()
            .any(|e| e.code == "command_missing_command"));

        ctx.mode = "template".into();
        let v_tpl = validate_workflow_spec(&s, &ctx);
        assert!(
            v_tpl.ok,
            "template without fixed command is allowed via inheritance hint: {:?}",
            v_tpl.errors
        );
        assert!(v_tpl
            .hints
            .iter()
            .any(|h| h.code == "command_inherits_verify"));

        ctx.mode = "instance".into();
        ctx.detected_commands = vec!["cargo test".into()];
        let v_det = validate_workflow_spec(&s, &ctx);
        assert!(v_det.ok, "cwd auto-detected command satisfies command node");
    }

    #[test]
    fn warnings_cover_verify_anchor_components_and_cwd_contention() {
        let s = spec(json!({
            "maxParallel": 4,
            "nodes": [
                { "id": "a1", "title": "A1", "kind": "agent", "goal": "x" },
                { "id": "a2", "title": "A2", "kind": "agent", "goal": "y" }
            ]
        }));
        let ctx = ValidateContext {
            mode: "instance".into(),
            base_cwd: Some("/tmp".into()),
            ..Default::default()
        };
        let v = validate_workflow_spec(&s, &ctx);
        assert!(v.ok);
        assert!(v.warnings.iter().any(|w| w.code == "no_independent_verify"));
        assert!(v.warnings.iter().any(|w| w.code == "disconnected_graph"));
        assert!(v
            .warnings
            .iter()
            .any(|w| w.code == "parallel_cwd_contention"));
        assert_eq!(v.stats.components, 2);
        assert_eq!(v.stats.critical_path_length, 1);

        let s2 = spec(json!({
            "nodes": [
                { "id": "a", "title": "A", "kind": "command", "command": "true", "timeoutSec": 100 },
                { "id": "b", "title": "B", "kind": "command", "command": "true", "timeoutSec": 200, "dependsOn": ["a"] },
                { "id": "c", "title": "C", "kind": "command", "command": "true", "timeoutSec": 300, "dependsOn": ["b"] }
            ]
        }));
        let v2 = validate_workflow_spec(&s2, &ctx);
        assert_eq!(v2.stats.critical_path_length, 3);
        assert_eq!(v2.stats.estimated_timeout_sec, 600);
        assert_eq!(v2.stats.layer_count, 3);
    }

    #[test]
    fn interpolate_text_replaces_supported_placeholders() {
        let out = interpolate_text(
            "目标={{goal}}；cwd={{task.cwd}}；节点={{node.title}}({{node.id}})",
            "交付登录",
            "/repo",
            "impl",
            "实现登录",
        );
        assert_eq!(out, "目标=交付登录；cwd=/repo；节点=实现登录(impl)");
    }
}
