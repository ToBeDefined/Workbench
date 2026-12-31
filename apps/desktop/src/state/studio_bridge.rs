use super::workflow_studio::StudioViewport;
use super::{Store, now_ms};
use crate::studio_model as m;

use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::MutexGuard;
use std::sync::atomic::Ordering;
use workstation_desktop_core::{
    ApplyAckOk, BannerKind, DocSnapshot, DraftAckOk, Effect, ModalKind, StudioEvent, StudioIntent,
    StudioSessionState, WireFailure, to_view_model,
};
use workstation_domain::{MergeConflictKind, MergeResolution, WorkflowNodeSpec};

struct ApplyEffectArgs<'a> {
    request_id: u64,
    task_id: String,
    snap: DocSnapshot,
    start: bool,
    opts: workstation_domain::planner::ApplySpecOptions,
    expected_graph_version: i64,
    window_id: &'a str,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StudioMergeRowVm {
    pub key: String,
    pub kind_label: String,
    pub title: String,
    pub detail_text: String,
    pub local_label: String,
    pub remote_label: String,
    pub is_field: bool,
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

pub fn to_domain_node(n: &m::StudioNodeSpec) -> WorkflowNodeSpec {
    WorkflowNodeSpec {
        id: n.id.clone(),
        title: n.title.clone(),
        kind: n.kind.clone(),
        goal: n.goal.clone(),
        cwd: n.cwd.clone(),
        driver_kind: n.driver_kind.clone(),
        isolation_mode: n.isolation_mode.clone(),
        verify_commands: n.verify_commands.clone(),
        command: n.command.clone(),
        mobile: n
            .mobile
            .clone()
            .and_then(|v| serde_json::from_value(v).ok()),
        depends_on: n.depends_on.clone(),
        optional: n.optional,
        timeout_sec: n.timeout_sec,
        autonomy_profile: n.autonomy_profile.clone(),
        protected_paths: n.protected_paths.clone(),
        locked: n.locked,
        origin: n.origin.clone(),
        notes: n.notes.clone(),
        auto_retry: n.auto_retry,
        on_failure: n.on_failure.clone(),
    }
}

fn clean_json_nulls(v: &Value) -> Value {
    match v {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, val) in map {
                if !val.is_null() {
                    out.insert(k.clone(), clean_json_nulls(val));
                }
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(clean_json_nulls).collect()),
        other => other.clone(),
    }
}

pub fn from_domain_node(n: &WorkflowNodeSpec) -> m::StudioNodeSpec {
    m::StudioNodeSpec {
        id: n.id.clone(),
        title: n.title.clone(),
        kind: n.kind.clone(),
        goal: n.goal.clone(),
        cwd: n.cwd.clone(),
        driver_kind: n.driver_kind.clone(),
        isolation_mode: n.isolation_mode.clone(),
        verify_commands: n.verify_commands.clone(),
        command: n.command.clone(),
        mobile: n
            .mobile
            .as_ref()
            .and_then(|mv| serde_json::to_value(mv).ok())
            .map(|v| clean_json_nulls(&v)),
        depends_on: n.depends_on.clone(),
        optional: n.optional,
        timeout_sec: n.timeout_sec,
        autonomy_profile: n.autonomy_profile.clone(),
        protected_paths: n.protected_paths.clone(),
        locked: n.locked,
        origin: n.origin.clone(),
        notes: n.notes.clone(),
        auto_retry: n.auto_retry,
        on_failure: n.on_failure.clone(),
    }
}

fn studio_nodes_vec(snap: &DocSnapshot) -> Vec<m::StudioNodeSpec> {
    snap.nodes.iter().map(from_domain_node).collect()
}

fn spec_value_from_snapshot(snap: &DocSnapshot, fallback_name: &str) -> Value {
    let mp = snap.max_parallel.unwrap_or(3).clamp(1, 16);
    let name = if snap.name.trim().is_empty() {
        fallback_name.to_string()
    } else {
        snap.name.clone()
    };
    let mut clean_nodes: Vec<m::StudioNodeSpec> = studio_nodes_vec(snap)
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
        "graphVersion": snap.graph_version.max(1),
        "nodes": clean_nodes,
    })
}

#[derive(Clone)]
struct UiFieldsSnap {
    right_tab: String,
    selected_node: String,
    selected_edge: Option<(String, String)>,
    connect_from: String,
    pan_x: f64,
    pan_y: f64,
    zoom: f64,
    viewport_w: f64,
    viewport_h: f64,
    minimap_open: bool,
}

impl Store {
    fn lock_studio_core(&self) -> MutexGuard<'_, StudioSessionState> {
        match self.wf_studio.studio_core.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    fn read_ui_fields(&self) -> UiFieldsSnap {
        let s = &self.wf_studio;
        let vp = s.viewport.get();
        UiFieldsSnap {
            right_tab: s.right_tab.get(),
            selected_node: s.selected_node.get(),
            selected_edge: s.selected_edge.get(),
            connect_from: s.connect_from.get(),
            pan_x: vp.pan_x,
            pan_y: vp.pan_y,
            zoom: vp.zoom,
            viewport_w: s.viewport_w.get(),
            viewport_h: s.viewport_h.get(),
            minimap_open: s.minimap_open.get(),
        }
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

        let ui_before = self.read_ui_fields();
        let local_snap_for_ui = if needs_local_snap {
            Some(self.studio_snapshot_from_signals())
        } else {
            None
        };

        let (
            effects,
            vm,
            base_nodes_opt,
            base_name,
            base_max_parallel,
            base_graph_version,
            base_updated_at,
            local_opt,
            remote_nodes_opt,
            modal_map,
            modals_changed,
            conflict_rows,
            pan_x,
            pan_y,
            zoom,
            ui_right_tab,
            ui_sel_node,
            ui_sel_edge,
            ui_connect,
            ui_minimap,
        ) = {
            let mut c = self.lock_studio_core();
            c.right_tab = ui_before.right_tab.clone();
            c.selected_node = ui_before.selected_node.clone();
            c.selected_edge = ui_before.selected_edge.clone();
            c.connect_from = ui_before.connect_from.clone();
            c.pan_x = ui_before.pan_x;
            c.pan_y = ui_before.pan_y;
            c.zoom = ui_before.zoom;
            c.viewport_w = ui_before.viewport_w;
            c.viewport_h = ui_before.viewport_h;
            c.minimap_open = ui_before.minimap_open;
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
            let rows = build_merge_rows(&c);
            let base_nodes_opt = if force_sync_base_remote
                || prev_base_nodes
                    .as_ref()
                    .map(|p| *p != c.base.nodes)
                    .unwrap_or(true)
            {
                Some(c.base.nodes.clone())
            } else {
                None
            };
            let remote_nodes_opt = if force_sync_base_remote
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
            let local_opt = if sync_canvas {
                Some(c.local.clone())
            } else {
                None
            };
            (
                effects,
                vm,
                base_nodes_opt,
                c.base.name.clone(),
                c.base.max_parallel,
                c.base.graph_version,
                c.base.updated_at,
                local_opt,
                remote_nodes_opt,
                c.modals.clone(),
                modals_changed,
                rows,
                c.pan_x,
                c.pan_y,
                c.zoom,
                c.right_tab.clone(),
                c.selected_node.clone(),
                c.selected_edge.clone(),
                c.connect_from.clone(),
                c.minimap_open,
            )
        };

        let s = &self.wf_studio;
        let push_undo = effects
            .iter()
            .any(|e| matches!(e, Effect::PushUndoSnapshot));
        if push_undo {
            self.push_studio_undo("");
        }

        if s.draft_dirty.get() != vm.draft_dirty {
            s.draft_dirty.set(vm.draft_dirty);
        }
        if s.graph_dirty.get() != vm.graph_dirty {
            s.graph_dirty.set(vm.graph_dirty);
        }
        if s.layout_dirty.get() != vm.layout_dirty {
            s.layout_dirty.set(vm.layout_dirty);
        }
        if s.banner.get() != vm.banner_text {
            s.banner.set(vm.banner_text);
        }
        if s.banner_kind.get() != vm.banner_kind_code {
            s.banner_kind.set(vm.banner_kind_code.to_string());
        }
        if !vm.autosave_status.is_empty() && s.autosave_status.get() != vm.autosave_status {
            s.autosave_status.set(vm.autosave_status);
        }
        if !vm.draft_dirty
            && s.mode.get() == "template"
            && !vm.draft_saving
            && self.infra.studio_autosave_due_ms.load(Ordering::SeqCst) != 0
        {
            // Keep any future user edit scheduling intact; clear stale pending autosave when clean.
            self.infra.studio_autosave_due_ms.store(0, Ordering::SeqCst);
        }

        if let Some(base_nodes) = base_nodes_opt {
            let next_base_nodes: Vec<m::StudioNodeSpec> =
                base_nodes.iter().map(from_domain_node).collect();
            if s.baseline_nodes.get() != next_base_nodes {
                s.baseline_nodes.set(next_base_nodes);
            }
        }
        if s.baseline_name.get() != base_name {
            s.baseline_name.set(base_name);
        }
        let base_mp = base_max_parallel.unwrap_or(3).to_string();
        if s.baseline_max_parallel.get() != base_mp {
            s.baseline_max_parallel.set(base_mp);
        }
        if base_graph_version > 0 && s.base_graph_version.get() != base_graph_version {
            s.base_graph_version.set(base_graph_version);
        }
        if base_updated_at > 0 && s.current_tpl_updated_at.get() != base_updated_at {
            s.current_tpl_updated_at.set(base_updated_at);
        }
        if s.mode.get() == "instance"
            && let Some(remote_nodes) = remote_nodes_opt
        {
            let next_remote_studio: Vec<m::StudioNodeSpec> =
                remote_nodes.iter().map(from_domain_node).collect();
            if s.server_nodes_snapshot.get() != next_remote_studio {
                s.server_nodes_snapshot.set(next_remote_studio);
            }
        }

        if let Some(local) = local_opt {
            let next_local_nodes: Vec<m::StudioNodeSpec> =
                local.nodes.iter().map(from_domain_node).collect();
            let mut nodes_changed = false;
            if s.nodes.get() != next_local_nodes {
                s.nodes.set(next_local_nodes);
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
        set_modal_sig(&s.save_as_open, modal_map.contains_key(&ModalKind::SaveAs));
        set_modal_sig(&s.publish_open, modal_map.contains_key(&ModalKind::Publish));
        set_modal_sig(&s.launch_open, modal_map.contains_key(&ModalKind::Launch));
        set_modal_sig(
            &s.apply_confirm_open,
            modal_map.contains_key(&ModalKind::ApplyConfirm),
        );
        set_modal_sig(
            &s.remove_node_open,
            modal_map.contains_key(&ModalKind::RemoveNode),
        );
        set_modal_sig(
            &s.discard_confirm_open,
            modal_map.contains_key(&ModalKind::Discard),
        );

        if modals_changed {
            s.modal_owner_epoch.update(|n| *n = n.wrapping_add(1));
        }
        if s.merge_conflict_rows.get() != conflict_rows {
            s.merge_conflict_rows.set(conflict_rows);
        }

        if is_intent {
            if s.right_tab.get() != ui_right_tab {
                s.right_tab.set(ui_right_tab);
            }
            let mut sel_changed = false;
            if s.selected_node.get() != ui_sel_node {
                s.selected_node.set(ui_sel_node);
                sel_changed = true;
            }
            if s.selected_edge.get() != ui_sel_edge {
                s.selected_edge.set(ui_sel_edge);
                sel_changed = true;
            }
            if s.connect_from.get() != ui_connect {
                s.connect_from.set(ui_connect);
            }
            let cur_vp = s.viewport.get();
            if (cur_vp.pan_x - pan_x).abs() > 1e-6
                || (cur_vp.pan_y - pan_y).abs() > 1e-6
                || (cur_vp.zoom - zoom).abs() > 1e-6
            {
                s.viewport.set(StudioViewport { pan_x, pan_y, zoom });
            }
            if s.minimap_open.get() != ui_minimap {
                s.minimap_open.set(ui_minimap);
            }
            if sel_changed {
                self.sync_selected_form();
                self.studio_recompute_local_validation();
            }
        }

        if is_save_or_apply_ack {
            s.busy.set(c_saving_any(&self.lock_studio_core()));
        } else if is_draft_or_apply_send_intent {
            // Effect executor below sets busy when actually launching RPC.
        }

        self.studio_exec_effects(effects, window_id);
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
                            .map(m::StudioNodeSpec::from_workflow_node)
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
        if need_w {
            self.wf_studio.viewport_w.set(w);
        }
        if need_h {
            self.wf_studio.viewport_h.set(h);
        }
        let (vw, vh) = (
            self.wf_studio.viewport_w.get(),
            self.wf_studio.viewport_h.get(),
        );
        let mut c = self.lock_studio_core();
        c.viewport_w = vw;
        c.viewport_h = vh;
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
        self.wf_studio.viewport.set(StudioViewport {
            pan_x: px,
            pan_y: py,
            zoom: z,
        });
        let mut c = self.lock_studio_core();
        c.pan_x = px;
        c.pan_y = py;
        let _ = (z, local_x);
    }

    pub fn studio_clear_selected_edge_ui(&self) {
        self.studio_dispatch(StudioEvent::Intent(StudioIntent::DeselectEdge), "main");
    }

    pub fn studio_clear_selected_node_ui(&self) {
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
            StudioTextInput::LaunchTplChoice => self.launch_tpl_choice.set(val.to_string()),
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
        self.launch_tpl_choice.set(tid.to_string());
    }

    pub fn studio_clear_launch_tpl_choice(&self) {
        self.launch_tpl_choice.set(String::new());
    }

    pub fn studio_design_from_composer(&self) {
        self.composer_open.set(false);
        self.studio_open_template_mode();
        let chosen = self.launch_tpl_choice.get();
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
        if window_id == "main" && self.active_tab.get() != "workflow_studio" {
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
        self.launch_mode.set("workflow".to_string());
    }

    pub fn studio_apply_polled_remote_graph(&self, g: &crate::types::WfGraphResp) {
        let s = &self.wf_studio;
        if s.mode.get() != "instance" || s.instance_task_id.get() != g.task_id {
            return;
        }
        let studio_nodes: Vec<m::StudioNodeSpec> = g
            .nodes
            .iter()
            .map(m::StudioNodeSpec::from_workflow_node)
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

fn build_merge_rows(c: &StudioSessionState) -> Vec<StudioMergeRowVm> {
    let Some(pm) = &c.pending_merge else {
        return Vec::new();
    };
    pm.conflicts
        .iter()
        .map(|cf| {
            let (kind_label, local_label, remote_label, is_field) = match cf.kind {
                MergeConflictKind::Field => (
                    format!("字段冲突 · {}", cf.field.clone().unwrap_or_default()),
                    format!("本地：{}", fmt_val(&cf.local)),
                    format!("线上：{}", fmt_val(&cf.remote)),
                    true,
                ),
                MergeConflictKind::DeleteEdit => {
                    let side_txt = if cf.side.as_deref() == Some("local_deleted") {
                        "本地删除了该节点，但线上修改了它"
                    } else {
                        "线上删除了该节点，但本地修改了它"
                    };
                    (
                        "删除 vs 修改冲突".to_string(),
                        side_txt.to_string(),
                        format!("节点 {}", cf.node_id),
                        false,
                    )
                }
                MergeConflictKind::GraphValidation => (
                    "合并后连线拓扑冲突".to_string(),
                    "合并双方依赖后产生了循环依赖或悬空引用，请裁决依赖来源。".to_string(),
                    String::new(),
                    false,
                ),
            };
            let title = if cf.kind == MergeConflictKind::Field {
                format!(
                    "节点 {} · {}",
                    cf.node_id,
                    cf.field.clone().unwrap_or_default()
                )
            } else {
                format!("节点 {}", cf.node_id)
            };
            let detail_text = format!("{} / {}", local_label, remote_label);
            StudioMergeRowVm {
                key: cf.key.clone(),
                kind_label,
                title,
                detail_text,
                local_label,
                remote_label,
                is_field,
            }
        })
        .collect()
}

fn fmt_val(v: &Value) -> String {
    if v.is_null() {
        return "null".into();
    }
    if let Some(s) = v.as_str() {
        return format!("\"{}\"", crate::timeline::truncate_chars(s, 36));
    }
    crate::timeline::truncate_chars(&v.to_string(), 48).to_string()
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
