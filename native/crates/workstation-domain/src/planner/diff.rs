use crate::{WorkflowNodeSpec, WorkflowSpec};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

fn norm_opt(s: &Option<String>) -> Option<&str> {
    s.as_deref().map(str::trim).filter(|v| !v.is_empty())
}

pub fn changed_node_fields(a: &WorkflowNodeSpec, b: &WorkflowNodeSpec) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |name: &str, changed: bool| {
        if changed {
            out.push(name.to_string());
        }
    };
    push("title", a.title != b.title);
    push("kind", a.kind != b.kind);
    push("goal", norm_opt(&a.goal) != norm_opt(&b.goal));
    push("cwd", norm_opt(&a.cwd) != norm_opt(&b.cwd));
    push(
        "driverKind",
        norm_opt(&a.driver_kind) != norm_opt(&b.driver_kind),
    );
    push(
        "isolationMode",
        norm_opt(&a.isolation_mode) != norm_opt(&b.isolation_mode),
    );
    push("verifyCommands", a.verify_commands != b.verify_commands);
    push("command", norm_opt(&a.command) != norm_opt(&b.command));
    push(
        "mobile",
        serde_json::to_value(&a.mobile).ok() != serde_json::to_value(&b.mobile).ok(),
    );
    push(
        "optional",
        a.optional.unwrap_or(false) != b.optional.unwrap_or(false),
    );
    push("timeoutSec", a.timeout_sec != b.timeout_sec);
    push(
        "autonomyProfile",
        norm_opt(&a.autonomy_profile) != norm_opt(&b.autonomy_profile),
    );
    push("protectedPaths", a.protected_paths != b.protected_paths);
    push(
        "locked",
        a.locked.unwrap_or(false) != b.locked.unwrap_or(false),
    );
    push("notes", norm_opt(&a.notes) != norm_opt(&b.notes));
    push(
        "autoRetry",
        a.auto_retry.unwrap_or(0) != b.auto_retry.unwrap_or(0),
    );
    let ea = a
        .on_failure
        .as_deref()
        .unwrap_or(if a.optional.unwrap_or(false) {
            "skip"
        } else {
            "gate"
        });
    let eb = b
        .on_failure
        .as_deref()
        .unwrap_or(if b.optional.unwrap_or(false) {
            "skip"
        } else {
            "gate"
        });
    push("onFailure", ea != eb);
    let sa: HashSet<&str> = a.depends_on.iter().map(|s| s.as_str()).collect();
    let sb: HashSet<&str> = b.depends_on.iter().map(|s| s.as_str()).collect();
    push("dependsOn", sa != sb);
    out
}

pub(super) fn exec_params_changed(a: &WorkflowNodeSpec, b: &WorkflowNodeSpec) -> bool {
    changed_node_fields(a, b)
        .into_iter()
        .any(|f| f != "dependsOn" && f != "locked")
}

pub(super) fn deps_changed(a: &WorkflowNodeSpec, b: &WorkflowNodeSpec) -> bool {
    let sa: HashSet<&str> = a.depends_on.iter().map(|s| s.as_str()).collect();
    let sb: HashSet<&str> = b.depends_on.iter().map(|s| s.as_str()).collect();
    sa != sb
}

pub fn diff_workflow_specs(base: &WorkflowSpec, target: &WorkflowSpec) -> Value {
    let base_ids: HashSet<&str> = base.nodes.iter().map(|n| n.id.as_str()).collect();
    let target_ids: HashSet<&str> = target.nodes.iter().map(|n| n.id.as_str()).collect();
    let base_map: HashMap<&str, &WorkflowNodeSpec> =
        base.nodes.iter().map(|n| (n.id.as_str(), n)).collect();

    let added: Vec<String> = target
        .nodes
        .iter()
        .filter(|n| !base_ids.contains(n.id.as_str()))
        .map(|n| n.id.clone())
        .collect();
    let removed: Vec<String> = base
        .nodes
        .iter()
        .filter(|n| !target_ids.contains(n.id.as_str()))
        .map(|n| n.id.clone())
        .collect();
    let mut modified = Vec::new();
    let mut unchanged = 0usize;
    for n in &target.nodes {
        if let Some(b) = base_map.get(n.id.as_str()) {
            let fields = changed_node_fields(b, n);
            if fields.is_empty() {
                unchanged += 1;
            } else {
                modified
                    .push(serde_json::json!({ "id": n.id, "title": n.title, "fields": fields }));
            }
        }
    }
    let mut base_edges: HashSet<(String, String)> = HashSet::new();
    for n in &base.nodes {
        for d in &n.depends_on {
            base_edges.insert((d.clone(), n.id.clone()));
        }
    }
    let mut target_edges: HashSet<(String, String)> = HashSet::new();
    for n in &target.nodes {
        for d in &n.depends_on {
            target_edges.insert((d.clone(), n.id.clone()));
        }
    }
    let mut added_edges: Vec<String> = target_edges
        .difference(&base_edges)
        .map(|(f, t)| format!("{}->{}", f, t))
        .collect();
    let mut removed_edges: Vec<String> = base_edges
        .difference(&target_edges)
        .map(|(f, t)| format!("{}->{}", f, t))
        .collect();
    added_edges.sort();
    removed_edges.sort();

    let mut parts = Vec::new();
    if !added.is_empty() {
        parts.push(format!("新增 {} 个节点", added.len()));
    }
    if !removed.is_empty() {
        parts.push(format!("移除 {} 个节点", removed.len()));
    }
    if !modified.is_empty() {
        parts.push(format!("修改 {} 个节点参数", modified.len()));
    }
    if !added_edges.is_empty() || !removed_edges.is_empty() {
        parts.push(format!(
            "连线 +{}/-{}",
            added_edges.len(),
            removed_edges.len()
        ));
    }
    let text = if parts.is_empty() {
        "拓扑与节点参数无变化".to_string()
    } else {
        parts.join("，")
    };
    serde_json::json!({
        "addedNodes": added, "removedNodes": removed, "modifiedNodes": modified,
        "addedEdges": added_edges, "removedEdges": removed_edges, "unchangedCount": unchanged,
        "summary": {
            "added": added.len(), "removed": removed.len(), "modified": modified.len(),
            "addedEdges": added_edges.len(), "removedEdges": removed_edges.len(), "text": text,
        }
    })
}
