use crate::graph::validate_dag;
use crate::model::{WorkflowNodeSpec, WorkflowSpec};
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum MergeConflictKind {
    Field,
    DeleteEdit,
    GraphValidation,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MergeConflict {
    pub key: String,
    pub kind: MergeConflictKind,
    pub node_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<String>,
    #[serde(default)]
    pub base: Value,
    #[serde(default)]
    pub local: Value,
    #[serde(default)]
    pub remote: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum MergeResolution {
    UseLocal,
    UseRemote,
    KeepNode,
    DeleteNode,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Merge3Outcome {
    pub nodes: Vec<WorkflowNodeSpec>,
    pub conflicts: Vec<MergeConflict>,
    pub infos: Vec<String>,
    pub origins: BTreeMap<String, BTreeMap<String, String>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Merge3SpecOutcome {
    pub spec: WorkflowSpec,
    pub conflicts: Vec<MergeConflict>,
    pub graph_errors: Vec<String>,
    pub infos: Vec<String>,
}

fn scalar3_val(b: &Value, l: &Value, r: &Value) -> (Value, Option<&'static str>) {
    if l == r {
        return (l.clone(), Some(if l == b { "base" } else { "both_same" }));
    }
    if l == b {
        return (r.clone(), Some("remote"));
    }
    if r == b {
        return (l.clone(), Some("local"));
    }
    (l.clone(), None)
}

fn scalar3<T: Serialize + DeserializeOwned + Clone>(b: &T, l: &T, r: &T) -> (T, bool) {
    let bv = serde_json::to_value(b).unwrap_or(Value::Null);
    let lv = serde_json::to_value(l).unwrap_or(Value::Null);
    let rv = serde_json::to_value(r).unwrap_or(Value::Null);
    let (v, o) = scalar3_val(&bv, &lv, &rv);
    (
        serde_json::from_value(v).unwrap_or_else(|_| l.clone()),
        o.is_none(),
    )
}

fn merge_dep_lists(b: &[String], l: &[String], r: &[String]) -> Vec<String> {
    let bs: BTreeSet<&str> = b.iter().map(|s| s.as_str()).collect();
    let ls: BTreeSet<&str> = l.iter().map(|s| s.as_str()).collect();
    let rs: BTreeSet<&str> = r.iter().map(|s| s.as_str()).collect();
    let universe: BTreeSet<&str> = bs.union(&ls).chain(bs.union(&rs)).copied().collect();
    let mut out: Vec<String> = Vec::new();
    for el in universe {
        let in_b = bs.contains(el);
        let in_l = ls.contains(el);
        let in_r = rs.contains(el);
        let keep = if in_l == in_b {
            in_r
        } else if in_r == in_b {
            in_l
        } else {
            in_l && in_r
        };
        if keep {
            out.push(el.to_string());
        }
    }
    out
}

fn obj_of(n: &WorkflowNodeSpec) -> Map<String, Value> {
    match serde_json::to_value(n).unwrap_or(Value::Null) {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

fn get_field(map: &Map<String, Value>, f: &str) -> Value {
    map.get(f).cloned().unwrap_or(Value::Null)
}

pub fn merge3_nodes(
    base: &[WorkflowNodeSpec],
    local: &[WorkflowNodeSpec],
    remote: &[WorkflowNodeSpec],
) -> Merge3Outcome {
    merge3_nodes_inner(base, local, remote, &BTreeMap::new())
}

pub fn merge3_nodes_with_resolutions(
    base: &[WorkflowNodeSpec],
    local: &[WorkflowNodeSpec],
    remote: &[WorkflowNodeSpec],
    resolutions: &BTreeMap<String, MergeResolution>,
) -> Merge3Outcome {
    merge3_nodes_inner(base, local, remote, resolutions)
}

fn merge3_nodes_inner(
    base: &[WorkflowNodeSpec],
    local: &[WorkflowNodeSpec],
    remote: &[WorkflowNodeSpec],
    resolutions: &BTreeMap<String, MergeResolution>,
) -> Merge3Outcome {
    let b_map: BTreeMap<&str, &WorkflowNodeSpec> =
        base.iter().map(|n| (n.id.as_str(), n)).collect();
    let l_map: BTreeMap<&str, &WorkflowNodeSpec> =
        local.iter().map(|n| (n.id.as_str(), n)).collect();
    let r_map: BTreeMap<&str, &WorkflowNodeSpec> =
        remote.iter().map(|n| (n.id.as_str(), n)).collect();

    let mut order: Vec<&str> = Vec::new();
    for n in base.iter().chain(local.iter()).chain(remote.iter()) {
        if !order.contains(&n.id.as_str()) {
            order.push(n.id.as_str());
        }
    }

    let mut nodes = Vec::new();
    let mut conflicts = Vec::new();
    let mut infos = Vec::new();
    let mut origins: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();

    for id in order {
        let b = b_map.get(id).copied();
        let l = l_map.get(id).copied();
        let r = r_map.get(id).copied();
        match (b, l, r) {
            (Some(bn), None, Some(rn)) => {
                if bn == rn {
                    infos.push(format!("本地删除节点 {}（远端未改）→ 接受删除", id));
                    continue;
                }
                let key = format!("del:{}", id);
                if resolutions.get(&key) == Some(&MergeResolution::DeleteNode) {
                    infos.push(format!("裁决：删除节点 {}", id));
                    continue;
                }
                if !resolutions.contains_key(&key) {
                    conflicts.push(MergeConflict {
                        key,
                        kind: MergeConflictKind::DeleteEdit,
                        node_id: id.to_string(),
                        field: None,
                        side: Some("local_deleted".into()),
                        base: serde_json::to_value(bn).unwrap_or(Value::Null),
                        local: Value::Null,
                        remote: serde_json::to_value(rn).unwrap_or(Value::Null),
                    });
                }
                nodes.push(rn.clone());
                origins.insert(id.to_string(), BTreeMap::new());
                continue;
            }
            (Some(bn), Some(ln), None) => {
                if bn == ln {
                    infos.push(format!("远端删除节点 {}（本地未改）→ 接受删除", id));
                    continue;
                }
                let key = format!("del:{}", id);
                if resolutions.get(&key) == Some(&MergeResolution::DeleteNode) {
                    infos.push(format!("裁决：删除节点 {}", id));
                    continue;
                }
                if !resolutions.contains_key(&key) {
                    conflicts.push(MergeConflict {
                        key,
                        kind: MergeConflictKind::DeleteEdit,
                        node_id: id.to_string(),
                        field: None,
                        side: Some("remote_deleted".into()),
                        base: serde_json::to_value(bn).unwrap_or(Value::Null),
                        local: serde_json::to_value(ln).unwrap_or(Value::Null),
                        remote: Value::Null,
                    });
                }
                nodes.push(ln.clone());
                origins.insert(id.to_string(), BTreeMap::new());
                continue;
            }
            (_, None, None) => continue,
            _ => {}
        }

        let Some(ln) = l.or(r) else { continue };
        let bm = b.map(obj_of).unwrap_or_default();
        let lm = obj_of(ln);
        let rm = r.map(obj_of).unwrap_or_default();

        let mut keys: BTreeSet<String> = bm.keys().cloned().collect();
        keys.extend(lm.keys().cloned());
        keys.extend(rm.keys().cloned());

        let mut out_map: Map<String, Value> = Map::new();
        let mut node_origins = BTreeMap::new();
        for k in keys {
            if k == "depends_on" || k == "dependsOn" {
                continue;
            }
            let bv = get_field(&bm, &k);
            let lv = get_field(&lm, &k);
            let rv = get_field(&rm, &k);
            let (val, origin) = {
                let (v, o) = scalar3_val(&bv, &lv, &rv);
                match o {
                    Some(tag) => (v, tag),
                    None => {
                        let key = format!("{}:{}", id, k);
                        match resolutions.get(&key).copied() {
                            Some(MergeResolution::UseLocal) => (lv, "local"),
                            Some(MergeResolution::UseRemote) => (rv, "remote"),
                            _ => {
                                conflicts.push(MergeConflict {
                                    key,
                                    kind: MergeConflictKind::Field,
                                    node_id: id.to_string(),
                                    field: Some(k.clone()),
                                    side: None,
                                    base: bv,
                                    local: lv,
                                    remote: rv,
                                });
                                (v, "conflict")
                            }
                        }
                    }
                }
            };
            node_origins.insert(k.clone(), origin.to_string());
            out_map.insert(k, val);
        }

        let bd: Vec<String> = b.map(|n| n.depends_on.clone()).unwrap_or_default();
        let ld: Vec<String> = l.map(|n| n.depends_on.clone()).unwrap_or_default();
        let rd: Vec<String> = r.map(|n| n.depends_on.clone()).unwrap_or_default();
        let merged_deps = merge_dep_lists(&bd, &ld, &rd);
        out_map.insert(
            "dependsOn".to_string(),
            serde_json::to_value(&merged_deps).unwrap_or(Value::Null),
        );
        node_origins.insert(
            "dependsOn".to_string(),
            if merged_deps == ld {
                "local".into()
            } else {
                "remote".into()
            },
        );

        origins.insert(id.to_string(), node_origins);
        if let Ok(node) = serde_json::from_value::<WorkflowNodeSpec>(Value::Object(out_map)) {
            nodes.push(node);
        }
    }

    Merge3Outcome {
        nodes,
        conflicts,
        infos,
        origins,
    }
}

pub fn merge3_specs(
    base: &WorkflowSpec,
    local: &WorkflowSpec,
    remote: &WorkflowSpec,
) -> Merge3SpecOutcome {
    merge3_specs_with_resolutions(base, local, remote, &BTreeMap::new())
}

pub fn merge3_specs_with_resolutions(
    base: &WorkflowSpec,
    local: &WorkflowSpec,
    remote: &WorkflowSpec,
    resolutions: &BTreeMap<String, MergeResolution>,
) -> Merge3SpecOutcome {
    let merged_nodes =
        merge3_nodes_with_resolutions(&base.nodes, &local.nodes, &remote.nodes, resolutions);
    let (name, name_conflict) = scalar3(&base.name, &local.name, &remote.name);
    let (max_parallel, mp_conflict) = scalar3(
        &base.max_parallel,
        &local.max_parallel,
        &remote.max_parallel,
    );

    let mut conflicts = merged_nodes.conflicts;
    for (key, field, b, l, r, is_conflict) in [
        (
            "__spec__:name",
            "name",
            serde_json::to_value(&base.name).unwrap_or(Value::Null),
            serde_json::to_value(&local.name).unwrap_or(Value::Null),
            serde_json::to_value(&remote.name).unwrap_or(Value::Null),
            name_conflict,
        ),
        (
            "__spec__:maxParallel",
            "maxParallel",
            serde_json::to_value(base.max_parallel).unwrap_or(Value::Null),
            serde_json::to_value(local.max_parallel).unwrap_or(Value::Null),
            serde_json::to_value(remote.max_parallel).unwrap_or(Value::Null),
            mp_conflict,
        ),
    ] {
        if is_conflict {
            let choice = resolutions.get(key).copied();
            if choice.is_none() {
                conflicts.push(MergeConflict {
                    key: key.to_string(),
                    kind: MergeConflictKind::Field,
                    node_id: "__spec__".into(),
                    field: Some(field.to_string()),
                    side: None,
                    base: b,
                    local: l,
                    remote: r,
                });
            }
        }
    }

    let name_out = match resolutions.get("__spec__:name").copied() {
        Some(MergeResolution::UseLocal) => local.name.clone(),
        Some(MergeResolution::UseRemote) => remote.name.clone(),
        _ => name,
    };
    let mp_out = match resolutions.get("__spec__:maxParallel").copied() {
        Some(MergeResolution::UseLocal) => local.max_parallel,
        Some(MergeResolution::UseRemote) => remote.max_parallel,
        _ => max_parallel,
    };

    let mut spec = WorkflowSpec {
        name: name_out,
        max_parallel: mp_out,
        graph_version: base
            .graph_version
            .max(local.graph_version)
            .max(remote.graph_version),
        nodes: merged_nodes.nodes,
    };

    let mut graph_errors = Vec::new();
    if let Err(e) = validate_dag(&spec) {
        graph_errors.push(e.clone());
        let key = "__graph__:validation".to_string();
        match resolutions.get(&key).copied() {
            Some(choice @ (MergeResolution::UseLocal | MergeResolution::UseRemote)) => {
                let chosen = if choice == MergeResolution::UseLocal {
                    local
                } else {
                    remote
                };
                for n in &mut spec.nodes {
                    if let Some(cn) = chosen.nodes.iter().find(|x| x.id == n.id) {
                        n.depends_on = cn.depends_on.clone();
                    }
                }
                if let Err(e2) = validate_dag(&spec) {
                    graph_errors = vec![e2];
                } else {
                    graph_errors.clear();
                }
            }
            _ => {
                conflicts.push(MergeConflict {
                    key,
                    kind: MergeConflictKind::GraphValidation,
                    node_id: "__graph__".into(),
                    field: None,
                    side: None,
                    base: Value::Null,
                    local: Value::Null,
                    remote: Value::Null,
                });
            }
        }
    }

    Merge3SpecOutcome {
        spec,
        conflicts,
        graph_errors,
        infos: merged_nodes.infos,
    }
}

pub fn merge3_positions(
    base: &HashMap<String, (f64, f64)>,
    local: &HashMap<String, (f64, f64)>,
    remote: &HashMap<String, (f64, f64)>,
) -> HashMap<String, (f64, f64)> {
    let mut ids: HashSet<&str> = HashSet::new();
    ids.extend(base.keys().map(|s| s.as_str()));
    ids.extend(local.keys().map(|s| s.as_str()));
    ids.extend(remote.keys().map(|s| s.as_str()));
    let mut sorted: Vec<&str> = ids.into_iter().collect();
    sorted.sort();
    let mut out = HashMap::new();
    for id in sorted {
        let b = base.get(id).copied();
        let l = local.get(id).copied();
        let r = remote.get(id).copied();
        let chosen = if l == r {
            l.or(r)
        } else if l == b {
            r.or(l)
        } else {
            l.or(r)
        };
        if let Some(pt) = chosen {
            out.insert(id.to_string(), pt);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task_status::*;

    fn node(id: &str, title: &str) -> WorkflowNodeSpec {
        WorkflowNodeSpec {
            id: id.into(),
            title: title.into(),
            kind: "command".into(),
            goal: None,
            cwd: None,
            driver_kind: None,
            isolation_mode: None,
            verify_commands: vec![],
            command: Some("echo ok".into()),
            mobile: None,
            depends_on: vec![],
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
    fn merge3_preserves_additions_from_both_sides() {
        let base = vec![node("a", "build")];
        let mut local = base.clone();
        local.push(node("Y", "archive by local"));
        let mut remote = base.clone();
        remote.push(node("X", "package by remote"));
        let m = merge3_nodes(&base, &local, &remote);
        assert!(
            m.conflicts.is_empty(),
            "no conflicts expected: {:?}",
            m.conflicts
        );
        assert!(m.nodes.iter().any(|n| n.id == "X"));
        assert!(m.nodes.iter().any(|n| n.id == "Y"));
        assert!(m.nodes.iter().any(|n| n.id == "a"));
    }

    #[test]
    fn merge3_field_conflict_is_explicit_and_resolvable() {
        let base = vec![node("b", "test")];
        let mut local = base.clone();
        local[0].timeout_sec = Some(30);
        let mut remote = base.clone();
        remote[0].timeout_sec = Some(120);
        let m = merge3_nodes(&base, &local, &remote);
        assert_eq!(m.conflicts.len(), 1);
        assert_eq!(m.conflicts[0].key, "b:timeoutSec");
        let mut res = BTreeMap::new();
        res.insert("b:timeoutSec".to_string(), MergeResolution::UseRemote);
        let m2 = merge3_nodes_with_resolutions(&base, &local, &remote, &res);
        assert!(m2.conflicts.is_empty());
        assert_eq!(m2.nodes[0].timeout_sec, Some(120));
    }

    #[test]
    fn merge3_cycle_from_combined_edges_is_gated() {
        let base_a = node("a", "a");
        let mut base_b = node("b", "b");
        base_b.depends_on = vec!["a".to_string()];
        let base_c = node("c", "c");
        let b_spec = WorkflowSpec {
            name: None,
            max_parallel: Some(3),
            graph_version: 1,
            nodes: vec![base_a.clone(), base_b.clone(), base_c.clone()],
        };
        // base: a <- b. local: c depends on a. remote: a depends on c -> a->c->a cycle only after merge? a<-b plus c->a plus a->c is cycle a<->c; b depends on a unchanged so valid alone.
        let mut l_spec = b_spec.clone();
        l_spec.nodes[2].depends_on = vec!["a".to_string()];
        let mut r_spec = b_spec.clone();
        r_spec.nodes[0].depends_on = vec!["c".to_string()];
        assert!(validate_dag(&l_spec).is_ok(), "local acyclic");
        assert!(validate_dag(&r_spec).is_ok(), "remote acyclic");
        let merged = merge3_specs(&b_spec, &l_spec, &r_spec);
        assert!(
            merged
                .conflicts
                .iter()
                .any(|c| c.kind == MergeConflictKind::GraphValidation),
            "cross-merge cycle must be gated: {:?}",
            merged
        );
        let mut res = BTreeMap::new();
        res.insert(
            "__graph__:validation".to_string(),
            MergeResolution::UseLocal,
        );
        let resolved = merge3_specs_with_resolutions(&b_spec, &l_spec, &r_spec, &res);
        assert!(resolved.conflicts.is_empty(), "resolved: {:?}", resolved);
        assert!(resolved.graph_errors.is_empty());
        assert_eq!(resolved.spec.nodes[0].depends_on, Vec::<String>::new());
        assert_eq!(resolved.spec.nodes[2].depends_on, vec!["a".to_string()]);
    }

    #[test]
    fn derive_status_never_done_with_pending() {
        let mut f = WorkflowFacts::default();
        f.node_states.insert("a".into(), NodeRunState::Done);
        f.node_states.insert("b".into(), NodeRunState::Pending);
        assert_ne!(derive_workflow_status(&f), TaskStatus::Done);
        assert!(!can_mark_workflow_done(&f));
        f.node_states.insert("b".into(), NodeRunState::Done);
        assert_eq!(derive_workflow_status(&f), TaskStatus::Done);
        f.open_gate_count = 1;
        assert_eq!(derive_workflow_status(&f), TaskStatus::WaitingGate);
    }

    struct Xor(u64);
    impl Xor {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        fn pick(&mut self, n: usize) -> usize {
            (self.next() % (n as u64)) as usize
        }
    }

    #[test]
    fn property_merge3_random_triples() {
        let mut rng = Xor(0x9e3779b97f4a7c15);
        let ids = ["n1", "n2", "n3", "n4", "n5"];
        for iter in 0..4000 {
            let mut base: Vec<WorkflowNodeSpec> = Vec::new();
            for id in &ids {
                if rng.pick(3) > 0 {
                    let mut n = node(id, &format!("base-{}", rng.pick(5)));
                    n.timeout_sec = Some([30, 60, 120][rng.pick(3)]);
                    base.push(n);
                }
            }
            if base.is_empty() {
                base.push(node("n1", "root"));
            }
            let mut local = base.clone();
            let mut remote = base.clone();
            for side in 0..2 {
                let arr = if side == 0 { &mut local } else { &mut remote };
                for op_i in 0..4 {
                    match rng.pick(3) {
                        0 => {
                            let nid =
                                format!("{}{}_{}", if side == 0 { "L" } else { "R" }, iter, op_i);
                            arr.push(node(&nid, &format!("add-{}-{}", side, rng.pick(20))));
                        }
                        1 if arr.len() > 1 => {
                            let idx = rng.pick(arr.len());
                            arr.remove(idx);
                        }
                        _ if !arr.is_empty() => {
                            let idx = rng.pick(arr.len());
                            arr[idx].title = format!("edit-{}-{}-{}", side, op_i, rng.pick(50));
                        }
                        _ => {}
                    }
                }
            }
            let m = merge3_nodes(&base, &local, &remote);
            let m2 = merge3_nodes(&base, &local, &remote);
            assert_eq!(m, m2, "determinism");
            for n in &local {
                if !base.iter().any(|b| b.id == n.id) {
                    assert!(
                        m.nodes.iter().any(|x| x.id == n.id),
                        "local added lost {}",
                        n.id
                    );
                }
            }
            for n in &remote {
                if !base.iter().any(|b| b.id == n.id) {
                    assert!(
                        m.nodes.iter().any(|x| x.id == n.id),
                        "remote added lost {}",
                        n.id
                    );
                }
            }
            let mut res = BTreeMap::new();
            for c in &m.conflicts {
                let r = match c.kind {
                    MergeConflictKind::Field => {
                        if rng.pick(2) == 0 {
                            MergeResolution::UseLocal
                        } else {
                            MergeResolution::UseRemote
                        }
                    }
                    MergeConflictKind::DeleteEdit => MergeResolution::KeepNode,
                    MergeConflictKind::GraphValidation => MergeResolution::UseLocal,
                };
                res.insert(c.key.clone(), r);
            }
            let resolved = merge3_nodes_with_resolutions(&base, &local, &remote, &res);
            assert!(
                resolved.conflicts.is_empty(),
                "all non-graph conflicts must resolve"
            );
        }
    }
}
