use super::StudioSnapshot;
use crate::state::*;
use crate::studio_model as m;
use workstation_desktop_core::ModalKind;

impl Store {
    pub(super) fn snapshot_studio_doc(&self) -> StudioSnapshot {
        let s = &self.wf_studio;
        StudioSnapshot {
            nodes: s.nodes.get(),
            positions: s.positions.get(),
            name: s.graph_name.get(),
            max_parallel: s.max_parallel.get(),
        }
    }

    pub(super) fn clear_studio_history(&self) {
        {
            let mut h = self.infra.studio_history.lock().unwrap();
            h.undo.clear();
            h.redo.clear();
        }
        *self.infra.studio_coalesce.lock().unwrap() = (String::new(), 0);
        self.wf_studio.undo_epoch.update(|n| *n += 1);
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

    pub(super) fn apply_studio_snapshot(&self, snap: StudioSnapshot) {
        let s = &self.wf_studio;
        s.nodes.set(snap.nodes.clone());
        s.positions.set(snap.positions);
        s.graph_name.set(snap.name);
        s.max_parallel.set(snap.max_parallel);
        let clear_sel_node = !s.selected_node.get().is_empty()
            && !m::node_exists(&snap.nodes, &s.selected_node.get());
        let clear_sel_edge = s.selected_edge.get().is_some_and(|(f, t)| {
            !snap
                .nodes
                .iter()
                .any(|n| n.id == t && n.depends_on.contains(&f))
        });
        if clear_sel_node || clear_sel_edge {
            self.studio_mutate_ui(|c| {
                if clear_sel_node {
                    c.selected_node.clear();
                }
                if clear_sel_edge {
                    c.selected_edge = None;
                }
            });
        }
        self.sync_selected_form();
        self.after_studio_doc_change(false);
    }

    pub(super) fn recompute_studio_dirty(&self) {
        let s = &self.wf_studio;
        let nodes = s.nodes.get();
        let base = s.baseline_nodes.get();
        let dirty = nodes != base
            || s.graph_name.get() != s.baseline_name.get()
            || s.max_parallel.get() != s.baseline_max_parallel.get();
        s.graph_dirty.set(dirty);
    }

    pub(crate) fn bump_studio_topology_and_cards(&self) {
        self.wf_studio
            .topology_epoch
            .update(|e| *e = e.wrapping_add(1));
        self.wf_studio
            .card_render_epoch
            .update(|e| *e = e.wrapping_add(1));
    }

    pub(crate) fn bump_studio_cards_only(&self) {
        self.wf_studio
            .card_render_epoch
            .update(|e| *e = e.wrapping_add(1));
    }

    pub(crate) fn set_studio_validation(&self, v: WorkflowValidation) {
        let mut err_ids: Vec<String> = v.errors.iter().filter_map(|e| e.node_id.clone()).collect();
        err_ids.sort();
        err_ids.dedup();
        let mut warn_ids: Vec<String> = v
            .warnings
            .iter()
            .filter_map(|w| w.node_id.clone())
            .collect();
        warn_ids.sort();
        warn_ids.dedup();
        let next_badges = (err_ids, warn_ids);
        if self.wf_studio.validation_badges.get_untracked() != next_badges {
            self.wf_studio.validation_badges.set(next_badges);
        }
        if self.wf_studio.validation.get_untracked() != v {
            self.wf_studio.validation.set(v);
        }
    }

    pub fn flush_studio_local_validation_if_pending(&self) {
        if self.infra.studio_local_val_due_ms.swap(0, Ordering::SeqCst) > 0 {
            self.studio_recompute_local_validation();
        }
    }

    pub fn studio_recompute_local_validation(&self) {
        self.infra
            .studio_local_val_due_ms
            .store(0, Ordering::SeqCst);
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
        self.set_studio_validation(v);
    }

    pub(super) fn after_studio_field_edit(
        &self,
        mark_draft_dirty: bool,
        affects_canvas_card: bool,
    ) {
        if affects_canvas_card {
            self.bump_studio_cards_only();
        }
        self.studio_on_local_doc_edited(mark_draft_dirty);
        let now = now_ms();
        self.infra
            .studio_local_val_due_ms
            .store(now + 250, Ordering::SeqCst);
        self.infra.studio_doc_epoch.fetch_add(1, Ordering::SeqCst);
        self.infra.studio_val_dirty.store(true, Ordering::SeqCst);
        self.infra
            .studio_last_val_edit_ms
            .store(now, Ordering::SeqCst);
        if mark_draft_dirty {
            let s = &self.wf_studio;
            if s.mode.get() == "template"
                && !s.current_tpl_builtin.get()
                && !s.current_tpl_id.get().is_empty()
            {
                self.infra
                    .studio_autosave_due_ms
                    .store(now + 1200, Ordering::SeqCst);
                s.autosave_status.set("正在编辑…将自动保存草稿".into());
            }
        }
    }

    pub(super) fn after_studio_doc_change(&self, mark_draft_dirty: bool) {
        self.bump_studio_topology_and_cards();
        self.studio_on_local_doc_edited(mark_draft_dirty);
        self.studio_recompute_local_validation();
        let now = now_ms();
        self.infra.studio_doc_epoch.fetch_add(1, Ordering::SeqCst);
        self.infra.studio_val_dirty.store(true, Ordering::SeqCst);
        self.infra
            .studio_last_val_edit_ms
            .store(now, Ordering::SeqCst);
        if mark_draft_dirty {
            let s = &self.wf_studio;
            if s.mode.get() == "template"
                && !s.current_tpl_builtin.get()
                && !s.current_tpl_id.get().is_empty()
            {
                self.infra
                    .studio_autosave_due_ms
                    .store(now + 1200, Ordering::SeqCst);
                s.autosave_status.set("正在编辑…将自动保存草稿".into());
            }
        }
    }

    pub(super) fn schedule_studio_layout_save(&self) {
        self.infra
            .studio_layout_due_ms
            .store(now_ms() + 1400, Ordering::SeqCst);
        self.wf_studio.layout_dirty.set(true);
        self.studio_on_positions_changed_for_layout();
    }

    pub(super) fn load_doc_into_canvas(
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
        self.bump_studio_topology_and_cards();
        s.positions.set(pos);
        s.graph_name.set(name.clone());
        s.current_tpl_name.set(name.clone());
        s.max_parallel.set(max_parallel.clone());
        if mark_baseline {
            s.baseline_nodes.set(nodes);
            s.baseline_name.set(name);
            s.baseline_max_parallel.set(max_parallel);
        }
        self.studio_mutate_ui(|c| {
            c.pan_x = px;
            c.pan_y = py;
            c.zoom = z;
            c.selected_node.clear();
            c.selected_edge = None;
            c.connect_from.clear();
        });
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
        self.studio_set_viewport_canonical(px, py, z);
        s.layout_dirty.set(true);
        self.schedule_studio_layout_save();
    }

    pub(super) fn format_studio_coord(v: f64) -> String {
        if (v - v.round()).abs() < 1e-3 {
            format!("{}", v.round() as i64)
        } else {
            format!("{:.1}", v)
        }
    }

    pub(super) fn sync_selected_pos_inputs(&self) {
        let s = &self.wf_studio;
        let id = s.selected_node.get();
        if id.is_empty() {
            s.sel_pos_x.set(String::new());
            s.sel_pos_y.set(String::new());
            return;
        }
        if let Some(&(x, y)) = s.positions.get().get(&id) {
            s.sel_pos_x.set(Self::format_studio_coord(x));
            s.sel_pos_y.set(Self::format_studio_coord(y));
        } else {
            s.sel_pos_x.set(String::new());
            s.sel_pos_y.set(String::new());
        }
    }

    pub fn sync_selected_form(&self) {
        let s = &self.wf_studio;
        let id = s.selected_node.get();
        let node = s.nodes.get().into_iter().find(|n| n.id == id);
        let Some(n) = node else {
            s.sel_id_draft.set(String::new());
            s.sel_title.set(String::new());
            s.sel_pos_x.set(String::new());
            s.sel_pos_y.set(String::new());
            return;
        };
        s.sel_id_draft.set(n.id.clone());
        s.sel_title.set(n.title.clone());
        self.sync_selected_pos_inputs();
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

    pub(super) fn has_studio_unsaved_work(&self) -> bool {
        let s = &self.wf_studio;
        s.graph_dirty.get() || s.draft_dirty.get()
    }

    pub(super) fn run_guarded_studio_action(&self, action: &str) {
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
                self.nav.selected_id.get()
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
        self.nav.active_tab.set("workflow_studio".to_string());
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
        self.nav.active_tab.set("workflow_studio".to_string());
        self.refresh_studio_templates();
        self.run_guarded_studio_action(&format!("open_instance:{}", task_id));
    }

    pub fn studio_open_instance_current(&self) {
        let tid = self.nav.selected_id.get();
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
}
