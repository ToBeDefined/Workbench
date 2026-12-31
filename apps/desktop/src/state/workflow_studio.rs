use super::*;
use crate::studio_model as m;
use crate::timeline::format_time_hms;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use workstation_desktop_core::{ModalKind, StudioEvent, StudioIntent};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct StudioRuntimeRow {
    pub status: String,
    pub attempt: i64,
    pub summary: String,
    pub child_task_id: String,
    pub child_status: String,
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
    pub pan_x: Signal<f64>,
    pub pan_y: Signal<f64>,
    pub zoom: Signal<f64>,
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
            pan_x: signal(24.0),
            pan_y: signal(24.0),
            zoom: signal(1.0),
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

pub fn parse_tags_text(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in text.split([',', '，', '\n']) {
        let t = part.trim();
        if !t.is_empty() && !out.iter().any(|x| x == t) && out.len() < 12 {
            out.push(t.to_string());
        }
    }
    out
}

pub fn spec_nodes_from_value(spec: &Option<Value>) -> Vec<m::StudioNodeSpec> {
    spec.as_ref()
        .and_then(|s| s.get("nodes"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| serde_json::from_value::<m::StudioNodeSpec>(v.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

pub fn spec_name_from_value(spec: &Option<Value>, fallback: &str) -> String {
    spec.as_ref()
        .and_then(|s| s.get("name"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(fallback)
        .to_string()
}

pub fn spec_max_parallel_str(spec: &Option<Value>, fallback: &str) -> String {
    spec.as_ref()
        .and_then(|s| s.get("maxParallel"))
        .and_then(Value::as_i64)
        .map(|v| v.to_string())
        .unwrap_or_else(|| fallback.to_string())
}

pub fn parse_spec_nodes_from_spec_json(
    spec_val: &Value,
) -> (Vec<m::StudioNodeSpec>, String, String) {
    let nodes: Vec<m::StudioNodeSpec> = spec_val
        .get("nodes")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| serde_json::from_value::<m::StudioNodeSpec>(v.clone()).ok())
                .collect()
        })
        .unwrap_or_default();
    let name = spec_val
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("工作流")
        .to_string();
    let mp = spec_val
        .get("maxParallel")
        .and_then(Value::as_i64)
        .unwrap_or(3)
        .to_string();
    (nodes, name, mp)
}

impl Store {
    fn snapshot_studio_doc(&self) -> StudioSnapshot {
        let s = &self.wf_studio;
        StudioSnapshot {
            nodes: s.nodes.get(),
            positions: s.positions.get(),
            name: s.graph_name.get(),
            max_parallel: s.max_parallel.get(),
        }
    }

    fn clear_studio_history(&self) {
        let mut h = self.infra.studio_history.lock().unwrap();
        h.undo.clear();
        h.redo.clear();
        self.wf_studio.undo_epoch.update(|n| *n += 1);
        *self.infra.studio_coalesce.lock().unwrap() = (String::new(), 0);
    }

    pub(crate) fn push_studio_undo(&self, tag: &str) {
        let now = now_ms();
        if tag.starts_with("field:") {
            let mut cz = self.infra.studio_coalesce.lock().unwrap();
            if cz.0 == tag && now - cz.1 < 1000 {
                cz.1 = now;
                return;
            }
            *cz = (tag.to_string(), now);
        } else {
            *self.infra.studio_coalesce.lock().unwrap() = (String::new(), 0);
        }
        let snap = self.snapshot_studio_doc();
        {
            let mut h = self.infra.studio_history.lock().unwrap();
            h.undo.push(snap);
            if h.undo.len() > 50 {
                h.undo.remove(0);
            }
            h.redo.clear();
        }
        self.wf_studio.undo_epoch.update(|n| *n += 1);
    }

    pub fn studio_can_undo(&self) -> bool {
        !self.infra.studio_history.lock().unwrap().undo.is_empty()
    }

    pub fn studio_can_redo(&self) -> bool {
        !self.infra.studio_history.lock().unwrap().redo.is_empty()
    }

    pub fn studio_undo(&self) {
        let cur = self.snapshot_studio_doc();
        let prev = {
            let mut h = self.infra.studio_history.lock().unwrap();
            match h.undo.pop() {
                Some(p) => {
                    h.redo.push(cur);
                    Some(p)
                }
                None => None,
            }
        };
        if let Some(p) = prev {
            self.apply_studio_snapshot(p);
            self.wf_studio.undo_epoch.update(|n| *n += 1);
            *self.infra.studio_coalesce.lock().unwrap() = (String::new(), 0);
        }
    }

    pub fn studio_redo(&self) {
        let cur = self.snapshot_studio_doc();
        let next = {
            let mut h = self.infra.studio_history.lock().unwrap();
            match h.redo.pop() {
                Some(n) => {
                    h.undo.push(cur);
                    Some(n)
                }
                None => None,
            }
        };
        if let Some(n) = next {
            self.apply_studio_snapshot(n);
            self.wf_studio.undo_epoch.update(|n| *n += 1);
            *self.infra.studio_coalesce.lock().unwrap() = (String::new(), 0);
        }
    }

    fn apply_studio_snapshot(&self, snap: StudioSnapshot) {
        let s = &self.wf_studio;
        s.nodes.set(snap.nodes.clone());
        s.positions.set(snap.positions);
        s.graph_name.set(snap.name);
        s.max_parallel.set(snap.max_parallel);
        if !s.selected_node.get().is_empty() && !m::node_exists(&snap.nodes, &s.selected_node.get())
        {
            s.selected_node.set(String::new());
        }
        if let Some((f, t)) = s.selected_edge.get() {
            let still = snap
                .nodes
                .iter()
                .any(|n| n.id == t && n.depends_on.contains(&f));
            if !still {
                s.selected_edge.set(None);
            }
        }
        self.sync_selected_form();
        self.after_studio_doc_change(false);
    }

    fn recompute_studio_dirty(&self) {
        let s = &self.wf_studio;
        let nodes = s.nodes.get();
        let base = s.baseline_nodes.get();
        let dirty = nodes != base
            || s.graph_name.get() != s.baseline_name.get()
            || s.max_parallel.get() != s.baseline_max_parallel.get();
        s.graph_dirty.set(dirty);
    }

    pub fn studio_recompute_local_validation(&self) {
        let s = &self.wf_studio;
        let mp = s.max_parallel.get().trim().parse::<usize>().unwrap_or(3);
        let mode_str = if s.mode.get() == "instance" {
            "instance"
        } else {
            "template"
        };
        let base_cwd = if s.mode.get() == "instance" {
            s.instance_cwd.get()
        } else {
            s.launch_cwd.get()
        };
        let parent_verify = if s.mode.get() == "instance" {
            s.instance_verify.get()
        } else {
            Vec::new()
        };
        let parent_has_mobile = s.mode.get() == "instance" && s.instance_has_mobile.get();
        let v = m::local_validate(
            &s.nodes.get(),
            mp,
            &base_cwd,
            &parent_verify,
            &s.detected_commands.get(),
            parent_has_mobile,
            mode_str,
        );
        s.validation.set(v);
    }

    fn after_studio_doc_change(&self, mark_draft_dirty: bool) {
        self.studio_on_local_doc_edited(mark_draft_dirty);
        self.recompute_studio_dirty();
        self.studio_recompute_local_validation();
        self.infra.studio_doc_epoch.fetch_add(1, Ordering::SeqCst);
        self.infra.studio_val_dirty.store(true, Ordering::SeqCst);
        self.infra
            .studio_last_val_edit_ms
            .store(now_ms(), Ordering::SeqCst);
        if mark_draft_dirty {
            let s = &self.wf_studio;
            if s.mode.get() == "template"
                && !s.current_tpl_builtin.get()
                && !s.current_tpl_id.get().is_empty()
            {
                self.infra
                    .studio_autosave_due_ms
                    .store(now_ms() + 1200, Ordering::SeqCst);
                s.autosave_status.set("正在编辑…将自动保存草稿".into());
            }
        }
    }

    fn schedule_studio_layout_save(&self) {
        self.infra
            .studio_layout_due_ms
            .store(now_ms() + 1400, Ordering::SeqCst);
        self.wf_studio.layout_dirty.set(true);
        self.studio_on_positions_changed_for_layout();
    }

    fn load_doc_into_canvas(
        &self,
        nodes: Vec<m::StudioNodeSpec>,
        layout: &Value,
        name: String,
        max_parallel: String,
        mark_baseline: bool,
    ) {
        let s = &self.wf_studio;
        let pos = m::positions_from_layout(&nodes, layout);
        let (px, py, z) = m::pan_zoom_from_layout(layout);
        s.nodes.set(nodes.clone());
        s.positions.set(pos);
        s.pan_x.set(px);
        s.pan_y.set(py);
        s.zoom.set(z);
        s.graph_name.set(name.clone());
        s.current_tpl_name.set(name.clone());
        s.max_parallel.set(max_parallel.clone());
        if mark_baseline {
            s.baseline_nodes.set(nodes);
            s.baseline_name.set(name);
            s.baseline_max_parallel.set(max_parallel);
        }
        s.selected_node.set(String::new());
        s.selected_edge.set(None);
        s.connect_from.set(String::new());
        s.graph_dirty.set(false);
        s.draft_dirty.set(false);
        s.layout_dirty.set(false);
        self.studio_clear_core_banner_only();
        s.history_diff_title.set(String::new());
        s.history_diff_lines.set(Vec::new());
        self.infra.studio_autosave_due_ms.store(0, Ordering::SeqCst);
        self.infra.studio_layout_due_ms.store(0, Ordering::SeqCst);
        self.clear_studio_history();
        self.sync_selected_form();
        self.studio_recompute_local_validation();
        self.infra.studio_doc_epoch.fetch_add(1, Ordering::SeqCst);
        self.infra.studio_val_dirty.store(true, Ordering::SeqCst);
        self.infra
            .studio_last_val_edit_ms
            .store(now_ms(), Ordering::SeqCst);
        self.studio_reset_core_doc_from_signals(false);
        // Center canvas on content for a clean first impression.
        self.studio_fit_canvas();
    }

    pub fn studio_fit_canvas(&self) {
        let s = &self.wf_studio;
        let (px, py, z) =
            m::fit_viewport(&s.positions.get(), s.viewport_w.get(), s.viewport_h.get());
        s.pan_x.set(px);
        s.pan_y.set(py);
        s.zoom.set(z);
        s.layout_dirty.set(true);
        self.schedule_studio_layout_save();
    }

    pub fn sync_selected_form(&self) {
        let s = &self.wf_studio;
        let id = s.selected_node.get();
        let node = s.nodes.get().into_iter().find(|n| n.id == id);
        let Some(n) = node else {
            s.sel_id_draft.set(String::new());
            s.sel_title.set(String::new());
            return;
        };
        s.sel_id_draft.set(n.id.clone());
        s.sel_title.set(n.title.clone());
        s.sel_kind.set(n.kind.clone());
        s.sel_goal.set(n.goal.clone().unwrap_or_default());
        s.sel_notes.set(n.notes.clone().unwrap_or_default());
        s.sel_command.set(n.command.clone().unwrap_or_default());
        s.sel_verify.set(n.verify_commands.join("\n"));
        s.sel_driver_kind
            .set(n.driver_kind.clone().unwrap_or_default());
        s.sel_autonomy
            .set(n.autonomy_profile.clone().unwrap_or_default());
        s.sel_cwd.set(n.cwd.clone().unwrap_or_default());
        s.sel_timeout
            .set(n.timeout_sec.map(|t| t.to_string()).unwrap_or_default());
        s.sel_protected.set(n.protected_paths.join("\n"));
        s.sel_optional.set(n.is_optional());
        s.sel_locked.set(n.is_locked_flag());
        s.sel_auto_retry.set(n.effective_auto_retry().to_string());
        s.sel_on_failure.set(n.effective_on_failure().to_string());
        let mob = &n.mobile;
        s.sel_mobile_platform.set({
            let p = m::mobile_str(mob, "platform");
            if p == "android" {
                "android".into()
            } else {
                "ios".into()
            }
        });
        s.sel_mobile_scheme.set(m::mobile_str(mob, "scheme"));
        let plat = if s.sel_mobile_platform.get() == "android" {
            m::mobile_str(mob, "packageName")
        } else {
            m::mobile_str(mob, "bundleId")
        };
        s.sel_mobile_id.set(plat);
        s.sel_mobile_build.set(m::mobile_str(mob, "buildCommand"));
        s.sel_mobile_steps.set(m::mobile_steps_to_text(mob));
    }

    fn has_studio_unsaved_work(&self) -> bool {
        let s = &self.wf_studio;
        s.graph_dirty.get() || s.draft_dirty.get()
    }

    fn run_guarded_studio_action(&self, action: &str) {
        if self.has_studio_unsaved_work() {
            self.wf_studio.pending_action.set(action.to_string());
            self.studio_open_modal_core(ModalKind::Discard);
        } else {
            self.run_studio_action(action);
        }
    }

    pub fn run_studio_action(&self, action: &str) {
        if action == "new_template" {
            self.studio_new_template_now();
        } else if action == "switch_mode:template" {
            self.wf_studio.mode.set("template".into());
            let tid = self.wf_studio.current_tpl_id.get();
            if !tid.is_empty() {
                self.load_studio_template(&tid);
            } else {
                self.studio_new_template_now();
            }
        } else if action == "switch_mode:instance" {
            self.wf_studio.mode.set("instance".into());
            let tid = if !self.wf_studio.instance_task_id.get().is_empty() {
                self.wf_studio.instance_task_id.get()
            } else {
                self.selected_id.get()
            };
            if !tid.is_empty() {
                self.load_studio_instance(&tid);
            }
        } else if let Some(tpl_id) = action.strip_prefix("open_tpl:") {
            self.wf_studio.mode.set("template".into());
            self.load_studio_template(tpl_id);
        } else if let Some(task_id) = action.strip_prefix("open_instance:") {
            self.wf_studio.mode.set("instance".into());
            self.load_studio_instance(task_id);
        }
    }

    pub fn studio_request_switch_mode(&self, mode: &str) {
        if self.wf_studio.mode.get() == mode {
            return;
        }
        self.run_guarded_studio_action(&format!("switch_mode:{}", mode));
    }

    pub fn studio_request_open_template(&self, tpl_id: &str) {
        self.run_guarded_studio_action(&format!("open_tpl:{}", tpl_id));
    }

    pub fn studio_open_template_mode(&self) {
        self.active_tab.set("workflow_studio".to_string());
        self.refresh_studio_templates();
        if self.wf_studio.mode.get() == "template" && !self.has_studio_unsaved_work() {
            if !self.wf_studio.current_tpl_id.get().is_empty() {
                let cur = self.wf_studio.current_tpl_id.get();
                if self.wf_studio.nodes.get().is_empty() {
                    self.load_studio_template(&cur);
                }
            } else if self.wf_studio.nodes.get().is_empty() {
                self.studio_new_template_now();
            }
        }
    }

    pub fn studio_open_instance_for_task(&self, task_id: &str) {
        self.active_tab.set("workflow_studio".to_string());
        self.refresh_studio_templates();
        self.run_guarded_studio_action(&format!("open_instance:{}", task_id));
    }

    pub fn studio_open_instance_current(&self) {
        let tid = self.selected_id.get();
        if tid.is_empty() {
            self.set_notice("请先在左侧选择一个工作流任务", "warn");
            return;
        }
        self.studio_open_instance_for_task(&tid);
    }

    pub fn studio_new_template(&self) {
        self.wf_studio.mode.set("template".into());
        self.run_guarded_studio_action("new_template");
    }

    pub fn studio_new_template_now(&self) {
        let s = &self.wf_studio;
        s.mode.set("template".into());
        s.current_tpl_id.set(String::new());
        s.current_tpl_name.set("未命名工作流模板".into());
        s.current_tpl_desc.set(String::new());
        s.current_tpl_category.set("custom".into());
        s.current_tpl_tags.set(String::new());
        s.current_tpl_builtin.set(false);
        s.current_tpl_head_version.set(0);
        s.current_tpl_updated_at.set(0);
        s.published_spec.set(None);
        s.versions.set(Vec::new());
        s.loaded_from_draft.set(false);
        s.autosave_status.set(String::new());
        let n1 = m::make_starter_node("impl", "agent");
        let mut n2 = m::make_starter_node("verify", "command");
        n2.depends_on = vec!["impl".to_string()];
        let nodes = vec![n1, n2];
        let layout = json!({});
        self.load_doc_into_canvas(
            nodes.clone(),
            &layout,
            "未命名工作流模板".into(),
            "3".into(),
            true,
        );
    }

    pub fn refresh_studio_templates(&self) {
        self.wf_studio.tpl_list_loading.set(true);
        let my_seq = self.infra.studio_tpl_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let category = self.wf_studio.tpl_category.get();
        let query = self.wf_studio.tpl_search.get();
        self.rpc_silent::<TemplateListResp, _>(
            "workflow.listTemplates",
            json!({ "category": category, "query": query, "includeArchived": false, "limit": 100 }),
            15,
            move |st, res| {
                if st.infra.studio_tpl_seq.load(Ordering::SeqCst) != my_seq { return; }
                st.wf_studio.tpl_list_loading.set(false);
                match res {
                    Ok(r) => {
                        st.wf_studio.templates.set(r.templates);
                        st.wf_studio.tpl_total.set(r.total);
                    }
                    Err(e) => {
                        if e.code == "METHOD_NOT_FOUND" || e.message.to_lowercase().contains("method not found") {
                            st.studio_set_banner_info("当前常驻后台 workstation-server 版本较旧，不支持模板库 RPC；请运行 make install-local 重启后台后使用完整模板保存/版本能力（本地画布编辑与实例图仍可预览）。".into());
                        }
                    }
                }
            },
        );
    }

    pub fn studio_set_tpl_category(&self, cat: &str) {
        self.wf_studio.tpl_category.set(cat.to_string());
        self.refresh_studio_templates();
    }

    pub fn studio_set_tpl_search(&self, q: &str) {
        self.wf_studio.tpl_search.set(q.to_string());
        self.refresh_studio_templates();
    }

    pub fn load_studio_template(&self, tpl_id: &str) {
        let my_seq = self.infra.studio_req_seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.wf_studio.busy.set(true);
        self.rpc_silent::<TemplateDetailResp, _>(
            "workflow.getTemplate",
            json!({ "id": tpl_id }),
            20,
            move |st, res| {
                if st.infra.studio_req_seq.load(Ordering::SeqCst) != my_seq {
                    return;
                }
                st.wf_studio.busy.set(false);
                match res {
                    Ok(d) => st.apply_template_detail_to_canvas(d),
                    Err(e) => {
                        st.set_notice(format!("加载模板失败: {} {}", e.code, e.message), "bad")
                    }
                }
            },
        );
    }

    fn apply_template_detail_to_canvas(&self, d: TemplateDetailResp) {
        let t = d.template;
        let s = &self.wf_studio;
        s.mode.set("template".into());
        s.current_tpl_id.set(t.id.clone());
        s.current_tpl_name.set(t.name.clone());
        s.current_tpl_desc.set(t.description.clone());
        s.current_tpl_category.set(if t.category.is_empty() {
            "custom".into()
        } else {
            t.category.clone()
        });
        s.current_tpl_tags.set(t.tags.join(","));
        s.current_tpl_builtin.set(t.builtin);
        s.current_tpl_head_version.set(t.head_version);
        s.current_tpl_updated_at.set(t.updated_at);
        s.published_spec.set(t.published_spec.clone());
        s.versions.set(d.versions);

        let draft_v = t.draft.clone().filter(|dv| dv.get("spec").is_some());
        if let Some(dv) = draft_v {
            let (nodes, _n, mp) =
                parse_spec_nodes_from_spec_json(dv.get("spec").unwrap_or(&Value::Null));
            let layout = dv.get("layout").cloned().unwrap_or_else(|| json!({}));
            let name = dv
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&t.name)
                .to_string();
            self.load_doc_into_canvas(nodes, &layout, name, mp, true);
            s.loaded_from_draft.set(true);
            s.draft_dirty.set(false);
            s.autosave_status
                .set(format!("已恢复未发布草稿（基于 v{}）", t.head_version));
        } else {
            let nodes = spec_nodes_from_value(&t.published_spec);
            let name = spec_name_from_value(&t.published_spec, &t.name);
            let mp = spec_max_parallel_str(&t.published_spec, "3");
            let layout = if t.layout.is_object() {
                t.layout.clone()
            } else {
                json!({})
            };
            self.load_doc_into_canvas(nodes, &layout, name, mp, true);
            s.loaded_from_draft.set(false);
            s.autosave_status.set(if t.builtin {
                "内置模板只读基准 · 修改后可另存为我的模板".into()
            } else if t.head_version == 0 {
                "尚未发布版本（草稿模板）".into()
            } else {
                String::new()
            });
        }
        if t.head_version > 0 {
            self.studio_refresh_versions();
        }
    }

    pub fn studio_use_published_instead_of_draft(&self) {
        let s = &self.wf_studio;
        let pub_spec = s.published_spec.get();
        let Some(ps) = pub_spec else { return };
        let (nodes, name, mp) = parse_spec_nodes_from_spec_json(&ps);
        self.load_doc_into_canvas(nodes, &json!({}), name, mp, true);
        s.loaded_from_draft.set(false);
        s.autosave_status
            .set("已切换到最新已发布版本视图（未改动线上模板）".into());
    }

    fn build_studio_spec_value(&self) -> Value {
        let s = &self.wf_studio;
        let mp = s
            .max_parallel
            .get()
            .trim()
            .parse::<i64>()
            .unwrap_or(3)
            .clamp(1, 16);
        let name = {
            let n = s.graph_name.get();
            if n.trim().is_empty() {
                s.current_tpl_name.get()
            } else {
                n
            }
        };
        let mut clean_nodes: Vec<m::StudioNodeSpec> = s
            .nodes
            .get()
            .into_iter()
            .map(|mut n| {
                n.id = n.id.trim().to_string();
                n.depends_on = m::dedup_strings(&n.depends_on);
                if n.kind == "gate" {
                    n.auto_retry = Some(0);
                }
                n
            })
            .collect();
        clean_nodes.shrink_to_fit();
        json!({
            "name": name,
            "maxParallel": mp,
            "graphVersion": 1,
            "nodes": clean_nodes,
        })
    }

    fn build_studio_layout_value(&self) -> Value {
        let s = &self.wf_studio;
        m::layout_value(
            &s.positions.get(),
            &s.nodes.get(),
            s.pan_x.get(),
            s.pan_y.get(),
            s.zoom.get(),
        )
    }

    pub fn studio_request_save_draft_or_save_as(&self) {
        let s = &self.wf_studio;
        if s.current_tpl_id.get().is_empty() || s.current_tpl_builtin.get() {
            self.studio_open_save_as_modal();
            return;
        }
        self.save_studio_draft_now(false);
    }

    pub fn studio_force_save_draft(&self) {
        self.save_studio_draft_with_force(true);
    }

    pub fn save_studio_draft_now(&self, silent: bool) {
        self.save_studio_draft_with_force_and_silent(false, silent);
    }

    fn save_studio_draft_with_force(&self, force: bool) {
        self.save_studio_draft_with_force_and_silent(force, false);
    }

    fn save_studio_draft_with_force_and_silent(&self, force: bool, silent: bool) {
        let s = &self.wf_studio;
        let id = s.current_tpl_id.get();
        if id.is_empty() || s.current_tpl_builtin.get() {
            if !silent {
                self.studio_open_save_as_modal();
            }
            return;
        }
        if !self.wf_studio.validation.get().errors.is_empty() {
            let structural_bad = self.wf_studio.validation.get().errors.iter().any(|e| {
                matches!(
                    e.code.as_str(),
                    "empty_graph"
                        | "duplicate_node_id"
                        | "invalid_node_id"
                        | "invalid_kind"
                        | "self_dependency"
                        | "dangling_dependency"
                        | "cycle_dependency"
                )
            });
            if structural_bad {
                if !silent {
                    self.set_notice("画布存在结构性拓扑错误，请先修复后再保存草稿", "warn");
                }
                return;
            }
        }
        let win = self.studio_window_hint();
        self.studio_dispatch(
            StudioEvent::Intent(StudioIntent::SaveDraft { force, silent }),
            &win,
        );
    }

    pub fn studio_reload_current_template_force(&self) {
        let id = self.wf_studio.current_tpl_id.get();
        if !id.is_empty() {
            self.wf_studio.graph_dirty.set(false);
            self.wf_studio.draft_dirty.set(false);
            self.load_studio_template(&id);
        }
    }

    pub fn studio_open_save_as_modal(&self) {
        let s = &self.wf_studio;
        let base_name = {
            let cur = s.current_tpl_name.get();
            let gn = s.graph_name.get();
            if s.current_tpl_builtin.get() {
                if cur.trim().is_empty() {
                    format!("{} 副本", gn)
                } else {
                    format!("{} 我的版本", cur)
                }
            } else if gn.trim().is_empty() {
                cur
            } else {
                gn
            }
        };
        s.save_as_name.set(base_name);
        s.save_as_desc.set(s.current_tpl_desc.get());
        s.save_as_cat.set(s.current_tpl_category.get());
        s.save_as_tags.set(s.current_tpl_tags.get());
        s.save_as_publish.set(true);
        s.busy.set(false);
        self.studio_open_modal_core(ModalKind::SaveAs);
    }

    pub fn studio_confirm_save_as(&self) {
        let s = &self.wf_studio;
        if s.busy.get() {
            return;
        }
        let name = s.save_as_name.get().trim().to_string();
        if name.is_empty() {
            self.set_notice("请填写模板名称", "warn");
            return;
        }
        let spec = self.build_studio_spec_value();
        if s.save_as_publish.get() {
            let local_v = s.validation.get();
            if !local_v.ok {
                self.studio_close_modal_core(ModalKind::SaveAs);
                s.right_tab.set("check".into());
                self.set_notice(
                    "画布存在预检错误，请先修复后再发布模板（或取消勾选「立即发布 v1」先存草稿）",
                    "warn",
                );
                return;
            }
        }
        s.busy.set(true);
        let params = json!({
            "name": name, "description": s.save_as_desc.get(), "category": s.save_as_cat.get(),
            "tags": parse_tags_text(&s.save_as_tags.get()), "spec": spec,
            "layout": self.build_studio_layout_value(), "publish": s.save_as_publish.get(),
            "note": "从编排工坊保存",
        });
        self.rpc_silent::<TemplateDetailResp, _>(
            "workflow.createTemplate",
            params,
            25,
            move |st, res| {
                st.wf_studio.busy.set(false);
                match res {
                    Ok(d) => {
                        st.studio_close_modal_core(ModalKind::SaveAs);
                        st.apply_template_detail_to_canvas(d);
                        st.wf_studio.graph_dirty.set(false);
                        st.wf_studio.draft_dirty.set(false);
                        st.set_notice(
                            if st.wf_studio.current_tpl_head_version.get() > 0 {
                                format!(
                                    "已保存为我的模板并发布 v1（{}）",
                                    st.wf_studio.current_tpl_name.get()
                                )
                            } else {
                                format!(
                                    "已保存模板草稿「{}」（尚未发布）",
                                    st.wf_studio.current_tpl_name.get()
                                )
                            },
                            "ok",
                        );
                        st.refresh_studio_templates();
                    }
                    Err(e) => st.set_notice(format!("保存模板失败: {}", e.message), "bad"),
                }
            },
        );
    }

    pub fn studio_duplicate_current_template(&self) {
        let s = &self.wf_studio;
        let id = s.current_tpl_id.get();
        if id.is_empty() {
            self.studio_open_save_as_modal();
            return;
        }
        if s.busy.get() {
            return;
        }
        s.busy.set(true);
        self.rpc_silent::<TemplateDetailResp, _>(
            "workflow.duplicateTemplate",
            json!({ "id": id, "name": format!("{} 副本", s.current_tpl_name.get()) }),
            20,
            move |st, res| {
                st.wf_studio.busy.set(false);
                match res {
                    Ok(d) => {
                        st.apply_template_detail_to_canvas(d);
                        st.set_notice("已另存为可编辑的用户模板副本", "ok");
                        st.refresh_studio_templates();
                    }
                    Err(e) => st.set_notice(format!("另存副本失败: {}", e.message), "bad"),
                }
            },
        );
    }

    pub fn studio_archive_template(&self, tpl_id: &str) {
        let tid = tpl_id.to_string();
        self.rpc_silent::<Value, _>(
            "workflow.archiveTemplate",
            json!({ "id": tpl_id, "archived": true }),
            15,
            move |st, res| match res {
                Ok(_) => {
                    if st.wf_studio.current_tpl_id.get() == tid {
                        st.studio_new_template_now();
                    }
                    st.set_notice("模板已归档（不再出现在默认列表）", "ok");
                    st.refresh_studio_templates();
                }
                Err(e) => st.set_notice(format!("归档失败: {}", e.message), "bad"),
            },
        );
    }

    pub fn studio_request_publish(&self) {
        let s = &self.wf_studio;
        if s.current_tpl_id.get().is_empty() || s.current_tpl_builtin.get() {
            self.studio_open_save_as_modal();
            return;
        }
        let v = s.validation.get();
        if !v.ok {
            s.right_tab.set("check".into());
            self.set_notice(
                format!("预检发现 {} 个错误，请先修复后再发布版本", v.errors.len()),
                "warn",
            );
            return;
        }
        let base_nodes = s
            .published_spec
            .get()
            .as_ref()
            .map(|_| spec_nodes_from_value(&s.published_spec.get()))
            .unwrap_or_default();
        let diff = m::compute_local_diff(&base_nodes, &s.nodes.get());
        let suggested = if diff.is_empty() {
            s.publish_note.get()
        } else {
            diff.summary_text()
        };
        s.publish_note.set(suggested);
        self.studio_open_modal_core(ModalKind::Publish);
    }

    pub fn studio_confirm_publish(&self) {
        let s = &self.wf_studio;
        let id = s.current_tpl_id.get();
        if id.is_empty() || s.busy.get() {
            return;
        }
        if !s.validation.get().ok {
            self.studio_close_modal_core(ModalKind::Publish);
            s.right_tab.set("check".into());
            self.set_notice("预检未通过，请修复错误后重试", "warn");
            return;
        }
        s.busy.set(true);
        let params = json!({
            "id": id, "spec": self.build_studio_spec_value(), "layout": self.build_studio_layout_value(),
            "note": s.publish_note.get(), "name": s.current_tpl_name.get(), "description": s.current_tpl_desc.get(),
            "category": s.current_tpl_category.get(), "tags": parse_tags_text(&s.current_tpl_tags.get()),
            "expectedHeadVersion": s.current_tpl_head_version.get(),
        });
        self.rpc_silent::<Value, _>("workflow.publishTemplate", params, 25, move |st, res| {
            st.wf_studio.busy.set(false);
            match res {
                Ok(v) => {
                    let ver = v.get("version").and_then(Value::as_i64).unwrap_or(0);
                    let saved_at = v.get("savedAt").and_then(Value::as_i64).unwrap_or_else(|| now_ms() as i64);
                    st.studio_close_modal_core(ModalKind::Publish);
                    st.wf_studio.current_tpl_head_version.set(ver);
                    st.wf_studio.current_tpl_updated_at.set(saved_at);
                    st.wf_studio.published_spec.set(Some(v.get("spec").cloned().unwrap_or(Value::Null)));
                    st.wf_studio.baseline_nodes.set(st.wf_studio.nodes.get());
                    st.wf_studio.baseline_name.set(st.wf_studio.graph_name.get());
                    st.wf_studio.baseline_max_parallel.set(st.wf_studio.max_parallel.get());
                    st.wf_studio.graph_dirty.set(false);
                    st.wf_studio.draft_dirty.set(false);
                    st.wf_studio.loaded_from_draft.set(false);
                    st.studio_note_published_baseline();
                    st.wf_studio.autosave_status.set(format!("已发布 v{} · {}", ver, format_time_hms(saved_at)));
                    st.infra.studio_autosave_due_ms.store(0, Ordering::SeqCst);
                    st.set_notice(format!("已发布模板版本 v{}（不可变快照已入库）", ver), "ok");
                    st.studio_refresh_versions();
                    st.refresh_studio_templates();
                }
                Err(e) => {
                    if e.code == "VERSION_CONFLICT" {
                        st.studio_close_modal_core(ModalKind::Publish);
                        let (exp_h, act_h) = (
                            e.details.get("expected").and_then(Value::as_i64).unwrap_or(0),
                            e.details.get("actual").and_then(Value::as_i64).unwrap_or(0),
                        );
                        st.studio_set_banner_typed(workstation_desktop_core::BannerKind::TemplateHeadConflict { expected: exp_h, actual: act_h }, format!("模板已在其他窗口发布了新版本（headVersion 冲突：期望 v{}，线上 v{}）。你的画布未丢失，请点击横幅「同步版本号」后再次发布。", exp_h, act_h));
                    } else {
                        st.set_notice(format!("发布失败: {}", e.message), "bad");
                    }
                }
            }
        });
    }

    pub fn studio_refresh_head_version_only(&self) {
        let id = self.wf_studio.current_tpl_id.get();
        if id.is_empty() {
            return;
        }
        let prev_id = id.clone();
        self.rpc_silent::<TemplateDetailResp, _>(
            "workflow.getTemplate",
            json!({ "id": id }),
            15,
            move |st, res| {
                if let Ok(d) = res {
                    if st.wf_studio.current_tpl_id.get() != prev_id {
                        return;
                    }
                    st.wf_studio
                        .current_tpl_head_version
                        .set(d.template.head_version);
                    st.wf_studio
                        .current_tpl_updated_at
                        .set(d.template.updated_at);
                    st.wf_studio.published_spec.set(d.template.published_spec);
                    st.studio_clear_core_banner_only();
                    st.set_notice(
                        format!(
                            "已同步最新版本号 headVersion=v{}（本地画布修改已保留）",
                            d.template.head_version
                        ),
                        "ok",
                    );
                    st.studio_refresh_versions();
                }
            },
        );
    }

    pub fn studio_refresh_versions(&self) {
        let id = self.wf_studio.current_tpl_id.get();
        if id.is_empty() {
            return;
        }
        self.rpc_silent::<TemplateVersionsResp, _>(
            "workflow.listTemplateVersions",
            json!({ "templateId": id, "limit": 50, "offset": 0 }),
            15,
            move |st, res| {
                if let Ok(r) = res
                    && !st.wf_studio.current_tpl_id.get().is_empty()
                {
                    st.wf_studio.versions.set(r.versions);
                }
            },
        );
    }

    pub fn studio_load_version_to_canvas(&self, version: i64) {
        let id = self.wf_studio.current_tpl_id.get();
        if id.is_empty() {
            return;
        }
        self.rpc_silent::<Value, _>(
            "workflow.getTemplateVersion",
            json!({ "templateId": id, "version": version }),
            15,
            move |st, res| match res {
                Ok(v) => {
                    let spec = v.get("spec").cloned().unwrap_or(Value::Null);
                    let layout = v.get("layout").cloned().unwrap_or_else(|| json!({}));
                    let (nodes, name, mp) = parse_spec_nodes_from_spec_json(&spec);
                    st.load_doc_into_canvas(nodes, &layout, name, mp, false);
                    // Keep baseline as latest published so graph_dirty reflects rollback diff.
                    let s = &st.wf_studio;
                    s.loaded_from_draft.set(false);
                    st.recompute_studio_dirty();
                    st.set_notice(
                        format!(
                            "已将历史版本 v{} 载入画布预览；确认后点「发布版本」即可生成新版本",
                            version
                        ),
                        "info",
                    );
                }
                Err(e) => st.set_notice(format!("读取历史版本失败: {}", e.message), "bad"),
            },
        );
    }

    pub fn studio_compare_template_version(&self, version: i64) {
        let id = self.wf_studio.current_tpl_id.get();
        if id.is_empty() {
            return;
        }
        self.rpc_silent::<Value, _>(
            "workflow.getTemplateVersion",
            json!({ "templateId": id, "version": version }),
            15,
            move |st, res| match res {
                Ok(v) => {
                    let spec = v.get("spec").cloned().unwrap_or(Value::Null);
                    let hist_nodes = spec_nodes_from_value(&Some(spec));
                    let diff = m::compute_local_diff(&hist_nodes, &st.wf_studio.nodes.get());
                    st.wf_studio.history_diff_title.set(format!(
                        "v{} → 当前画布差异（{}）",
                        version,
                        diff.summary_text()
                    ));
                    st.wf_studio.history_diff_lines.set(diff.detail_lines());
                }
                Err(e) => st.set_notice(format!("版本对比失败: {}", e.message), "bad"),
            },
        );
    }

    pub fn studio_rollback_template_version(&self, version: i64) {
        let id = self.wf_studio.current_tpl_id.get();
        if id.is_empty() || self.wf_studio.current_tpl_builtin.get() || self.wf_studio.busy.get() {
            return;
        }
        self.wf_studio.busy.set(true);
        self.rpc_silent::<Value, _>(
            "workflow.rollbackTemplate",
            json!({ "templateId": id, "version": version, "expectedHeadVersion": self.wf_studio.current_tpl_head_version.get() }),
            20,
            move |st, res| {
                st.wf_studio.busy.set(false);
                match res {
                    Ok(v) => {
                        let ver = v.get("version").and_then(Value::as_i64).unwrap_or(0);
                        let hv = v.get("headVersion").and_then(Value::as_i64).unwrap_or(ver);
                        st.wf_studio.current_tpl_head_version.set(hv);
                        st.wf_studio.current_tpl_updated_at.set(v.get("savedAt").and_then(Value::as_i64).unwrap_or_else(|| now_ms() as i64));
                        st.wf_studio.published_spec.set(v.get("spec").cloned());
                        let (nodes, name, mp) = v.get("spec").cloned().map(|s| parse_spec_nodes_from_spec_json(&s)).unwrap_or_default();
                        let layout = v.get("layout").cloned().unwrap_or_else(|| json!({}));
                        st.load_doc_into_canvas(nodes, &layout, name, mp, true);
                        st.wf_studio.current_tpl_name.set(st.wf_studio.graph_name.get());
                        st.set_notice(format!("已回滚：基于历史 v{} 发布了新版本 v{}", version, ver), "ok");
                        st.studio_refresh_versions();
                        st.refresh_studio_templates();
                    }
                    Err(e) => st.set_notice(format!("回滚发布失败: {}", e.message), "bad"),
                }
            },
        );
    }
}

fn runtime_row_from_wf_node(n: &WorkflowNode) -> StudioRuntimeRow {
    StudioRuntimeRow {
        status: n.status.clone(),
        attempt: n.attempt,
        summary: n.summary.clone(),
        child_task_id: n.child_task_id.clone().unwrap_or_default(),
        child_status: n.child_status.clone(),
        child_open_gates: n.child_open_gates,
        blocked_by_child_gate: n.blocked_by_child_gate,
    }
}

fn wf_nodes_to_studio_nodes(wn: &[WorkflowNode]) -> Vec<m::StudioNodeSpec> {
    wn.iter()
        .map(m::StudioNodeSpec::from_workflow_node)
        .collect()
}

impl Store {
    fn studio_desired_pos_for_new(&self, anchor_ids: &[String]) -> (f64, f64) {
        let s = &self.wf_studio;
        let pos = s.positions.get();
        let anchor_pts: Vec<(f64, f64)> = anchor_ids
            .iter()
            .filter_map(|a| pos.get(a).copied())
            .collect();
        if anchor_pts.is_empty() {
            if pos.is_empty() {
                let z = s.zoom.get().max(0.2);
                return (
                    m::snap_grid((s.viewport_w.get() * 0.35 - s.pan_x.get()) / z),
                    m::snap_grid((s.viewport_h.get() * 0.35 - s.pan_y.get()) / z),
                );
            }
            let max_x = pos.values().map(|p| p.0).fold(0.0f64, f64::max);
            let min_y = pos.values().map(|p| p.1).fold(f64::INFINITY, f64::min);
            return (max_x + m::LAYER_GAP_X, min_y.max(48.0));
        }
        let max_x = anchor_pts
            .iter()
            .map(|p| p.0)
            .fold(f64::NEG_INFINITY, f64::max);
        let avg_y = anchor_pts.iter().map(|p| p.1).sum::<f64>() / anchor_pts.len() as f64;
        (max_x + m::LAYER_GAP_X, avg_y)
    }

    fn reveal_node_on_canvas(&self, gx: f64, gy: f64) {
        let s = &self.wf_studio;
        let z = s.zoom.get().max(0.2);
        let vw = s.viewport_w.get();
        let vh = s.viewport_h.get();
        let pan_x = s.pan_x.get();
        let pan_y = s.pan_y.get();
        let mut npx = pan_x;
        let mut npy = pan_y;
        let sx = pan_x + gx * z;
        let sy = pan_y + gy * z;
        if sx + m::NODE_W * z > vw - 28.0 {
            npx = vw - (gx + m::NODE_W) * z - 36.0;
        }
        if gx * z + npx < 24.0 {
            npx = 24.0 - gx * z;
        }
        if sy + m::NODE_H * z > vh - 24.0 {
            npy = vh - (gy + m::NODE_H) * z - 32.0;
        }
        if gy * z + npy < 16.0 {
            npy = 16.0 - gy * z;
        }
        let min_gx = s
            .positions
            .get()
            .values()
            .map(|p| p.0)
            .fold(f64::INFINITY, f64::min);
        if min_gx.is_finite() && npx + min_gx * z < 8.0 {
            // Whole graph is wider than current viewport at this zoom: fit all nodes instead of cutting off leftmost cards.
            self.studio_fit_canvas();
            return;
        }
        if (npx - pan_x).abs() > 0.5 {
            s.pan_x.set(npx);
        }
        if (npy - pan_y).abs() > 0.5 {
            s.pan_y.set(npy);
        }
    }

    pub fn studio_add_node_of_kind(&self, kind: &str) {
        let s = &self.wf_studio;
        self.push_studio_undo("");
        let selected = s.selected_node.get();
        let cur_nodes = s.nodes.get();
        let anchor_ids = if !selected.is_empty() && m::node_exists(&cur_nodes, &selected) {
            vec![selected.clone()]
        } else {
            m::leaf_ids(&cur_nodes)
        };
        let mut nodes = cur_nodes;
        let mut pos = s.positions.get();
        let at = self.studio_desired_pos_for_new(&anchor_ids);
        match m::add_palette_node(&mut nodes, &mut pos, kind, &anchor_ids, at) {
            Ok(new_id) => {
                let new_gxy = pos.get(&new_id).copied().unwrap_or(at);
                s.nodes.set(nodes);
                s.positions.set(pos);
                s.selected_node.set(new_id.clone());
                s.selected_edge.set(None);
                if s.right_tab.get() != "props" {
                    s.right_tab.set("props".into());
                }
                s.connect_from.set(String::new());
                self.after_studio_doc_change(true);
                self.reveal_node_on_canvas(new_gxy.0, new_gxy.1);
                self.schedule_studio_layout_save();
                s.layout_dirty.set(true);
                self.sync_selected_form();
                self.set_notice(
                    format!("已添加{}节点 {}", m::node_kind_label_zh(kind), new_id),
                    "ok",
                );
            }
            Err(e) => {
                self.set_notice(e, "warn");
            }
        }
    }

    pub fn studio_drop_palette_on_canvas(&self, kind: &str, local_x: f64, local_y: f64) {
        let s = &self.wf_studio;
        self.push_studio_undo("");
        let pan_x = s.pan_x.get();
        let pan_y = s.pan_y.get();
        let z = s.zoom.get().max(0.2);
        let gx = (local_x - pan_x) / z - m::NODE_W * 0.5;
        let gy = (local_y - pan_y) / z - m::NODE_H * 0.5;
        let selected = s.selected_node.get();
        let cur_nodes = s.nodes.get();
        let anchor_ids = if !selected.is_empty() && m::node_exists(&cur_nodes, &selected) {
            vec![selected]
        } else {
            Vec::new()
        };
        let mut nodes = cur_nodes;
        let mut pos = s.positions.get();
        match m::add_palette_node(&mut nodes, &mut pos, kind, &anchor_ids, (gx, gy)) {
            Ok(new_id) => {
                s.nodes.set(nodes);
                s.positions.set(pos);
                s.selected_node.set(new_id);
                s.selected_edge.set(None);
                s.connect_from.set(String::new());
                self.after_studio_doc_change(true);
                s.layout_dirty.set(true);
                self.schedule_studio_layout_save();
                self.sync_selected_form();
            }
            Err(e) => {
                self.infra.studio_history.lock().unwrap().undo.pop();
                self.set_notice(e, "warn");
            }
        }
    }

    pub fn studio_insert_pattern(&self, pattern_id: &str) {
        let s = &self.wf_studio;
        self.push_studio_undo("");
        let selected = s.selected_node.get();
        let mut nodes = s.nodes.get();
        let mut pos = s.positions.get();
        let anchor_ids = if !selected.is_empty() && m::node_exists(&nodes, &selected) {
            vec![selected]
        } else {
            m::leaf_ids(&nodes)
        };
        match m::insert_pattern(&mut nodes, &mut pos, pattern_id, &anchor_ids) {
            Ok(added) => {
                s.nodes.set(nodes);
                s.positions.set(pos);
                if let Some(last) = added.last() {
                    s.selected_node.set(last.clone());
                }
                s.selected_edge.set(None);
                s.connect_from.set(String::new());
                s.right_tab.set("props".into());
                self.after_studio_doc_change(true);
                s.layout_dirty.set(true);
                self.schedule_studio_layout_save();
                self.sync_selected_form();
                self.set_notice(
                    format!(
                        "已插入编排积木（新增 {} 个节点，可继续微调后保存）",
                        added.len()
                    ),
                    "ok",
                );
            }
            Err(e) => {
                self.infra.studio_history.lock().unwrap().undo.pop();
                self.set_notice(e, "warn");
            }
        }
    }

    pub fn studio_node_press(&self, id: &str) {
        let s = &self.wf_studio;
        let from = s.connect_from.get();
        if !from.is_empty() {
            if from == id {
                s.connect_from.set(String::new());
                return;
            }
            self.studio_connect_nodes_action(&from, id);
            return;
        }
        s.selected_node.set(id.to_string());
        s.selected_edge.set(None);
        s.right_tab.set("props".into());
        self.sync_selected_form();
    }

    pub fn studio_select_node_silent(&self, id: &str) {
        let s = &self.wf_studio;
        s.selected_node.set(id.to_string());
        s.selected_edge.set(None);
        s.right_tab.set("props".into());
        self.sync_selected_form();
    }

    pub fn studio_port_out_press(&self, id: &str) {
        let s = &self.wf_studio;
        if s.connect_from.get() == id {
            s.connect_from.set(String::new());
            return;
        }
        s.connect_from.set(id.to_string());
        s.selected_edge.set(None);
        self.set_notice(
            format!(
                "连线起点：「{}」→ 请点击目标节点或其左侧圆点完成连线（Esc 取消）",
                id
            ),
            "info",
        );
    }

    pub fn studio_port_in_press(&self, id: &str) {
        let s = &self.wf_studio;
        if s.connect_from.get().is_empty() {
            s.selected_node.set(id.to_string());
            s.selected_edge.set(None);
            self.sync_selected_form();
            return;
        }
        let from = s.connect_from.get();
        self.studio_connect_nodes_action(&from, id);
    }

    pub fn studio_connect_nodes_action(&self, from: &str, to: &str) {
        let s = &self.wf_studio;
        let mut nodes = s.nodes.get();
        match m::connect_nodes(&mut nodes, from, to) {
            Ok(()) => {
                self.push_studio_undo("");
                s.nodes.set(nodes);
                s.connect_from.set(String::new());
                s.selected_node.set(to.to_string());
                s.selected_edge.set(None);
                s.right_tab.set("props".into());
                self.after_studio_doc_change(true);
                self.sync_selected_form();
                self.set_notice(
                    format!("已连线 {} → {}（{}）", from, to, "保存/发布后生效"),
                    "ok",
                );
            }
            Err(msg) => {
                s.connect_from.set(from.to_string());
                self.set_notice(msg, "warn");
            }
        }
    }

    pub fn studio_remove_edge(&self, from: &str, to: &str) {
        let s = &self.wf_studio;
        let mut nodes = s.nodes.get();
        if m::disconnect_nodes(&mut nodes, from, to) {
            self.push_studio_undo("");
            s.nodes.set(nodes);
            if s.selected_edge.get().as_ref() == Some(&(from.to_string(), to.to_string())) {
                s.selected_edge.set(None);
            }
            self.after_studio_doc_change(true);
        }
    }

    pub fn studio_delete_selected_edge(&self) {
        if let Some((f, t)) = self.wf_studio.selected_edge.get() {
            self.studio_remove_edge(&f, &t);
            self.set_notice(format!("已删除连线 {} → {}", f, t), "ok");
        }
    }

    pub fn studio_canvas_press(&self, local_x: f64, local_y: f64) {
        let s = &self.wf_studio;
        if !s.connect_from.get().is_empty() {
            s.connect_from.set(String::new());
            return;
        }
        let pan_x = s.pan_x.get();
        let pan_y = s.pan_y.get();
        let z = s.zoom.get().max(0.2);
        let gx = (local_x - pan_x) / z;
        let gy = (local_y - pan_y) / z;
        let hit = m::hit_test_edge(&s.positions.get(), &s.nodes.get(), gx, gy, 9.0 / z);
        if let Some((f, t)) = hit {
            s.selected_edge.set(Some((f, t)));
            s.selected_node.set(String::new());
            s.right_tab.set("props".into());
        } else {
            s.selected_edge.set(None);
            s.selected_node.set(String::new());
        }
    }

    pub fn studio_escape_action(&self) -> bool {
        self.studio_escape_action_in_window("main")
    }

    pub fn studio_has_blocking_modal(&self) -> bool {
        self.studio_has_blocking_modal_in_window(&self.studio_window_hint())
    }

    pub fn studio_shortcut_delete(&self) {
        self.studio_shortcut_delete_in_window("main");
    }

    pub fn studio_request_remove_node(&self, id: &str) {
        let s = &self.wf_studio;
        let nodes = s.nodes.get();
        if !m::node_exists(&nodes, id) {
            self.set_notice("该节点已不在画布中", "warn");
            return;
        }
        s.remove_node_id.set(id.to_string());
        s.remove_node_preview
            .set(m::remove_node_preview_text(&nodes, id));
        self.studio_open_modal_core(ModalKind::RemoveNode);
    }

    pub fn studio_confirm_remove_node(&self) {
        let s = &self.wf_studio;
        let id = s.remove_node_id.get();
        let mut nodes = s.nodes.get();
        let mut pos = s.positions.get();
        self.push_studio_undo("");
        match m::remove_node_bypass(&mut nodes, &mut pos, &id, true) {
            Ok(_) => {
                s.nodes.set(nodes);
                s.positions.set(pos);
                if s.selected_node.get() == id {
                    s.selected_node.set(String::new());
                    self.sync_selected_form();
                }
                if let Some((f, t)) = s.selected_edge.get()
                    && (f == id || t == id)
                {
                    s.selected_edge.set(None);
                }
                if s.connect_from.get() == id {
                    s.connect_from.set(String::new());
                }
                self.studio_close_modal_core(ModalKind::RemoveNode);
                self.after_studio_doc_change(true);
                s.layout_dirty.set(true);
                self.schedule_studio_layout_save();
                self.set_notice(
                    format!("已从画布移除节点 {}（应用/发布后线上生效）", id),
                    "ok",
                );
            }
            Err(e) => {
                self.infra.studio_history.lock().unwrap().undo.pop();
                self.studio_close_modal_core(ModalKind::RemoveNode);
                self.set_notice(e, "warn");
            }
        }
    }

    pub fn studio_auto_layout_nodes(&self) {
        self.push_studio_undo("");
        let s = &self.wf_studio;
        let new_pos = m::auto_layout(&s.nodes.get());
        s.positions.set(new_pos);
        self.recompute_studio_dirty();
        self.studio_on_local_doc_edited(true);
        if s.mode.get() == "template"
            && !s.current_tpl_builtin.get()
            && !s.current_tpl_id.get().is_empty()
        {
            self.infra
                .studio_autosave_due_ms
                .store(now_ms() + 1200, Ordering::SeqCst);
        }
        s.layout_dirty.set(true);
        self.schedule_studio_layout_save();
        self.studio_fit_canvas();
        self.set_notice("已按依赖层级自动排版（连线拓扑不变）", "ok");
    }

    pub fn studio_zoom_step(&self, factor: f64) {
        let s = &self.wf_studio;
        let (px, py, z) = m::zoom_at(
            s.pan_x.get(),
            s.pan_y.get(),
            s.zoom.get(),
            factor,
            s.viewport_w.get() * 0.5,
            s.viewport_h.get() * 0.5,
        );
        s.pan_x.set(px);
        s.pan_y.set(py);
        s.zoom.set(z);
    }

    pub fn studio_zoom_reset(&self) {
        let s = &self.wf_studio;
        let z = s.zoom.get();
        if z.abs() < 1e-6 {
            return;
        }
        self.studio_zoom_step(1.0 / z);
    }

    pub fn studio_zoom_to(&self, target: f64) {
        let s = &self.wf_studio;
        let z = s.zoom.get().max(0.05);
        self.studio_zoom_step(target / z);
    }

    pub fn studio_wheel(&self, dx: f32, dy: f32, is_zoom: bool, local_x: f64, local_y: f64) {
        let s = &self.wf_studio;
        if is_zoom {
            let factor = (-(dy as f64) * 0.004).exp().clamp(0.82, 1.22);
            let (px, py, z) = m::zoom_at(
                s.pan_x.get(),
                s.pan_y.get(),
                s.zoom.get(),
                factor,
                local_x,
                local_y,
            );
            s.pan_x.set(px);
            s.pan_y.set(py);
            s.zoom.set(z);
        } else {
            s.pan_x.set(s.pan_x.get() - dx as f64);
            s.pan_y.set(s.pan_y.get() - dy as f64);
        }
    }

    pub fn studio_begin_node_drag(&self, id: &str, page_x: f64, page_y: f64) {
        let s = &self.wf_studio;
        let (ox, oy) = s.positions.get().get(id).copied().unwrap_or((0.0, 0.0));
        *self.infra.studio_drag.lock().unwrap() = Some(StudioDragState {
            node_id: id.to_string(),
            is_pan: false,
            start_px: page_x,
            start_py: page_y,
            last_px: page_x,
            last_py: page_y,
            orig_x: ox,
            orig_y: oy,
            orig_pan_x: s.pan_x.get(),
            orig_pan_y: s.pan_y.get(),
            moved: false,
            pushed_undo: false,
        });
    }

    pub fn studio_begin_canvas_pan(&self, page_x: f64, page_y: f64) {
        let s = &self.wf_studio;
        *self.infra.studio_drag.lock().unwrap() = Some(StudioDragState {
            node_id: String::new(),
            is_pan: true,
            start_px: page_x,
            start_py: page_y,
            last_px: page_x,
            last_py: page_y,
            orig_x: 0.0,
            orig_y: 0.0,
            orig_pan_x: s.pan_x.get(),
            orig_pan_y: s.pan_y.get(),
            moved: false,
            pushed_undo: false,
        });
    }

    pub fn studio_mouse_move(
        &self,
        page_x: f64,
        page_y: f64,
        local_x: f64,
        local_y: f64,
        shift: bool,
    ) {
        let s = &self.wf_studio;
        let pan_x = s.pan_x.get();
        let pan_y = s.pan_y.get();
        let z = s.zoom.get().max(0.2);
        if !s.connect_from.get().is_empty() {
            s.cursor_g
                .set(((local_x - pan_x) / z, (local_y - pan_y) / z));
        }
        let mut drag_opt = self.infra.studio_drag.lock().unwrap();
        let Some(d) = drag_opt.as_mut() else { return };
        d.last_px = page_x;
        d.last_py = page_y;
        if d.is_pan {
            let nx = d.orig_pan_x + (page_x - d.start_px);
            let ny = d.orig_pan_y + (page_y - d.start_py);
            if (nx - d.orig_pan_x).abs() + (ny - d.orig_pan_y).abs() > 3.0 {
                d.moved = true;
            }
            s.pan_x.set(nx);
            s.pan_y.set(ny);
        } else if !d.node_id.is_empty() {
            let dx = page_x - d.start_px;
            let dy = page_y - d.start_py;
            if dx.abs() + dy.abs() < 2.5 {
                return;
            }
            d.moved = true;
            if !d.pushed_undo {
                d.pushed_undo = true;
                self.push_studio_undo("");
            }
            let gx = if shift {
                d.orig_x + dx / z
            } else {
                m::snap_grid(d.orig_x + dx / z)
            };
            let gy = if shift {
                d.orig_y + dy / z
            } else {
                m::snap_grid(d.orig_y + dy / z)
            };
            let nid = d.node_id.clone();
            s.positions.update(|map| {
                map.insert(nid, (gx, gy));
            });
            if s.mode.get() == "instance" {
                s.layout_dirty.set(true);
                self.schedule_studio_layout_save();
            } else {
                self.studio_on_local_doc_edited(true);
                if !s.current_tpl_builtin.get() && !s.current_tpl_id.get().is_empty() {
                    self.infra
                        .studio_autosave_due_ms
                        .store(now_ms() + 1200, Ordering::SeqCst);
                }
            }
        }
    }

    pub fn studio_drag_end(&self) {
        let had = self.infra.studio_drag.lock().unwrap().take();
        if let Some(d) = had
            && d.moved
        {
            self.wf_studio.undo_epoch.update(|n| *n += 1);
        }
    }

    // ---------- Inspector field setters ----------

    fn studio_edit_selected<F: FnOnce(&mut m::StudioNodeSpec)>(&self, tag: &str, f: F) {
        let s = &self.wf_studio;
        let id = s.selected_node.get();
        if id.is_empty() || !m::node_exists(&s.nodes.get(), &id) {
            return;
        }
        self.push_studio_undo(tag);
        s.nodes.update(|list| {
            if let Some(n) = list.iter_mut().find(|x| x.id == id) {
                f(n);
            }
        });
        self.after_studio_doc_change(true);
    }

    pub fn studio_set_graph_name(&self, name: &str) {
        let s = &self.wf_studio;
        s.graph_name.set(name.to_string());
        if s.mode.get() == "template" {
            s.current_tpl_name.set(name.to_string());
        }
        self.recompute_studio_dirty();
        if s.mode.get() == "template"
            && !s.current_tpl_builtin.get()
            && !s.current_tpl_id.get().is_empty()
        {
            self.studio_on_local_doc_edited(true);
            self.infra
                .studio_autosave_due_ms
                .store(now_ms() + 1200, Ordering::SeqCst);
        }
    }

    pub fn studio_set_max_parallel(&self, mp: &str) {
        if mp
            .trim()
            .parse::<usize>()
            .map(|v| !(1..=16).contains(&v))
            .unwrap_or(true)
        {
            return;
        }
        self.wf_studio.max_parallel.set(mp.trim().to_string());
        self.after_studio_doc_change(true);
    }

    pub fn studio_set_sel_title(&self, v: &str) {
        self.wf_studio.sel_title.set(v.to_string());
        self.studio_edit_selected("field:title", |n| n.title = v.to_string());
    }

    pub fn studio_set_sel_kind(&self, kind: &str) {
        if !m::valid_node_kind(kind) {
            return;
        }
        self.studio_edit_selected("kind", |n| {
            n.kind = kind.to_string();
            if kind == "gate" {
                n.auto_retry = Some(0);
            }
            if kind == "mobile" && n.mobile.is_none() {
                n.mobile = Some(serde_json::json!({"platform":"ios","steps":[]}));
            }
        });
        self.sync_selected_form();
    }

    pub fn studio_set_sel_goal(&self, v: &str) {
        self.wf_studio.sel_goal.set(v.to_string());
        let owned = v.to_string();
        self.studio_edit_selected("field:goal", move |n| {
            n.goal = if owned.trim().is_empty() {
                None
            } else {
                Some(owned)
            }
        });
    }

    pub fn studio_insert_goal_placeholder(&self) {
        let cur = self.wf_studio.sel_goal.get();
        let next = if cur.trim().is_empty() {
            "{{goal}}".to_string()
        } else {
            format!("{}\n任务目标：{{{{goal}}}}", cur.trim_end())
        };
        self.studio_set_sel_goal(&next);
    }

    pub fn studio_set_sel_notes(&self, v: &str) {
        self.wf_studio.sel_notes.set(v.to_string());
        let owned = v.to_string();
        self.studio_edit_selected("field:notes", move |n| {
            n.notes = if owned.trim().is_empty() {
                None
            } else {
                Some(owned)
            }
        });
    }

    pub fn studio_set_sel_command(&self, v: &str) {
        self.wf_studio.sel_command.set(v.to_string());
        let owned = v.to_string();
        self.studio_edit_selected("field:command", move |n| {
            n.command = if owned.trim().is_empty() {
                None
            } else {
                Some(owned)
            }
        });
    }

    pub fn studio_set_sel_verify(&self, v: &str) {
        self.wf_studio.sel_verify.set(v.to_string());
        let owned = v.to_string();
        self.studio_edit_selected("field:verify", move |n| {
            n.verify_commands = m::split_commands_text(&owned)
        });
    }

    pub fn studio_set_sel_driver(&self, v: &str) {
        self.wf_studio.sel_driver_kind.set(v.to_string());
        let owned = v.to_string();
        self.studio_edit_selected("field:driver", move |n| {
            n.driver_kind = if owned.trim().is_empty() {
                None
            } else {
                Some(owned)
            }
        });
    }

    pub fn studio_set_sel_autonomy(&self, v: &str) {
        self.wf_studio.sel_autonomy.set(v.to_string());
        let owned = v.to_string();
        self.studio_edit_selected("field:autonomy", move |n| {
            n.autonomy_profile = if owned.trim().is_empty() {
                None
            } else {
                Some(owned)
            }
        });
    }

    pub fn studio_set_sel_cwd(&self, v: &str) {
        self.wf_studio.sel_cwd.set(v.to_string());
        let owned = v.to_string();
        self.studio_edit_selected("field:cwd", move |n| {
            n.cwd = if owned.trim().is_empty() {
                None
            } else {
                Some(owned)
            }
        });
    }

    pub fn studio_set_sel_timeout(&self, v: &str) {
        self.wf_studio.sel_timeout.set(v.to_string());
        if v.trim().is_empty() {
            self.studio_edit_selected("field:timeout", move |n| n.timeout_sec = None);
        } else if let Ok(t) = v.trim().parse::<u64>() {
            self.studio_edit_selected("field:timeout", move |n| n.timeout_sec = Some(t));
        }
    }

    pub fn timeout_input_invalid(text: &str) -> bool {
        let t = text.trim();
        if t.is_empty() {
            return false;
        }
        match t.parse::<u64>() {
            Ok(v) => !(10..=14_400).contains(&v),
            Err(_) => true,
        }
    }

    pub fn studio_set_sel_protected(&self, v: &str) {
        self.wf_studio.sel_protected.set(v.to_string());
        let owned = v.to_string();
        self.studio_edit_selected("field:protected", move |n| {
            n.protected_paths = m::split_commands_text(&owned)
        });
    }

    pub fn studio_set_sel_optional(&self, on: bool) {
        self.wf_studio.sel_optional.set(on);
        self.studio_edit_selected("optional", move |n| {
            n.optional = if on { Some(true) } else { Some(false) }
        });
        self.sync_selected_form();
    }

    pub fn studio_set_sel_locked(&self, on: bool) {
        self.wf_studio.sel_locked.set(on);
        self.studio_edit_selected("locked", move |n| n.locked = Some(on));
    }

    pub fn studio_set_sel_auto_retry(&self, val: &str) {
        self.wf_studio.sel_auto_retry.set(val.to_string());
        if let Ok(v) = val.trim().parse::<u32>() {
            self.studio_edit_selected("autoRetry", move |n| n.auto_retry = Some(v.min(5)));
        }
    }

    pub fn studio_set_sel_on_failure(&self, val: &str) {
        if !matches!(val, "gate" | "skip" | "fail") {
            return;
        }
        self.wf_studio.sel_on_failure.set(val.to_string());
        self.studio_edit_selected("onFailure", move |n| n.on_failure = Some(val.to_string()));
    }

    pub fn studio_set_sel_mobile_platform(&self, val: &str) {
        if !matches!(val, "ios" | "android") {
            return;
        }
        self.wf_studio.sel_mobile_platform.set(val.to_string());
        self.studio_edit_selected("mplat", move |n| {
            n.mobile = Some(m::mobile_with_str(&n.mobile, "platform", val))
        });
        self.sync_selected_form();
    }

    pub fn studio_set_sel_mobile_scheme(&self, val: &str) {
        self.wf_studio.sel_mobile_scheme.set(val.to_string());
        self.studio_edit_selected("field:mscheme", move |n| {
            n.mobile = Some(m::mobile_with_str(&n.mobile, "scheme", val))
        });
    }

    pub fn studio_set_sel_mobile_id(&self, val: &str) {
        self.wf_studio.sel_mobile_id.set(val.to_string());
        self.studio_edit_selected("field:mid", move |n| {
            let key = if n
                .mobile
                .as_ref()
                .and_then(|x| x.get("platform"))
                .and_then(Value::as_str)
                == Some("android")
            {
                "packageName"
            } else {
                "bundleId"
            };
            n.mobile = Some(m::mobile_with_str(&n.mobile, key, val));
        });
    }

    pub fn studio_set_sel_mobile_build(&self, val: &str) {
        self.wf_studio.sel_mobile_build.set(val.to_string());
        self.studio_edit_selected("field:mbuild", move |n| {
            n.mobile = Some(m::mobile_with_str(&n.mobile, "buildCommand", val))
        });
    }

    pub fn studio_set_sel_mobile_steps(&self, val: &str) {
        self.wf_studio.sel_mobile_steps.set(val.to_string());
        let steps = m::mobile_steps_from_text(val);
        self.studio_edit_selected("field:msteps", move |n| {
            n.mobile = Some(m::mobile_with_steps(&n.mobile, steps))
        });
    }

    pub fn studio_toggle_selected_dep(&self, dep_id: &str) {
        let s = &self.wf_studio;
        let id = s.selected_node.get();
        if id.is_empty() || id == dep_id {
            if id == dep_id {
                self.set_notice("节点不能依赖自身", "warn");
            }
            return;
        }
        let nodes = s.nodes.get();
        if let Some(n) = nodes.iter().find(|x| x.id == id)
            && n.depends_on.iter().any(|d| d == dep_id)
        {
            self.studio_remove_edge(dep_id, &id);
            return;
        }
        self.studio_connect_nodes_action(dep_id, &id);
    }

    pub fn studio_deps_preset(&self, preset: &str) {
        let s = &self.wf_studio;
        let id = s.selected_node.get();
        if id.is_empty() {
            return;
        }
        let cur_nodes = s.nodes.get();
        let mut next_nodes = cur_nodes.clone();
        if preset == "root" {
            self.push_studio_undo("");
            if let Some(n) = next_nodes.iter_mut().find(|x| x.id == id) {
                n.depends_on.clear();
            }
            s.nodes.set(next_nodes);
            self.after_studio_doc_change(true);
            return;
        }
        // tail: connect leaves that do not create a cycle with selected node
        let leaves = m::leaf_ids(&cur_nodes);
        let mut test = cur_nodes.clone();
        let mut new_deps: Vec<String> = Vec::new();
        for l in leaves {
            if l == id {
                continue;
            }
            let mut cand = test.clone();
            if m::connect_nodes(&mut cand, &l, &id).is_ok() {
                new_deps.push(l.clone());
                test = cand;
            }
        }
        if !new_deps.is_empty()
            || cur_nodes
                .iter()
                .find(|x| x.id == id)
                .map(|n| !n.depends_on.is_empty())
                .unwrap_or(false)
        {
            self.push_studio_undo("");
            if let Some(n) = next_nodes.iter_mut().find(|x| x.id == id) {
                n.depends_on = new_deps;
            }
            s.nodes.set(next_nodes);
            self.after_studio_doc_change(true);
        }
    }

    pub fn studio_commit_selected_rename(&self) {
        let s = &self.wf_studio;
        let old_id = s.selected_node.get();
        let new_id = s.sel_id_draft.get().trim().to_string();
        if old_id.is_empty() || new_id == old_id {
            return;
        }
        let mut nodes = s.nodes.get();
        if let Err(e) = m::rename_node(&mut nodes, &old_id, &new_id) {
            self.set_notice(e, "warn");
            return;
        }
        self.push_studio_undo("");
        s.nodes.set(nodes);
        s.positions.update(|p| {
            if let Some(pos) = p.remove(&old_id) {
                p.insert(new_id.clone(), pos);
            }
        });
        s.selected_node.set(new_id.clone());
        if s.connect_from.get() == old_id {
            s.connect_from.set(new_id.clone());
        }
        if let Some((f, t)) = s.selected_edge.get() {
            s.selected_edge.set(Some((
                if f == old_id { new_id.clone() } else { f },
                if t == old_id { new_id } else { t },
            )));
        }
        self.after_studio_doc_change(true);
        self.sync_selected_form();
        self.set_notice("节点 ID 已重命名，所有依赖引用同步更新", "ok");
    }

    // ---------- Instance graph actions ----------

    pub fn load_studio_instance(&self, task_id: &str) {
        if task_id.is_empty() {
            return;
        }
        let s = &self.wf_studio;
        s.mode.set("instance".into());
        self.wf_studio.busy.set(true);
        let my_seq = self.infra.studio_req_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let tid = task_id.to_string();
        self.rpc_silent::<WfGraphResp, _>(
            "workflow.getGraph",
            json!({ "taskId": task_id }),
            20,
            move |st, res| {
                if st.infra.studio_req_seq.load(Ordering::SeqCst) != my_seq {
                    return;
                }
                st.wf_studio.busy.set(false);
                let cur_target = if !st.wf_studio.instance_task_id.get().is_empty() {
                    st.wf_studio.instance_task_id.get()
                } else {
                    st.selected_id.get()
                };
                match res {
                    Ok(g) => {
                        if g.task_id != cur_target && g.task_id != tid {
                            return;
                        }
                        st.apply_instance_graph_resp(&g, true);
                        st.refresh_studio_graph_history();
                    }
                    Err(e) => st.set_notice(format!("加载实例工作流图失败: {}", e.message), "bad"),
                }
            },
        );
    }

    pub fn apply_instance_graph_resp(&self, g: &WfGraphResp, reset_view: bool) {
        let s = &self.wf_studio;
        s.mode.set("instance".into());
        s.instance_task_id.set(g.task_id.clone());
        let title = {
            let ov = self.overview.get();
            ov.missions
                .iter()
                .find(|m| m.id == g.task_id)
                .map(|m| m.title.clone())
                .unwrap_or_else(|| g.task_id.clone())
        };
        s.instance_task_title.set(title);
        s.instance_cwd.set(g.cwd.clone());
        s.instance_verify.set(g.verify_commands.clone());
        s.instance_has_mobile.set(g.has_parent_mobile);
        s.instance_source_tpl_id
            .set(g.source_template_id.clone().unwrap_or_default());
        s.instance_source_tpl_ver
            .set(g.source_template_version.unwrap_or(0));
        s.instance_supported.set(g.supported);
        if !g.supported {
            s.nodes.set(Vec::new());
            s.baseline_nodes.set(Vec::new());
            s.server_nodes_snapshot.set(Vec::new());
            s.positions.set(HashMap::new());
            s.graph_dirty.set(false);
            self.studio_reset_core_doc_from_signals(false);
            self.studio_set_banner_info(
                "当前任务不是 workflow 模式，没有动态工作流图。你可以从模板创建一个工作流任务。"
                    .into(),
            );
            return;
        }
        let nodes = wf_nodes_to_studio_nodes(&g.nodes);
        let map: HashMap<String, StudioRuntimeRow> = g
            .nodes
            .iter()
            .map(|n| {
                let id = if n.node_id.is_empty() {
                    n.id.clone()
                } else {
                    n.node_id.clone()
                };
                (id, runtime_row_from_wf_node(n))
            })
            .collect();
        s.runtime_map.set(map);
        s.base_graph_version.set(g.graph_version);
        s.server_graph_version.set(g.graph_version);
        let gname = if g.name.trim().is_empty() {
            format!("任务工作流（图 v{}）", g.graph_version)
        } else {
            g.name.clone()
        };
        let mp = if g.max_parallel > 0 {
            g.max_parallel.to_string()
        } else {
            "3".into()
        };
        let layout = if g.layout.is_object()
            && g.layout
                .get("nodes")
                .and_then(Value::as_object)
                .map(|o| !o.is_empty())
                .unwrap_or(false)
        {
            g.layout.clone()
        } else {
            // Merge current positions if already viewing this task so refresh doesn't jump nodes.
            let cur_pos = s.positions.get();
            if g.task_id == s.instance_task_id.get() && !cur_pos.is_empty() && !reset_view {
                m::layout_value(&cur_pos, &nodes, s.pan_x.get(), s.pan_y.get(), s.zoom.get())
            } else {
                json!({ "nodes": {} })
            }
        };
        if reset_view {
            self.load_doc_into_canvas(nodes.clone(), &layout, gname, mp, true);
        }
        if !reset_view {
            self.studio_apply_polled_remote_graph(g);
        }
        self.studio_recompute_local_validation();
    }

    pub fn studio_refresh_instance_runtime(&self) {
        let s = &self.wf_studio;
        if s.mode.get() != "instance" {
            return;
        }
        let tid = s.instance_task_id.get();
        if tid.is_empty() {
            return;
        }
        let my_seq = self.infra.studio_rt_seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.rpc_silent::<WfGraphResp, _>(
            "workflow.getGraph",
            json!({ "taskId": tid }),
            15,
            move |st, res| {
                if st.infra.studio_rt_seq.load(Ordering::SeqCst) != my_seq {
                    return;
                }
                if let Ok(g) = res {
                    if st.wf_studio.instance_task_id.get() != g.task_id
                        || st.wf_studio.mode.get() != "instance"
                    {
                        return;
                    }
                    st.apply_instance_graph_resp(&g, false);
                }
            },
        );
    }

    pub fn refresh_studio_graph_history(&self) {
        let tid = self.wf_studio.instance_task_id.get();
        if tid.is_empty() {
            return;
        }
        let tid_c = tid.clone();
        self.rpc_silent::<GraphHistoryResp, _>(
            "workflow.history",
            json!({ "taskId": tid, "limit": 30 }),
            15,
            move |st, res| {
                if st.wf_studio.instance_task_id.get() != tid_c {
                    return;
                }
                if let Ok(r) = res {
                    st.wf_studio.graph_history.set(r.versions);
                }
            },
        );
    }

    pub fn studio_request_apply_instance(&self, start: bool) {
        let s = &self.wf_studio;
        if s.instance_task_id.get().is_empty() {
            self.set_notice("请先加载一个工作流任务实例", "warn");
            return;
        }
        if start && !s.validation.get().ok {
            s.right_tab.set("check".into());
            self.set_notice(
                format!(
                    "预检存在 {} 个错误，请先修复后再运行（也可点「仅保存图」）",
                    s.validation.get().errors.len()
                ),
                "warn",
            );
            return;
        }

        let cur_nodes = s.nodes.get();
        let server_nodes = s.server_nodes_snapshot.get();
        let diff = m::compute_local_diff(&server_nodes, &cur_nodes);
        let runtime = s.runtime_map.get();

        let status_of_rt = |id: &str| -> String {
            runtime
                .get(id)
                .map(|r| r.status.clone())
                .unwrap_or_else(|| "pending".into())
        };
        let locked_set: HashSet<String> = server_nodes
            .iter()
            .filter(|n| n.is_locked_flag())
            .map(|n| n.id.clone())
            .collect();

        let mut running_impacted: Vec<String> = Vec::new();
        let mut locked_removed: Vec<String> = Vec::new();
        let mut done_modified: Vec<String> = Vec::new();

        for rid in &diff.removed_nodes {
            if status_of_rt(rid) == "running" {
                running_impacted.push(rid.clone());
            }
            if locked_set.contains(rid) {
                locked_removed.push(rid.clone());
            }
        }
        for mnode in &diff.modified {
            let base_n = server_nodes.iter().find(|n| n.id == mnode.id);
            let cur_n = cur_nodes.iter().find(|n| n.id == mnode.id);
            let exec_ch = match (base_n, cur_n) {
                (Some(b), Some(c)) => m::exec_params_changed(b, c),
                _ => false,
            };
            let st = status_of_rt(&mnode.id);
            if st == "running" && (exec_ch || mnode.fields.iter().any(|f| f == "dependsOn")) {
                running_impacted.push(mnode.id.clone());
            }
            if exec_ch && matches!(st.as_str(), "done" | "skipped") {
                done_modified.push(mnode.id.clone());
            }
        }

        let needs_confirm = !diff.removed_nodes.is_empty()
            || !running_impacted.is_empty()
            || !locked_removed.is_empty()
            || !done_modified.is_empty()
            || diff.removed_edges.len() > 2;

        if !needs_confirm {
            self.studio_do_apply_instance(start, true, false, false);
            return;
        }

        let mut lines = vec![format!("变更摘要：{}", diff.summary_text())];
        lines.extend(diff.detail_lines().into_iter().take(20));
        if !running_impacted.is_empty() {
            lines.push(format!(
                "\n⚠ 以下正在运行的节点将被取消并应用新状态：{}",
                running_impacted.join("、")
            ));
        }
        if !locked_removed.is_empty() {
            lines.push(format!(
                "\n⚠ 以下 locked 关键锚点将被移除：{}",
                locked_removed.join("、")
            ));
        }
        if !done_modified.is_empty() {
            lines.push(format!(
                "\n提示：以下已完成节点的执行参数有调整：{}（可在下方选择是否重跑）",
                done_modified.join("、")
            ));
        }
        s.apply_summary_text.set(lines.join("\n"));
        s.apply_pending_start.set(start);
        s.apply_reset_changed_done.set(true);
        s.apply_reset_downstream.set(false);
        s.busy.set(false);
        self.studio_open_modal_core(ModalKind::ApplyConfirm);
    }

    pub fn studio_confirm_apply_modal(&self) {
        let s = &self.wf_studio;
        let start = s.apply_pending_start.get();
        let rcd = s.apply_reset_changed_done.get();
        let rds = s.apply_reset_downstream.get();
        self.studio_do_apply_instance(start, rcd, rds, true);
    }

    fn studio_do_apply_instance(
        &self,
        start: bool,
        reset_changed_done: bool,
        reset_downstream: bool,
        confirmed: bool,
    ) {
        let s = &self.wf_studio;
        let busy_applying = {
            self.wf_studio
                .studio_core
                .lock()
                .map(|c| c.apply_saving())
                .unwrap_or(false)
        };
        if busy_applying {
            return;
        }
        let tid = s.instance_task_id.get();
        if tid.is_empty() {
            return;
        }

        let cur_nodes = s.nodes.get();
        let server_nodes = s.server_nodes_snapshot.get();
        let diff = m::compute_local_diff(&server_nodes, &cur_nodes);
        let runtime = s.runtime_map.get();
        let is_done_rt = |id: &str| -> bool {
            runtime
                .get(id)
                .map(|r| matches!(r.status.as_str(), "done" | "skipped"))
                .unwrap_or(false)
        };

        let mut reset_ids: Vec<String> = Vec::new();
        if confirmed || reset_changed_done {
            for mnode in &diff.modified {
                let b = server_nodes.iter().find(|n| n.id == mnode.id);
                let c = cur_nodes.iter().find(|n| n.id == mnode.id);
                let exec_ch = match (b, c) {
                    (Some(bn), Some(cn)) => m::exec_params_changed(bn, cn),
                    _ => false,
                };
                if is_done_rt(&mnode.id) && ((exec_ch && reset_changed_done) || reset_downstream) {
                    reset_ids.push(mnode.id.clone());
                }
            }
        }
        if confirmed && reset_downstream {
            for mnode in &diff.modified {
                for d in m::downstream_closure_local(&cur_nodes, &mnode.id) {
                    if is_done_rt(&d) && !reset_ids.contains(&d) {
                        reset_ids.push(d);
                    }
                }
            }
        }
        reset_ids = m::dedup_strings(&reset_ids);

        let mut cancel_ids: Vec<String> = Vec::new();
        if confirmed {
            for id in diff
                .removed_nodes
                .iter()
                .map(|s| s.as_str())
                .chain(diff.modified.iter().map(|m| m.id.as_str()))
            {
                if runtime
                    .get(id)
                    .map(|r| r.status == "running")
                    .unwrap_or(false)
                    && !cancel_ids.iter().any(|x| x == id)
                {
                    cancel_ids.push(id.to_string());
                }
            }
        }

        let opts = workstation_domain::planner::ApplySpecOptions {
            reset_done_ids: reset_ids,
            reset_changed_done,
            force_locked: confirmed,
            cancel_node_ids: cancel_ids,
            detach_removed: false,
        };
        let win = self.studio_window_hint();
        self.studio_dispatch(
            StudioEvent::Intent(StudioIntent::Apply { start, opts }),
            &win,
        );
    }

    pub fn studio_rebase_to_latest_server(&self) {
        let win = self.studio_window_hint();
        self.studio_rebase_to_latest_server_in_window(&win);
    }

    pub fn studio_request_discard_local_edits(&self) {
        let tid = self.wf_studio.instance_task_id.get();
        if tid.is_empty() {
            return;
        }
        self.wf_studio.graph_dirty.set(false);
        self.wf_studio.draft_dirty.set(false);
        self.load_studio_instance(&tid);
    }

    pub fn studio_compare_graph_version(&self, gv: i64) {
        let tid = self.wf_studio.instance_task_id.get();
        if tid.is_empty() {
            return;
        }
        self.rpc_silent::<Value, _>(
            "workflow.getVersion",
            json!({ "taskId": tid, "graphVersion": gv }),
            15,
            move |st, res| match res {
                Ok(v) => {
                    let spec = v.get("spec").cloned().unwrap_or(Value::Null);
                    let hist_nodes: Vec<m::StudioNodeSpec> = spec
                        .get("nodes")
                        .and_then(Value::as_array)
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| {
                                    serde_json::from_value::<m::StudioNodeSpec>(x.clone()).ok()
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    let diff = m::compute_local_diff(&hist_nodes, &st.wf_studio.nodes.get());
                    st.wf_studio.history_diff_title.set(format!(
                        "图 v{} → 当前画布（{}）",
                        gv,
                        diff.summary_text()
                    ));
                    st.wf_studio.history_diff_lines.set(diff.detail_lines());
                }
                Err(e) => st.set_notice(format!("读取图版本失败: {}", e.message), "bad"),
            },
        );
    }

    pub fn studio_rollback_graph_version(&self, gv: i64) {
        let s = &self.wf_studio;
        let tid = s.instance_task_id.get();
        if tid.is_empty() || s.busy.get() {
            return;
        }
        s.busy.set(true);
        self.rpc_silent::<Value, _>(
            "workflow.rollback",
            json!({
                "taskId": tid, "targetGraphVersion": gv, "expectedGraphVersion": s.base_graph_version.get(),
                "start": false,
            }),
            20,
            move |st, res| {
                st.wf_studio.busy.set(false);
                match res {
                    Ok(v) => {
                        let ngv = v.get("graphVersion").and_then(Value::as_i64).unwrap_or(0);
                        st.set_notice(format!("已回滚到图 v{} 的拓扑并生成新图版本 v{}（未自动触发重跑，可检查后再运行）", gv, ngv), "ok");
                        st.load_studio_instance(&st.wf_studio.instance_task_id.get());
                    }
                    Err(e) => {
                        if e.code == "VERSION_CONFLICT" {
                            st.set_notice("图版本已变化导致回滚冲突，请刷新历史后重试", "warn");
                        } else {
                            st.set_notice(format!("回滚失败: {}", e.message), "bad");
                        }
                    }
                }
            },
        );
    }

    pub fn studio_open_launch_modal(&self) {
        let s = &self.wf_studio;
        let v = s.validation.get();
        if !v.ok {
            s.right_tab.set("check".into());
            self.set_notice(
                format!("预检存在 {} 个错误，请先修复再新建任务", v.errors.len()),
                "warn",
            );
            return;
        }
        if s.launch_cwd.get().trim().is_empty() {
            let cwd = if s.mode.get() == "instance" && !s.instance_cwd.get().is_empty() {
                s.instance_cwd.get()
            } else {
                self.launch_cwd.get()
            };
            s.launch_cwd.set(cwd);
        }
        if s.launch_verify.get().trim().is_empty() && !s.instance_verify.get().is_empty() {
            s.launch_verify.set(s.instance_verify.get().join("\n"));
        }
        s.busy.set(false);
        self.studio_open_modal_core(ModalKind::Launch);
    }

    pub fn studio_confirm_launch(&self) {
        let s = &self.wf_studio;
        if s.busy.get() {
            return;
        }
        let goal = s.launch_goal.get().trim().to_string();
        if goal.is_empty() {
            self.set_notice("请填写任务总目标（会注入到 {{goal}} 变量）", "warn");
            return;
        }
        if !s.validation.get().ok {
            self.studio_close_modal_core(ModalKind::Launch);
            s.right_tab.set("check".into());
            self.set_notice("图预检存在错误，请先修复", "warn");
            return;
        }
        s.busy.set(true);
        let vc = m::split_commands_text(&s.launch_verify.get());
        let mut params = json!({
            "goal": goal, "mode": "workflow",
            "workflowSpec": self.build_studio_spec_value(),
            "workflowLayout": self.build_studio_layout_value(),
            "driverKind": if s.launch_driver.get().trim().is_empty() { "omp-rpc".to_string() } else { s.launch_driver.get().trim().to_string() },
            "isolationMode": if s.launch_iso.get().trim().is_empty() { "in-place".to_string() } else { s.launch_iso.get() },
            "autonomyProfile": s.launch_auto.get(),
            "autoStart": s.launch_autostart.get(),
            "idempotencyKey": format!("studio-launch-{}", now_ms()),
        });
        let cwd = s.launch_cwd.get().trim().to_string();
        if !cwd.is_empty() {
            params["cwd"] = json!(cwd);
        }
        if !vc.is_empty() {
            params["verifyCommands"] = json!(vc);
        }
        if let Ok(b) = s.launch_budget.get().trim().parse::<f64>()
            && b > 0.0
        {
            params["budgetUsd"] = json!(b);
        }
        if s.mode.get() == "template" && !s.current_tpl_id.get().is_empty() {
            params["templateId"] = json!(s.current_tpl_id.get());
            if s.current_tpl_head_version.get() > 0 {
                params["templateVersion"] = json!(s.current_tpl_head_version.get());
            }
        }
        self.rpc_silent::<Value, _>("workstation.launch", params, 30, move |st, res| {
            st.wf_studio.busy.set(false);
            match res {
                Ok(v) => {
                    let tid = v
                        .get("taskId")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if tid.is_empty() {
                        st.set_notice("启动响应缺少 taskId", "bad");
                        return;
                    }
                    st.studio_close_modal_core(ModalKind::Launch);
                    st.refresh_studio_templates();
                    st.select_task(&tid);
                    st.detail_tab.set("context".to_string());
                    st.ctx_subtab.set("dag".to_string());
                    let auto = v.get("started").and_then(Value::as_bool).unwrap_or(false);
                    st.set_notice(
                        format!(
                            "已用当前编排图创建工作流任务 {}（{}）",
                            tid,
                            if auto {
                                "已进入自主执行"
                            } else {
                                "已创建待启动"
                            }
                        ),
                        "ok",
                    );
                    st.refresh_overview();
                    st.refresh_ledger();
                }
                Err(e) => st.set_notice(format!("从图新建任务失败: {}", e.message), "bad"),
            }
        });
    }

    pub fn studio_focus_node_on_canvas(&self, id: &str) {
        let s = &self.wf_studio;
        if let Some(&(x, y)) = s.positions.get().get(id) {
            let (px, py) = m::focus_pan(x, y, s.viewport_w.get(), s.viewport_h.get(), s.zoom.get());
            s.pan_x.set(px);
            s.pan_y.set(py);
        }
        self.studio_select_node_silent(id);
    }

    pub fn studio_locate_issue(&self, node_id: &str) {
        if node_id.is_empty() {
            return;
        }
        let s = &self.wf_studio;
        s.selected_node.set(node_id.to_string());
        s.selected_edge.set(None);
        self.sync_selected_form();
        if let Some(&(x, y)) = s.positions.get().get(node_id) {
            let (px, py) = m::focus_pan(x, y, s.viewport_w.get(), s.viewport_h.get(), s.zoom.get());
            s.pan_x.set(px);
            s.pan_y.set(py);
        }
    }

    pub fn run_studio_confirmed_pending_action(&self, save_first: bool) {
        let action = self.wf_studio.pending_action.get();
        self.studio_close_modal_core(ModalKind::Discard);
        if action.is_empty() {
            return;
        }
        if save_first {
            let s = &self.wf_studio;
            if s.mode.get() == "template"
                && !s.current_tpl_builtin.get()
                && !s.current_tpl_id.get().is_empty()
            {
                self.save_studio_draft_now(true);
            }
        }
        self.wf_studio.pending_action.set(String::new());
        self.run_studio_action(&action);
    }

    pub fn studio_run_server_preflight_now(&self) {
        self.send_server_preflight_rpc(true);
    }

    fn send_server_preflight_rpc(&self, show_feedback: bool) {
        let s = &self.wf_studio;
        if self.infra.studio_val_inflight.load(Ordering::SeqCst) {
            return;
        }
        self.infra.studio_val_inflight.store(true, Ordering::SeqCst);
        self.infra.studio_val_dirty.store(false, Ordering::SeqCst);
        self.infra
            .studio_last_val_req_ms
            .store(now_ms(), Ordering::SeqCst);
        let doc_epoch = self.infra.studio_doc_epoch.load(Ordering::SeqCst);
        let mode = if s.mode.get() == "instance" {
            "instance"
        } else {
            "template"
        };
        let cwd = if s.mode.get() == "instance" {
            s.instance_cwd.get()
        } else {
            s.launch_cwd.get()
        };
        let verify = if s.mode.get() == "instance" {
            s.instance_verify.get()
        } else {
            Vec::new()
        };
        let spec = self.build_studio_spec_value();
        self.rpc_silent::<Value, _>(
            "workflow.validate",
            json!({ "spec": spec, "mode": mode, "cwd": cwd, "verifyCommands": verify, "hasParentMobile": s.instance_has_mobile.get() }),
            15,
            move |st, res| {
                st.infra.studio_val_inflight.store(false, Ordering::SeqCst);
                if let Ok(v) = res {
                    if let Some(arr) = v.get("detectedCommands").and_then(Value::as_array) {
                        let cmds: Vec<String> = arr.iter().filter_map(Value::as_str).map(|s| s.to_string()).collect();
                        if st.wf_studio.detected_commands.get() != cmds {
                            st.wf_studio.detected_commands.set(cmds);
                            st.studio_recompute_local_validation();
                        }
                    }
                    // Apply server cross-check only if document has not changed since request.
                    if doc_epoch == st.infra.studio_doc_epoch.load(Ordering::SeqCst)
                        && let Ok(parsed) = serde_json::from_value::<WorkflowValidation>(v)
                    {
                        st.wf_studio.validation.set(parsed);
                    }
                    if show_feedback { st.set_notice("服务端预检已完成（含目录验收命令探测）", "ok"); }
                } else if show_feedback {
                    st.set_notice("服务端预检暂不可用（后台版本可能较旧），当前展示本地预检结果", "warn");
                }
            },
        );
    }

    /// Driven every ~110ms from Store::engine_tick.
    pub fn tick_workflow_studio(&self) {
        let s = &self.wf_studio;
        let active = self.active_tab.get() == "workflow_studio" || s.window_open.get();
        if !active {
            return;
        }
        let now = now_ms();

        // 1. Debounced template draft autosave (never touches builtin or unpublished in-memory id).
        let autosave_due = self.infra.studio_autosave_due_ms.load(Ordering::SeqCst);
        if autosave_due > 0 && now >= autosave_due {
            if s.mode.get() == "template"
                && !s.current_tpl_builtin.get()
                && !s.current_tpl_id.get().is_empty()
                && s.draft_dirty.get()
                && self.studio_can_autosave_now()
            {
                self.infra.studio_autosave_due_ms.store(0, Ordering::SeqCst);
                self.save_studio_draft_now(true);
            } else if !s.draft_dirty.get() {
                self.infra.studio_autosave_due_ms.store(0, Ordering::SeqCst);
            }
        }

        // 2. Debounced instance layout save (never bumps graph_version).
        let layout_due = self.infra.studio_layout_due_ms.load(Ordering::SeqCst);
        if layout_due > 0 && now >= layout_due {
            self.infra.studio_layout_due_ms.store(0, Ordering::SeqCst);
            if s.mode.get() == "instance" && !s.instance_task_id.get().is_empty() {
                self.studio_dispatch(StudioEvent::Intent(StudioIntent::SaveLayout), "main");
            } else {
                s.layout_dirty.set(false);
            }
        }

        // 3. Debounced authoritative server preflight cross-check.
        if self.infra.studio_val_dirty.load(Ordering::SeqCst)
            && now.saturating_sub(self.infra.studio_last_val_edit_ms.load(Ordering::SeqCst)) >= 750
            && now.saturating_sub(self.infra.studio_last_val_req_ms.load(Ordering::SeqCst)) >= 1200
        {
            self.send_server_preflight_rpc(false);
        }

        // 4. Periodic instance runtime overlay poll (updates statuses without clobbering local edits).
        if s.mode.get() == "instance"
            && !s.instance_task_id.get().is_empty()
            && now.saturating_sub(self.infra.studio_last_poll_ms.load(Ordering::SeqCst)) >= 2500
        {
            self.infra.studio_last_poll_ms.store(now, Ordering::SeqCst);
            self.studio_refresh_instance_runtime();
            self.refresh_studio_graph_history();
        }
    }
}

impl Store {
    pub fn studio_retry_live_node(&self, node_id: &str, include_downstream: bool) {
        let s = &self.wf_studio;
        let tid = s.instance_task_id.get();
        if tid.is_empty() || s.busy.get() {
            return;
        }
        s.busy.set(true);
        let mut params = json!({
            "taskId": tid,
            "ops": [{ "op": "retryNode", "nodeId": node_id, "includeDownstream": include_downstream }],
            "actor": "desktop-nsh-studio", "reason": "实例画布立即重跑节点",
            "idempotencyKey": format!("studio-live-retry-{}-{}", tid, now_ms()),
        });
        let gv = s.server_graph_version.get();
        if gv > 0 {
            params["expectedGraphVersion"] = json!(gv);
        }
        self.rpc_silent::<Value, _>("workflow.mutate", params, 20, move |st, res| {
            st.wf_studio.busy.set(false);
            match res {
                Ok(_) => {
                    st.set_notice("已提交节点重跑（立即作用于线上实例）", "ok");
                    st.studio_refresh_instance_runtime();
                    st.refresh_studio_graph_history();
                    st.refresh_ledger();
                }
                Err(e) => st.set_notice(format!("重跑失败: {}", e.message), "bad"),
            }
        });
    }

    pub fn studio_cancel_live_node(&self, node_id: &str) {
        let s = &self.wf_studio;
        let tid = s.instance_task_id.get();
        if tid.is_empty() || s.busy.get() {
            return;
        }
        s.busy.set(true);
        let mut params = json!({
            "taskId": tid,
            "ops": [{ "op": "cancelNode", "nodeId": node_id }],
            "actor": "desktop-nsh-studio", "reason": "实例画布立即取消节点（等待人工重跑）",
            "idempotencyKey": format!("studio-live-cancel-{}-{}", tid, now_ms()),
        });
        let gv = s.server_graph_version.get();
        if gv > 0 {
            params["expectedGraphVersion"] = json!(gv);
        }
        self.rpc_silent::<Value, _>("workflow.mutate", params, 20, move |st, res| {
            st.wf_studio.busy.set(false);
            match res {
                Ok(_) => {
                    st.set_notice(
                        "已取消该运行节点（节点进入已取消待恢复态，可随时重跑）",
                        "ok",
                    );
                    st.studio_refresh_instance_runtime();
                    st.refresh_ledger();
                }
                Err(e) => st.set_notice(format!("取消节点失败: {}", e.message), "bad"),
            }
        });
    }

    pub fn studio_save_instance_as_template(&self) {
        let tid = if self.wf_studio.mode.get() == "instance"
            && !self.wf_studio.instance_task_id.get().is_empty()
        {
            self.wf_studio.instance_task_id.get()
        } else {
            self.selected_id.get()
        };
        if tid.is_empty() {
            self.set_notice("请先选择要另存为模板的任务", "warn");
            return;
        }
        self.rpc_silent::<WfGraphResp, _>(
            "workflow.getGraph",
            json!({ "taskId": tid }),
            15,
            move |st, res| match res {
                Ok(g) if g.supported => {
                    let s = &st.wf_studio;
                    let cur_nodes = s.nodes.get();
                    let (nodes, layout, name) = if s.mode.get() == "instance"
                        && s.instance_task_id.get() == tid
                        && !cur_nodes.is_empty()
                    {
                        let pos_map = m::layout_value(
                            &s.positions.get(),
                            &cur_nodes,
                            s.pan_x.get(),
                            s.pan_y.get(),
                            s.zoom.get(),
                        );
                        (
                            cur_nodes,
                            pos_map,
                            format!(
                                "{} 模板",
                                if s.instance_task_title.get().is_empty() {
                                    "自定义工作流".into()
                                } else {
                                    s.instance_task_title.get()
                                }
                            ),
                        )
                    } else {
                        let ns = wf_nodes_to_studio_nodes(&g.nodes);
                        (
                            ns,
                            g.layout.clone(),
                            format!(
                                "工作流模板 {}",
                                crate::timeline::truncate_chars(&g.task_id, 10)
                            ),
                        )
                    };
                    st.load_doc_into_canvas(
                        nodes,
                        &layout,
                        name.clone(),
                        g.max_parallel.max(1).to_string(),
                        true,
                    );
                    let s = &st.wf_studio;
                    s.mode.set("template".into());
                    s.current_tpl_id.set(String::new());
                    s.current_tpl_builtin.set(false);
                    s.current_tpl_head_version.set(0);
                    s.current_tpl_updated_at.set(0);
                    s.published_spec.set(None);
                    s.loaded_from_draft.set(false);
                    s.left_tab.set("templates".into());
                    st.active_tab.set("workflow_studio".to_string());
                    s.baseline_nodes.set(Vec::new());
                    s.baseline_name.set(String::new());
                    st.studio_sync_core_base_from_signals();
                    st.studio_open_save_as_modal();
                }
                Ok(_) => st.set_notice("该任务不是工作流模式，无法另存为工作流模板", "warn"),
                Err(e) => st.set_notice(format!("读取任务图失败: {}", e.message), "bad"),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_parsing_dedups_and_supports_chinese_comma() {
        assert_eq!(
            parse_tags_text(" iOS, 测试，iOS\n交付 "),
            vec!["iOS", "测试", "交付"]
        );
    }

    #[test]
    fn spec_value_parsing_handles_missing_fields() {
        let spec = Some(
            json!({ "name": "X", "maxParallel": 4, "nodes": [{ "id": "a", "title": "A", "kind": "command" }] }),
        );
        let nodes = spec_nodes_from_value(&spec);
        assert_eq!(nodes.len(), 1);
        assert_eq!(spec_name_from_value(&spec, "fb"), "X");
        assert_eq!(spec_max_parallel_str(&spec, "3"), "4");
        let empty = spec_nodes_from_value(&None);
        assert!(empty.is_empty());
    }
}
