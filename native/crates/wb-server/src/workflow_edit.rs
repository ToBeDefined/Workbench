//! Pure DAG mutation planner. Computes a new WorkflowSpec and runtime row writes from a batch of
//! GraphOp commands without performing I/O. Persistence wraps the result in one SQLite transaction
//! guarded by optimistic graph version CAS and an idempotency key.

use crate::workflow::{downstream_closure, validate_dag, WorkflowNodeSpec, WorkflowSpec};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op")]
pub enum GraphOp {
    #[serde(rename = "addNode", rename_all = "camelCase")]
    AddNode {
        node: WorkflowNodeSpec,
        #[serde(default)]
        insert_after: Vec<String>,
        #[serde(default)]
        before: Vec<String>,
    },
    #[serde(rename = "removeNode", rename_all = "camelCase")]
    RemoveNode {
        node_id: String,
        #[serde(default)]
        rewire: Option<String>,
        #[serde(default)]
        force: Option<bool>,
    },
    #[serde(rename = "updateNode", rename_all = "camelCase")]
    UpdateNode {
        node_id: String,
        patch: Value,
        #[serde(default)]
        reset_to_pending: Option<bool>,
    },
    #[serde(rename = "setDependencies", rename_all = "camelCase")]
    SetDependencies {
        node_id: String,
        depends_on: Vec<String>,
    },
    #[serde(rename = "retryNode", rename_all = "camelCase")]
    RetryNode {
        node_id: String,
        #[serde(default)]
        include_downstream: Option<bool>,
    },
    #[serde(rename = "cancelNode", rename_all = "camelCase")]
    CancelNode {
        node_id: String,
        #[serde(default)]
        remove: Option<bool>,
    },
    #[serde(rename = "setMaxParallel", rename_all = "camelCase")]
    SetMaxParallel { max_parallel: usize },
}

#[derive(Debug, Clone, Default)]
pub struct NodeRuntimeInfo {
    pub status: String,
    pub attempt: i64,
    pub summary: String,
    pub child_task_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeRowWrite {
    pub node_id: String,
    pub title: String,
    pub kind: String,
    pub status: String,
    pub summary: String,
    pub attempt: Option<i64>,
    pub mark_removed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedMutation {
    pub next_spec: WorkflowSpec,
    pub node_writes: Vec<NodeRowWrite>,
    pub cancel_gate_node_ids: Vec<String>,
    pub cancel_child_task_ids: Vec<String>,
    pub rewired_edges: Vec<String>,
    pub warnings: Vec<String>,
    pub parent_should_run: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NodePatch {
    title: Option<String>,
    kind: Option<String>,
    goal: Option<String>,
    cwd: Option<String>,
    driver_kind: Option<String>,
    isolation_mode: Option<String>,
    verify_commands: Option<Vec<String>>,
    command: Option<String>,
    optional: Option<bool>,
    timeout_sec: Option<u64>,
    autonomy_profile: Option<String>,
    protected_paths: Option<Vec<String>>,
    locked: Option<bool>,
}

fn invalid(msg: impl Into<String>) -> anyhow::Error {
    anyhow::anyhow!("INVALID_INPUT:{}", msg.into())
}

fn dedup(list: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for x in list {
        let t = x.trim().to_string();
        if !t.is_empty() && seen.insert(t.clone()) {
            out.push(t);
        }
    }
    out
}

fn pos_of(spec: &WorkflowSpec, id: &str) -> Option<usize> {
    spec.nodes.iter().position(|n| n.id == id)
}

fn status_of(states: &HashMap<String, NodeRuntimeInfo>, id: &str) -> String {
    states.get(id).map(|s| s.status.as_str()).unwrap_or("pending").to_string()
}

pub fn plan_graph_mutation(
    cur_spec: &WorkflowSpec,
    cur_rows: &HashMap<String, NodeRuntimeInfo>,
    ops: &[GraphOp],
) -> anyhow::Result<PlannedMutation> {
    if ops.is_empty() {
        return Err(invalid("ops 不能为空，至少提交一个图变更操作"));
    }
    let mut next_spec = cur_spec.clone();
    let mut states: HashMap<String, NodeRuntimeInfo> = HashMap::new();
    for n in &cur_spec.nodes {
        let base = cur_rows.get(&n.id).cloned().unwrap_or_default();
        states.insert(n.id.clone(), NodeRuntimeInfo {
            status: if base.status.is_empty() { "pending".into() } else { base.status },
            ..base
        });
    }

    let mut writes: HashMap<String, NodeRowWrite> = HashMap::new();
    let mut write_order: Vec<String> = Vec::new();
    let mut cancel_gate_node_ids: Vec<String> = Vec::new();
    let mut cancel_child_task_ids: Vec<String> = Vec::new();
    let mut rewired_edges: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut parent_should_run = false;

    let record_write = |writes: &mut HashMap<String, NodeRowWrite>, order: &mut Vec<String>, w: NodeRowWrite| {
        if !writes.contains_key(&w.node_id) { order.push(w.node_id.clone()); }
        writes.insert(w.node_id.clone(), w);
    };

    for (idx, op) in ops.iter().enumerate() {
        let res = apply_one_op(
            &mut next_spec, &mut states, op,
            &mut writes, &mut write_order, &record_write,
            &mut cancel_gate_node_ids, &mut cancel_child_task_ids,
            &mut rewired_edges, &mut warnings, &mut parent_should_run,
        );
        if let Err(e) = res {
            let msg = e.to_string();
            let clean = msg.strip_prefix("INVALID_INPUT:").unwrap_or(&msg);
            return Err(invalid(format!("op #{}: {}", idx + 1, clean)));
        }
        let mut deduped = next_spec.clone();
        for n in &mut deduped.nodes { n.depends_on = dedup(n.depends_on.clone()); }
        if let Err(e) = validate_dag(&deduped) {
            return Err(invalid(format!("op #{} 后拓扑非法: {}", idx + 1, e)));
        }
        next_spec = deduped;
    }

    next_spec.graph_version = cur_spec.graph_version.max(1) + 1;
    if next_spec.max_parallel.is_none() { next_spec.max_parallel = cur_spec.max_parallel; }

    let node_writes = write_order.into_iter().filter_map(|id| writes.remove(&id)).collect();
    Ok(PlannedMutation {
        next_spec,
        node_writes,
        cancel_gate_node_ids,
        cancel_child_task_ids,
        rewired_edges,
        warnings,
        parent_should_run,
    })
}

#[allow(clippy::too_many_arguments)]
fn apply_one_op<F>(
    next_spec: &mut WorkflowSpec,
    states: &mut HashMap<String, NodeRuntimeInfo>,
    op: &GraphOp,
    writes: &mut HashMap<String, NodeRowWrite>,
    write_order: &mut Vec<String>,
    record_write: &F,
    cancel_gate_node_ids: &mut Vec<String>,
    cancel_child_task_ids: &mut Vec<String>,
    rewired_edges: &mut Vec<String>,
    warnings: &mut Vec<String>,
    parent_should_run: &mut bool,
) -> anyhow::Result<()>
where
    F: Fn(&mut HashMap<String, NodeRowWrite>, &mut Vec<String>, NodeRowWrite),
{
    match op {
        GraphOp::AddNode { node, insert_after, before } => {
            let mut n = node.clone();
            if n.id.trim().is_empty() {
                let mut k = next_spec.nodes.len() + 1;
                loop {
                    let cand = format!("node_{}", k);
                    if pos_of(next_spec, &cand).is_none() { n.id = cand; break; }
                    k += 1;
                }
            }
            n.id = n.id.trim().to_string();
            if !n.id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.') || n.id.len() > 64 {
                return Err(invalid(format!("节点 id 含非法字符或过长: {}", n.id)));
            }
            if pos_of(next_spec, &n.id).is_some() {
                return Err(invalid(format!("节点 id 已存在: {}", n.id)));
            }
            if n.title.trim().is_empty() { n.title = n.id.clone(); }
            if n.kind.trim().is_empty() { n.kind = "agent".into(); }
            if n.origin.is_none() { n.origin = Some("human".into()); }

            let ins_after: Vec<String> = dedup(insert_after.clone());
            let bef: Vec<String> = dedup(before.clone());
            for a in &ins_after {
                if pos_of(next_spec, a).is_none() { return Err(invalid(format!("insertAfter 目标节点不存在: {}", a))); }
            }
            for b in &bef {
                if pos_of(next_spec, b).is_none() { return Err(invalid(format!("before 目标节点不存在: {}", b))); }
                if b == &n.id { return Err(invalid("before 不能指向新节点自身")); }
            }

            n.depends_on = dedup(n.depends_on.clone());
            if n.depends_on.is_empty() && !ins_after.is_empty() {
                n.depends_on = ins_after.clone();
            }
            for d in &n.depends_on {
                if pos_of(next_spec, d).is_none() { return Err(invalid(format!("dependsOn 目标节点不存在: {}", d))); }
            }

            if !bef.is_empty() {
                for b_id in &bef {
                    let bpos = pos_of(next_spec, b_id).unwrap();
                    let cur_deps = next_spec.nodes[bpos].depends_on.clone();
                    let splice_sources: Vec<String> = if !ins_after.is_empty() {
                        cur_deps.iter().filter(|d| ins_after.contains(d)).cloned().collect()
                    } else {
                        n.depends_on.iter().filter(|d| cur_deps.contains(d)).cloned().collect()
                    };
                    let mut new_deps: Vec<String> = Vec::new();
                    if splice_sources.is_empty() {
                        new_deps = cur_deps.clone();
                        if !new_deps.contains(&n.id) { new_deps.push(n.id.clone()); }
                    } else {
                        for d in &cur_deps {
                            if splice_sources.contains(d) {
                                if !new_deps.contains(&n.id) { new_deps.push(n.id.clone()); }
                            } else if !new_deps.contains(d) {
                                new_deps.push(d.clone());
                            }
                        }
                    }
                    // Ensure n depends on splice_sources (not on b) so chain is upstream -> n -> b.
                    for s in &splice_sources {
                        if !n.depends_on.contains(s) { n.depends_on.push(s.clone()); }
                    }
                    next_spec.nodes[bpos].depends_on = dedup(new_deps);
                    for s in &splice_sources {
                        rewired_edges.push(format!("{} → {} → {}（替代原边 {} → {}）", s, n.id, b_id, s, b_id));
                    }
                    if splice_sources.is_empty() {
                        rewired_edges.push(format!("{} 追加到 {} 之前（新增依赖 {} → {}）", n.id, b_id, n.id, b_id));
                    }
                }
            }
            n.depends_on = dedup(n.depends_on);
            for d in &n.depends_on {
                if d == &n.id { return Err(invalid(format!("节点 {} 不能依赖自身", n.id))); }
            }

            states.insert(n.id.clone(), NodeRuntimeInfo { status: "pending".into(), attempt: 0, summary: String::new(), child_task_id: None });
            record_write(writes, write_order, NodeRowWrite {
                node_id: n.id.clone(), title: n.title.clone(), kind: n.kind.clone(),
                status: "pending".into(), summary: String::new(), attempt: Some(0), mark_removed: false,
            });
            next_spec.nodes.push(n);
            *parent_should_run = true;
        }

        GraphOp::RemoveNode { node_id, rewire, force } => {
            apply_remove(next_spec, states, node_id, rewire.as_deref().unwrap_or("bypass"), force.unwrap_or(false),
                writes, write_order, record_write, cancel_gate_node_ids, rewired_edges)?;
        }

        GraphOp::CancelNode { node_id, remove } => {
            let pos = pos_of(next_spec, node_id).ok_or_else(|| invalid(format!("节点不存在或已移除: {}", node_id)))?;
            let st = status_of(states, node_id);
            if st == "running" {
                if let Some(cid) = states.get(node_id).and_then(|s| s.child_task_id.clone()) {
                    if !cancel_child_task_ids.contains(&cid) { cancel_child_task_ids.push(cid); }
                }
            }
            if st == "waiting_gate" && !cancel_gate_node_ids.contains(node_id) {
                cancel_gate_node_ids.push(node_id.clone());
            }
            if remove.unwrap_or(false) {
                if let Some(s) = states.get_mut(node_id) { s.status = "cancelled".into(); }
                apply_remove(next_spec, states, node_id, "bypass", true,
                    writes, write_order, record_write, cancel_gate_node_ids, rewired_edges)?;
            } else {
                states.get_mut(node_id).map(|s| s.status = "cancelled".into());
                record_write(writes, write_order, NodeRowWrite {
                    node_id: node_id.clone(), title: next_spec.nodes[pos].title.clone(), kind: next_spec.nodes[pos].kind.clone(),
                    status: "cancelled".into(), summary: "已人工取消该节点（可使用重跑恢复）".into(),
                    attempt: None, mark_removed: false,
                });
            }
        }

        GraphOp::UpdateNode { node_id, patch, reset_to_pending } => {
            let pos = pos_of(next_spec, node_id).ok_or_else(|| invalid(format!("节点不存在或已移除: {}", node_id)))?;
            let st = status_of(states, node_id);
            if st == "running" {
                return Err(invalid(format!("节点 {} 正在运行，不能修改参数或依赖；请通过插话调整或先取消该节点", node_id)));
            }
            if st == "waiting_gate" {
                return Err(invalid(format!("节点 {} 正在等待门禁裁决，请先裁决或重跑该节点", node_id)));
            }
            if patch.get("dependsOn").is_some() {
                return Err(invalid(format!("修改节点 {} 依赖请使用 setDependencies 操作", node_id)));
            }
            let p: NodePatch = serde_json::from_value(patch.clone()).map_err(|e| invalid(format!("updateNode.patch 格式错误: {}", e)))?;
            let has_param_change = p.title.is_some() || p.kind.is_some() || p.goal.is_some() || p.cwd.is_some()
                || p.driver_kind.is_some() || p.isolation_mode.is_some() || p.verify_commands.is_some()
                || p.command.is_some() || p.optional.is_some() || p.timeout_sec.is_some()
                || p.autonomy_profile.is_some() || p.protected_paths.is_some();

            let is_done_like = matches!(st.as_str(), "done" | "skipped");
            if is_done_like && has_param_change && !reset_to_pending.unwrap_or(false) {
                return Err(invalid(format!("节点 {} 已完成（{}），修改参数需显式传 resetToPending=true 或改用 retryNode", node_id, st)));
            }

            let n = &mut next_spec.nodes[pos];
            if let Some(v) = p.title { n.title = v; }
            if let Some(v) = p.kind {
                if !matches!(v.as_str(), "agent" | "command" | "mobile") { return Err(invalid(format!("kind 必须是 agent/command/mobile，收到 {}", v))); }
                n.kind = v;
            }
            if let Some(v) = p.goal { n.goal = if v.trim().is_empty() { None } else { Some(v) }; }
            if let Some(v) = p.cwd { n.cwd = if v.trim().is_empty() { None } else { Some(v) }; }
            if let Some(v) = p.driver_kind { n.driver_kind = if v.trim().is_empty() { None } else { Some(v) }; }
            if let Some(v) = p.isolation_mode { n.isolation_mode = if v.trim().is_empty() { None } else { Some(v) }; }
            if let Some(v) = p.verify_commands { n.verify_commands = v; }
            if let Some(v) = p.command { n.command = if v.trim().is_empty() { None } else { Some(v) }; }
            if let Some(v) = p.optional { n.optional = Some(v); }
            if let Some(v) = p.timeout_sec { n.timeout_sec = Some(v.clamp(10, 3 * 60 * 60)); }
            if let Some(v) = p.autonomy_profile { n.autonomy_profile = if v.trim().is_empty() { None } else { Some(v) }; }
            if let Some(v) = p.protected_paths { n.protected_paths = v; }
            if let Some(v) = p.locked { n.locked = Some(v); }

            if (is_done_like && reset_to_pending.unwrap_or(false)) || (has_param_change && matches!(st.as_str(), "failed" | "cancelled") && reset_to_pending.unwrap_or(false)) {
                states.get_mut(node_id).map(|s| s.status = "pending".into());
                record_write(writes, write_order, NodeRowWrite {
                    node_id: node_id.clone(), title: n.title.clone(), kind: n.kind.clone(),
                    status: "pending".into(), summary: "参数已更新，等待重新执行".into(),
                    attempt: None, mark_removed: false,
                });
                let downs = downstream_closure(next_spec, node_id);
                for d in downs {
                    if status_of(states, &d) == "done" {
                        warnings.push(format!("下游节点 {} 已完成，本次不会自动重跑；如需连带重跑请追加 retryNode(includeDownstream=true)", d));
                    }
                }
                *parent_should_run = true;
            }
        }

        GraphOp::SetDependencies { node_id, depends_on } => {
            let pos = pos_of(next_spec, node_id).ok_or_else(|| invalid(format!("节点不存在或已移除: {}", node_id)))?;
            let st = status_of(states, node_id);
            match st.as_str() {
                "running" => return Err(invalid(format!("节点 {} 正在运行，不能修改依赖关系", node_id))),
                "waiting_gate" => return Err(invalid(format!("节点 {} 正在等待门禁裁决，请先裁决后再调整依赖", node_id))),
                "done" | "skipped" => return Err(invalid(format!("节点 {} 已结束（{}），不能直接改依赖；请用 retryNode 重跑或 remove+add 重建", node_id, st))),
                _ => {}
            }
            let deps = dedup(depends_on.clone());
            for d in &deps {
                if d == node_id { return Err(invalid(format!("节点 {} 不能依赖自身", node_id))); }
                if pos_of(next_spec, d).is_none() { return Err(invalid(format!("依赖节点不存在或已移除: {}", d))); }
            }
            next_spec.nodes[pos].depends_on = deps;
        }

        GraphOp::RetryNode { node_id, include_downstream } => {
            if pos_of(next_spec, node_id).is_none() { return Err(invalid(format!("节点不存在或已移除: {}", node_id))); }
            let mut targets = vec![node_id.clone()];
            if include_downstream.unwrap_or(false) {
                targets.extend(downstream_closure(next_spec, node_id));
            }
            for tid in &targets {
                let st = status_of(states, tid);
                if st == "running" {
                    return Err(invalid(format!("节点 {} 正在运行，不能重跑；如需重启请先 cancelNode", tid)));
                }
            }
            for tid in &targets {
                let pos = pos_of(next_spec, tid).unwrap();
                let prev_st = status_of(states, tid);
                if prev_st == "waiting_gate" && !cancel_gate_node_ids.contains(tid) {
                    cancel_gate_node_ids.push(tid.clone());
                }
                states.get_mut(tid).map(|s| s.status = "pending".into());
                record_write(writes, write_order, NodeRowWrite {
                    node_id: tid.clone(), title: next_spec.nodes[pos].title.clone(), kind: next_spec.nodes[pos].kind.clone(),
                    status: "pending".into(), summary: if tid == node_id { "已请求重跑".into() } else { "随上游一并重置重跑".into() },
                    attempt: None, mark_removed: false,
                });
            }
            *parent_should_run = true;
        }

        GraphOp::SetMaxParallel { max_parallel } => {
            if *max_parallel == 0 || *max_parallel > 16 {
                return Err(invalid("maxParallel 必须在 1..=16 之间"));
            }
            next_spec.max_parallel = Some(*max_parallel);
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn apply_remove<F>(
    next_spec: &mut WorkflowSpec,
    states: &mut HashMap<String, NodeRuntimeInfo>,
    node_id: &str,
    rewire: &str,
    force: bool,
    writes: &mut HashMap<String, NodeRowWrite>,
    write_order: &mut Vec<String>,
    record_write: &F,
    cancel_gate_node_ids: &mut Vec<String>,
    rewired_edges: &mut Vec<String>,
) -> anyhow::Result<()>
where
    F: Fn(&mut HashMap<String, NodeRowWrite>, &mut Vec<String>, NodeRowWrite),
{
    let pos = pos_of(next_spec, node_id).ok_or_else(|| invalid(format!("节点不存在或已移除: {}", node_id)))?;
    if !matches!(rewire, "bypass" | "detach" | "error") {
        return Err(invalid(format!("rewire 必须是 bypass/detach/error，收到 {}", rewire)));
    }
    let removed_node = next_spec.nodes[pos].clone();
    if removed_node.locked.unwrap_or(false) && !force {
        return Err(invalid(format!("节点 {} 标记为 locked（关键锚点），需 force=true 才能移除", node_id)));
    }
    let st = status_of(states, node_id);
    if st == "running" {
        return Err(invalid(format!("节点 {} 正在运行，不能直接移除；请先使用 cancelNode 或 cancelNode(remove=true)", node_id)));
    }
    if st == "waiting_gate" && !cancel_gate_node_ids.contains(&node_id.to_string()) {
        cancel_gate_node_ids.push(node_id.to_string());
    }

    let dependents: Vec<String> = next_spec.nodes.iter()
        .filter(|n| n.id != node_id && n.depends_on.iter().any(|d| d == node_id))
        .map(|n| n.id.clone())
        .collect();
    if rewire == "error" && !dependents.is_empty() {
        return Err(invalid(format!("节点 {} 仍有下游依赖 {:?}，rewire=error 拒绝移除", node_id, dependents)));
    }

    let removed_deps: Vec<String> = removed_node.depends_on.iter()
        .filter(|d| pos_of(next_spec, d).is_some() && d.as_str() != node_id)
        .cloned().collect();
    for dep_id in &dependents {
        let dp = pos_of(next_spec, dep_id).unwrap();
        if rewire == "bypass" {
            let old = next_spec.nodes[dp].depends_on.clone();
            let mut nd: Vec<String> = Vec::new();
            for d in old {
                if d == node_id {
                    for u in &removed_deps {
                        if !nd.contains(u) && u != dep_id { nd.push(u.clone()); }
                    }
                    if removed_deps.is_empty() {
                        rewired_edges.push(format!("{} 解除对 {} 的依赖（{} 无上游）", dep_id, node_id, node_id));
                    } else {
                        for u in &removed_deps {
                            rewired_edges.push(format!("{} → {}（绕过已移除的 {}）", u, dep_id, node_id));
                        }
                    }
                } else if !nd.contains(&d) {
                    nd.push(d);
                }
            }
            next_spec.nodes[dp].depends_on = dedup(nd);
        } else if rewire == "detach" {
            next_spec.nodes[dp].depends_on.retain(|d| d != node_id);
            rewired_edges.push(format!("{} 断开对已移除节点 {} 的依赖", dep_id, node_id));
        }
    }

    next_spec.nodes.remove(pos);
    states.remove(node_id);
    record_write(writes, write_order, NodeRowWrite {
        node_id: node_id.to_string(), title: removed_node.title, kind: removed_node.kind,
        status: "removed".into(), summary: "已人工从工作流移除（子任务与历史记录保留）".into(),
        attempt: None, mark_removed: true,
    });

    if next_spec.nodes.is_empty() {
        return Err(invalid("工作流至少需要保留 1 个节点；如需整体结束请取消任务"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(id: &str, kind: &str, deps: &[&str]) -> WorkflowNodeSpec {
        serde_json::from_value(json!({
            "id": id, "title": format!("标题{}", id), "kind": kind, "dependsOn": deps
        })).unwrap()
    }

    fn spec(nodes: Vec<WorkflowNodeSpec>) -> WorkflowSpec {
        WorkflowSpec { name: Some("测试工作流".into()), max_parallel: Some(2), graph_version: 3, nodes }
    }

    fn rows(pairs: &[(&str, &str)]) -> HashMap<String, NodeRuntimeInfo> {
        let mut m = HashMap::new();
        for (id, st) in pairs {
            m.insert(id.to_string(), NodeRuntimeInfo {
                status: st.to_string(), attempt: 1, summary: format!("{}-summary", id), child_task_id: Some(format!("task_child_{}", id)),
            });
        }
        m
    }

    #[test]
    fn graph_op_json_tag_uses_camel_case_fields() {
        let op: GraphOp = serde_json::from_value(json!({
            "op": "addNode", "insertAfter": ["impl"], "before": ["verify"],
            "node": { "id": "sec", "title": "安全扫描", "kind": "command", "command": "./scan.sh" }
        })).unwrap();
        match &op {
            GraphOp::AddNode { insert_after, before, node } => {
                assert_eq!(insert_after, &vec!["impl".to_string()]);
                assert_eq!(before, &vec!["verify".to_string()]);
                assert_eq!(node.id, "sec");
            }
            _ => panic!("expected addNode"),
        }
        let rm: GraphOp = serde_json::from_value(json!({ "op": "removeNode", "nodeId": "x", "rewire": "bypass" })).unwrap();
        assert!(matches!(rm, GraphOp::RemoveNode { node_id, .. } if node_id == "x"));
        let rt: GraphOp = serde_json::from_value(json!({ "op": "retryNode", "nodeId": "x", "includeDownstream": true })).unwrap();
        assert!(matches!(rt, GraphOp::RetryNode { include_downstream: Some(true), .. }));
        let sp: GraphOp = serde_json::from_value(json!({ "op": "setMaxParallel", "maxParallel": 4 })).unwrap();
        assert!(matches!(sp, GraphOp::SetMaxParallel { max_parallel: 4 }));
    }

    #[test]
    fn add_node_tail_bumps_version_and_wakes_parent() {
        let s = spec(vec![node("a", "command", &[]), node("b", "command", &["a"])]);
        let r = rows(&[("a", "done"), ("b", "done")]);
        let plan = plan_graph_mutation(&s, &r, &[GraphOp::AddNode {
            node: node("c", "command", &[]), insert_after: vec!["b".into()], before: vec![],
        }]).unwrap();
        assert_eq!(plan.next_spec.graph_version, 4);
        assert!(plan.parent_should_run);
        assert_eq!(plan.next_spec.nodes.last().unwrap().depends_on, vec!["b".to_string()]);
        let w = plan.node_writes.iter().find(|w| w.node_id == "c").unwrap();
        assert_eq!(w.status, "pending");
        assert_eq!(w.attempt, Some(0));
        assert_eq!(s.graph_version, 3, "input spec must not be mutated");
    }

    #[test]
    fn add_node_insert_after_and_before_splices_middle_edge() {
        let s = spec(vec![node("impl", "agent", &[]), node("verify", "command", &["impl"])]);
        let plan = plan_graph_mutation(&s, &rows(&[]), &[GraphOp::AddNode {
            node: node("sec_scan", "command", &[]), insert_after: vec!["impl".into()], before: vec!["verify".into()],
        }]).unwrap();
        let sec = plan.next_spec.nodes.iter().find(|n| n.id == "sec_scan").unwrap();
        let ver = plan.next_spec.nodes.iter().find(|n| n.id == "verify").unwrap();
        assert_eq!(sec.depends_on, vec!["impl".to_string()]);
        assert_eq!(ver.depends_on, vec!["sec_scan".to_string()]);
        assert!(plan.rewired_edges.iter().any(|e| e.contains("impl → sec_scan → verify")));
        assert!(!plan.rewired_edges.iter().any(|e| e.contains("替代原边 impl → verify") && !e.contains("sec_scan")));
    }

    #[test]
    fn add_node_generates_id_and_rejects_duplicate_or_bad_dep() {
        let s = spec(vec![node("a", "command", &[])]);
        let p = plan_graph_mutation(&s, &rows(&[]), &[GraphOp::AddNode {
            node: node("", "command", &[]), insert_after: vec![], before: vec![],
        }]).unwrap();
        assert_eq!(p.next_spec.nodes.len(), 2);
        assert!(p.next_spec.nodes[1].id.starts_with("node_"));

        let dup = plan_graph_mutation(&s, &rows(&[]), &[GraphOp::AddNode {
            node: node("a", "command", &[]), insert_after: vec![], before: vec![],
        }]);
        assert!(dup.is_err());
        let bad_dep = plan_graph_mutation(&s, &rows(&[]), &[GraphOp::AddNode {
            node: node("b", "command", &["ghost"]), insert_after: vec![], before: vec![],
        }]);
        assert!(bad_dep.is_err());
    }

    #[test]
    fn remove_node_bypass_rewires_and_dedups() {
        let s = spec(vec![
            node("root", "command", &[]),
            node("mid", "command", &["root"]),
            node("other", "command", &["root"]),
            node("tail", "command", &["mid", "root"]),
        ]);
        let p = plan_graph_mutation(&s, &rows(&[("mid", "done")]), &[GraphOp::RemoveNode {
            node_id: "mid".into(), rewire: None, force: None,
        }]).unwrap();
        let tail = p.next_spec.nodes.iter().find(|n| n.id == "tail").unwrap();
        assert_eq!(tail.depends_on, vec!["root".to_string()], "bypass mid must connect root→tail without duplicates: {:?}", tail.depends_on);
        assert!(plan_is_removed(&p, "mid"));
        assert!(!p.rewired_edges.is_empty());
    }

    #[test]
    fn remove_node_bypass_root_promotes_dependents_to_root() {
        let s = spec(vec![node("a", "command", &[]), node("b", "command", &["a"]), node("c", "command", &["b"])]);
        let p = plan_graph_mutation(&s, &rows(&[]), &[GraphOp::RemoveNode {
            node_id: "a".into(), rewire: Some("bypass".into()), force: None,
        }]).unwrap();
        assert!(p.next_spec.nodes.iter().find(|n| n.id == "b").unwrap().depends_on.is_empty());
        assert_eq!(p.next_spec.nodes.iter().find(|n| n.id == "c").unwrap().depends_on, vec!["b".to_string()]);
    }

    #[test]
    fn remove_node_detach_error_and_empty_guards() {
        let s = spec(vec![node("a", "command", &[]), node("b", "command", &["a"])]);
        let det = plan_graph_mutation(&s, &rows(&[]), &[GraphOp::RemoveNode {
            node_id: "a".into(), rewire: Some("detach".into()), force: None,
        }]).unwrap();
        assert!(det.next_spec.nodes[0].depends_on.is_empty());

        let err_mode = plan_graph_mutation(&s, &rows(&[]), &[GraphOp::RemoveNode {
            node_id: "a".into(), rewire: Some("error".into()), force: None,
        }]);
        assert!(err_mode.is_err());

        let single = spec(vec![node("only", "command", &[])]);
        assert!(plan_graph_mutation(&single, &rows(&[]), &[GraphOp::RemoveNode {
            node_id: "only".into(), rewire: None, force: None,
        }]).is_err(), "cannot remove last remaining node");
    }

    #[test]
    fn remove_node_locked_and_running_guards_and_waiting_gate_cleanup() {
        let mut locked_node = node("locked", "command", &[]);
        locked_node.locked = Some(true);
        let s = spec(vec![locked_node, node("run", "agent", &["locked"]), node("wg", "command", &[]), node("keep", "command", &["wg"])]);
        let st = rows(&[("locked", "done"), ("run", "running"), ("wg", "waiting_gate")]);
        assert!(plan_graph_mutation(&s, &st, &[GraphOp::RemoveNode {
            node_id: "locked".into(), rewire: None, force: None,
        }]).is_err(), "locked node needs force");
        assert!(plan_graph_mutation(&s, &st, &[GraphOp::RemoveNode {
            node_id: "run".into(), rewire: None, force: None,
        }]).is_err(), "running node cannot be directly removed");

        let p = plan_graph_mutation(&s, &st, &[
            GraphOp::RemoveNode { node_id: "locked".into(), rewire: None, force: Some(true) },
            GraphOp::RemoveNode { node_id: "wg".into(), rewire: Some("bypass".into()), force: None },
        ]).unwrap();
        assert_eq!(p.cancel_gate_node_ids, vec!["wg".to_string()]);
        assert_eq!(p.next_spec.nodes.len(), 2);
    }

    #[test]
    fn cancel_node_remove_running_cancels_child_and_removes() {
        let s = spec(vec![node("a", "agent", &[]), node("b", "command", &["a"])]);
        let st = rows(&[("a", "running"), ("b", "pending")]);
        let p = plan_graph_mutation(&s, &st, &[GraphOp::CancelNode {
            node_id: "a".into(), remove: Some(true),
        }]).unwrap();
        assert_eq!(p.cancel_child_task_ids, vec!["task_child_a".to_string()]);
        assert!(plan_is_removed(&p, "a"));
        assert!(p.next_spec.nodes.iter().find(|n| n.id == "b").unwrap().depends_on.is_empty());

        let p2 = plan_graph_mutation(&s, &st, &[GraphOp::CancelNode { node_id: "a".into(), remove: None }]).unwrap();
        assert!(p2.next_spec.nodes.iter().any(|n| n.id == "a"));
        assert_eq!(p2.node_writes.iter().find(|w| w.node_id == "a").unwrap().status, "cancelled");
        assert_eq!(p2.cancel_child_task_ids, vec!["task_child_a".to_string()]);
    }

    #[test]
    fn update_node_state_matrix_and_reset_to_pending_warnings() {
        let s = spec(vec![node("a", "agent", &[]), node("b", "command", &["a"])]);
        let st = rows(&[("a", "done"), ("b", "done")]);
        assert!(plan_graph_mutation(&s, &st, &[GraphOp::UpdateNode {
            node_id: "a".into(), patch: json!({ "command": "echo 2" }), reset_to_pending: None,
        }]).is_err(), "done node param edit without resetToPending rejected");

        let p = plan_graph_mutation(&s, &st, &[GraphOp::UpdateNode {
            node_id: "a".into(), patch: json!({ "command": "echo 2", "title": "新标题" }), reset_to_pending: Some(true),
        }]).unwrap();
        assert!(p.parent_should_run);
        assert_eq!(p.next_spec.nodes[0].command.as_deref(), Some("echo 2"));
        assert_eq!(p.next_spec.nodes[0].title, "新标题");
        assert!(!p.warnings.is_empty(), "must warn that downstream done node b is not auto rerun");
        assert_eq!(p.node_writes.iter().find(|w| w.node_id == "a").unwrap().status, "pending");

        let st2 = rows(&[("a", "running")]);
        assert!(plan_graph_mutation(&s, &st2, &[GraphOp::UpdateNode {
            node_id: "a".into(), patch: json!({ "command": "echo 2" }), reset_to_pending: Some(true),
        }]).is_err());
        let st3 = rows(&[("a", "waiting_gate")]);
        assert!(plan_graph_mutation(&s, &st3, &[GraphOp::UpdateNode {
            node_id: "a".into(), patch: json!({ "command": "echo 2" }), reset_to_pending: None,
        }]).is_err());
    }

    #[test]
    fn update_node_failed_keeps_failed_until_retry_batch() {
        let s = spec(vec![node("a", "command", &[])]);
        let st = rows(&[("a", "failed")]);
        let p = plan_graph_mutation(&s, &st, &[GraphOp::UpdateNode {
            node_id: "a".into(), patch: json!({ "command": "echo fixed" }), reset_to_pending: None,
        }]).unwrap();
        assert!(!p.parent_should_run, "editing failed node alone does not auto rerun unless resetToPending");
        assert_eq!(p.next_spec.nodes[0].command.as_deref(), Some("echo fixed"));

        let batch = plan_graph_mutation(&s, &st, &[
            GraphOp::UpdateNode { node_id: "a".into(), patch: json!({ "command": "echo fixed" }), reset_to_pending: None },
            GraphOp::RetryNode { node_id: "a".into(), include_downstream: None },
        ]).unwrap();
        assert!(batch.parent_should_run);
        assert_eq!(batch.node_writes.iter().find(|w| w.node_id == "a").unwrap().status, "pending");
        assert_eq!(batch.next_spec.nodes[0].command.as_deref(), Some("echo fixed"));
    }

    #[test]
    fn set_dependencies_rejects_cycles_and_status_conflicts() {
        let s = spec(vec![node("a", "command", &[]), node("b", "command", &["a"]), node("c", "command", &["b"])]);
        assert!(plan_graph_mutation(&s, &rows(&[]), &[GraphOp::SetDependencies {
            node_id: "a".into(), depends_on: vec!["c".into()],
        }]).is_err(), "cycle a->c must be rejected");
        assert!(plan_graph_mutation(&s, &rows(&[]), &[GraphOp::SetDependencies {
            node_id: "a".into(), depends_on: vec!["a".into()],
        }]).is_err(), "self dependency rejected");
        assert!(plan_graph_mutation(&s, &rows(&[]), &[GraphOp::SetDependencies {
            node_id: "a".into(), depends_on: vec!["missing".into()],
        }]).is_err(), "missing dep rejected");

        let p = plan_graph_mutation(&s, &rows(&[]), &[GraphOp::SetDependencies {
            node_id: "c".into(), depends_on: vec!["a".into(), "a".into()],
        }]).unwrap();
        assert_eq!(p.next_spec.nodes.iter().find(|n| n.id == "c").unwrap().depends_on, vec!["a".to_string()]);

        let st_done = rows(&[("c", "done")]);
        assert!(plan_graph_mutation(&s, &st_done, &[GraphOp::SetDependencies {
            node_id: "c".into(), depends_on: vec!["a".into()],
        }]).is_err(), "done node setDependencies rejected");
    }

    #[test]
    fn retry_node_include_downstream_resets_transitive_and_cancels_open_gates() {
        let s = spec(vec![node("a", "command", &[]), node("b", "command", &["a"]), node("c", "command", &["b"])]);
        let st = rows(&[("a", "waiting_gate"), ("b", "done"), ("c", "done")]);
        let p = plan_graph_mutation(&s, &st, &[GraphOp::RetryNode { node_id: "a".into(), include_downstream: Some(true) }]).unwrap();
        assert_eq!(p.cancel_gate_node_ids, vec!["a".to_string()]);
        assert_eq!(p.node_writes.iter().filter(|w| w.status == "pending").count(), 3);
        assert!(p.parent_should_run);

        let st_run = rows(&[("a", "done"), ("b", "running")]);
        assert!(plan_graph_mutation(&s, &st_run, &[GraphOp::RetryNode { node_id: "a".into(), include_downstream: Some(true) }]).is_err(),
            "cannot cascade retry into running downstream");
    }

    #[test]
    fn set_max_parallel_and_multi_op_atomicity() {
        let s = spec(vec![node("a", "command", &[])]);
        assert!(plan_graph_mutation(&s, &rows(&[]), &[GraphOp::SetMaxParallel { max_parallel: 0 }]).is_err());
        let ok = plan_graph_mutation(&s, &rows(&[]), &[GraphOp::SetMaxParallel { max_parallel: 5 }]).unwrap();
        assert_eq!(ok.next_spec.max_parallel, Some(5));

        let fail_batch = plan_graph_mutation(&s, &rows(&[]), &[
            GraphOp::AddNode { node: node("b", "command", &[]), insert_after: vec![], before: vec![] },
            GraphOp::RemoveNode { node_id: "nonexistent".into(), rewire: None, force: None },
        ]);
        assert!(fail_batch.is_err(), "any failing op rejects the whole plan without partial state");
        assert!(plan_graph_mutation(&s, &rows(&[]), &[]).is_err(), "empty ops rejected");
    }

    #[test]
    fn retry_after_cancel_in_same_batch_works() {
        let s = spec(vec![node("a", "agent", &[])]);
        let st = rows(&[("a", "running")]);
        let p = plan_graph_mutation(&s, &st, &[
            GraphOp::CancelNode { node_id: "a".into(), remove: None },
            GraphOp::RetryNode { node_id: "a".into(), include_downstream: None },
        ]).unwrap();
        assert!(p.parent_should_run);
        assert_eq!(p.cancel_child_task_ids, vec!["task_child_a".to_string()]);
        assert_eq!(p.node_writes.last().unwrap().status, "pending");
    }

    fn plan_is_removed(p: &PlannedMutation, id: &str) -> bool {
        !p.next_spec.nodes.iter().any(|n| n.id == id)
            && p.node_writes.iter().any(|w| w.node_id == id && w.mark_removed && w.status == "removed")
    }
}
