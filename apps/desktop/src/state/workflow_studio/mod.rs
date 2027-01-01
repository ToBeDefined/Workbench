mod canvas;
mod helpers;
mod history;
mod inspector;
mod instance;
mod templates;
#[cfg(test)]
mod tests;

pub use helpers::{
    parse_spec_nodes_from_spec_json, parse_tags_text, spec_max_parallel_str, spec_name_from_value,
    spec_nodes_from_value,
};

use super::*;
use crate::studio_model as m;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StudioRuntimeRow {
    pub status: String,
    pub attempt: i64,
    pub summary: String,
    pub child_task_id: String,
    pub child_status: Option<String>,
    pub child_open_gates: i64,
    pub blocked_by_child_gate: bool,
}

#[derive(Debug, Clone, Default)]
pub struct StudioSnapshot {
    pub nodes: Vec<m::StudioNodeSpec>,
    pub positions: HashMap<String, (f64, f64)>,
    pub name: String,
    pub max_parallel: String,
}

#[derive(Debug, Default)]
pub struct StudioUndoHistory {
    pub undo: Vec<StudioSnapshot>,
    pub redo: Vec<StudioSnapshot>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StudioViewport {
    pub pan_x: f64,
    pub pan_y: f64,
    pub zoom: f64,
}

impl Default for StudioViewport {
    fn default() -> Self {
        Self {
            pan_x: 24.0,
            pan_y: 24.0,
            zoom: 1.0,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct StudioDragState {
    pub node_id: String,
    pub is_pan: bool,
    pub start_px: f64,
    pub start_py: f64,
    pub last_px: f64,
    pub last_py: f64,
    pub orig_x: f64,
    pub orig_y: f64,
    pub orig_pan_x: f64,
    pub orig_pan_y: f64,
    pub moved: bool,
    pub pushed_undo: bool,
}

#[derive(Clone)]
pub struct WorkflowStudioState {
    pub mode: Signal<String>,
    pub left_tab: Signal<String>,
    pub right_tab: Signal<String>,
    pub window_open: Signal<bool>,
    pub sidebar_open_in_studio: Signal<bool>,

    pub templates: Signal<Vec<WorkflowTemplateSummary>>,
    pub tpl_total: Signal<i64>,
    pub tpl_search: Signal<String>,
    pub tpl_category: Signal<String>,
    pub tpl_list_loading: Signal<bool>,

    pub current_tpl_id: Signal<String>,
    pub current_tpl_name: Signal<String>,
    pub current_tpl_desc: Signal<String>,
    pub current_tpl_category: Signal<String>,
    pub current_tpl_tags: Signal<String>,
    pub current_tpl_builtin: Signal<bool>,
    pub current_tpl_head_version: Signal<i64>,
    pub current_tpl_updated_at: Signal<i64>,
    pub published_spec: Signal<Option<Value>>,
    pub versions: Signal<Vec<WorkflowTemplateVersionMeta>>,
    pub loaded_from_draft: Signal<bool>,

    pub instance_task_id: Signal<String>,
    pub instance_task_title: Signal<String>,
    pub instance_cwd: Signal<String>,
    pub instance_verify: Signal<Vec<String>>,
    pub instance_has_mobile: Signal<bool>,
    pub instance_source_tpl_id: Signal<String>,
    pub instance_source_tpl_ver: Signal<i64>,
    pub instance_supported: Signal<bool>,

    pub nodes: Signal<Vec<m::StudioNodeSpec>>,
    pub topology_epoch: Signal<u64>,
    pub card_render_epoch: Signal<u64>,
    pub validation_badges: Signal<(Vec<String>, Vec<String>)>,
    pub positions: Signal<HashMap<String, (f64, f64)>>,
    pub graph_name: Signal<String>,
    pub max_parallel: Signal<String>,
    pub baseline_nodes: Signal<Vec<m::StudioNodeSpec>>,
    pub baseline_name: Signal<String>,
    pub baseline_max_parallel: Signal<String>,
    pub server_nodes_snapshot: Signal<Vec<m::StudioNodeSpec>>,

    pub base_graph_version: Signal<i64>,
    pub server_graph_version: Signal<i64>,
    pub runtime_map: Signal<HashMap<String, StudioRuntimeRow>>,
    pub detected_commands: Signal<Vec<String>>,

    pub selected_node: Signal<String>,
    pub selected_edge: Signal<Option<(String, String)>>,
    pub connect_from: Signal<String>,
    pub cursor_g: Signal<(f64, f64)>,
    pub viewport: Signal<StudioViewport>,
    pub viewport_w: Signal<f64>,
    pub viewport_h: Signal<f64>,
    pub minimap_open: Signal<bool>,

    pub graph_dirty: Signal<bool>,
    pub draft_dirty: Signal<bool>,
    pub layout_dirty: Signal<bool>,
    pub busy: Signal<bool>,
    pub autosave_status: Signal<String>,
    pub banner: Signal<String>,
    pub validation: Signal<WorkflowValidation>,
    pub server_val_pending: Signal<bool>,
    pub undo_epoch: Signal<u64>,

    pub graph_history: Signal<Vec<HistoryVersionItem>>,
    pub history_diff_title: Signal<String>,
    pub history_diff_lines: Signal<Vec<String>>,

    pub sel_id_draft: Signal<String>,
    pub sel_title: Signal<String>,
    pub sel_pos_x: Signal<String>,
    pub sel_pos_y: Signal<String>,
    pub sel_kind: Signal<String>,
    pub sel_goal: Signal<String>,
    pub sel_notes: Signal<String>,
    pub sel_command: Signal<String>,
    pub sel_verify: Signal<String>,
    pub sel_driver_kind: Signal<String>,
    pub sel_autonomy: Signal<String>,
    pub sel_cwd: Signal<String>,
    pub sel_timeout: Signal<String>,
    pub sel_protected: Signal<String>,
    pub sel_optional: Signal<bool>,
    pub sel_locked: Signal<bool>,
    pub sel_auto_retry: Signal<String>,
    pub sel_on_failure: Signal<String>,
    pub sel_mobile_platform: Signal<String>,
    pub sel_mobile_scheme: Signal<String>,
    pub sel_mobile_id: Signal<String>,
    pub sel_mobile_build: Signal<String>,
    pub sel_mobile_steps: Signal<String>,

    pub save_as_open: Signal<bool>,
    pub save_as_name: Signal<String>,
    pub save_as_desc: Signal<String>,
    pub save_as_cat: Signal<String>,
    pub save_as_tags: Signal<String>,
    pub save_as_publish: Signal<bool>,

    pub publish_open: Signal<bool>,
    pub publish_note: Signal<String>,

    pub launch_open: Signal<bool>,
    pub launch_goal: Signal<String>,
    pub launch_cwd: Signal<String>,
    pub launch_verify: Signal<String>,
    pub launch_iso: Signal<String>,
    pub launch_auto: Signal<String>,
    pub launch_driver: Signal<String>,
    pub launch_budget: Signal<String>,
    pub launch_autostart: Signal<bool>,

    pub apply_confirm_open: Signal<bool>,
    pub apply_pending_start: Signal<bool>,
    pub apply_reset_changed_done: Signal<bool>,
    pub apply_reset_downstream: Signal<bool>,
    pub apply_summary_text: Signal<String>,

    pub remove_node_open: Signal<bool>,
    pub remove_node_id: Signal<String>,
    pub remove_node_preview: Signal<String>,

    pub cancel_node_open: Signal<bool>,
    pub cancel_node_id: Signal<String>,
    pub cancel_node_title: Signal<String>,

    pub inspector_advanced_open: Signal<bool>,

    pub discard_confirm_open: Signal<bool>,
    pub pending_action: Signal<String>,

    pub studio_core: Arc<Mutex<workstation_desktop_core::StudioSessionState>>,
    pub banner_kind: Signal<String>,
    pub modal_owner_epoch: Signal<u64>,
    pub merge_conflict_rows: Signal<Vec<super::studio_bridge::StudioMergeRowVm>>,
    pub window_hint: Signal<String>,
}

impl Default for WorkflowStudioState {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkflowStudioState {
    pub fn new() -> Self {
        Self {
            mode: signal("template".into()),
            left_tab: signal("templates".into()),
            right_tab: signal("props".into()),
            window_open: signal(false),
            sidebar_open_in_studio: signal(true),

            templates: signal(Vec::new()),
            tpl_total: signal(0),
            tpl_search: signal(String::new()),
            tpl_category: signal("all".into()),
            tpl_list_loading: signal(false),

            current_tpl_id: signal(String::new()),
            current_tpl_name: signal("未命名工作流蓝图".into()),
            current_tpl_desc: signal(String::new()),
            current_tpl_category: signal("custom".into()),
            current_tpl_tags: signal(String::new()),
            current_tpl_builtin: signal(false),
            current_tpl_head_version: signal(0),
            current_tpl_updated_at: signal(0),
            published_spec: signal(None),
            versions: signal(Vec::new()),
            loaded_from_draft: signal(false),

            instance_task_id: signal(String::new()),
            instance_task_title: signal(String::new()),
            instance_cwd: signal(String::new()),
            instance_verify: signal(Vec::new()),
            instance_has_mobile: signal(false),
            instance_source_tpl_id: signal(String::new()),
            instance_source_tpl_ver: signal(0),
            instance_supported: signal(true),

            nodes: signal(Vec::new()),
            topology_epoch: signal(0),
            card_render_epoch: signal(0),
            validation_badges: signal((Vec::new(), Vec::new())),
            positions: signal(HashMap::new()),
            graph_name: signal("未命名工作流".into()),
            max_parallel: signal("3".into()),
            baseline_nodes: signal(Vec::new()),
            baseline_name: signal(String::new()),
            baseline_max_parallel: signal("3".into()),
            server_nodes_snapshot: signal(Vec::new()),

            base_graph_version: signal(1),
            server_graph_version: signal(1),
            runtime_map: signal(HashMap::new()),
            detected_commands: signal(Vec::new()),

            selected_node: signal(String::new()),
            selected_edge: signal(None),
            connect_from: signal(String::new()),
            cursor_g: signal((0.0, 0.0)),
            viewport: signal(StudioViewport::default()),
            viewport_w: signal(840.0),
            viewport_h: signal(600.0),
            minimap_open: signal(true),

            graph_dirty: signal(false),
            draft_dirty: signal(false),
            layout_dirty: signal(false),
            busy: signal(false),
            autosave_status: signal(String::new()),
            banner: signal(String::new()),
            validation: signal(WorkflowValidation::default()),
            server_val_pending: signal(false),
            undo_epoch: signal(0),

            graph_history: signal(Vec::new()),
            history_diff_title: signal(String::new()),
            history_diff_lines: signal(Vec::new()),

            sel_id_draft: signal(String::new()),
            sel_title: signal(String::new()),
            sel_pos_x: signal(String::new()),
            sel_pos_y: signal(String::new()),
            sel_kind: signal("command".into()),
            sel_goal: signal(String::new()),
            sel_notes: signal(String::new()),
            sel_command: signal(String::new()),
            sel_verify: signal(String::new()),
            sel_driver_kind: signal(String::new()),
            sel_autonomy: signal(String::new()),
            sel_cwd: signal(String::new()),
            sel_timeout: signal(String::new()),
            sel_protected: signal(String::new()),
            sel_optional: signal(false),
            sel_locked: signal(false),
            sel_auto_retry: signal("0".into()),
            sel_on_failure: signal("gate".into()),
            sel_mobile_platform: signal("ios".into()),
            sel_mobile_scheme: signal(String::new()),
            sel_mobile_id: signal(String::new()),
            sel_mobile_build: signal(String::new()),
            sel_mobile_steps: signal(String::new()),

            save_as_open: signal(false),
            save_as_name: signal(String::new()),
            save_as_desc: signal(String::new()),
            save_as_cat: signal("custom".into()),
            save_as_tags: signal(String::new()),
            save_as_publish: signal(true),

            publish_open: signal(false),
            publish_note: signal(String::new()),

            launch_open: signal(false),
            launch_goal: signal(String::new()),
            launch_cwd: signal(String::new()),
            launch_verify: signal(String::new()),
            launch_iso: signal("in-place".into()),
            launch_auto: signal("A2".into()),
            launch_driver: signal("omp-rpc".into()),
            launch_budget: signal(String::new()),
            launch_autostart: signal(true),

            apply_confirm_open: signal(false),
            apply_pending_start: signal(true),
            apply_reset_changed_done: signal(true),
            apply_reset_downstream: signal(false),
            apply_summary_text: signal(String::new()),

            remove_node_open: signal(false),
            remove_node_id: signal(String::new()),
            remove_node_preview: signal(String::new()),

            cancel_node_open: signal(false),
            cancel_node_id: signal(String::new()),
            cancel_node_title: signal(String::new()),

            inspector_advanced_open: signal(false),

            discard_confirm_open: signal(false),
            pending_action: signal(String::new()),
            studio_core: Arc::new(Mutex::new(
                workstation_desktop_core::StudioSessionState::new("studio-main"),
            )),
            banner_kind: signal(String::new()),
            modal_owner_epoch: signal(0),
            merge_conflict_rows: signal(Vec::new()),
            window_hint: signal("main".to_string()),
        }
    }
}
