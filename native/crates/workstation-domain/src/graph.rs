use crate::error::{DomainError, DomainIssue};
use crate::model::{WorkflowNodeSpec, WorkflowSpec};
use std::collections::{HashMap, HashSet, VecDeque};

pub fn valid_node_id(id: &str) -> bool {
    let t = id.trim();
    !t.is_empty()
        && t.len() <= 64
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
}

pub fn valid_node_kind(kind: &str) -> bool {
    matches!(kind, "agent" | "command" | "mobile" | "gate")
}

pub fn validate_dag(spec: &WorkflowSpec) -> Result<(), String> {
    if spec.nodes.is_empty() {
        return Err("workflowSpec.nodes 不能为空".into());
    }
    if spec.nodes.len() > 64 {
        return Err("单个工作流最多 64 个节点".into());
    }
    if let Some(mp) = spec.max_parallel {
        if !(1..=16).contains(&mp) {
            return Err(format!("maxParallel 必须在 1..=16 之间（当前 {}）", mp));
        }
    }
    let mut ids = HashSet::new();
    for n in &spec.nodes {
        if !valid_node_id(&n.id) {
            return Err(format!(
                "节点 id 非法（仅允许 1..=64 位字母、数字与 _. - 且不含空格）: 「{}」",
                n.id
            ));
        }
        if !ids.insert(n.id.clone()) {
            return Err(format!("重复节点 id: {}", n.id));
        }
        if !valid_node_kind(&n.kind) {
            return Err(format!(
                "节点 {} kind 必须是 agent/command/mobile/gate",
                n.id
            ));
        }
        if let Some(t) = n.timeout_sec {
            if !(10..=14_400).contains(&t) {
                return Err(format!("节点 {} timeoutSec 必须在 10..=14400 秒之间", n.id));
            }
        }
        if let Some(r) = n.auto_retry {
            if r > 5 {
                return Err(format!("节点 {} autoRetry 必须在 0..=5 之间", n.id));
            }
        }
        if let Some(of) = n.on_failure.as_deref() {
            if !matches!(of, "gate" | "skip" | "fail") {
                return Err(format!("节点 {} onFailure 必须是 gate/skip/fail", n.id));
            }
        }
    }
    for n in &spec.nodes {
        for d in &n.depends_on {
            if !ids.contains(d) {
                return Err(format!("节点 {} 依赖了不存在的节点 {}", n.id, d));
            }
            if d == &n.id {
                return Err(format!("节点 {} 不能依赖自身", n.id));
            }
        }
    }
    let mut indeg: HashMap<&str, usize> = HashMap::new();
    for n in &spec.nodes {
        let uniq: HashSet<&str> = n.depends_on.iter().map(|s| s.as_str()).collect();
        indeg.insert(n.id.as_str(), uniq.len());
    }
    let mut q: VecDeque<&str> = indeg
        .iter()
        .filter(|(_, d)| **d == 0)
        .map(|(k, _)| *k)
        .collect();
    let mut seen = 0;
    while let Some(cur) = q.pop_front() {
        seen += 1;
        for n in &spec.nodes {
            if n.depends_on.iter().any(|d| d == cur) {
                if let Some(e) = indeg.get_mut(n.id.as_str()) {
                    *e -= 1;
                    if *e == 0 {
                        q.push_back(n.id.as_str());
                    }
                }
            }
        }
    }
    if seen != spec.nodes.len() {
        return Err("工作流 DAG 存在循环依赖，请调整 dependsOn".into());
    }
    Ok(())
}

pub fn validate_dag_domain(spec: &WorkflowSpec) -> Result<(), DomainError> {
    match validate_dag(spec) {
        Ok(()) => Ok(()),
        Err(msg) => Err(DomainError::ValidationFailed {
            issues: vec![DomainIssue {
                code: "dag_invalid".into(),
                message: msg,
                node_id: None,
                field: Some("nodes".into()),
            }],
        }),
    }
}

pub fn topo_layers(spec: &WorkflowSpec) -> Vec<Vec<String>> {
    let mut remaining: Vec<&WorkflowNodeSpec> = spec.nodes.iter().collect();
    let mut done: HashSet<String> = HashSet::new();
    let mut layers = Vec::new();
    while !remaining.is_empty() {
        let (ready, next): (Vec<&WorkflowNodeSpec>, Vec<&WorkflowNodeSpec>) =
            remaining.into_iter().partition(|n| {
                n.depends_on
                    .iter()
                    .all(|d| done.contains(d) || !spec.nodes.iter().any(|m| &m.id == d))
            });
        if ready.is_empty() {
            break;
        }
        let ids: Vec<String> = ready.iter().map(|n| n.id.clone()).collect();
        for id in &ids {
            done.insert(id.clone());
        }
        layers.push(ids);
        remaining = next;
    }
    layers
}

pub fn downstream_closure(spec: &WorkflowSpec, start: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut queue = VecDeque::new();
    queue.push_back(start.to_string());
    let mut seen: HashSet<String> = HashSet::new();
    seen.insert(start.to_string());
    while let Some(cur) = queue.pop_front() {
        for n in &spec.nodes {
            if n.depends_on.iter().any(|d| d == &cur) && seen.insert(n.id.clone()) {
                out.push(n.id.clone());
                queue.push_back(n.id.clone());
            }
        }
    }
    out
}
