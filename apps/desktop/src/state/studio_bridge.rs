use super::workflow_studio::StudioViewport;
use super::{Store, now_ms};
use crate::studio_model as m;

use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::MutexGuard;
use std::sync::atomic::Ordering;
use workstation_desktop_core::{
    ApplyAckOk, BannerKind, DocSnapshot, DraftAckOk, Effect, ModalKind, StudioEvent, StudioIntent,
    StudioSessionState, WireFailure, build_merge_rows, spec_value_from_snapshot, studio_nodes_vec,
    to_view_model,
};
pub use workstation_desktop_core::{StudioMergeRowVm, from_domain_node, to_domain_node};
use workstation_domain::{MergeResolution, WorkflowNodeSpec};

struct ApplyEffectArgs<'a> {
    request_id: u64,
    task_id: String,
    snap: DocSnapshot,
    start: bool,
    opts: workstation_domain::planner::ApplySpecOptions,
    expected_graph_version: i64,
    window_id: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudioTextInput {
    TplSearch,
    LeftTab,
    SelIdDraft,
    SaveAsCat,
    LaunchIso,
    LaunchAuto,
    LaunchDriver,
    LaunchTplChoice,
}

#[derive(Clone, Debug)]
pub struct StudioUiPatch {
    pub right_tab: String,
    pub selected_node: String,
    pub selected_edge: Option<(String, String)>,
    pub connect_from: String,
    pub viewport: StudioViewport,
    pub viewport_w: f64,
    pub viewport_h: f64,
    pub minimap_open: bool,
}

impl StudioUiPatch {
    fn from_core(c: &StudioSessionState) -> Self {
        Self {
            right_tab: c.right_tab.clone(),
            selected_node: c.selected_node.clone(),
            selected_edge: c.selected_edge.clone(),
            connect_from: c.connect_from.clone(),
            viewport: StudioViewport {
                pan_x: c.pan_x,
                pan_y: c.pan_y,
                zoom: c.zoom,
            },
            viewport_w: c.viewport_w,
            viewport_h: c.viewport_h,
            minimap_open: c.minimap_open,
        }
    }
}

pub struct StudioSyncPatch {
    pub effects: Vec<Effect>,
    pub vm: workstation_desktop_core::StudioViewModel,
    pub base_nodes: Option<Vec<WorkflowNodeSpec>>,
    pub base_name: String,
    pub base_max_parallel: Option<usize>,
    pub base_graph_version: i64,
    pub base_updated_at: i64,
    pub local_doc: Option<DocSnapshot>,
    pub remote_nodes: Option<Vec<WorkflowNodeSpec>>,
    pub modals: std::collections::BTreeMap<ModalKind, workstation_desktop_core::ModalRecord>,
    pub modals_changed: bool,
    pub conflict_rows: Vec<StudioMergeRowVm>,
    pub ui: StudioUiPatch,
    pub saving_any: bool,
}

impl Store {
    fn lock_studio_core(&self) -> MutexGuard<'_, StudioSessionState> {
        match self.wf_studio.studio_core.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    pub(super) fn studio_apply_ui_patch(&self, ui: &StudioUiPatch) -> bool {
        let s = &self.wf_studio;
        if s.right_tab.get() != ui.right_tab {
            s.right_tab.set(ui.right_tab.clone());
        }
        let mut sel_changed = false;
        if s.selected_node.get() != ui.selected_node {
            s.selected_node.set(ui.selected_node.clone());
            sel_changed = true;
        }
        if s.selected_edge.get() != ui.selected_edge {
            s.selected_edge.set(ui.selected_edge.clone());
            sel_changed = true;
        }
        if s.connect_from.get() != ui.connect_from {
            s.connect_from.set(ui.connect_from.clone());
        }
        let cur_vp = s.viewport.get();
        if (cur_vp.pan_x - ui.viewport.pan_x).abs() > 1e-6
            || (cur_vp.pan_y - ui.viewport.pan_y).abs() > 1e-6
            || (cur_vp.zoom - ui.viewport.zoom).abs() > 1e-6
        {
            s.viewport.set(ui.viewport);
        }
        if (s.viewport_w.get() - ui.viewport_w).abs() > 0.5 {
            s.viewport_w.set(ui.viewport_w);
        }
        if (s.viewport_h.get() - ui.viewport_h).abs() > 0.5 {
            s.viewport_h.set(ui.viewport_h);
        }
        if s.minimap_open.get() != ui.minimap_open {
            s.minimap_open.set(ui.minimap_open);
        }
        sel_changed
    }

    pub(super) fn studio_mutate_ui(&self, f: impl FnOnce(&mut StudioSessionState)) -> bool {
        let ui = {
            let mut c = self.lock_studio_core();
            f(&mut c);
            StudioUiPatch::from_core(&c)
        };
        self.studio_apply_ui_patch(&ui)
    }

    pub(super) fn studio_set_viewport_canonical(&self, pan_x: f64, pan_y: f64, zoom: f64) {
        self.studio_mutate_ui(|c| {
            c.pan_x = pan_x;
            c.pan_y = pan_y;
            c.zoom = zoom;
        });
    }

    pub fn studio_snapshot_from_signals(&self) -> DocSnapshot {
        let s = &self.wf_studio;
        let nodes: Vec<WorkflowNodeSpec> = s.nodes.get().iter().map(to_domain_node).collect();
        let positions = s.positions.get();
        let mp = s
            .max_parallel
            .get()
            .trim()
            .parse::<usize>()
            .ok()
            .or(Some(3));
        let gv = s.base_graph_version.get().max(1);
        DocSnapshot {
            nodes,
            positions,
            name: s.graph_name.get(),
            max_parallel: mp,
            graph_version: gv,
            updated_at: s.current_tpl_updated_at.get(),
        }
    }

    pub fn studio_can_autosave_now(&self) -> bool {
        let c = self.lock_studio_core();
        c.can_autosave_draft() && c.draft_inflight.is_empty()
    }

    pub fn studio_window_hint(&self) -> String {
        let h = self.wf_studio.window_hint.get();
        if h.is_empty() { "main".to_string() } else { h }
    }

    pub fn studio_set_window_hint(&self, window_id: &str) {
        let w = if window_id.is_empty() {
            "main"
        } else {
            window_id
        };
        if self.wf_studio.window_hint.get() != w {
            self.wf_studio.window_hint.set(w.to_string());
        }
    }

    pub fn studio_is_modal_open_for(&self, kind: ModalKind, window_id: &str) -> bool {
        let _ = self.wf_studio.modal_owner_epoch.get();
        let c = self.lock_studio_core();
        c.is_modal_open_in_window(kind, window_id)
    }

    pub fn studio_has_blocking_modal_in_window(&self, window_id: &str) -> bool {
        let c = self.lock_studio_core();
        c.has_blocking_modal_in_window(window_id)
    }

    pub fn studio_modal_owner_for(&self, kind: ModalKind) -> Option<String> {
        let c = self.lock_studio_core();
        c.modals.get(&kind).map(|r| r.owner_window_id.clone())
    }

    pub fn studio_merge_conflict_rows(&self) -> Vec<StudioMergeRowVm> {
        self.wf_studio.merge_conflict_rows.get()
    }

    pub fn studio_banner_kind_is(&self, kind: &str) -> bool {
        self.wf_studio.banner_kind.get() == kind
    }

    pub fn studio_dispatch(&self, ev: StudioEvent, window_id: &str) {
        if let StudioEvent::LocalDocEdited { .. } = &ev {
            let (
                draft_dirty,
                graph_dirty,
                layout_dirty,
                draft_saving,
                banner_text,
                banner_kind_code,
                autosave_status,
            ) = {
                let mut c = self.lock_studio_core();
                let _ = workstation_desktop_core::reduce(&mut c, ev);
                (
                    c.draft_dirty(),
                    c.graph_dirty(),
                    c.layout_needs_save(),
                    c.draft_saving(),
                    c.banner_text(),
                    c.banner_kind_code(),
                    c.autosave_status.clone(),
                )
            };
            let s = &self.wf_studio;
            if s.draft_dirty.get_untracked() != draft_dirty {
                s.draft_dirty.set(draft_dirty);
            }
            if s.graph_dirty.get_untracked() != graph_dirty {
                s.graph_dirty.set(graph_dirty);
            }
            if s.layout_dirty.get_untracked() != layout_dirty {
                s.layout_dirty.set(layout_dirty);
            }
            if s.banner.get_untracked() != banner_text {
                s.banner.set(banner_text);
            }
            if s.banner_kind.get_untracked() != banner_kind_code {
                s.banner_kind.set(banner_kind_code.to_string());
            }
            if !autosave_status.is_empty() && s.autosave_status.get_untracked() != autosave_status {
                s.autosave_status.set(autosave_status);
            }
            if !draft_dirty
                && s.mode.get_untracked() == "template"
                && !draft_saving
                && self.infra.studio_autosave_due_ms.load(Ordering::SeqCst) != 0
            {
                self.infra.studio_autosave_due_ms.store(0, Ordering::SeqCst);
            }
            return;
        }
        let is_intent = matches!(ev, StudioEvent::Intent(_));
        let sync_canvas = matches!(
            &ev,
            StudioEvent::ApplyCompleted { result: Ok(_), .. }
                | StudioEvent::RemoteGraphFetched { .. }
                | StudioEvent::RemoteInstancePolled { .. }
                | StudioEvent::Intent(StudioIntent::ResolveMergeConflict { .. })
        );
        let is_save_or_apply_ack = matches!(
            ev,
            StudioEvent::DraftSaveAck { .. }
                | StudioEvent::ApplyCompleted { .. }
                | StudioEvent::LayoutSaveAck { .. }
        );
        let is_draft_or_apply_send_intent = matches!(
            ev,
            StudioEvent::Intent(StudioIntent::SaveDraft { .. })
                | StudioEvent::Intent(StudioIntent::Apply { .. })
        );
        let needs_local_snap = matches!(
            ev,
            StudioEvent::Intent(
                StudioIntent::MarkLayoutDirty
                    | StudioIntent::SaveDraft { .. }
                    | StudioIntent::SaveLayout
                    | StudioIntent::Apply { .. }
            )
        );
        let force_sync_base_remote = matches!(ev, StudioEvent::DocLoaded { .. });

        let local_snap_for_ui = if needs_local_snap {
            Some(self.studio_snapshot_from_signals())
        } else {
            None
        };

        let patch = {
            let mut c = self.lock_studio_core();
            if let Some(mut s) = local_snap_for_ui {
                s.graph_version = c.base.graph_version;
                if !c.local.content_eq(&s) {
                    c.local_revision += 1;
                    c.local = s;
                }
            }
            let prev_base_nodes = if force_sync_base_remote {
                None
            } else {
                Some(c.base.nodes.clone())
            };
            let prev_remote_nodes = if force_sync_base_remote {
                None
            } else {
                Some(c.remote.nodes.clone())
            };
            let prev_modals = c.modals.clone();
            let effects = workstation_desktop_core::reduce(&mut c, ev);
            let vm = to_view_model(&c);
            let conflict_rows = build_merge_rows(&c);
            let base_nodes = if force_sync_base_remote
                || prev_base_nodes
                    .as_ref()
                    .map(|p| *p != c.base.nodes)
                    .unwrap_or(true)
            {
                Some(c.base.nodes.clone())
            } else {
                None
            };
            let remote_nodes = if force_sync_base_remote
                || prev_remote_nodes
                    .as_ref()
                    .map(|p| *p != c.remote.nodes)
                    .unwrap_or(true)
            {
                Some(c.remote.nodes.clone())
            } else {
                None
            };
            let modals_changed = c.modals != prev_modals;
            let local_doc = if sync_canvas {
                Some(c.local.clone())
            } else {
                None
            };
            StudioSyncPatch {
                effects,
                vm,
                base_nodes,
                base_name: c.base.name.clone(),
                base_max_parallel: c.base.max_parallel,
                base_graph_version: c.base.graph_version,
                base_updated_at: c.base.updated_at,
                local_doc,
                remote_nodes,
                modals: c.modals.clone(),
                modals_changed,
                conflict_rows,
                ui: StudioUiPatch::from_core(&c),
                saving_any: c_saving_any(&c),
            }
        };

        let effects = self.apply_studio_sync_patch(
            patch,
            is_intent,
            is_save_or_apply_ack,
            is_draft_or_apply_send_intent,
        );
        self.studio_exec_effects(effects, window_id);
    }

    fn apply_studio_sync_patch(
        &self,
        patch: StudioSyncPatch,
        is_intent: bool,
        is_save_or_apply_ack: bool,
        is_draft_or_apply_send_intent: bool,
    ) -> Vec<Effect> {
        let s = &self.wf_studio;
        let push_undo = patch
            .effects
            .iter()
            .any(|e| matches!(e, Effect::PushUndoSnapshot));
        if push_undo {
            self.push_studio_undo("");
        }

        if s.draft_dirty.get() != patch.vm.draft_dirty {
            s.draft_dirty.set(patch.vm.draft_dirty);
        }
        if s.graph_dirty.get() != patch.vm.graph_dirty {
            s.graph_dirty.set(patch.vm.graph_dirty);
        }
        if s.layout_dirty.get() != patch.vm.layout_dirty {
            s.layout_dirty.set(patch.vm.layout_dirty);
        }
        if s.banner.get() != patch.vm.banner_text {
            s.banner.set(patch.vm.banner_text);
        }
        if s.banner_kind.get() != patch.vm.banner_kind_code {
            s.banner_kind.set(patch.vm.banner_kind_code.to_string());
        }
        if !patch.vm.autosave_status.is_empty()
            && s.autosave_status.get() != patch.vm.autosave_status
        {
            s.autosave_status.set(patch.vm.autosave_status);
        }
        if !patch.vm.draft_dirty
            && s.mode.get() == "template"
            && !patch.vm.draft_saving
            && self.infra.studio_autosave_due_ms.load(Ordering::SeqCst) != 0
        {
            // Keep any future user edit scheduling intact; clear stale pending autosave when clean.
            self.infra.studio_autosave_due_ms.store(0, Ordering::SeqCst);
        }

        if let Some(base_nodes) = patch.base_nodes {
            let next_base_nodes: Vec<m::StudioNodeSpec> =
                base_nodes.iter().map(from_domain_node).collect();
            if s.baseline_nodes.get() != next_base_nodes {
                s.baseline_nodes.set(next_base_nodes);
            }
        }
        if s.baseline_name.get() != patch.base_name {
            s.baseline_name.set(patch.base_name);
        }
        let base_mp = patch.base_max_parallel.unwrap_or(3).to_string();
        if s.baseline_max_parallel.get() != base_mp {
            s.baseline_max_parallel.set(base_mp);
        }
        if patch.base_graph_version > 0 && s.base_graph_version.get() != patch.base_graph_version {
            s.base_graph_version.set(patch.base_graph_version);
        }
        if patch.base_updated_at > 0 && s.current_tpl_updated_at.get() != patch.base_updated_at {
            s.current_tpl_updated_at.set(patch.base_updated_at);
        }
        if s.mode.get() == "instance"
            && let Some(remote_nodes) = patch.remote_nodes
        {
            let next_remote_studio: Vec<m::StudioNodeSpec> =
                remote_nodes.iter().map(from_domain_node).collect();
            if s.server_nodes_snapshot.get() != next_remote_studio {
                s.server_nodes_snapshot.set(next_remote_studio);
            }
        }

        if let Some(local) = patch.local_doc {
            let next_local_nodes: Vec<m::StudioNodeSpec> =
                local.nodes.iter().map(from_domain_node).collect();
            let mut nodes_changed = false;
            if s.nodes.get() != next_local_nodes {
                s.nodes.set(next_local_nodes);
                self.bump_studio_topology_and_cards();
                nodes_changed = true;
            }
            if s.positions.get() != local.positions {
                s.positions.set(local.positions.clone());
            }
            if s.graph_name.get() != local.name {
                s.graph_name.set(local.name.clone());
            }
            let local_mp = local.max_parallel.unwrap_or(3).to_string();
            if s.max_parallel.get() != local_mp {
                s.max_parallel.set(local_mp);
            }
            if nodes_changed {
                self.studio_recompute_local_validation();
            }
        }

        let set_modal_sig = |sig: &nsh_core::prelude::Signal<bool>, on: bool| {
            if sig.get() != on {
                sig.set(on);
            }
        };
        set_modal_sig(
            &s.save_as_open,
            patch.modals.contains_key(&ModalKind::SaveAs),
        );
        set_modal_sig(
            &s.publish_open,
            patch.modals.contains_key(&ModalKind::Publish),
        );
        set_modal_sig(
            &s.launch_open,
            patch.modals.contains_key(&ModalKind::Launch),
        );
        set_modal_sig(
            &s.apply_confirm_open,
            patch.modals.contains_key(&ModalKind::ApplyConfirm),
        );
        set_modal_sig(
            &s.remove_node_open,
            patch.modals.contains_key(&ModalKind::RemoveNode),
        );
        set_modal_sig(
            &s.cancel_node_open,
            patch.modals.contains_key(&ModalKind::CancelLiveNode),
        );
        set_modal_sig(
            &s.discard_confirm_open,
            patch.modals.contains_key(&ModalKind::Discard),
        );

        if patch.modals_changed {
            s.modal_owner_epoch.update(|n| *n = n.wrapping_add(1));
        }
        if s.merge_conflict_rows.get() != patch.conflict_rows {
            s.merge_conflict_rows.set(patch.conflict_rows);
        }

        if is_intent && self.studio_apply_ui_patch(&patch.ui) {
            self.sync_selected_form();
            self.studio_recompute_local_validation();
        }

        if is_save_or_apply_ack {
            s.busy.set(patch.saving_any);
        } else if is_draft_or_apply_send_intent {
            // Effect executor below sets busy when actually launching RPC.
        }

        patch.effects
    }

    fn studio_exec_effects(&self, effects: Vec<Effect>, window_id: &str) {
        for eff in effects {
            match eff {
                Effect::PushUndoSnapshot => {}
                Effect::ScheduleAutosave { after_ms } => {
                    let now = now_ms();
                    self.infra
                        .studio_autosave_due_ms
                        .store(now + after_ms.max(0) as u64, Ordering::SeqCst);
                }
                Effect::ScheduleLayoutSave { after_ms } => {
                    let now = now_ms();
                    self.infra
                        .studio_layout_due_ms
                        .store(now + after_ms.max(0) as u64, Ordering::SeqCst);
                }
                Effect::ShowNotice { text, tone } => {
                    self.set_notice(text, &tone);
                }
                Effect::RefreshTemplates => {
                    self.refresh_studio_templates();
                }
                Effect::RefreshInstanceRuntime => {
                    self.studio_refresh_instance_runtime();
                }
                Effect::RefreshInstanceAfterApply {
                    start,
                    graph_version,
                    noop,
                } => {
                    if noop {
                        self.set_notice("画布与线上图一致，无图版本变更", "info");
                        self.studio_refresh_instance_runtime();
                    } else {
                        self.studio_refresh_instance_runtime();
                        self.refresh_studio_graph_history();
                        self.refresh_ledger();
                        self.refresh_overview();
                        self.set_notice(
                            if start {
                                format!(
                                    "已原子应用到任务实例（图 v{}），待执行节点自动进入调度",
                                    graph_version
                                )
                            } else {
                                format!(
                                    "图定义已保存到任务（图 v{}），未自动唤醒暂停/终态任务",
                                    graph_version
                                )
                            },
                            "ok",
                        );
                    }
                }
                Effect::SaveDraftRpc {
                    request_id,
                    sent_snapshot,
                    force,
                    silent,
                    expected_updated_at,
                    ..
                } => {
                    self.studio_run_draft_save_effect(
                        request_id,
                        sent_snapshot,
                        force,
                        silent,
                        expected_updated_at,
                        window_id,
                    );
                }
                Effect::LayoutSaveRpc {
                    request_id,
                    sent_snapshot,
                    ..
                } => {
                    self.studio_run_layout_save_effect(request_id, sent_snapshot, window_id);
                }
                Effect::ApplySpecRpc {
                    request_id,
                    task_id,
                    sent_snapshot,
                    start,
                    opts,
                    expected_graph_version,
                    ..
                } => {
                    self.studio_run_apply_effect(ApplyEffectArgs {
                        request_id,
                        task_id,
                        snap: sent_snapshot,
                        start,
                        opts,
                        expected_graph_version,
                        window_id,
                    });
                }
                Effect::FetchRemoteGraph {
                    task_id,
                    owner_window_id,
                    ..
                } => {
                    self.studio_run_fetch_remote_for_merge(task_id, owner_window_id, window_id);
                }
            }
        }
    }

    fn studio_run_draft_save_effect(
        &self,
        request_id: u64,
        snap: DocSnapshot,
        force: bool,
        _silent: bool,
        expected_updated_at: i64,
        window_id: &str,
    ) {
        let s = &self.wf_studio;
        let id = s.current_tpl_id.get();
        if id.is_empty() || s.current_tpl_builtin.get() {
            let win = window_id.to_string();
            self.studio_dispatch(
                StudioEvent::DraftSaveAck {
                    request_id,
                    result: Err(WireFailure::new("ABORTED", "模板未打开，已取消草稿保存")),
                },
                &win,
            );
            return;
        }
        let fallback_name = s.current_tpl_name.get();
        let vp = s.viewport.get();
        let mut params = json!({
            "id": id,
            "spec": spec_value_from_snapshot(&snap, &fallback_name),
            "layout": m::layout_value(&snap.positions, &studio_nodes_vec(&snap), vp.pan_x, vp.pan_y, vp.zoom),
            "name": s.current_tpl_name.get(),
            "description": s.current_tpl_desc.get(),
            "category": s.current_tpl_category.get(),
            "tags": super::workflow_studio::parse_tags_text(&s.current_tpl_tags.get()),
            "force": force,
        });
        let upd = if expected_updated_at > 0 {
            expected_updated_at
        } else {
            s.current_tpl_updated_at.get()
        };
        if upd > 0 && !force {
            params["expectedUpdatedAt"] = json!(upd);
        }
        s.busy.set(true);
        let win = window_id.to_string();
        self.rpc_silent::<Value, _>("workflow.saveDraft", params, 20, move |st, res| {
            let result = match res {
                Ok(v) => {
                    let saved_at = v
                        .get("updatedAt")
                        .and_then(Value::as_i64)
                        .unwrap_or_else(|| now_ms() as i64);
                    Ok(DraftAckOk {
                        updated_at: saved_at,
                    })
                }
                Err(e) => Err(WireFailure::new(e.code, e.message)
                    .with_details(Some(*e.details).filter(|d| !d.is_null()))),
            };
            let ok_draft = result.is_ok();
            st.studio_dispatch(StudioEvent::DraftSaveAck { request_id, result }, &win);
            if ok_draft {
                st.wf_studio.loaded_from_draft.set(true);
            }
        });
    }

    fn studio_run_layout_save_effect(&self, request_id: u64, snap: DocSnapshot, window_id: &str) {
        let s = &self.wf_studio;
        let tid = self.lock_studio_core().doc_key.clone();
        let tid = if tid.is_empty() {
            s.instance_task_id.get()
        } else {
            tid
        };
        if tid.is_empty() {
            self.studio_dispatch(
                StudioEvent::LayoutSaveAck {
                    request_id,
                    ok: false,
                },
                window_id,
            );
            return;
        }
        let vp = s.viewport.get();
        let layout = m::layout_value(
            &snap.positions,
            &studio_nodes_vec(&snap),
            vp.pan_x,
            vp.pan_y,
            vp.zoom,
        );
        let win = window_id.to_string();
        self.rpc_silent::<Value, _>(
            "workflow.saveLayout",
            json!({ "taskId": tid, "layout": layout }),
            10,
            move |st, res| {
                let ok = res.is_ok();
                st.studio_dispatch(StudioEvent::LayoutSaveAck { request_id, ok }, &win);
            },
        );
    }

    fn studio_run_apply_effect(&self, args: ApplyEffectArgs<'_>) {
        let ApplyEffectArgs {
            request_id,
            task_id,
            snap,
            start,
            opts,
            expected_graph_version,
            window_id,
        } = args;
        let s = &self.wf_studio;
        let fallback_name = if s.graph_name.get().trim().is_empty() {
            s.instance_task_title.get()
        } else {
            s.graph_name.get()
        };
        let spec_json = spec_value_from_snapshot(&snap, &fallback_name);
        let vp = s.viewport.get();
        let layout = m::layout_value(
            &snap.positions,
            &studio_nodes_vec(&snap),
            vp.pan_x,
            vp.pan_y,
            vp.zoom,
        );
        let params = json!({
            "taskId": task_id,
            "spec": spec_json,
            "layout": layout,
            "expectedGraphVersion": expected_graph_version,
            "resetDoneNodeIds": opts.reset_done_ids,
            "resetChangedDone": opts.reset_changed_done,
            "forceLocked": opts.force_locked,
            "cancelNodeIds": opts.cancel_node_ids,
            "start": start,
            "idempotencyKey": format!("studio-apply-{}-{}", task_id, request_id),
            "actor": "desktop-nsh-studio",
            "reason": if start { "编排画布应用并运行" } else { "编排画布仅保存图" },
        });
        s.busy.set(true);
        let win = window_id.to_string();
        self.rpc_silent::<Value, _>("workflow.applySpec", params, 30, move |st, res| {
            let result = match res {
                Ok(v) => {
                    let gv = v.get("graphVersion").and_then(Value::as_i64).unwrap_or(0);
                    let noop = v.get("noop").and_then(Value::as_bool).unwrap_or(false);
                    let (nodes, name, mp) =
                        match serde_json::from_value::<workstation_domain::WorkflowSpec>(
                            v.get("spec").cloned().unwrap_or(Value::Null),
                        ) {
                            Ok(sp) => (sp.nodes, sp.name.unwrap_or_default(), sp.max_parallel),
                            Err(_) => (snap.nodes.clone(), snap.name.clone(), snap.max_parallel),
                        };
                    Ok(ApplyAckOk {
                        graph_version: gv,
                        noop,
                        nodes,
                        name,
                        max_parallel: mp,
                    })
                }
                Err(e) => Err(WireFailure::new(e.code, e.message)
                    .with_details(Some(*e.details).filter(|d| !d.is_null()))),
            };
            st.studio_dispatch(StudioEvent::ApplyCompleted { request_id, result }, &win);
        });
    }

    fn studio_run_fetch_remote_for_merge(
        &self,
        task_id: String,
        merge_owner_window: String,
        window_id: &str,
    ) {
        let win_cb = window_id.to_string();
        self.rpc_silent::<crate::types::WfGraphResp, _>(
            "workflow.getGraph",
            json!({ "taskId": task_id }),
            15,
            move |st, res| {
                if st.wf_studio.mode.get() == "instance"
                    && st.wf_studio.instance_task_id.get() != task_id
                {
                    return;
                }
                match res {
                    Ok(g) => {
                        let studio_nodes: Vec<m::StudioNodeSpec> = g
                            .nodes
                            .iter()
                            .map(m::studio_node_from_workflow_node)
                            .collect();
                        let nodes: Vec<WorkflowNodeSpec> =
                            studio_nodes.iter().map(to_domain_node).collect();
                        let pos = m::positions_from_layout(&studio_nodes, &g.layout);
                        let mp = if g.max_parallel > 0 {
                            g.max_parallel as usize
                        } else {
                            3
                        };
                        let name = if g.name.trim().is_empty() {
                            st.wf_studio.graph_name.get()
                        } else {
                            g.name.clone()
                        };
                        let remote = DocSnapshot {
                            nodes,
                            positions: pos,
                            name,
                            max_parallel: Some(mp),
                            graph_version: g.graph_version.max(1),
                            updated_at: now_ms() as i64,
                        };
                        st.studio_dispatch(
                            StudioEvent::RemoteGraphFetched {
                                remote,
                                owner_window_id: merge_owner_window,
                            },
                            &win_cb,
                        );
                    }
                    Err(e) => {
                        st.studio_dispatch(
                            StudioEvent::RemoteGraphFetchFailed { message: e.message },
                            &win_cb,
                        );
                    }
                }
            },
        );
    }

    // ---------- Called by WorkflowStudioState / Store methods ----------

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
            .map(|v| super::workflow_studio::spec_nodes_from_value(&Some(v)))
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
            .map(|v| super::workflow_studio::spec_nodes_from_value(&Some(v)))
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

    pub fn studio_apply_polled_remote_graph(&self, g: &crate::types::WfGraphResp) {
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
            g.max_parallel as usize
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

fn c_saving_any(c: &StudioSessionState) -> bool {
    c.apply_saving() || c.draft_saving()
}

fn snapshot_from_parts(
    nodes: &[m::StudioNodeSpec],
    name: &str,
    positions: &HashMap<String, (f64, f64)>,
    mp_str: &str,
) -> DocSnapshot {
    DocSnapshot {
        nodes: nodes.iter().map(to_domain_node).collect(),
        positions: positions.clone(),
        name: name.to_string(),
        max_parallel: mp_str.trim().parse::<usize>().ok().or(Some(3)),
        graph_version: 1,
        updated_at: 0,
    }
}
