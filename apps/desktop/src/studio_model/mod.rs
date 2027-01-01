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

pub use workstation_desktop_core::StudioNodeSpec;
pub use workstation_desktop_core::geometry::{
    GRID_SNAP, LAYER_GAP_X, MAX_ZOOM, MIN_ZOOM, NODE_H, NODE_W, ROW_GAP_Y, bezier_controls,
    cubic_point, edge_polyline, fit_viewport, focus_pan, point_to_polyline_dist, snap_grid,
    zoom_at,
};
pub use workstation_domain::{
    connect_nodes, dedup_strings, disconnect_nodes, leaf_ids, node_exists, norm_opt, pos_of_node,
    reachable_upstream_from, rename_node, valid_node_id, valid_node_kind,
};

use crate::types::NodeViewDto;
use std::collections::HashMap;
use workstation_domain::{downstream_closure_nodes, remove_node_and_bypass, topo_layers_nodes};

pub fn studio_node_from_workflow_node(n: &NodeViewDto) -> StudioNodeSpec {
    StudioNodeSpec {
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
        mobile: n.mobile.as_ref().and_then(|m| serde_json::to_value(m).ok()),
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
