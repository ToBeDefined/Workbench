use crate::graph::norm_opt;
use crate::{WorkflowNodeSpec, WorkflowSpec};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModifiedNodeDiff {
    pub id: String,
    pub title: String,
    pub fields: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowSpecDiff {
    pub added_nodes: Vec<String>,
    pub removed_nodes: Vec<String>,
    pub modified_nodes: Vec<ModifiedNodeDiff>,
    pub added_edges: Vec<String>,
    pub removed_edges: Vec<String>,
    pub unchanged_count: usize,
}

impl WorkflowSpecDiff {
    pub fn is_empty(&self) -> bool {
        self.added_nodes.is_empty()
            && self.removed_nodes.is_empty()
            && self.modified_nodes.is_empty()
            && self.added_edges.is_empty()
            && self.removed_edges.is_empty()
    }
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
    push("optional", a.is_optional() != b.is_optional());
    push("timeoutSec", a.timeout_sec != b.timeout_sec);
    push(
        "autonomyProfile",
        norm_opt(&a.autonomy_profile) != norm_opt(&b.autonomy_profile),
    );
    push("protectedPaths", a.protected_paths != b.protected_paths);
    push("locked", a.is_locked() != b.is_locked());
    push("notes", norm_opt(&a.notes) != norm_opt(&b.notes));
    push(
        "autoRetry",
        a.effective_auto_retry() != b.effective_auto_retry(),
    );
    push(
        "onFailure",
        a.effective_on_failure() != b.effective_on_failure(),
    );
    let sa: HashSet<&str> = a.depends_on.iter().map(|s| s.as_str()).collect();
    let sb: HashSet<&str> = b.depends_on.iter().map(|s| s.as_str()).collect();
    push("dependsOn", sa != sb);
    out
}

pub fn exec_params_changed(a: &WorkflowNodeSpec, b: &WorkflowNodeSpec) -> bool {
    changed_node_fields(a, b)
        .into_iter()
        .any(|f| f != "dependsOn" && f != "locked")
}

pub(super) fn deps_changed(a: &WorkflowNodeSpec, b: &WorkflowNodeSpec) -> bool {
    let sa: HashSet<&str> = a.depends_on.iter().map(|s| s.as_str()).collect();
    let sb: HashSet<&str> = b.depends_on.iter().map(|s| s.as_str()).collect();
    sa != sb
}

pub fn diff_workflow_nodes(
    base_nodes: &[WorkflowNodeSpec],
    target_nodes: &[WorkflowNodeSpec],
) -> WorkflowSpecDiff {
    let base_ids: HashSet<&str> = base_nodes.iter().map(|n| n.id.as_str()).collect();
    let target_ids: HashSet<&str> = target_nodes.iter().map(|n| n.id.as_str()).collect();
    let base_map: HashMap<&str, &WorkflowNodeSpec> =
        base_nodes.iter().map(|n| (n.id.as_str(), n)).collect();

    let added_nodes: Vec<String> = target_nodes
        .iter()
        .filter(|n| !base_ids.contains(n.id.as_str()))
        .map(|n| n.id.clone())
        .collect();
    let removed_nodes: Vec<String> = base_nodes
        .iter()
        .filter(|n| !target_ids.contains(n.id.as_str()))
        .map(|n| n.id.clone())
        .collect();
    let mut modified_nodes = Vec::new();
    let mut unchanged_count = 0usize;
    for n in target_nodes {
        if let Some(b) = base_map.get(n.id.as_str()) {
            let fields = changed_node_fields(b, n);
            if fields.is_empty() {
                unchanged_count += 1;
            } else {
                modified_nodes.push(ModifiedNodeDiff {
                    id: n.id.clone(),
                    title: n.title.clone(),
                    fields,
                });
            }
        }
    }
    let mut base_edges: HashSet<(String, String)> = HashSet::new();
    for n in base_nodes {
        for d in &n.depends_on {
            base_edges.insert((d.clone(), n.id.clone()));
        }
    }
    let mut target_edges: HashSet<(String, String)> = HashSet::new();
    for n in target_nodes {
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

    WorkflowSpecDiff {
        added_nodes,
        removed_nodes,
        modified_nodes,
        added_edges,
        removed_edges,
        unchanged_count,
    }
}

pub fn diff_workflow_specs(base: &WorkflowSpec, target: &WorkflowSpec) -> Value {
    let diff = diff_workflow_nodes(&base.nodes, &target.nodes);
    let modified: Vec<Value> = diff
        .modified_nodes
        .iter()
        .map(|m| serde_json::json!({ "id": m.id, "title": m.title, "fields": m.fields }))
        .collect();

    let mut parts = Vec::new();
    if !diff.added_nodes.is_empty() {
        parts.push(format!("新增 {} 个节点", diff.added_nodes.len()));
    }
    if !diff.removed_nodes.is_empty() {
        parts.push(format!("移除 {} 个节点", diff.removed_nodes.len()));
    }
    if !modified.is_empty() {
        parts.push(format!("修改 {} 个节点参数", modified.len()));
    }
    if !diff.added_edges.is_empty() || !diff.removed_edges.is_empty() {
        parts.push(format!(
            "连线 +{}/-{}",
            diff.added_edges.len(),
            diff.removed_edges.len()
        ));
    }
    let text = if parts.is_empty() {
        "拓扑与节点参数无变化".to_string()
    } else {
        parts.join("，")
    };
    serde_json::json!({
        "addedNodes": diff.added_nodes, "removedNodes": diff.removed_nodes, "modifiedNodes": modified,
        "addedEdges": diff.added_edges, "removedEdges": diff.removed_edges, "unchangedCount": diff.unchanged_count,
        "summary": {
            "added": diff.added_nodes.len(), "removed": diff.removed_nodes.len(), "modified": modified.len(),
            "addedEdges": diff.added_edges.len(), "removedEdges": diff.removed_edges.len(), "text": text,
        }
    })
}
