use super::diff::{deps_changed, diff_workflow_specs, exec_params_changed};
use super::{
    ApplySpecOptions, NodeRowWrite, NodeRuntimeInfo, PlannedMutation, dedup, invalid, status_of,
};
use crate::{DomainError, WorkflowNodeSpec, WorkflowSpec, downstream_closure, validate_dag};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};

/// Collect bypass upstreams of a removed node through chains of removed nodes, stopping at retained nodes.
fn bypass_upstreams(
    removed_id: &str,
    cur_by_id: &HashMap<&str, &WorkflowNodeSpec>,
    target_ids: &HashSet<String>,
    removed_set: &HashSet<&str>,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut visited: HashSet<&str> = HashSet::new();
    let mut queue: VecDeque<&str> = VecDeque::new();
    if let Some(n) = cur_by_id.get(removed_id) {
        for d in &n.depends_on {
            queue.push_back(d.as_str());
        }
    }
    while let Some(u) = queue.pop_front() {
        if u == removed_id || !visited.insert(u) {
            continue;
        }
        if target_ids.contains(u) {
            if !out.iter().any(|x| x == u) {
                out.push(u.to_string());
            }
        } else if removed_set.contains(u)
            && let Some(un) = cur_by_id.get(u)
        {
            for d in &un.depends_on {
                queue.push_back(d.as_str());
            }
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub fn plan_apply_spec(
    cur_spec: &WorkflowSpec,
    cur_rows: &HashMap<String, NodeRuntimeInfo>,
    target_spec: &WorkflowSpec,
    opts: &ApplySpecOptions,
) -> Result<(PlannedMutation, Value), DomainError> {
    let mut clean_target = target_spec.clone();
    let mut seen_ids: HashSet<String> = HashSet::new();
    for n in &mut clean_target.nodes {
        n.id = n.id.trim().to_string();
        if n.id.is_empty() || !seen_ids.insert(n.id.clone()) {
            return Err(invalid(format!("节点 id 为空或重复: 「{}」", n.id)));
        }
        n.depends_on = dedup(n.depends_on.clone());
        if n.title.trim().is_empty() {
            n.title = n.id.clone();
        }
    }

    let mut next_spec = clean_target.clone();
    next_spec.max_parallel = clean_target.max_parallel.or(cur_spec.max_parallel);
    next_spec.name = clean_target.name.clone().or_else(|| cur_spec.name.clone());

    let cur_by_id: HashMap<&str, &WorkflowNodeSpec> =
        cur_spec.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let target_ids: HashSet<String> = next_spec.nodes.iter().map(|n| n.id.clone()).collect();
    let removed_ids: Vec<String> = cur_spec
        .nodes
        .iter()
        .filter(|n| !target_ids.contains(&n.id))
        .map(|n| n.id.clone())
        .collect();
    let removed_set: HashSet<&str> = removed_ids.iter().map(|s| s.as_str()).collect();

    let mut writes: HashMap<String, NodeRowWrite> = HashMap::new();
    let mut write_order: Vec<String> = Vec::new();
    let record_write =
        |writes: &mut HashMap<String, NodeRowWrite>, order: &mut Vec<String>, w: NodeRowWrite| {
            if !writes.contains_key(&w.node_id) {
                order.push(w.node_id.clone());
            }
            writes.insert(w.node_id.clone(), w);
        };
    let mut cancel_gate_node_ids: Vec<String> = Vec::new();
    let mut cancel_child_task_ids: Vec<String> = Vec::new();
    let mut cancel_running_node_ids: Vec<String> = Vec::new();
    let mut rewired_edges: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut parent_should_run = false;

    for rid in &removed_ids {
        let cur_n = cur_by_id[rid.as_str()];
        if cur_n.locked.unwrap_or(false) && !opts.force_locked {
            return Err(invalid(format!(
                "节点 {} 标记为 locked 关键锚点，移除需确认 forceLocked=true",
                rid
            )));
        }
        let st = status_of(cur_rows, rid);
        if st == "running" {
            if !opts.cancel_node_ids.iter().any(|x| x == rid) {
                return Err(invalid(format!(
                    "节点 {} 正在运行，不能直接移除；如需移除请在确认中传入 cancelNodeIds",
                    rid
                )));
            }
            if !cancel_running_node_ids.contains(rid) {
                cancel_running_node_ids.push(rid.clone());
            }
            if let Some(cid) = cur_rows.get(rid).and_then(|r| r.child_task_id.clone())
                && !cancel_child_task_ids.contains(&cid)
            {
                cancel_child_task_ids.push(cid);
            }
        }
        if st == "waiting_gate" && !cancel_gate_node_ids.contains(rid) {
            cancel_gate_node_ids.push(rid.clone());
        }
        record_write(
            &mut writes,
            &mut write_order,
            NodeRowWrite {
                node_id: rid.clone(),
                title: cur_n.title.clone(),
                kind: cur_n.kind.clone(),
                status: "removed".into(),
                summary: "已从工作流移除（自动接线，历史运行记录保留）".into(),
                attempt: None,
                mark_removed: true,
            },
        );
    }

    if !removed_set.is_empty() {
        for n in &mut next_spec.nodes {
            if !n
                .depends_on
                .iter()
                .any(|d| removed_set.contains(d.as_str()))
            {
                continue;
            }
            let mut nd: Vec<String> = Vec::new();
            for d in &n.depends_on {
                if !removed_set.contains(d.as_str()) {
                    if !nd.contains(d) {
                        nd.push(d.clone());
                    }
                } else {
                    if opts.detach_removed {
                        rewired_edges.push(format!("{} 断开对已移除节点 {} 的依赖", n.id, d));
                    } else {
                        let ups = bypass_upstreams(d, &cur_by_id, &target_ids, &removed_set);
                        if ups.is_empty() {
                            rewired_edges.push(format!(
                                "{} 解除对已移除节点 {} 的依赖（无保留上游）",
                                n.id, d
                            ));
                        } else {
                            for u in ups {
                                if u != n.id && !nd.contains(&u) {
                                    nd.push(u.clone());
                                    rewired_edges
                                        .push(format!("{} → {}（绕过已移除的 {}）", u, n.id, d));
                                }
                            }
                        }
                    }
                }
            }
            n.depends_on = nd;
        }
    }

    validate_dag(&next_spec).map_err(|e| invalid(format!("整图接线后拓扑非法: {}", e)))?;

    let cur_ids: HashSet<&str> = cur_spec.nodes.iter().map(|n| n.id.as_str()).collect();
    for n in &mut next_spec.nodes {
        if !cur_ids.contains(n.id.as_str()) && n.origin.is_none() {
            n.origin = Some("user".into());
        }
        if n.kind == "gate" {
            n.auto_retry = Some(0);
        }
    }

    for tn in &next_spec.nodes {
        let id = &tn.id;
        if !cur_ids.contains(id.as_str()) {
            record_write(
                &mut writes,
                &mut write_order,
                NodeRowWrite {
                    node_id: id.clone(),
                    title: tn.title.clone(),
                    kind: tn.kind.clone(),
                    status: "pending".into(),
                    summary: String::new(),
                    attempt: Some(0),
                    mark_removed: false,
                },
            );
            parent_should_run = true;
            continue;
        }

        let cn = cur_by_id[id.as_str()];
        let st = status_of(cur_rows, id);
        let p_changed = exec_params_changed(cn, tn);
        let d_changed = deps_changed(cn, tn);
        let mut cn_norm = cn.clone();
        cn_norm.title = tn.title.clone();
        cn_norm.kind = tn.kind.clone();
        let real_exec_changed = exec_params_changed(&cn_norm, tn);
        let reset_req = opts.reset_done_ids.iter().any(|x| x == id);
        let cancel_allowed = opts.cancel_node_ids.iter().any(|x| x == id);

        if st == "running" && (p_changed || d_changed) {
            if !cancel_allowed {
                return Err(invalid(format!(
                    "节点 {} 正在运行，不能修改参数或依赖；如需修改请确认同时取消该节点（cancelNodeIds）",
                    id
                )));
            }
            if !cancel_running_node_ids.contains(id) {
                cancel_running_node_ids.push(id.clone());
            }
            if let Some(cid) = cur_rows.get(id).and_then(|r| r.child_task_id.clone())
                && !cancel_child_task_ids.contains(&cid)
            {
                cancel_child_task_ids.push(cid);
            }
            record_write(
                &mut writes,
                &mut write_order,
                NodeRowWrite {
                    node_id: id.clone(),
                    title: tn.title.clone(),
                    kind: tn.kind.clone(),
                    status: "pending".into(),
                    summary: "运行中节点已按确认取消并应用新参数，等待重新执行".into(),
                    attempt: None,
                    mark_removed: false,
                },
            );
            parent_should_run = true;
            continue;
        }
        if st == "waiting_gate" && (p_changed || d_changed || reset_req) {
            if !cancel_allowed {
                return Err(invalid(format!(
                    "节点 {} 正在等待门禁裁决，请先裁决或在确认中传入 cancelNodeIds 取消其门禁",
                    id
                )));
            }
            if !cancel_gate_node_ids.contains(id) {
                cancel_gate_node_ids.push(id.clone());
            }
            record_write(
                &mut writes,
                &mut write_order,
                NodeRowWrite {
                    node_id: id.clone(),
                    title: tn.title.clone(),
                    kind: tn.kind.clone(),
                    status: "pending".into(),
                    summary: "已取消门禁裁决并应用新参数，等待重新执行".into(),
                    attempt: None,
                    mark_removed: false,
                },
            );
            parent_should_run = true;
            continue;
        }

        match st.as_str() {
            "done" | "skipped" => {
                if reset_req || (real_exec_changed && opts.reset_changed_done) {
                    record_write(
                        &mut writes,
                        &mut write_order,
                        NodeRowWrite {
                            node_id: id.clone(),
                            title: tn.title.clone(),
                            kind: tn.kind.clone(),
                            status: "pending".into(),
                            summary: "参数已更新或人工指定，等待重新执行".into(),
                            attempt: None,
                            mark_removed: false,
                        },
                    );
                    parent_should_run = true;
                    for d in downstream_closure(&next_spec, id) {
                        if status_of(cur_rows, &d) == "done"
                            && !opts.reset_done_ids.iter().any(|x| x == &d)
                        {
                            warnings.push(format!(
                                "下游节点 {} 已完成且不在本次重跑列表中，不会自动重跑",
                                d
                            ));
                        }
                    }
                } else {
                    if real_exec_changed {
                        warnings.push(format!("节点 {} 已完成且执行参数有更新，本次保留已完成结果未重跑（可勾选重跑或使用节点重跑）", id));
                        let prev_summary = cur_rows
                            .get(id)
                            .map(|r| r.summary.clone())
                            .unwrap_or_default();
                        record_write(
                            &mut writes,
                            &mut write_order,
                            NodeRowWrite {
                                node_id: id.clone(),
                                title: tn.title.clone(),
                                kind: tn.kind.clone(),
                                status: st.clone(),
                                summary: prev_summary,
                                attempt: None,
                                mark_removed: false,
                            },
                        );
                    } else if cn.title != tn.title || cn.kind != tn.kind {
                        let prev_summary = cur_rows
                            .get(id)
                            .map(|r| r.summary.clone())
                            .unwrap_or_default();
                        record_write(
                            &mut writes,
                            &mut write_order,
                            NodeRowWrite {
                                node_id: id.clone(),
                                title: tn.title.clone(),
                                kind: tn.kind.clone(),
                                status: st.clone(),
                                summary: prev_summary,
                                attempt: None,
                                mark_removed: false,
                            },
                        );
                    }
                }
            }
            "failed" | "cancelled" => {
                if p_changed || d_changed || reset_req {
                    record_write(
                        &mut writes,
                        &mut write_order,
                        NodeRowWrite {
                            node_id: id.clone(),
                            title: tn.title.clone(),
                            kind: tn.kind.clone(),
                            status: "pending".into(),
                            summary: "失败/取消节点参数或依赖已调整，等待重新执行".into(),
                            attempt: None,
                            mark_removed: false,
                        },
                    );
                    parent_should_run = true;
                }
            }
            "running" | "waiting_gate" => {
                // Unchanged running/waiting_gate node (or only locked flag changed) keeps runtime row intact.
            }
            _ => {
                // pending or row missing in DB: ensure a pending row exists so workflow_nodes matches spec.
                if !cur_rows.contains_key(id) || p_changed || d_changed {
                    record_write(
                        &mut writes,
                        &mut write_order,
                        NodeRowWrite {
                            node_id: id.clone(),
                            title: tn.title.clone(),
                            kind: tn.kind.clone(),
                            status: "pending".into(),
                            summary: cur_rows
                                .get(id)
                                .map(|r| r.summary.clone())
                                .unwrap_or_default(),
                            attempt: None,
                            mark_removed: false,
                        },
                    );
                }
            }
        }
    }

    let next_gv = cur_spec.graph_version.max(1) + 1;
    next_spec.graph_version = next_gv;
    let diff = diff_workflow_specs(cur_spec, &next_spec);
    let node_writes = write_order
        .into_iter()
        .filter_map(|id| writes.remove(&id))
        .collect();
    Ok((
        PlannedMutation {
            next_spec,
            node_writes,
            cancel_gate_node_ids,
            cancel_child_task_ids,
            cancel_running_node_ids,
            rewired_edges,
            warnings,
            parent_should_run,
        },
        diff,
    ))
}
