//! Pure workflow preflight validation and topology statistics.
//! Zero filesystem or network I/O: callers supply context and an optional path normalizer.

use crate::graph::{
    connected_component_count, dedup_strings, reachable_upstream_from, topo_layers_nodes,
    valid_node_id, valid_node_kind,
};
use crate::model::{WorkflowNodeSpec, WorkflowSpec};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreflightIssue {
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreflightStats {
    pub node_count: usize,
    pub edge_count: usize,
    pub layer_count: usize,
    pub critical_path_length: usize,
    pub components: usize,
    pub max_parallel: usize,
    pub estimated_timeout_sec: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreflightReport {
    pub ok: bool,
    pub errors: Vec<PreflightIssue>,
    pub warnings: Vec<PreflightIssue>,
    pub hints: Vec<PreflightIssue>,
    pub stats: PreflightStats,
}

#[derive(Debug, Clone)]
pub struct PreflightContext<'a> {
    pub max_parallel: usize,
    pub base_cwd: &'a str,
    pub parent_verify: &'a [String],
    pub detected_cmds: &'a [String],
    pub has_parent_mobile: bool,
    /// `"template"` or `"instance"`.
    pub mode: &'a str,
}

fn issue(code: &str, node_id: Option<&str>, message: impl Into<String>) -> PreflightIssue {
    PreflightIssue {
        code: code.to_string(),
        node_id: node_id.map(|s| s.to_string()),
        message: message.into(),
    }
}

/// Pure lexical CWD resolution without touching the filesystem.
pub fn resolve_cwd_lexical(node_cwd: Option<&str>, base_cwd: &str) -> String {
    let raw = node_cwd.map(str::trim).filter(|s| !s.is_empty());
    let p = match raw {
        Some(c) => {
            let pb = PathBuf::from(c);
            if pb.is_absolute() {
                pb
            } else {
                PathBuf::from(base_cwd).join(pb)
            }
        }
        None => PathBuf::from(base_cwd),
    };
    p.to_string_lossy().into_owned()
}

pub fn preflight_validate_spec(spec: &WorkflowSpec, ctx: &PreflightContext<'_>) -> PreflightReport {
    preflight_validate_nodes(&spec.nodes, ctx, resolve_cwd_lexical)
}

pub fn preflight_validate_nodes<F>(
    nodes: &[WorkflowNodeSpec],
    ctx: &PreflightContext<'_>,
    resolve_cwd: F,
) -> PreflightReport
where
    F: Fn(Option<&str>, &str) -> String,
{
    let mut errors: Vec<PreflightIssue> = Vec::new();
    let mut warnings: Vec<PreflightIssue> = Vec::new();
    let mut hints: Vec<PreflightIssue> = Vec::new();

    if nodes.is_empty() {
        errors.push(issue("empty_graph", None, "工作流至少需要一个节点"));
    }
    if nodes.len() > 64 {
        errors.push(issue(
            "too_many_nodes",
            None,
            format!("节点数 {} 超过上限 64", nodes.len()),
        ));
    }
    if !(1..=16).contains(&ctx.max_parallel) {
        errors.push(issue(
            "invalid_max_parallel",
            None,
            "maxParallel 必须在 1..=16 之间",
        ));
    } else if ctx.max_parallel > 8 {
        warnings.push(issue(
            "high_parallelism",
            None,
            format!(
                "maxParallel={} 较高，注意 CPU/内存/设备资源争抢",
                ctx.max_parallel
            ),
        ));
    }

    let mut seen: HashSet<&str> = HashSet::new();
    for n in nodes {
        if !valid_node_id(&n.id) {
            errors.push(issue(
                "invalid_node_id",
                Some(&n.id),
                format!("节点 id 非法: 「{}」", n.id),
            ));
        }
        if !seen.insert(n.id.as_str()) {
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
                format!("节点 {} 类型非法: {}", n.id, n.kind),
            ));
        }
        if n.title.chars().count() > 300 {
            errors.push(issue(
                "invalid_title",
                Some(&n.id),
                format!("节点 {} 标题超过 300 字符上限", n.id),
            ));
        }
        if let Some(t) = n.timeout_sec
            && !(10..=14_400).contains(&t)
        {
            errors.push(issue(
                "invalid_timeout",
                Some(&n.id),
                format!("节点「{}」超时需在 10..=14400 秒之间", n.title),
            ));
        }
        if n.effective_auto_retry() > 5 {
            errors.push(issue(
                "invalid_auto_retry",
                Some(&n.id),
                format!("节点「{}」自动重试次数需在 0..=5 之间", n.title),
            ));
        }
        if let Some(of) = n.on_failure.as_deref()
            && !matches!(of, "gate" | "skip" | "fail")
        {
            errors.push(issue(
                "invalid_on_failure",
                Some(&n.id),
                format!("节点「{}」onFailure 必须是 gate/skip/fail", n.title),
            ));
        }
    }

    let known: HashSet<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
    let mut edge_count = 0usize;
    for n in nodes {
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
                    format!("节点「{}」不能依赖自身", n.title),
                ));
                continue;
            }
            if !known.contains(d.as_str()) {
                errors.push(issue(
                    "dangling_dependency",
                    Some(&n.id),
                    format!("节点「{}」依赖了不存在的节点 {}", n.title, d),
                ));
                continue;
            }
            edge_count += 1;
        }
    }

    // Kahn topological check on valid unique non-self edges.
    let mut indeg: HashMap<&str, usize> = HashMap::new();
    for n in nodes {
        let uniq: HashSet<&str> = n
            .depends_on
            .iter()
            .map(|s| s.as_str())
            .filter(|d| known.contains(d) && *d != n.id.as_str())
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
        for n in nodes {
            if n.id != cur
                && n.depends_on.iter().any(|d| d == cur)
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
        let mut cyclic_seen: HashSet<&str> = HashSet::new();
        let involved: Vec<String> = nodes
            .iter()
            .filter(|n| {
                indeg.get(n.id.as_str()).copied().unwrap_or(0) > 0
                    && cyclic_seen.insert(n.id.as_str())
            })
            .map(|n| n.id.clone())
            .collect();
        errors.push(issue(
            "cycle_dependency",
            involved.first().map(|s| s.as_str()),
            format!("存在循环依赖，涉及节点: {}", involved.join(", ")),
        ));
    }
    let layers = topo_layers_nodes(nodes);

    for n in nodes {
        match n.kind.as_str() {
            "command" => {
                let direct = n
                    .command
                    .as_deref()
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(false)
                    || !n.verify_commands.is_empty();
                let inherited = !ctx.parent_verify.is_empty() || !ctx.detected_cmds.is_empty();
                if !direct && !inherited {
                    if ctx.mode == "template" {
                        hints.push(issue(
                            "command_inherits_verify",
                            Some(&n.id),
                            format!(
                                "命令节点「{}」未写死命令：运行时继承父任务验收命令或目录自动探测",
                                n.title
                            ),
                        ));
                    } else {
                        errors.push(issue(
                            "command_missing_command",
                            Some(&n.id),
                            format!(
                                "命令节点「{}」未配置命令，且当前任务无验收命令可用，执行时会失败；请填写 command 或验收命令",
                                n.title
                            ),
                        ));
                    }
                } else if !direct && inherited {
                    hints.push(issue(
                        "command_inherits_verify",
                        Some(&n.id),
                        format!("命令节点「{}」将继承任务验收命令或自动探测命令", n.title),
                    ));
                }
            }
            "agent" => {
                if n.goal.as_deref().unwrap_or("").trim().is_empty() {
                    hints.push(issue(
                        "agent_goal_default",
                        Some(&n.id),
                        format!(
                            "智能体节点「{}」goal 为空，将用节点标题作为默认目标",
                            n.title
                        ),
                    ));
                }
            }
            "mobile" => {
                if let Some(ms) = &n.mobile {
                    if ms.steps.is_empty() {
                        hints.push(issue(
                            "mobile_no_steps",
                            Some(&n.id),
                            format!(
                                "移动端节点「{}」未配置 steps 断言，默认验证构建/安装/启动",
                                n.title
                            ),
                        ));
                    }
                } else if !ctx.has_parent_mobile {
                    hints.push(issue(
                        "mobile_default_platform",
                        Some(&n.id),
                        format!(
                            "移动端节点「{}」未单独配置 mobile 参数，默认使用 platform=ios 与父级默认配置",
                            n.title
                        ),
                    ));
                }
            }
            "gate" if n.goal.as_deref().unwrap_or("").trim().is_empty() => {
                hints.push(issue(
                    "approval_no_notes",
                    Some(&n.id),
                    format!("审批节点「{}」建议填写放行标准说明", n.title),
                ));
            }
            _ => {}
        }
    }

    let anchors = nodes
        .iter()
        .filter(|n| matches!(n.kind.as_str(), "command" | "mobile") && !n.is_optional())
        .count();
    if !nodes.is_empty() && anchors == 0 {
        warnings.push(issue(
            "no_independent_verify",
            None,
            "缺少非可选的 command/mobile 独立验收节点（交付将主要依赖 Agent 自报）",
        ));
    }

    let components = connected_component_count(nodes);
    if components > 1 {
        warnings.push(issue(
            "disconnected_graph",
            None,
            format!(
                "存在 {} 个互不相连的子图，请确认是否为独立并行编排",
                components
            ),
        ));
    }

    let mut est_timeout = 0u64;
    if !has_cycle {
        let mut weight: HashMap<&str, u64> = HashMap::new();
        for layer in &layers {
            for id in layer {
                if let Some(n) = nodes.iter().find(|x| &x.id == id) {
                    let mut up = 0u64;
                    for d in dedup_strings(&n.depends_on) {
                        if let Some(&w) = weight.get(d.as_str())
                            && w > up
                        {
                            up = w;
                        }
                    }
                    let w = up.saturating_add(n.effective_timeout_sec());
                    if w > est_timeout {
                        est_timeout = w;
                    }
                    weight.insert(n.id.as_str(), w);
                }
            }
        }
        let mut cwd_warned = 0;
        let mut resolved_cwds: Vec<Option<String>> = vec![None; nodes.len()];
        'cwd_pairs: for i in 0..nodes.len() {
            for j in (i + 1)..nodes.len() {
                if cwd_warned >= 8 {
                    break 'cwd_pairs;
                }
                let (a, b) = (&nodes[i], &nodes[j]);
                if a.id == b.id {
                    continue;
                }
                if reachable_upstream_from(nodes, &a.id, &b.id)
                    || reachable_upstream_from(nodes, &b.id, &a.id)
                {
                    continue;
                }
                if resolved_cwds[i].is_none() {
                    resolved_cwds[i] = Some(resolve_cwd(a.cwd.as_deref(), ctx.base_cwd));
                }
                if resolved_cwds[j].is_none() {
                    resolved_cwds[j] = Some(resolve_cwd(b.cwd.as_deref(), ctx.base_cwd));
                }
                if resolved_cwds[i] == resolved_cwds[j] {
                    cwd_warned += 1;
                    warnings.push(issue(
                        "parallel_cwd_contention",
                        Some(&b.id),
                        format!(
                            "「{}」与「{}」无依赖关系但目录相同，运行时互斥串行",
                            a.title, b.title
                        ),
                    ));
                }
            }
        }
    }

    for n in nodes {
        if matches!(n.isolation_mode.as_deref(), Some("worktree") | Some("pool")) {
            warnings.push(issue(
                "isolated_child_workspace",
                Some(&n.id),
                format!(
                    "「{}」使用 {} 隔离目录，代码改动不会自动回流父集成目录（仅适合只读审查/扫描）",
                    n.title,
                    n.isolation_mode.as_deref().unwrap_or("")
                ),
            ));
        }
    }

    PreflightReport {
        ok: errors.is_empty(),
        errors,
        warnings,
        hints,
        stats: PreflightStats {
            node_count: nodes.len(),
            edge_count,
            layer_count: if has_cycle { 0 } else { layers.len() },
            critical_path_length: if has_cycle { 0 } else { layers.len() },
            components,
            max_parallel: ctx.max_parallel.clamp(1, 16),
            estimated_timeout_sec: est_timeout,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, kind: &str, deps: &[&str]) -> WorkflowNodeSpec {
        WorkflowNodeSpec {
            id: id.into(),
            title: format!("节点{}", id),
            kind: kind.into(),
            goal: None,
            cwd: None,
            driver_kind: None,
            isolation_mode: None,
            verify_commands: vec![],
            command: if kind == "command" {
                Some(format!("echo {}", id))
            } else {
                None
            },
            mobile: None,
            depends_on: deps.iter().map(|s| s.to_string()).collect(),
            optional: None,
            timeout_sec: Some(60),
            autonomy_profile: None,
            protected_paths: vec![],
            locked: None,
            origin: None,
            notes: None,
            auto_retry: None,
            on_failure: None,
        }
    }

    #[test]
    fn template_vs_instance_missing_command_and_verify_anchors() {
        let mut bare = node("c", "command", &[]);
        bare.command = None;

        let tpl_ctx = PreflightContext {
            max_parallel: 3,
            base_cwd: "/tmp",
            parent_verify: &[],
            detected_cmds: &[],
            has_parent_mobile: false,
            mode: "template",
        };
        let v_tpl =
            preflight_validate_nodes(std::slice::from_ref(&bare), &tpl_ctx, resolve_cwd_lexical);
        assert!(v_tpl.ok);
        assert!(
            v_tpl
                .hints
                .iter()
                .any(|h| h.code == "command_inherits_verify")
        );
        assert!(v_tpl.warnings.is_empty());

        let inst_ctx = PreflightContext {
            mode: "instance",
            ..tpl_ctx
        };
        let v_inst = preflight_validate_nodes(&[bare], &inst_ctx, resolve_cwd_lexical);
        assert!(!v_inst.ok);
        assert!(
            v_inst
                .errors
                .iter()
                .any(|e| e.code == "command_missing_command")
        );

        let agent_only = vec![node("a", "agent", &[])];
        let v_ag = preflight_validate_nodes(&agent_only, &inst_ctx, resolve_cwd_lexical);
        assert!(v_ag.ok);
        assert!(
            v_ag.warnings
                .iter()
                .any(|w| w.code == "no_independent_verify")
        );
    }

    #[test]
    fn detects_cycle_disconnected_and_parallel_cwd_contention() {
        let cyclic = vec![node("a", "command", &["b"]), node("b", "command", &["a"])];
        let ctx = PreflightContext {
            max_parallel: 3,
            base_cwd: "/repo",
            parent_verify: &[],
            detected_cmds: &[],
            has_parent_mobile: false,
            mode: "instance",
        };
        let r = preflight_validate_nodes(&cyclic, &ctx, resolve_cwd_lexical);
        assert!(!r.ok);
        assert!(r.errors.iter().any(|e| e.code == "cycle_dependency"));
        assert_eq!(r.stats.layer_count, 0);

        let parallel = vec![node("a", "command", &[]), node("b", "command", &[])];
        let r2 = preflight_validate_nodes(&parallel, &ctx, resolve_cwd_lexical);
        assert!(r2.ok);
        assert_eq!(r2.stats.components, 2);
        assert!(r2.warnings.iter().any(|w| w.code == "disconnected_graph"));
        assert!(
            r2.warnings
                .iter()
                .any(|w| w.code == "parallel_cwd_contention")
        );
    }

    #[test]
    fn enforces_title_limit_duplicate_and_self_dependency_rules() {
        let ctx = PreflightContext {
            max_parallel: 3,
            base_cwd: "/repo",
            parent_verify: &[],
            detected_cmds: &[],
            has_parent_mobile: false,
            mode: "instance",
        };

        let mut long_title = node("a", "command", &[]);
        long_title.title = "标".repeat(301);
        let r_title = preflight_validate_nodes(&[long_title], &ctx, resolve_cwd_lexical);
        assert!(!r_title.ok);
        assert!(r_title.errors.iter().any(|e| e.code == "invalid_title"));

        let mut exact_title = node("a", "command", &[]);
        exact_title.title = "标".repeat(300);
        let r_ok_title = preflight_validate_nodes(&[exact_title], &ctx, resolve_cwd_lexical);
        assert!(r_ok_title.ok);
        assert!(!r_ok_title.errors.iter().any(|e| e.code == "invalid_title"));

        let dup_dep = vec![node("a", "command", &[]), node("b", "command", &["a", "a"])];
        let r_dup = preflight_validate_nodes(&dup_dep, &ctx, resolve_cwd_lexical);
        assert!(r_dup.ok);
        assert_eq!(r_dup.stats.edge_count, 1);
        assert!(
            r_dup
                .hints
                .iter()
                .any(|h| h.code == "duplicate_dependency" && h.node_id.as_deref() == Some("b"))
        );

        let self_dep = vec![node("a", "command", &["a"])];
        let r_self = preflight_validate_nodes(&self_dep, &ctx, resolve_cwd_lexical);
        assert!(!r_self.ok);
        assert_eq!(
            r_self
                .errors
                .iter()
                .filter(|e| e.code == "self_dependency")
                .count(),
            1
        );
        assert!(
            !r_self
                .errors
                .iter()
                .any(|e| e.code == "dangling_dependency")
        );
        assert!(!r_self.errors.iter().any(|e| e.code == "cycle_dependency"));
    }

    #[test]
    fn mobile_default_platform_duplicate_id_cwd_guard_and_unified_timeouts() {
        let mut mob = node("m", "mobile", &[]);
        mob.timeout_sec = None;

        let ctx_no_parent = PreflightContext {
            max_parallel: 3,
            base_cwd: "/repo",
            parent_verify: &[],
            detected_cmds: &[],
            has_parent_mobile: false,
            mode: "instance",
        };
        let r_no_parent = preflight_validate_nodes(
            std::slice::from_ref(&mob),
            &ctx_no_parent,
            resolve_cwd_lexical,
        );
        assert!(r_no_parent.ok);
        assert!(
            r_no_parent
                .hints
                .iter()
                .any(|h| h.code == "mobile_default_platform")
        );
        assert!(
            !r_no_parent
                .hints
                .iter()
                .any(|h| h.code == "mobile_no_steps")
        );
        assert_eq!(
            r_no_parent.stats.estimated_timeout_sec,
            crate::model::DEFAULT_NODE_TIMEOUT_SEC
        );

        let ctx_with_parent = PreflightContext {
            has_parent_mobile: true,
            ..ctx_no_parent
        };
        let r_with_parent = preflight_validate_nodes(&[mob], &ctx_with_parent, resolve_cwd_lexical);
        assert!(r_with_parent.ok);
        assert!(
            !r_with_parent
                .hints
                .iter()
                .any(|h| h.code == "mobile_default_platform")
        );
        assert!(
            !r_with_parent
                .hints
                .iter()
                .any(|h| h.code == "mobile_no_steps")
        );

        // Duplicate node IDs must not trigger parallel_cwd_contention against themselves.
        let dup_ids = vec![node("same", "command", &[]), node("same", "command", &[])];
        let r_dup_ids = preflight_validate_nodes(&dup_ids, &ctx_no_parent, resolve_cwd_lexical);
        assert!(!r_dup_ids.ok);
        assert!(
            r_dup_ids
                .errors
                .iter()
                .any(|e| e.code == "duplicate_node_id")
        );
        assert!(
            !r_dup_ids
                .warnings
                .iter()
                .any(|w| w.code == "parallel_cwd_contention")
        );

        // Non-agent and agent nodes without explicit timeout_sec both default to 2700s.
        let mut cmd = node("c", "command", &[]);
        cmd.timeout_sec = None;
        let mut ag = node("a", "agent", &["c"]);
        ag.timeout_sec = None;
        let r_to = preflight_validate_nodes(&[cmd, ag], &ctx_no_parent, resolve_cwd_lexical);
        assert!(r_to.ok);
        assert_eq!(r_to.stats.estimated_timeout_sec, 5400);
    }

    #[test]
    fn preflight_validate_resolves_cwd_at_most_once_per_node_on_parallel_graph() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let mut parallel = Vec::new();
        for i in 0..15 {
            let mut n = node(&format!("p{i}"), "command", &[]);
            n.cwd = Some(format!("/repo/dir-{}", i % 5));
            parallel.push(n);
        }
        let ctx = PreflightContext {
            max_parallel: 4,
            base_cwd: "/repo",
            parent_verify: &[],
            detected_cmds: &[],
            has_parent_mobile: false,
            mode: "instance",
        };
        let calls = AtomicUsize::new(0);
        let r = preflight_validate_nodes(&parallel, &ctx, |node_cwd, base_cwd| {
            calls.fetch_add(1, Ordering::SeqCst);
            resolve_cwd_lexical(node_cwd, base_cwd)
        });
        assert!(r.ok);
        let total_calls = calls.load(Ordering::SeqCst);
        assert!(
            total_calls <= parallel.len(),
            "resolve_cwd must be called at most N={} times, got {}",
            parallel.len(),
            total_calls
        );
        let contention_warnings = r
            .warnings
            .iter()
            .filter(|w| w.code == "parallel_cwd_contention")
            .count();
        assert_eq!(contention_warnings, 8);
    }
}
