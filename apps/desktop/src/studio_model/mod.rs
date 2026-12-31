//! Workflow studio desktop model facade.
//!
//! Pure DAG primitives, diffing, and preflight validation delegate directly to
//! `workstation-domain`; canvas geometry constants and math delegate to
//! `workstation-desktop-core::geometry`. Desktop-only layout, pattern builders,
//! mobile step text codecs, and Chinese UI labels live in focused submodules.

mod diff;
mod layout;
mod mobile;
mod patterns;
#[cfg(test)]
mod tests;
mod validate;

pub use diff::{
    ModifiedNodeInfo, StudioDiff, changed_fields, compute_local_diff, exec_params_changed,
    field_label_zh,
};
pub use layout::{
    auto_layout, find_free_pos, hit_test_edge, layout_value, pan_zoom_from_layout,
    positions_from_layout,
};
pub use mobile::{
    mobile_steps_from_text, mobile_steps_to_text, mobile_str, mobile_with_steps, mobile_with_str,
};
pub use patterns::{
    add_palette_node, insert_pattern, interpolate_preview, make_starter_node, node_kind_label_zh,
    remove_node_preview_text, split_commands_text, unique_node_id,
};
pub use validate::local_validate;

pub use workstation_desktop_core::geometry::{
    GRID_SNAP, LAYER_GAP_X, MAX_ZOOM, MIN_ZOOM, NODE_H, NODE_W, ROW_GAP_Y, bezier_controls,
    cubic_point, edge_polyline, fit_viewport, focus_pan, point_to_polyline_dist, snap_grid,
    zoom_at,
};
pub use workstation_domain::{
    connect_nodes, dedup_strings, disconnect_nodes, leaf_ids, node_exists, norm_opt, pos_of_node,
    reachable_upstream_from, rename_node, valid_node_id, valid_node_kind,
};

use crate::types::WorkflowNode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use workstation_domain::{
    DagNode, DagNodeMut, MobileVerifySpec, WorkflowNodeSpec, downstream_closure_nodes,
    remove_node_and_bypass, topo_layers_nodes,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct StudioNodeSpec {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub goal: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub driver_kind: Option<String>,
    #[serde(default)]
    pub isolation_mode: Option<String>,
    #[serde(default)]
    pub verify_commands: Vec<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub mobile: Option<Value>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub optional: Option<bool>,
    #[serde(default)]
    pub timeout_sec: Option<u64>,
    #[serde(default)]
    pub autonomy_profile: Option<String>,
    #[serde(default)]
    pub protected_paths: Vec<String>,
    #[serde(default)]
    pub locked: Option<bool>,
    #[serde(default)]
    pub origin: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub auto_retry: Option<u32>,
    #[serde(default)]
    pub on_failure: Option<String>,
}

impl StudioNodeSpec {
    pub fn from_workflow_node(n: &WorkflowNode) -> Self {
        Self {
            id: if n.node_id.is_empty() {
                n.id.clone()
            } else {
                n.node_id.clone()
            },
            title: n.title.clone(),
            kind: if n.kind.is_empty() {
                "command".into()
            } else {
                n.kind.clone()
            },
            goal: n.goal.clone(),
            cwd: n.cwd.clone(),
            driver_kind: n.driver_kind.clone(),
            isolation_mode: n.isolation_mode.clone(),
            verify_commands: n.verify_commands.clone(),
            command: n.command.clone(),
            mobile: n.mobile.clone(),
            depends_on: n.depends_on.clone(),
            optional: Some(n.optional),
            timeout_sec: n.timeout_sec,
            autonomy_profile: n.autonomy_profile.clone(),
            protected_paths: n.protected_paths.clone(),
            locked: Some(n.locked),
            origin: n.origin.clone(),
            notes: n.notes.clone(),
            auto_retry: n.auto_retry,
            on_failure: n.on_failure.clone(),
        }
    }

    pub fn to_domain(&self) -> WorkflowNodeSpec {
        let mobile = self.mobile.as_ref().and_then(parse_mobile_spec);
        WorkflowNodeSpec {
            id: self.id.clone(),
            title: self.title.clone(),
            kind: self.kind.clone(),
            goal: self.goal.clone(),
            cwd: self.cwd.clone(),
            driver_kind: self.driver_kind.clone(),
            isolation_mode: self.isolation_mode.clone(),
            verify_commands: self.verify_commands.clone(),
            command: self.command.clone(),
            mobile,
            depends_on: self.depends_on.clone(),
            optional: self.optional,
            timeout_sec: self.timeout_sec,
            autonomy_profile: self.autonomy_profile.clone(),
            protected_paths: self.protected_paths.clone(),
            locked: self.locked,
            origin: self.origin.clone(),
            notes: self.notes.clone(),
            auto_retry: self.auto_retry,
            on_failure: self.on_failure.clone(),
        }
    }

    pub fn is_optional(&self) -> bool {
        self.optional.unwrap_or(false)
    }

    pub fn is_locked_flag(&self) -> bool {
        self.locked.unwrap_or(false)
    }

    pub fn effective_auto_retry(&self) -> u32 {
        self.auto_retry.unwrap_or(0)
    }

    pub fn effective_on_failure(&self) -> &str {
        self.on_failure
            .as_deref()
            .unwrap_or(if self.is_optional() { "skip" } else { "gate" })
    }

    pub fn effective_timeout_sec(&self) -> u64 {
        self.timeout_sec
            .unwrap_or(if self.kind == "agent" { 2700 } else { 900 })
    }
}

fn parse_mobile_spec(v: &Value) -> Option<MobileVerifySpec> {
    if let Ok(ms) = serde_json::from_value::<MobileVerifySpec>(v.clone()) {
        return Some(ms);
    }
    if let Some(obj) = v.as_object() {
        let mut fallback = obj.clone();
        fallback
            .entry("platform".to_string())
            .or_insert_with(|| json!("ios"));
        return serde_json::from_value::<MobileVerifySpec>(Value::Object(fallback)).ok();
    }
    None
}

impl DagNode for StudioNodeSpec {
    fn id(&self) -> &str {
        &self.id
    }

    fn depends_on(&self) -> &[String] {
        &self.depends_on
    }

    fn is_locked(&self) -> bool {
        self.is_locked_flag()
    }
}

impl DagNodeMut for StudioNodeSpec {
    fn id_mut(&mut self) -> &mut String {
        &mut self.id
    }

    fn depends_on_mut(&mut self) -> &mut Vec<String> {
        &mut self.depends_on
    }
}

pub fn downstream_closure_local(nodes: &[StudioNodeSpec], start: &str) -> Vec<String> {
    downstream_closure_nodes(nodes, start)
}

pub fn topo_layers_local(nodes: &[StudioNodeSpec]) -> Vec<Vec<String>> {
    topo_layers_nodes(nodes)
}

pub fn remove_node_bypass(
    nodes: &mut Vec<StudioNodeSpec>,
    positions: &mut HashMap<String, (f64, f64)>,
    remove_id: &str,
    force_locked: bool,
) -> Result<Vec<String>, String> {
    let removed_deps = remove_node_and_bypass(nodes, remove_id, force_locked)?;
    positions.remove(remove_id);
    Ok(removed_deps)
}
