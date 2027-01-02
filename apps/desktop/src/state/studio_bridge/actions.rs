use super::StudioTextInput;
use crate::state::Store;
use crate::studio_model as m;
use workstation_desktop_core::{
    BannerKind, DocSnapshot, ModalKind, StudioEvent, StudioIntent, snapshot_from_parts,
    to_domain_node,
};
use workstation_domain::{MergeResolution, WorkflowNodeSpec};

impl Store {
    pub fn studio_on_local_doc_edited(&self, _mark_draft_dirty: bool) {
        let snap = self.studio_snapshot_from_signals();
        self.studio_dispatch(
            StudioEvent::LocalDocEdited {
                snapshot: snap,
                commit_undo: false,
            },
            "main",
        );
    }

    pub fn studio_reset_core_doc_from_signals(&self, preserve_autosave_status: bool) {
        self.bump_studio_topology_and_cards();
        let snap = self.studio_snapshot_from_signals();
        let doc_key = if self.wf_studio.mode.get() == "instance" {
            self.wf_studio.instance_task_id.get()
        } else {
            self.wf_studio.current_tpl_id.get()
        };
        let mode = self.wf_studio.mode.get();
        let win = self.studio_window_hint();
        self.studio_dispatch(
            StudioEvent::DocLoaded {
                snapshot: snap,
                doc_key,
                mode,
            },
            &win,
        );
        let mut c = self.lock_studio_core();
        let vp = self.wf_studio.viewport.get();
        c.pan_x = vp.pan_x;
        c.pan_y = vp.pan_y;
        c.zoom = vp.zoom;
        c.viewport_w = self.wf_studio.viewport_w.get();
        c.viewport_h = self.wf_studio.viewport_h.get();
        if preserve_autosave_status {
            c.autosave_status = self.wf_studio.autosave_status.get();
        }
    }

    pub fn studio_adopt_baseline_from_signals(&self) {
        let snap = self.studio_snapshot_from_signals();
        self.studio_dispatch(
            StudioEvent::DocLoaded {
                snapshot: snap,
                doc_key: self.lock_studio_core().doc_key.clone(),
                mode: self.wf_studio.mode.get(),
            },
            "main",
        );
        let mut c = self.lock_studio_core();
        let vp = self.wf_studio.viewport.get();
        c.pan_x = vp.pan_x;
        c.pan_y = vp.pan_y;
        c.zoom = vp.zoom;
    }

    pub fn studio_on_positions_changed_for_layout(&self) {
        let mut snap = self.studio_snapshot_from_signals();
        let prev_local = { self.lock_studio_core().local.clone() };
        if prev_local.positions == snap.positions {
            return;
        }
        snap.graph_version = prev_local.graph_version;
        self.studio_dispatch(
            StudioEvent::LocalDocEdited {
                snapshot: snap,
                commit_undo: false,
            },
            "main",
        );
        self.studio_dispatch(StudioEvent::Intent(StudioIntent::MarkLayoutDirty), "main");
    }

    pub fn studio_open_modal_core(&self, kind: ModalKind) {
        let win = self.studio_window_hint();
        self.studio_open_modal_in_window(kind, &win);
    }

    pub fn studio_open_modal_in_window(&self, kind: ModalKind, window_id: &str) {
        self.studio_dispatch(
            StudioEvent::Intent(StudioIntent::OpenModal {
                kind,
                owner_window_id: window_id.to_string(),
            }),
            window_id,
        );
    }

    pub fn studio_close_modal_core(&self, kind: ModalKind) {
        let win = self.studio_window_hint();
        self.studio_dispatch(StudioEvent::Intent(StudioIntent::CloseModal { kind }), &win);
    }

    pub fn studio_close_modal_in_window(&self, kind: ModalKind, window_id: &str) {
        let is_owner = self
            .studio_modal_owner_for(kind)
            .map(|o| o == window_id)
            .unwrap_or(true);
        if is_owner {
            self.studio_dispatch(
                StudioEvent::Intent(StudioIntent::CloseModal { kind }),
                window_id,
            );
            if kind == ModalKind::Discard {
                self.wf_studio.pending_action.set(String::new());
            }
        }
    }

    pub fn studio_select_right_tab(&self, tab: &str) {
        if tab == "check" {
            self.flush_studio_local_validation_if_pending();
        }
        self.studio_dispatch(
            StudioEvent::Intent(StudioIntent::SwitchRightTab(tab.to_string())),
            "main",
        );
    }

    pub fn studio_set_left_tab(&self, tab: &str) {
        if self.wf_studio.left_tab.get() != tab {
            self.wf_studio.left_tab.set(tab.to_string());
        }
    }

    pub fn studio_toggle_window_open(&self) {
        let n = !self.wf_studio.window_open.get();
        self.wf_studio.window_open.set(n);
    }

    pub fn studio_dismiss_banner(&self) {
        self.studio_dispatch(StudioEvent::Intent(StudioIntent::DismissBanner), "main");
    }

    pub fn studio_cancel_connect(&self) {
        self.studio_dispatch(StudioEvent::Intent(StudioIntent::CancelConnect), "main");
    }

    pub fn studio_toggle_minimap(&self) {
        self.studio_dispatch(StudioEvent::Intent(StudioIntent::ToggleMinimap), "main");
    }

    pub fn studio_set_studio_viewport(&self, w: f64, h: f64) {
        let need_w = (self.wf_studio.viewport_w.get() - w).abs() > 0.5;
        let need_h = (self.wf_studio.viewport_h.get() - h).abs() > 0.5;
        if w <= 50.0 || h <= 50.0 {
            return;
        }
        if !need_w && !need_h {
            return;
        }
        self.studio_mutate_ui(|c| {
            c.viewport_w = w;
            c.viewport_h = h;
        });
    }

    pub fn studio_minimap_jump_at(&self, local_x: f64, local_y: f64) {
        let z = self.wf_studio.viewport.get().zoom;
        let vw = self.wf_studio.viewport_w.get();
        let vh = self.wf_studio.viewport_h.get();
        let positions = self.wf_studio.positions.get();
        if positions.is_empty() {
            return;
        }
        let (px, py) = workstation_desktop_core::minimap_jump_pan(
            &positions,
            (m::NODE_W, m::NODE_H),
            (local_x, local_y),
            (vw, vh),
            z,
        );
        self.studio_set_viewport_canonical(px, py, z);
    }

    pub fn studio_clear_selected_edge_ui(&self) {
        self.studio_dispatch(StudioEvent::Intent(StudioIntent::DeselectEdge), "main");
    }

    pub fn studio_clear_selected_node_ui(&self) {
        self.flush_studio_local_validation_if_pending();
        self.studio_dispatch(StudioEvent::Intent(StudioIntent::ClearSelectedNode), "main");
        self.sync_selected_form();
    }

    pub fn studio_set_sel_id_draft_input(&self, v: &str) {
        self.wf_studio.sel_id_draft.set(v.to_string());
    }

    pub fn studio_set_text_input(&self, field: StudioTextInput, val: &str) {
        let s = &self.wf_studio;
        match field {
            StudioTextInput::SaveAsCat => s.save_as_cat.set(val.to_string()),
            StudioTextInput::LaunchIso => s.launch_iso.set(val.to_string()),
            StudioTextInput::LaunchAuto => s.launch_auto.set(val.to_string()),
            StudioTextInput::LaunchDriver => s.launch_driver.set(val.to_string()),
            StudioTextInput::LaunchTplChoice => self.launch.launch_tpl_choice.set(val.to_string()),
            _ => {}
        }
    }

    pub fn studio_toggle_form_bool(&self, which: &str) {
        let s = &self.wf_studio;
        match which {
            "save_as_publish" => {
                let n = !s.save_as_publish.get();
                s.save_as_publish.set(n);
            }
            "launch_autostart" => {
                let n = !s.launch_autostart.get();
                s.launch_autostart.set(n);
            }
            "apply_reset_changed_done" => {
                let n = !s.apply_reset_changed_done.get();
                s.apply_reset_changed_done.set(n);
            }
            "apply_reset_downstream" => {
                let n = !s.apply_reset_downstream.get();
                s.apply_reset_downstream.set(n);
            }
            _ => {}
        }
    }

    pub fn studio_pick_composer_tpl(&self, tid: &str) {
        self.launch.launch_tpl_choice.set(tid.to_string());
    }

    pub fn studio_clear_launch_tpl_choice(&self) {
        self.launch.launch_tpl_choice.set(String::new());
    }

    pub fn studio_design_from_composer(&self) {
        self.launch.composer_open.set(false);
        self.studio_open_template_mode();
        let chosen = self.launch.launch_tpl_choice.get();
        if !chosen.is_empty() {
            self.studio_request_open_template(&chosen);
        } else if self.wf_studio.nodes.get().is_empty() {
            self.studio_new_template_now();
        }
        self.set_notice(
            "在编排画布设计完成后，点击右上角「以此图新建任务」即可按自定义 DAG 启动",
            "info",
        );
    }

    pub fn studio_escape_action_in_window(&self, window_id: &str) -> bool {
        let before_modals = {
            let c = self.lock_studio_core();
            c.modals.len()
        };
        let before_discard_open = self.wf_studio.discard_confirm_open.get();
        let before_connect = self.wf_studio.connect_from.get();
        let before_edge = self.wf_studio.selected_edge.get();
        self.studio_set_window_hint(window_id);
        self.studio_dispatch(
            StudioEvent::Intent(StudioIntent::EscapeInWindow {
                window_id: window_id.to_string(),
            }),
            window_id,
        );
        let (after_modals, after_connect, after_edge) = {
            let c = self.lock_studio_core();
            (
                c.modals.len(),
                c.connect_from.clone(),
                c.selected_edge.clone(),
            )
        };
        if before_discard_open && !self.wf_studio.discard_confirm_open.get() {
            self.wf_studio.pending_action.set(String::new());
        }
        before_modals != after_modals
            || before_connect != after_connect
            || before_edge != after_edge
    }

    pub fn studio_shortcut_delete_in_window(&self, window_id: &str) {
        let s = &self.wf_studio;
        if window_id == "main" && self.nav.active_tab.get() != "workflow_studio" {
            return;
        }
        if window_id != "main" && !s.window_open.get() {
            return;
        }
        if self.studio_has_blocking_modal_in_window(window_id) {
            return;
        }
        if !s.connect_from.get().is_empty() {
            return;
        }
        self.studio_set_window_hint(window_id);
        if s.selected_edge.get().is_some() {
            self.studio_delete_selected_edge();
        } else if !s.selected_node.get().is_empty() {
            let sel = s.selected_node.get();
            self.studio_request_remove_node(&sel);
        }
    }

    pub fn studio_rebase_to_latest_server_in_window(&self, window_id: &str) {
        self.studio_set_window_hint(window_id);
        self.studio_dispatch(
            StudioEvent::Intent(StudioIntent::RebaseAndMerge {
                owner_window_id: window_id.to_string(),
            }),
            window_id,
        );
    }

    pub fn studio_resolve_merge(&self, key: &str, resolution: MergeResolution) {
        let win = self.studio_window_hint();
        self.studio_dispatch(
            StudioEvent::Intent(StudioIntent::ResolveMergeConflict {
                key: key.to_string(),
                resolution,
            }),
            &win,
        );
    }

    pub fn studio_open_save_as_in_window(&self, window_id: &str) {
        self.studio_set_window_hint(window_id);
        self.studio_open_save_as_modal();
    }

    pub fn studio_request_publish_in_window(&self, window_id: &str) {
        self.studio_set_window_hint(window_id);
        self.studio_request_publish();
    }

    pub fn studio_open_launch_in_window(&self, window_id: &str) {
        self.studio_set_window_hint(window_id);
        self.studio_open_launch_modal();
    }

    pub fn studio_request_apply_in_window(&self, window_id: &str, start: bool) {
        self.studio_set_window_hint(window_id);
        self.studio_request_apply_instance(start);
    }

    pub fn studio_request_discard_in_window(&self, window_id: &str) {
        self.studio_set_window_hint(window_id);
        self.studio_request_discard_local_edits();
    }

    // ---------- Diff view-model helpers (View calls Store, never domain functions) ----------

    pub fn studio_publish_diff_lines(&self) -> Vec<String> {
        let pub_n = self
            .wf_studio
            .published_spec
            .get()
            .map(|v| crate::state::workflow_studio::spec_nodes_from_value(&Some(v)))
            .unwrap_or_default();
        let base = snapshot_from_parts(
            &pub_n,
            &self.wf_studio.graph_name.get(),
            &self.wf_studio.positions.get(),
            &self.wf_studio.max_parallel.get(),
        );
        let local = self.studio_snapshot_from_signals();
        workstation_desktop_core::diff_summary_and_lines(&base, &local).1
    }

    pub fn studio_publish_diff_summary(&self) -> String {
        let pub_n = self
            .wf_studio
            .published_spec
            .get()
            .map(|v| crate::state::workflow_studio::spec_nodes_from_value(&Some(v)))
            .unwrap_or_default();
        let base = snapshot_from_parts(
            &pub_n,
            &self.wf_studio.graph_name.get(),
            &self.wf_studio.positions.get(),
            &self.wf_studio.max_parallel.get(),
        );
        let local = self.studio_snapshot_from_signals();
        workstation_desktop_core::diff_summary_and_lines(&base, &local).0
    }

    pub fn studio_instance_diff_summary(&self) -> String {
        let s = &self.wf_studio;
        let base = snapshot_from_parts(
            &s.server_nodes_snapshot.get(),
            &s.graph_name.get(),
            &s.positions.get(),
            &s.max_parallel.get(),
        );
        let local = self.studio_snapshot_from_signals();
        workstation_desktop_core::diff_summary_and_lines(&base, &local).0
    }

    pub fn studio_instance_diff_lines(&self) -> Vec<String> {
        let s = &self.wf_studio;
        let base = snapshot_from_parts(
            &s.server_nodes_snapshot.get(),
            &s.graph_name.get(),
            &s.positions.get(),
            &s.max_parallel.get(),
        );
        let local = self.studio_snapshot_from_signals();
        workstation_desktop_core::diff_summary_and_lines(&base, &local).1
    }

    pub fn studio_open_workflow_composer(&self) {
        self.open_composer();
        self.launch.launch_mode.set("workflow".to_string());
    }

    pub fn studio_apply_polled_remote_graph(&self, g: &crate::types::GetGraphResp) {
        let s = &self.wf_studio;
        if s.mode.get() != "instance" || s.instance_task_id.get() != g.task_id {
            return;
        }
        let studio_nodes: Vec<m::StudioNodeSpec> = g
            .nodes
            .iter()
            .map(m::studio_node_from_workflow_node)
            .collect();
        let domain_nodes: Vec<WorkflowNodeSpec> = studio_nodes.iter().map(to_domain_node).collect();
        let vp = s.viewport.get();
        let merged_pos = m::positions_from_layout(
            &studio_nodes,
            &m::layout_value(
                &s.positions.get(),
                &studio_nodes,
                vp.pan_x,
                vp.pan_y,
                vp.zoom,
            ),
        );
        let mp = if g.max_parallel > 0 {
            g.max_parallel
        } else {
            3
        };
        let gname = if g.name.trim().is_empty() {
            s.graph_name.get()
        } else {
            g.name.clone()
        };
        let remote = DocSnapshot {
            nodes: domain_nodes,
            positions: merged_pos,
            name: gname,
            max_parallel: Some(mp),
            graph_version: g.graph_version.max(1),
            updated_at: s.current_tpl_updated_at.get(),
        };
        s.server_graph_version.set(g.graph_version);
        self.studio_dispatch(StudioEvent::RemoteInstancePolled { remote }, "main");
    }

    pub fn studio_set_banner_info(&self, text: String) {
        if text.is_empty() {
            self.studio_dispatch(
                StudioEvent::BannerRaised {
                    kind: BannerKind::LegacyInfo(String::new()),
                    text,
                },
                "main",
            );
        } else {
            self.studio_dispatch(
                StudioEvent::BannerRaised {
                    kind: BannerKind::LegacyInfo(text.clone()),
                    text,
                },
                "main",
            );
        }
    }

    pub fn studio_set_banner_typed(&self, kind: BannerKind, text: String) {
        self.studio_dispatch(StudioEvent::BannerRaised { kind, text }, "main");
    }

    pub fn studio_clear_core_banner_only(&self) {
        let mut c = self.lock_studio_core();
        c.banner = None;
        c.draft_conflict = None;
        drop(c);
        self.wf_studio.banner.set(String::new());
        self.wf_studio.banner_kind.set(String::new());
    }

    pub fn studio_note_published_baseline(&self) {
        self.studio_sync_core_base_from_signals();
        self.wf_studio.loaded_from_draft.set(false);
    }

    pub fn studio_sync_core_base_from_signals(&self) {
        let s = &self.wf_studio;
        let base_nodes: Vec<workstation_domain::WorkflowNodeSpec> =
            s.baseline_nodes.get().iter().map(to_domain_node).collect();
        let mp = s
            .baseline_max_parallel
            .get()
            .trim()
            .parse::<usize>()
            .ok()
            .or(Some(3));
        let snap = DocSnapshot {
            nodes: base_nodes,
            positions: s.positions.get(),
            name: s.baseline_name.get(),
            max_parallel: mp,
            graph_version: s.base_graph_version.get().max(1),
            updated_at: s.current_tpl_updated_at.get(),
        };
        let mut c = self.lock_studio_core();
        c.base.nodes = snap.nodes;
        c.base.name = snap.name;
        c.base.max_parallel = snap.max_parallel;
        c.base.positions = snap.positions.clone();
        c.base.updated_at = snap.updated_at;
        if s.mode.get() != "instance" {
            c.base.graph_version = snap.graph_version;
        }
        drop(c);
        let (dd, gd) = {
            let c = self.lock_studio_core();
            (c.draft_dirty(), c.graph_dirty())
        };
        self.wf_studio.draft_dirty.set(dd);
        self.wf_studio.graph_dirty.set(gd);
    }

    pub fn studio_mark_loaded_from_draft_after_save(&self) {
        self.wf_studio.loaded_from_draft.set(true);
    }
}
