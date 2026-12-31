use crate::error::{DomainError, DomainIssue};
use crate::model::{WorkflowNodeSpec, WorkflowSpec};
use std::collections::{HashMap, HashSet, VecDeque};

pub fn valid_node_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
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
    if let Some(mp) = spec.max_parallel
        && !(1..=16).contains(&mp)
    {
        return Err(format!("maxParallel 必须在 1..=16 之间（当前 {}）", mp));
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
        if let Some(t) = n.timeout_sec
            && !(10..=14_400).contains(&t)
        {
            return Err(format!("节点 {} timeoutSec 必须在 10..=14400 秒之间", n.id));
        }
        if let Some(r) = n.auto_retry
            && r > 5
        {
            return Err(format!("节点 {} autoRetry 必须在 0..=5 之间", n.id));
        }
        if let Some(of) = n.on_failure.as_deref()
            && !matches!(of, "gate" | "skip" | "fail")
        {
            return Err(format!("节点 {} onFailure 必须是 gate/skip/fail", n.id));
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
            if n.depends_on.iter().any(|d| d == cur)
                && let Some(e) = indeg.get_mut(n.id.as_str())
            {
                *e -= 1;
                if *e == 0 {
                    q.push_back(n.id.as_str());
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

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, kind: &str, depends_on: &[&str]) -> WorkflowNodeSpec {
        WorkflowNodeSpec {
            id: id.into(),
            title: format!("Node {id}"),
            kind: kind.into(),
            goal: None,
            cwd: None,
            driver_kind: None,
            isolation_mode: None,
            verify_commands: Vec::new(),
            command: None,
            mobile: None,
            depends_on: depends_on.iter().map(|s| (*s).to_string()).collect(),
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

    fn spec(nodes: Vec<WorkflowNodeSpec>) -> WorkflowSpec {
        WorkflowSpec {
            name: None,
            max_parallel: None,
            graph_version: 1,
            nodes,
        }
    }

    #[test]
    fn valid_node_id_accepts_valid_and_rejects_invalid_and_whitespace() {
        assert!(valid_node_id("a"));
        assert!(valid_node_id("node_1-2.3"));
        assert!(valid_node_id(&"a".repeat(64)));

        assert!(!valid_node_id(""));
        assert!(!valid_node_id("   "));
        assert!(!valid_node_id(" node"));
        assert!(!valid_node_id("node "));
        assert!(!valid_node_id(" node "));
        assert!(!valid_node_id("\tnode"));
        assert!(!valid_node_id("node\n"));
        assert!(!valid_node_id("has space"));
        assert!(!valid_node_id(&"a".repeat(65)));
        assert!(!valid_node_id("节点"));
        assert!(!valid_node_id("a/b"));
        assert!(!valid_node_id("a:b"));
    }

    #[test]
    fn valid_node_kind_matches_allowed_kinds_only() {
        for kind in ["agent", "command", "mobile", "gate"] {
            assert!(valid_node_kind(kind));
        }
        for kind in ["", "Agent", " agent", "agent ", "script", "unknown"] {
            assert!(!valid_node_kind(kind));
        }
    }

    #[test]
    fn validate_dag_enforces_node_count_and_max_parallel_limits() {
        let empty = spec(vec![]);
        assert!(validate_dag(&empty).unwrap_err().contains("不能为空"));

        let nodes_64: Vec<_> = (0..64)
            .map(|i| node(&format!("n{i}"), "agent", &[]))
            .collect();
        assert!(validate_dag(&spec(nodes_64)).is_ok());

        let nodes_65: Vec<_> = (0..65)
            .map(|i| node(&format!("n{i}"), "agent", &[]))
            .collect();
        assert!(validate_dag(&spec(nodes_65)).unwrap_err().contains("64"));

        for mp in [1, 16] {
            let mut s = spec(vec![node("a", "agent", &[])]);
            s.max_parallel = Some(mp);
            assert!(validate_dag(&s).is_ok());
        }
        for mp in [0, 17] {
            let mut s = spec(vec![node("a", "agent", &[])]);
            s.max_parallel = Some(mp);
            assert!(validate_dag(&s).unwrap_err().contains("maxParallel"));
        }
    }

    #[test]
    fn validate_dag_enforces_node_field_constraints() {
        for bad_id in ["", " a", "a ", "has space"] {
            let s = spec(vec![node(bad_id, "agent", &[])]);
            assert!(validate_dag(&s).unwrap_err().contains("节点 id 非法"));
        }

        let dup = spec(vec![node("a", "agent", &[]), node("a", "command", &[])]);
        assert!(validate_dag(&dup).unwrap_err().contains("重复节点 id"));

        let bad_kind = spec(vec![node("a", "shell", &[])]);
        assert!(validate_dag(&bad_kind).unwrap_err().contains("kind"));

        for t in [10, 14_400] {
            let mut n = node("a", "command", &[]);
            n.timeout_sec = Some(t);
            assert!(validate_dag(&spec(vec![n])).is_ok());
        }
        for t in [0, 9, 14_401] {
            let mut n = node("a", "command", &[]);
            n.timeout_sec = Some(t);
            assert!(
                validate_dag(&spec(vec![n]))
                    .unwrap_err()
                    .contains("timeoutSec")
            );
        }

        for r in [0, 5] {
            let mut n = node("a", "command", &[]);
            n.auto_retry = Some(r);
            assert!(validate_dag(&spec(vec![n])).is_ok());
        }
        let mut bad_retry = node("a", "command", &[]);
        bad_retry.auto_retry = Some(6);
        assert!(
            validate_dag(&spec(vec![bad_retry]))
                .unwrap_err()
                .contains("autoRetry")
        );

        for of in ["gate", "skip", "fail"] {
            let mut n = node("a", "command", &[]);
            n.on_failure = Some(of.into());
            assert!(validate_dag(&spec(vec![n])).is_ok());
        }
        let mut bad_of = node("a", "command", &[]);
        bad_of.on_failure = Some("abort".into());
        assert!(
            validate_dag(&spec(vec![bad_of]))
                .unwrap_err()
                .contains("onFailure")
        );
    }

    #[test]
    fn validate_dag_detects_missing_self_and_cyclic_dependencies() {
        let missing = spec(vec![node("a", "agent", &["ghost"])]);
        assert!(validate_dag(&missing).unwrap_err().contains("不存在的节点"));

        let self_dep = spec(vec![node("a", "agent", &["a"])]);
        assert!(
            validate_dag(&self_dep)
                .unwrap_err()
                .contains("不能依赖自身")
        );

        let cycle2 = spec(vec![
            node("a", "agent", &["b"]),
            node("b", "command", &["a"]),
        ]);
        assert!(validate_dag(&cycle2).unwrap_err().contains("循环依赖"));

        let cycle3 = spec(vec![
            node("root", "agent", &[]),
            node("a", "agent", &["c", "root"]),
            node("b", "command", &["a"]),
            node("c", "gate", &["b"]),
        ]);
        assert!(validate_dag(&cycle3).unwrap_err().contains("循环依赖"));

        let diamond = spec(vec![
            node("a", "agent", &[]),
            node("b", "command", &["a"]),
            node("c", "mobile", &["a"]),
            node("d", "gate", &["b", "c", "b"]),
        ]);
        assert!(validate_dag(&diamond).is_ok());
    }

    #[test]
    fn validate_dag_domain_wraps_errors_in_validation_failed() {
        let valid = spec(vec![node("a", "agent", &[])]);
        assert!(validate_dag_domain(&valid).is_ok());

        let invalid = spec(vec![]);
        let err = validate_dag_domain(&invalid).unwrap_err();
        assert_eq!(
            err,
            DomainError::ValidationFailed {
                issues: vec![DomainIssue {
                    code: "dag_invalid".into(),
                    message: "workflowSpec.nodes 不能为空".into(),
                    node_id: None,
                    field: Some("nodes".into()),
                }],
            }
        );
    }

    #[test]
    fn topo_layers_handles_diamond_unknown_dep_and_cycles_safely() {
        assert!(topo_layers(&spec(vec![])).is_empty());

        let diamond = spec(vec![
            node("a", "agent", &[]),
            node("b", "agent", &[]),
            node("c", "command", &["a", "b"]),
            node("d", "gate", &["c"]),
        ]);
        assert_eq!(
            topo_layers(&diamond),
            vec![
                vec!["a".to_string(), "b".to_string()],
                vec!["c".to_string()],
                vec!["d".to_string()],
            ]
        );

        let unknown_dep = spec(vec![
            node("a", "agent", &["missing"]),
            node("b", "command", &["a"]),
        ]);
        assert_eq!(
            topo_layers(&unknown_dep),
            vec![vec!["a".to_string()], vec!["b".to_string()]]
        );

        let pure_cycle = spec(vec![node("a", "agent", &["b"]), node("b", "agent", &["a"])]);
        assert!(topo_layers(&pure_cycle).is_empty());

        let partial_cycle = spec(vec![
            node("root", "agent", &[]),
            node("a", "agent", &["root", "b"]),
            node("b", "agent", &["a"]),
        ]);
        assert_eq!(topo_layers(&partial_cycle), vec![vec!["root".to_string()]]);
    }

    #[test]
    fn downstream_closure_traverses_dag_deduplicates_and_stops_on_cycles() {
        let diamond = spec(vec![
            node("a", "agent", &[]),
            node("b", "command", &["a"]),
            node("c", "command", &["a"]),
            node("d", "gate", &["b", "c"]),
            node("isolated", "agent", &[]),
        ]);
        assert_eq!(
            downstream_closure(&diamond, "a"),
            vec!["b".to_string(), "c".to_string(), "d".to_string()]
        );
        assert!(downstream_closure(&diamond, "d").is_empty());
        assert!(downstream_closure(&diamond, "unknown").is_empty());

        let cyclic = spec(vec![
            node("a", "agent", &["b"]),
            node("b", "command", &["a"]),
        ]);
        assert_eq!(downstream_closure(&cyclic, "a"), vec!["b".to_string()]);
    }
}
