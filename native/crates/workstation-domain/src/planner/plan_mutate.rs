use super::{NodeRowWrite, NodeRuntimeInfo, PlannedMutation, dedup, invalid, pos_of, status_of};
use crate::patch::FieldPatch;
use crate::{
    DomainError, GraphOp, MobileVerifySpec, WorkflowSpec, downstream_closure, validate_dag,
};
use serde::Deserialize;
use serde::de::{DeserializeOwned, Deserializer};
use std::collections::HashMap;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodePatch {
    pub title: Option<String>,
    pub kind: Option<String>,
    pub goal: Option<String>,
    pub cwd: Option<String>,
    pub driver_kind: Option<String>,
    pub isolation_mode: Option<String>,
    pub verify_commands: Option<Vec<String>>,
    pub command: Option<String>,
    pub optional: Option<bool>,
    #[serde(default, deserialize_with = "de_field_patch")]
    pub timeout_sec: Option<FieldPatch<u64>>,
    #[serde(default, deserialize_with = "de_field_patch")]
    pub mobile: Option<FieldPatch<MobileVerifySpec>>,
    pub autonomy_profile: Option<String>,
    pub protected_paths: Option<Vec<String>>,
    pub locked: Option<bool>,
    pub notes: Option<String>,
    pub auto_retry: Option<u32>,
    pub on_failure: Option<String>,
}

fn de_field_patch<'de, D, T>(d: D) -> std::result::Result<Option<FieldPatch<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    FieldPatch::<T>::deserialize(d).map(Some)
}

pub fn plan_graph_mutation(
    cur_spec: &WorkflowSpec,
    cur_rows: &HashMap<String, NodeRuntimeInfo>,
    ops: &[GraphOp],
) -> Result<PlannedMutation, DomainError> {
    if ops.is_empty() {
        return Err(invalid("ops 不能为空，至少提交一个图变更操作"));
    }
    let mut next_spec = cur_spec.clone();
    let mut states: HashMap<String, NodeRuntimeInfo> = HashMap::new();
    for n in &cur_spec.nodes {
        let base = cur_rows.get(&n.id).cloned().unwrap_or_default();
        states.insert(
            n.id.clone(),
            NodeRuntimeInfo {
                status: if base.status.is_empty() {
                    "pending".into()
                } else {
                    base.status
                },
                ..base
            },
        );
    }

    let mut writes: HashMap<String, NodeRowWrite> = HashMap::new();
    let mut write_order: Vec<String> = Vec::new();
    let mut cancel_gate_node_ids: Vec<String> = Vec::new();
    let mut cancel_child_task_ids: Vec<String> = Vec::new();
    let mut cancel_running_node_ids: Vec<String> = Vec::new();
    let mut rewired_edges: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut parent_should_run = false;

    let record_write =
        |writes: &mut HashMap<String, NodeRowWrite>, order: &mut Vec<String>, w: NodeRowWrite| {
            if !writes.contains_key(&w.node_id) {
                order.push(w.node_id.clone());
            }
            writes.insert(w.node_id.clone(), w);
        };

    for (idx, op) in ops.iter().enumerate() {
        let res = apply_one_op(
            &mut next_spec,
            &mut states,
            op,
            &mut writes,
            &mut write_order,
            &record_write,
            &mut cancel_gate_node_ids,
            &mut cancel_child_task_ids,
            &mut cancel_running_node_ids,
            &mut rewired_edges,
            &mut warnings,
            &mut parent_should_run,
        );
        if let Err(e) = res {
            let msg = e.to_string();
            let clean = msg.strip_prefix("INVALID_INPUT:").unwrap_or(&msg);
            return Err(invalid(format!("op #{}: {}", idx + 1, clean)));
        }
        let mut deduped = next_spec.clone();
        for n in &mut deduped.nodes {
            n.depends_on = dedup(n.depends_on.clone());
        }
        if let Err(e) = validate_dag(&deduped) {
            return Err(invalid(format!("op #{} 后拓扑非法: {}", idx + 1, e)));
        }
        next_spec = deduped;
    }

    next_spec.graph_version = cur_spec.graph_version.max(1) + 1;
    if next_spec.max_parallel.is_none() {
        next_spec.max_parallel = cur_spec.max_parallel;
    }

    let node_writes = write_order
        .into_iter()
        .filter_map(|id| writes.remove(&id))
        .collect();
    Ok(PlannedMutation {
        next_spec,
        node_writes,
        cancel_gate_node_ids,
        cancel_child_task_ids,
        cancel_running_node_ids,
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
    cancel_running_node_ids: &mut Vec<String>,
    rewired_edges: &mut Vec<String>,
    warnings: &mut Vec<String>,
    parent_should_run: &mut bool,
) -> Result<(), DomainError>
where
    F: Fn(&mut HashMap<String, NodeRowWrite>, &mut Vec<String>, NodeRowWrite),
{
    match op {
        GraphOp::AddNode {
            node,
            insert_after,
            before,
        } => {
            let mut n = node.as_ref().clone();
            if n.id.trim().is_empty() {
                let mut k = next_spec.nodes.len() + 1;
                loop {
                    let cand = format!("node_{}", k);
                    if pos_of(next_spec, &cand).is_none() {
                        n.id = cand;
                        break;
                    }
                    k += 1;
                }
            }
            n.id = n.id.trim().to_string();
            if !n
                .id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
                || n.id.len() > 64
            {
                return Err(invalid(format!("节点 id 含非法字符或过长: {}", n.id)));
            }
            if pos_of(next_spec, &n.id).is_some() {
                return Err(invalid(format!("节点 id 已存在: {}", n.id)));
            }
            if n.title.trim().is_empty() {
                n.title = n.id.clone();
            }
            if n.kind.trim().is_empty() {
                n.kind = "agent".into();
            }
            if n.origin.is_none() {
                n.origin = Some("human".into());
            }

            let ins_after: Vec<String> = dedup(insert_after.clone());
            let bef: Vec<String> = dedup(before.clone());
            for a in &ins_after {
                if pos_of(next_spec, a).is_none() {
                    return Err(invalid(format!("insertAfter 目标节点不存在: {}", a)));
                }
            }
            for b in &bef {
                if pos_of(next_spec, b).is_none() {
                    return Err(invalid(format!("before 目标节点不存在: {}", b)));
                }
                if b == &n.id {
                    return Err(invalid("before 不能指向新节点自身"));
                }
            }

            n.depends_on = dedup(n.depends_on.clone());
            if n.depends_on.is_empty() && !ins_after.is_empty() {
                n.depends_on = ins_after.clone();
            }
            for d in &n.depends_on {
                if pos_of(next_spec, d).is_none() {
                    return Err(invalid(format!("dependsOn 目标节点不存在: {}", d)));
                }
            }

            if !bef.is_empty() {
                for b_id in &bef {
                    let bpos = pos_of(next_spec, b_id).unwrap();
                    let cur_deps = next_spec.nodes[bpos].depends_on.clone();
                    let splice_sources: Vec<String> = if !ins_after.is_empty() {
                        cur_deps
                            .iter()
                            .filter(|d| ins_after.contains(d))
                            .cloned()
                            .collect()
                    } else {
                        n.depends_on
                            .iter()
                            .filter(|d| cur_deps.contains(d))
                            .cloned()
                            .collect()
                    };
                    let mut new_deps: Vec<String> = Vec::new();
                    if splice_sources.is_empty() {
                        new_deps = cur_deps.clone();
                        if !new_deps.contains(&n.id) {
                            new_deps.push(n.id.clone());
                        }
                    } else {
                        for d in &cur_deps {
                            if splice_sources.contains(d) {
                                if !new_deps.contains(&n.id) {
                                    new_deps.push(n.id.clone());
                                }
                            } else if !new_deps.contains(d) {
                                new_deps.push(d.clone());
                            }
                        }
                    }
                    // Ensure n depends on splice_sources (not on b) so chain is upstream -> n -> b.
                    for s in &splice_sources {
                        if !n.depends_on.contains(s) {
                            n.depends_on.push(s.clone());
                        }
                    }
                    next_spec.nodes[bpos].depends_on = dedup(new_deps);
                    for s in &splice_sources {
                        rewired_edges.push(format!(
                            "{} → {} → {}（替代原边 {} → {}）",
                            s, n.id, b_id, s, b_id
                        ));
                    }
                    if splice_sources.is_empty() {
                        rewired_edges.push(format!(
                            "{} 追加到 {} 之前（新增依赖 {} → {}）",
                            n.id, b_id, n.id, b_id
                        ));
                    }
                }
            }
            n.depends_on = dedup(n.depends_on);
            for d in &n.depends_on {
                if d == &n.id {
                    return Err(invalid(format!("节点 {} 不能依赖自身", n.id)));
                }
            }

            states.insert(
                n.id.clone(),
                NodeRuntimeInfo {
                    status: "pending".into(),
                    attempt: 0,
                    summary: String::new(),
                    child_task_id: None,
                },
            );
            record_write(
                writes,
                write_order,
                NodeRowWrite {
                    node_id: n.id.clone(),
                    title: n.title.clone(),
                    kind: n.kind.clone(),
                    status: "pending".into(),
                    summary: String::new(),
                    attempt: Some(0),
                    mark_removed: false,
                },
            );
            next_spec.nodes.push(n);
            *parent_should_run = true;
        }

        GraphOp::RemoveNode {
            node_id,
            rewire,
            force,
        } => {
            apply_remove(
                next_spec,
                states,
                node_id,
                rewire.as_deref().unwrap_or("bypass"),
                force.unwrap_or(false),
                writes,
                write_order,
                record_write,
                cancel_gate_node_ids,
                rewired_edges,
            )?;
        }

        GraphOp::CancelNode { node_id, remove } => {
            let pos = pos_of(next_spec, node_id)
                .ok_or_else(|| invalid(format!("节点不存在或已移除: {}", node_id)))?;
            let st = status_of(states, node_id);
            if st == "running" {
                if !cancel_running_node_ids.contains(node_id) {
                    cancel_running_node_ids.push(node_id.clone());
                }
                if let Some(cid) = states.get(node_id).and_then(|s| s.child_task_id.clone())
                    && !cancel_child_task_ids.contains(&cid)
                {
                    cancel_child_task_ids.push(cid);
                }
            }
            if st == "waiting_gate" && !cancel_gate_node_ids.contains(node_id) {
                cancel_gate_node_ids.push(node_id.clone());
            }
            if remove.unwrap_or(false) {
                if let Some(s) = states.get_mut(node_id) {
                    s.status = "cancelled".into();
                }
                apply_remove(
                    next_spec,
                    states,
                    node_id,
                    "bypass",
                    true,
                    writes,
                    write_order,
                    record_write,
                    cancel_gate_node_ids,
                    rewired_edges,
                )?;
            } else {
                if let Some(s) = states.get_mut(node_id) {
                    s.status = "cancelled".into();
                }
                record_write(
                    writes,
                    write_order,
                    NodeRowWrite {
                        node_id: node_id.clone(),
                        title: next_spec.nodes[pos].title.clone(),
                        kind: next_spec.nodes[pos].kind.clone(),
                        status: "cancelled".into(),
                        summary: "已人工取消该节点（可使用重跑恢复）".into(),
                        attempt: None,
                        mark_removed: false,
                    },
                );
            }
        }

        GraphOp::UpdateNode {
            node_id,
            patch,
            reset_to_pending,
        } => {
            let pos = pos_of(next_spec, node_id)
                .ok_or_else(|| invalid(format!("节点不存在或已移除: {}", node_id)))?;
            let st = status_of(states, node_id);
            if st == "running" {
                return Err(invalid(format!(
                    "节点 {} 正在运行，不能修改参数或依赖；请通过插话调整或先取消该节点",
                    node_id
                )));
            }
            if st == "waiting_gate" {
                return Err(invalid(format!(
                    "节点 {} 正在等待门禁裁决，请先裁决或重跑该节点",
                    node_id
                )));
            }
            if patch.get("dependsOn").is_some() {
                return Err(invalid(format!(
                    "修改节点 {} 依赖请使用 setDependencies 操作",
                    node_id
                )));
            }
            let p: NodePatch = serde_json::from_value(patch.clone())
                .map_err(|e| invalid(format!("updateNode.patch 格式错误: {}", e)))?;
            let has_mobile_change = p
                .mobile
                .as_ref()
                .map(|fp| fp.is_mutation())
                .unwrap_or(false);
            let has_timeout_change = p
                .timeout_sec
                .as_ref()
                .map(|fp| fp.is_mutation())
                .unwrap_or(false);
            let has_param_change = p.title.is_some()
                || p.kind.is_some()
                || p.goal.is_some()
                || p.cwd.is_some()
                || p.driver_kind.is_some()
                || p.isolation_mode.is_some()
                || p.verify_commands.is_some()
                || p.command.is_some()
                || p.optional.is_some()
                || has_timeout_change
                || p.autonomy_profile.is_some()
                || p.protected_paths.is_some()
                || p.notes.is_some()
                || p.auto_retry.is_some()
                || p.on_failure.is_some()
                || has_mobile_change;

            let is_done_like = matches!(st.as_str(), "done" | "skipped");
            if is_done_like && has_param_change && !reset_to_pending.unwrap_or(false) {
                return Err(invalid(format!(
                    "节点 {} 已完成（{}），修改参数需显式传 resetToPending=true 或改用 retryNode",
                    node_id, st
                )));
            }

            let n = &mut next_spec.nodes[pos];
            if let Some(v) = p.title {
                n.title = v;
            }
            if let Some(v) = p.kind {
                if !crate::graph::valid_node_kind(&v) {
                    return Err(invalid(format!(
                        "kind 必须是 {}/gate，收到 {}",
                        crate::graph::EXECUTABLE_NODE_KINDS.join("/"),
                        v
                    )));
                }
                n.kind = v;
            }
            if let Some(v) = p.goal {
                n.goal = if v.trim().is_empty() { None } else { Some(v) };
            }
            if let Some(v) = p.cwd {
                n.cwd = if v.trim().is_empty() { None } else { Some(v) };
            }
            if let Some(v) = p.driver_kind {
                n.driver_kind = if v.trim().is_empty() { None } else { Some(v) };
            }
            if let Some(v) = p.isolation_mode {
                n.isolation_mode = if v.trim().is_empty() { None } else { Some(v) };
            }
            if let Some(v) = p.verify_commands {
                n.verify_commands = v;
            }
            if let Some(v) = p.command {
                n.command = if v.trim().is_empty() { None } else { Some(v) };
            }
            if let Some(v) = p.optional {
                n.optional = Some(v);
            }
            if let Some(fp) = p.timeout_sec {
                fp.apply_to(&mut n.timeout_sec);
                if let Some(t) = n.timeout_sec {
                    n.timeout_sec = Some(t.clamp(10, 4 * 60 * 60));
                }
            }
            if let Some(v) = p.autonomy_profile {
                n.autonomy_profile = if v.trim().is_empty() { None } else { Some(v) };
            }
            if let Some(v) = p.protected_paths {
                n.protected_paths = v;
            }
            if let Some(v) = p.locked {
                n.locked = Some(v);
            }
            if let Some(v) = p.notes {
                n.notes = if v.trim().is_empty() { None } else { Some(v) };
            }
            if let Some(v) = p.auto_retry {
                n.auto_retry = Some(v.min(5));
            }
            if let Some(v) = p.on_failure {
                n.on_failure = if v.trim().is_empty() {
                    None
                } else {
                    if !matches!(v.as_str(), "gate" | "skip" | "fail") {
                        return Err(invalid(format!(
                            "onFailure 必须是 gate/skip/fail，收到 {}",
                            v
                        )));
                    }
                    Some(v)
                };
            }
            if let Some(fp) = p.mobile {
                fp.apply_to(&mut n.mobile);
            }

            if (is_done_like && reset_to_pending.unwrap_or(false))
                || (has_param_change
                    && matches!(st.as_str(), "failed" | "cancelled")
                    && reset_to_pending.unwrap_or(false))
            {
                if let Some(s) = states.get_mut(node_id) {
                    s.status = "pending".into();
                }
                record_write(
                    writes,
                    write_order,
                    NodeRowWrite {
                        node_id: node_id.clone(),
                        title: n.title.clone(),
                        kind: n.kind.clone(),
                        status: "pending".into(),
                        summary: "参数已更新，等待重新执行".into(),
                        attempt: None,
                        mark_removed: false,
                    },
                );
                let downs = downstream_closure(next_spec, node_id);
                for d in downs {
                    if status_of(states, &d) == "done" {
                        warnings.push(format!("下游节点 {} 已完成，本次不会自动重跑；如需连带重跑请追加 retryNode(includeDownstream=true)", d));
                    }
                }
                *parent_should_run = true;
            }
        }

        GraphOp::SetDependencies {
            node_id,
            depends_on,
        } => {
            let pos = pos_of(next_spec, node_id)
                .ok_or_else(|| invalid(format!("节点不存在或已移除: {}", node_id)))?;
            let st = status_of(states, node_id);
            match st.as_str() {
                "running" => {
                    return Err(invalid(format!(
                        "节点 {} 正在运行，不能修改依赖关系",
                        node_id
                    )));
                }
                "waiting_gate" => {
                    return Err(invalid(format!(
                        "节点 {} 正在等待门禁裁决，请先裁决后再调整依赖",
                        node_id
                    )));
                }
                "done" | "skipped" => {
                    return Err(invalid(format!(
                        "节点 {} 已结束（{}），不能直接改依赖；请用 retryNode 重跑或 remove+add 重建",
                        node_id, st
                    )));
                }
                _ => {}
            }
            let deps = dedup(depends_on.clone());
            for d in &deps {
                if d == node_id {
                    return Err(invalid(format!("节点 {} 不能依赖自身", node_id)));
                }
                if pos_of(next_spec, d).is_none() {
                    return Err(invalid(format!("依赖节点不存在或已移除: {}", d)));
                }
            }
            next_spec.nodes[pos].depends_on = deps;
        }

        GraphOp::RetryNode {
            node_id,
            include_downstream,
        } => {
            if pos_of(next_spec, node_id).is_none() {
                return Err(invalid(format!("节点不存在或已移除: {}", node_id)));
            }
            let mut targets = vec![node_id.clone()];
            if include_downstream.unwrap_or(false) {
                targets.extend(downstream_closure(next_spec, node_id));
            }
            for tid in &targets {
                let st = status_of(states, tid);
                if st == "running" {
                    return Err(invalid(format!(
                        "节点 {} 正在运行，不能重跑；如需重启请先 cancelNode",
                        tid
                    )));
                }
            }
            for tid in &targets {
                let pos = pos_of(next_spec, tid).unwrap();
                let prev_st = status_of(states, tid);
                if prev_st == "waiting_gate" && !cancel_gate_node_ids.contains(tid) {
                    cancel_gate_node_ids.push(tid.clone());
                }
                if let Some(s) = states.get_mut(tid) {
                    s.status = "pending".into();
                }
                record_write(
                    writes,
                    write_order,
                    NodeRowWrite {
                        node_id: tid.clone(),
                        title: next_spec.nodes[pos].title.clone(),
                        kind: next_spec.nodes[pos].kind.clone(),
                        status: "pending".into(),
                        summary: if tid == node_id {
                            "已请求重跑".into()
                        } else {
                            "随上游一并重置重跑".into()
                        },
                        attempt: None,
                        mark_removed: false,
                    },
                );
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
) -> Result<(), DomainError>
where
    F: Fn(&mut HashMap<String, NodeRowWrite>, &mut Vec<String>, NodeRowWrite),
{
    let pos = pos_of(next_spec, node_id)
        .ok_or_else(|| invalid(format!("节点不存在或已移除: {}", node_id)))?;
    if !matches!(rewire, "bypass" | "detach" | "error") {
        return Err(invalid(format!(
            "rewire 必须是 bypass/detach/error，收到 {}",
            rewire
        )));
    }
    let removed_node = next_spec.nodes[pos].clone();
    if removed_node.locked.unwrap_or(false) && !force {
        return Err(invalid(format!(
            "节点 {} 标记为 locked（关键锚点），需 force=true 才能移除",
            node_id
        )));
    }
    let st = status_of(states, node_id);
    if st == "running" {
        return Err(invalid(format!(
            "节点 {} 正在运行，不能直接移除；请先使用 cancelNode 或 cancelNode(remove=true)",
            node_id
        )));
    }
    if st == "waiting_gate" && !cancel_gate_node_ids.contains(&node_id.to_string()) {
        cancel_gate_node_ids.push(node_id.to_string());
    }

    let dependents: Vec<String> = next_spec
        .nodes
        .iter()
        .filter(|n| n.id != node_id && n.depends_on.iter().any(|d| d == node_id))
        .map(|n| n.id.clone())
        .collect();
    if rewire == "error" && !dependents.is_empty() {
        return Err(invalid(format!(
            "节点 {} 仍有下游依赖 {:?}，rewire=error 拒绝移除",
            node_id, dependents
        )));
    }

    let removed_deps: Vec<String> = removed_node
        .depends_on
        .iter()
        .filter(|d| pos_of(next_spec, d).is_some() && d.as_str() != node_id)
        .cloned()
        .collect();
    for dep_id in &dependents {
        let dp = pos_of(next_spec, dep_id).unwrap();
        if rewire == "bypass" {
            let old = next_spec.nodes[dp].depends_on.clone();
            let mut nd: Vec<String> = Vec::new();
            for d in old {
                if d == node_id {
                    for u in &removed_deps {
                        if !nd.contains(u) && u != dep_id {
                            nd.push(u.clone());
                        }
                    }
                    if removed_deps.is_empty() {
                        rewired_edges.push(format!(
                            "{} 解除对 {} 的依赖（{} 无上游）",
                            dep_id, node_id, node_id
                        ));
                    } else {
                        for u in &removed_deps {
                            rewired_edges
                                .push(format!("{} → {}（绕过已移除的 {}）", u, dep_id, node_id));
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
    record_write(
        writes,
        write_order,
        NodeRowWrite {
            node_id: node_id.to_string(),
            title: removed_node.title,
            kind: removed_node.kind,
            status: "removed".into(),
            summary: "已人工从工作流移除（子任务与历史记录保留）".into(),
            attempt: None,
            mark_removed: true,
        },
    );

    if next_spec.nodes.is_empty() {
        return Err(invalid(
            "工作流至少需要保留 1 个节点；如需整体结束请取消任务",
        ));
    }
    Ok(())
}
