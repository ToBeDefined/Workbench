use crate::geometry::minimap_jump_pan;
use crate::model::*;
use serde_json::Value;
use std::collections::BTreeMap;
use workstation_domain::{
    Merge3SpecOutcome, MergeResolution, merge3_positions, merge3_specs_with_resolutions,
};

#[derive(Debug, Clone, PartialEq)]
pub struct StudioSessionState {
    pub session_id: String,
    pub mode: String,
    pub doc_key: String,
    pub doc_epoch: u64,

    pub base: DocSnapshot,
    pub local: DocSnapshot,
    pub remote: DocSnapshot,

    pub local_revision: u64,
    pub base_layout_rev: u64,
    pub next_request_id: u64,
    pub modal_seq: u64,

    pub draft_inflight: Vec<InFlightSave>,
    pub layout_inflight: Vec<InFlightSave>,
    pub apply_inflight: Vec<InFlightSave>,

    pub draft_conflict: Option<(i64, i64)>,
    pub apply_conflict_remote_version: Option<i64>,
    pub pending_merge: Option<PendingMerge>,

    pub banner: Option<BannerState>,
    pub modals: BTreeMap<ModalKind, ModalRecord>,

    pub right_tab: String,
    pub selected_node: String,
    pub selected_edge: Option<(String, String)>,
    pub connect_from: String,
    pub pan_x: f64,
    pub pan_y: f64,
    pub zoom: f64,
    pub viewport_w: f64,
    pub viewport_h: f64,
    pub minimap_open: bool,
    pub layout_save_requested: bool,
    pub autosave_status: String,

    pub undo_stack: Vec<DocSnapshot>,
    pub redo_stack: Vec<DocSnapshot>,
}

impl Default for StudioSessionState {
    fn default() -> Self {
        Self::new("default")
    }
}

impl StudioSessionState {
    pub fn new(session_id: impl Into<String>) -> Self {
        Self {
            session_id: session_id.into(),
            mode: "template".into(),
            doc_key: String::new(),
            doc_epoch: 1,
            base: DocSnapshot::default(),
            local: DocSnapshot::default(),
            remote: DocSnapshot::default(),
            local_revision: 0,
            base_layout_rev: 0,
            next_request_id: 1,
            modal_seq: 1,
            draft_inflight: Vec::new(),
            layout_inflight: Vec::new(),
            apply_inflight: Vec::new(),
            draft_conflict: None,
            apply_conflict_remote_version: None,
            pending_merge: None,
            banner: None,
            modals: BTreeMap::new(),
            right_tab: "props".into(),
            selected_node: String::new(),
            selected_edge: None,
            connect_from: String::new(),
            pan_x: 24.0,
            pan_y: 24.0,
            zoom: 1.0,
            viewport_w: 840.0,
            viewport_h: 600.0,
            minimap_open: true,
            layout_save_requested: false,
            autosave_status: String::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    pub fn draft_dirty(&self) -> bool {
        if !self.local.spec_eq(&self.base) {
            return true;
        }
        if self.mode == "template" && self.local.positions != self.base.positions {
            return true;
        }
        false
    }

    pub fn graph_dirty(&self) -> bool {
        !self.local.spec_eq(&self.base)
    }

    pub fn layout_needs_save(&self) -> bool {
        self.layout_save_requested || self.local.positions != self.base.positions
    }

    pub fn draft_saving(&self) -> bool {
        !self.draft_inflight.is_empty()
    }
    pub fn apply_saving(&self) -> bool {
        !self.apply_inflight.is_empty()
    }
    pub fn layout_saving(&self) -> bool {
        !self.layout_inflight.is_empty()
    }

    pub fn can_autosave_draft(&self) -> bool {
        self.draft_dirty() && self.draft_conflict.is_none() && self.pending_merge.is_none()
    }

    pub fn is_modal_open_in_window(&self, kind: ModalKind, window_id: &str) -> bool {
        self.modals
            .get(&kind)
            .map(|r| r.owner_window_id == window_id)
            .unwrap_or(false)
    }

    pub fn has_blocking_modal_in_window(&self, window_id: &str) -> bool {
        self.modals.values().any(|r| r.owner_window_id == window_id)
    }

    pub fn has_any_modal(&self) -> bool {
        !self.modals.is_empty()
    }

    pub fn banner_kind_code(&self) -> &'static str {
        self.banner.as_ref().map(|b| b.kind.code()).unwrap_or("")
    }

    pub fn banner_text(&self) -> String {
        self.banner
            .as_ref()
            .map(|b| b.text.clone())
            .unwrap_or_default()
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_request_id;
        self.next_request_id += 1;
        id
    }

    fn push_undo(&mut self) {
        self.undo_stack.push(self.local.clone());
        if self.undo_stack.len() > 80 {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    fn open_modal(&mut self, kind: ModalKind, owner_window_id: String) {
        let seq = self.modal_seq;
        self.modal_seq += 1;
        self.modals.insert(
            kind,
            ModalRecord {
                owner_window_id,
                seq,
            },
        );
    }

    fn close_modals_owned_by(&mut self, window_id: &str, all: bool) {
        if all {
            self.modals.retain(|_, r| r.owner_window_id != window_id);
            return;
        }
        let top = self
            .modals
            .iter()
            .filter(|(_, r)| r.owner_window_id == window_id)
            .max_by_key(|(_, r)| r.seq)
            .map(|(k, _)| *k);
        if let Some(k) = top {
            self.modals.remove(&k);
            if k == ModalKind::Discard {
                // bridge clears pending_action when Discard modal closes via signal sync
            }
        }
    }
}

pub fn reduce(state: &mut StudioSessionState, event: StudioEvent) -> Vec<Effect> {
    match event {
        StudioEvent::Intent(i) => reduce_intent(state, i),
        StudioEvent::DocLoaded {
            snapshot,
            doc_key,
            mode,
        } => {
            state.base = snapshot.clone();
            state.local = snapshot.clone();
            state.remote = snapshot;
            state.doc_key = doc_key;
            state.mode = mode;
            state.local_revision = 0;
            state.base_layout_rev = 0;
            state.doc_epoch += 1;
            state.draft_inflight.clear();
            state.layout_inflight.clear();
            state.apply_inflight.clear();
            state.draft_conflict = None;
            state.apply_conflict_remote_version = None;
            state.pending_merge = None;
            state.banner = None;
            state.modals.clear();
            state.selected_node.clear();
            state.selected_edge = None;
            state.connect_from.clear();
            state.layout_save_requested = false;
            state.autosave_status.clear();
            state.undo_stack.clear();
            state.redo_stack.clear();
            vec![]
        }
        StudioEvent::LocalDocEdited {
            snapshot,
            commit_undo,
        } => {
            if commit_undo && !state.local.content_eq(&snapshot) {
                state.push_undo();
            }
            let mut next = snapshot;
            next.graph_version = state.base.graph_version;
            state.local = next;
            state.local_revision += 1;
            vec![]
        }
        StudioEvent::DraftSaveAck { request_id, result } => on_draft_ack(state, request_id, result),
        StudioEvent::LayoutSaveAck { request_id, ok } => on_layout_ack(state, request_id, ok),
        StudioEvent::ApplyCompleted { request_id, result } => {
            on_apply_completed(state, request_id, result)
        }
        StudioEvent::RemoteGraphFetched {
            remote,
            owner_window_id,
        } => on_remote_fetched(state, remote, owner_window_id),
        StudioEvent::RemoteDraftSnapshot { mut snapshot } => {
            snapshot.graph_version = state.base.graph_version;
            if state.draft_inflight.is_empty() && !state.draft_dirty() {
                state.base = snapshot.clone();
                state.local = snapshot.clone();
                state.remote = snapshot;
                state.draft_conflict = None;
                if state.banner.as_ref().map(|b| b.kind.code()) == Some("draft_conflict") {
                    state.banner = None;
                }
            } else {
                state.remote = snapshot;
            }
            vec![]
        }
        StudioEvent::RemoteGraphFetchFailed { message } => {
            vec![Effect::ShowNotice {
                text: format!("读取线上最新图失败: {}", message),
                tone: "warn".into(),
            }]
        }
        StudioEvent::BannerRaised { kind, text } => {
            if text.trim().is_empty() {
                state.banner = None;
            } else {
                state.banner = Some(BannerState { kind, text });
            }
            vec![]
        }
        StudioEvent::RemoteInstancePolled { mut remote } => {
            let mut changed_local = false;
            if !state.graph_dirty() && !state.apply_saving() {
                remote.graph_version = remote.graph_version.max(1);
                state.local.nodes = remote.nodes.clone();
                state.local.name = remote.name.clone();
                state.local.max_parallel = remote.max_parallel;
                state.local.graph_version = remote.graph_version;
                changed_local = true;
                let mut b = remote.clone();
                b.positions = state.local.positions.clone();
                state.base = b;
                state.base.positions = state.local.positions.clone();
            }
            let base_gv = state.base.graph_version;
            let remote_gv = remote.graph_version;
            state.remote = remote;
            if remote_gv > base_gv && state.banner.is_none() {
                state.banner = Some(BannerState {
                    kind: BannerKind::InstanceRemoteAhead {
                        remote_version: remote_gv,
                    },
                    text: format!(
                        "线上图已更新到 v{}（你的画布基于 v{}）。本地未应用更改已完整保留，可点击「三方合并线上新版本」合并双方改动。",
                        remote_gv, base_gv
                    ),
                });
            }
            if changed_local {
                vec![Effect::RefreshInstanceRuntime]
            } else {
                vec![]
            }
        }
    }
}

fn reduce_intent(state: &mut StudioSessionState, intent: StudioIntent) -> Vec<Effect> {
    match intent {
        StudioIntent::SwitchRightTab(t) => {
            state.right_tab = t;
            vec![]
        }
        StudioIntent::SelectNode { node_id } => {
            state.selected_node = node_id;
            state.selected_edge = None;
            state.right_tab = "props".into();
            vec![]
        }
        StudioIntent::SelectEdge { from, to } => {
            state.selected_edge = Some((from, to));
            state.selected_node.clear();
            state.right_tab = "props".into();
            vec![]
        }
        StudioIntent::Deselect => {
            state.selected_node.clear();
            state.selected_edge = None;
            vec![]
        }
        StudioIntent::DeselectEdge => {
            state.selected_edge = None;
            vec![]
        }
        StudioIntent::ClearSelectedNode => {
            state.selected_node.clear();
            vec![]
        }
        StudioIntent::BeginConnect { node_id } => {
            state.connect_from = node_id;
            vec![]
        }
        StudioIntent::CancelConnect => {
            state.connect_from.clear();
            vec![]
        }
        StudioIntent::ToggleMinimap => {
            state.minimap_open = !state.minimap_open;
            vec![]
        }
        StudioIntent::SetPanZoom { pan_x, pan_y, zoom } => {
            state.pan_x = pan_x;
            state.pan_y = pan_y;
            state.zoom = zoom;
            vec![]
        }
        StudioIntent::SetViewport { w, h } => {
            state.viewport_w = w;
            state.viewport_h = h;
            vec![]
        }
        StudioIntent::MinimapJump {
            gx,
            gy,
            node_w,
            node_h,
        } => {
            let (px, py) = minimap_jump_pan(
                &state.local.positions,
                (node_w, node_h),
                (gx, gy),
                (state.viewport_w, state.viewport_h),
                state.zoom,
            );
            state.pan_x = px;
            state.pan_y = py;
            vec![]
        }
        StudioIntent::OpenModal {
            kind,
            owner_window_id,
        } => {
            state.open_modal(kind, owner_window_id);
            vec![]
        }
        StudioIntent::CloseModal { kind } => {
            state.modals.remove(&kind);
            if kind == ModalKind::MergeConflict {
                state.pending_merge = None;
            }
            vec![]
        }
        StudioIntent::CloseModalsInWindow { window_id } => {
            state.close_modals_owned_by(&window_id, true);
            vec![]
        }
        StudioIntent::EscapeInWindow { window_id } => {
            let before = state.modals.len();
            state.close_modals_owned_by(&window_id, false);
            if state.modals.len() != before {
                return vec![];
            }
            if !state.connect_from.is_empty() {
                state.connect_from.clear();
                return vec![];
            }
            if state.selected_edge.is_some() {
                state.selected_edge = None;
                return vec![];
            }
            vec![]
        }
        StudioIntent::DismissBanner => {
            state.banner = None;
            vec![]
        }
        StudioIntent::MarkLayoutDirty => {
            state.layout_save_requested = true;
            vec![Effect::ScheduleLayoutSave { after_ms: 1400 }]
        }
        StudioIntent::SaveDraft { force, silent } => {
            if state.mode != "template" || state.doc_key.is_empty() {
                return vec![];
            }
            if state.draft_conflict.is_some() && !force {
                return vec![];
            }
            if state
                .draft_inflight
                .iter()
                .any(|r| r.sent.content_eq(&state.local))
            {
                return vec![];
            }
            if !force && !state.draft_dirty() && state.draft_inflight.is_empty() {
                return vec![];
            }
            let id = state.alloc_id();
            let sent = state.local.clone();
            let rev = state.local_revision;
            state.draft_inflight.push(InFlightSave {
                request_id: id,
                sent: sent.clone(),
                sent_local_rev: rev,
                silent,
                force,
                start: false,
                opts: None,
            });
            let expected_updated_at = state.base.updated_at;
            vec![Effect::SaveDraftRpc {
                request_id: id,
                sent_snapshot: sent,
                force,
                silent,
                expected_updated_at,
                doc_epoch: state.doc_epoch,
            }]
        }
        StudioIntent::SaveLayout => {
            if state.doc_key.is_empty() || state.mode != "instance" {
                return vec![];
            }
            if state
                .layout_inflight
                .last()
                .map(|r| r.sent.positions == state.local.positions)
                .unwrap_or(false)
            {
                return vec![];
            }
            let id = state.alloc_id();
            let sent = state.local.clone();
            let rev = state.local_revision;
            state.layout_inflight.push(InFlightSave {
                request_id: id,
                sent: sent.clone(),
                sent_local_rev: rev,
                silent: true,
                force: false,
                start: false,
                opts: None,
            });
            vec![Effect::LayoutSaveRpc {
                request_id: id,
                sent_snapshot: sent,
                doc_epoch: state.doc_epoch,
            }]
        }
        StudioIntent::Apply { start, opts } => {
            if state.mode != "instance" || state.doc_key.is_empty() || state.apply_saving() {
                return vec![];
            }
            let id = state.alloc_id();
            let sent = state.local.clone();
            let rev = state.local_revision;
            state.apply_inflight.push(InFlightSave {
                request_id: id,
                sent: sent.clone(),
                sent_local_rev: rev,
                silent: false,
                force: false,
                start,
                opts: Some(opts.clone()),
            });
            vec![Effect::ApplySpecRpc {
                request_id: id,
                task_id: state.doc_key.clone(),
                sent_snapshot: sent,
                start,
                opts,
                expected_graph_version: state.base.graph_version,
                doc_epoch: state.doc_epoch,
            }]
        }
        StudioIntent::RebaseAndMerge { owner_window_id } => {
            if state.doc_key.is_empty() {
                return vec![];
            }
            vec![Effect::FetchRemoteGraph {
                task_id: state.doc_key.clone(),
                owner_window_id,
                doc_epoch: state.doc_epoch,
            }]
        }
        StudioIntent::ResolveMergeConflict { key, resolution } => {
            let Some(mut pm) = state.pending_merge.take() else {
                return vec![];
            };
            pm.resolutions.insert(key, resolution);
            state.pending_merge = Some(pm);
            finish_pending_merge(state)
        }
        StudioIntent::Undo => {
            let Some(prev) = state.undo_stack.pop() else {
                return vec![];
            };
            state.redo_stack.push(state.local.clone());
            state.local = prev;
            state.local_revision += 1;
            vec![]
        }
        StudioIntent::Redo => {
            let Some(next) = state.redo_stack.pop() else {
                return vec![];
            };
            state.undo_stack.push(state.local.clone());
            state.local = next;
            state.local_revision += 1;
            vec![]
        }
    }
}

fn on_draft_ack(
    state: &mut StudioSessionState,
    request_id: u64,
    result: Result<DraftAckOk, WireFailure>,
) -> Vec<Effect> {
    let Some(pos) = state
        .draft_inflight
        .iter()
        .position(|r| r.request_id == request_id)
    else {
        return vec![]; // duplicate or stale ack for already-removed/reset request: ignore safely
    };
    let req = state.draft_inflight.remove(pos);
    match result {
        Ok(ok) => {
            if ok.updated_at >= state.base.updated_at {
                let mut b = req.sent.clone();
                b.updated_at = ok.updated_at;
                b.graph_version = state.base.graph_version;
                state.base = b;
            }
            if state.local.positions == state.base.positions {
                state.layout_save_requested = false;
            }
            state.draft_conflict = None;
            if matches!(
                state.banner.as_ref().map(|b| b.kind.code()),
                Some("draft_conflict")
            ) {
                state.banner = None;
            }
            let mut effects = vec![Effect::RefreshTemplates];
            if state.draft_dirty() {
                state.autosave_status = "有在途新修改，自动补发保存中…".into();
                if state.draft_inflight.is_empty() {
                    effects.push(Effect::ScheduleAutosave { after_ms: 0 });
                }
            } else {
                state.autosave_status = "草稿已保存".into();
            }
            effects
        }
        Err(e) => {
            if e.code == "VERSION_CONFLICT" {
                let exp = e.detail_i64("expected").unwrap_or(state.base.updated_at);
                let act = e.detail_i64("actual").unwrap_or(0);
                state.draft_conflict = Some((exp, act));
                let msg = if e.message.trim().is_empty() {
                    format!(
                        "草稿冲突：其他窗口已保存该模板草稿（期望 updatedAt={}，当前 {}）。当前本地编辑未丢失。",
                        exp, act
                    )
                } else {
                    format!(
                        "草稿冲突：{}（当前本地编辑未丢失，可强制覆盖或重新加载）",
                        e.message
                    )
                };
                state.banner = Some(BannerState {
                    kind: BannerKind::DraftConflict {
                        expected: exp,
                        actual: act,
                    },
                    text: msg,
                });
                if !req.silent {
                    return vec![Effect::ShowNotice {
                        text: "草稿版本冲突，请查看顶部横幅选择重新加载或强制覆盖".into(),
                        tone: "warn".into(),
                    }];
                }
            } else if !req.silent {
                return vec![Effect::ShowNotice {
                    text: format!("保存草稿失败: {}", e.message),
                    tone: "bad".into(),
                }];
            }
            vec![]
        }
    }
}

fn on_layout_ack(state: &mut StudioSessionState, request_id: u64, ok: bool) -> Vec<Effect> {
    let Some(pos) = state
        .layout_inflight
        .iter()
        .position(|r| r.request_id == request_id)
    else {
        return vec![];
    };
    let req = state.layout_inflight.remove(pos);
    if ok {
        if req.sent_local_rev >= state.base_layout_rev {
            state.base.positions = req.sent.positions.clone();
            state.base_layout_rev = req.sent_local_rev;
        }
        if !state.layout_needs_save() {
            state.layout_save_requested = false;
        } else if state.layout_inflight.is_empty() {
            return vec![Effect::ScheduleLayoutSave { after_ms: 0 }];
        }
    }
    vec![]
}

fn on_apply_completed(
    state: &mut StudioSessionState,
    request_id: u64,
    result: Result<ApplyAckOk, WireFailure>,
) -> Vec<Effect> {
    let Some(pos) = state
        .apply_inflight
        .iter()
        .position(|r| r.request_id == request_id)
    else {
        return vec![];
    };
    let req = state.apply_inflight.remove(pos);
    match result {
        Ok(a) => {
            let mut new_base = req.sent.clone();
            if !a.noop {
                if !a.nodes.is_empty() {
                    new_base.nodes = a.nodes;
                }
                if !a.name.is_empty() {
                    new_base.name = a.name;
                }
                if a.max_parallel.is_some() {
                    new_base.max_parallel = a.max_parallel;
                }
            }
            new_base.graph_version = a.graph_version;
            state.base = new_base.clone();
            state.remote = new_base.clone();
            state.apply_conflict_remote_version = None;
            state.banner = None;
            state.modals.remove(&ModalKind::ApplyConfirm);

            if a.noop || req.sent_local_rev == state.local_revision {
                state.local = new_base;
            } else {
                state.local.graph_version = a.graph_version;
            }
            if state.local.positions == state.base.positions {
                state.layout_save_requested = false;
            }
            let mut effects = vec![Effect::RefreshInstanceAfterApply {
                start: req.start,
                graph_version: a.graph_version,
                noop: a.noop,
            }];
            if state.layout_needs_save() && state.layout_inflight.is_empty() {
                effects.push(Effect::ScheduleLayoutSave { after_ms: 0 });
            }
            effects
        }
        Err(e) => {
            if e.code == "VERSION_CONFLICT" {
                let remote_gv = e.detail_i64("actual").unwrap_or(0);
                state.apply_conflict_remote_version = Some(remote_gv);
                state.banner = Some(BannerState {
                    kind: BannerKind::InstanceConflict {
                        base_version: state.base.graph_version,
                        remote_version: remote_gv,
                    },
                    text: format!(
                        "线上图已被其他窗口/操作修改（你的画布基于图 v{}）。本地未应用更改已保留，未覆盖线上。可点击「三方合并线上新版本」合并双方改动后重试。",
                        state.base.graph_version
                    ),
                });
                vec![Effect::ShowNotice {
                    text: "图版本冲突：本地编辑已保留，请查看画布顶部横幅进行三方合并".into(),
                    tone: "warn".into(),
                }]
            } else {
                vec![Effect::ShowNotice {
                    text: format!("应用图变更失败: {}", e.message),
                    tone: "bad".into(),
                }]
            }
        }
    }
}

fn build_merge(
    base: &DocSnapshot,
    local: &DocSnapshot,
    remote: &DocSnapshot,
    resolutions: &BTreeMap<String, MergeResolution>,
) -> Merge3SpecOutcome {
    merge3_specs_with_resolutions(
        &base.to_spec(),
        &local.to_spec(),
        &remote.to_spec(),
        resolutions,
    )
}

fn on_remote_fetched(
    state: &mut StudioSessionState,
    remote: DocSnapshot,
    owner_window_id: String,
) -> Vec<Effect> {
    let m = build_merge(&state.base, &state.local, &remote, &BTreeMap::new());
    if m.conflicts.is_empty() && m.graph_errors.is_empty() {
        let mut merged = state.local.clone();
        merged.nodes = m.spec.nodes;
        merged.name = m.spec.name.unwrap_or_default();
        merged.max_parallel = m.spec.max_parallel;
        merged.graph_version = remote.graph_version;
        merged.positions = merge3_positions(
            &state.base.positions,
            &state.local.positions,
            &remote.positions,
        );
        state.base = remote.clone();
        state.remote = remote.clone();
        state.local = merged;
        state.local_revision += 1;
        state.apply_conflict_remote_version = None;
        state.pending_merge = None;
        state.banner = None;
        state.modals.remove(&ModalKind::MergeConflict);
        let msg = format!(
            "已三方合并线上图 v{}（双方新增与修改已合并），本地画布编辑完整保留，可再次点击保存/运行",
            remote.graph_version
        );
        return vec![
            Effect::PushUndoSnapshot,
            Effect::RefreshInstanceRuntime,
            Effect::ShowNotice {
                text: msg,
                tone: "ok".into(),
            },
        ];
    }

    let mut pm = PendingMerge {
        local_orig: state.local.clone(),
        remote: remote.clone(),
        conflicts: m.conflicts,
        resolutions: BTreeMap::new(),
        owner_window_id: owner_window_id.clone(),
    };
    let count = pm.conflicts.len();
    if !m.graph_errors.is_empty()
        && !pm
            .conflicts
            .iter()
            .any(|c| c.kind == workstation_domain::MergeConflictKind::GraphValidation)
    {
        pm.conflicts.push(workstation_domain::MergeConflict {
            key: "__graph__:validation".to_string(),
            kind: workstation_domain::MergeConflictKind::GraphValidation,
            node_id: "__graph__".to_string(),
            field: None,
            side: None,
            base: Value::Null,
            local: Value::Null,
            remote: Value::Null,
        });
    }
    state.pending_merge = Some(pm);
    state.open_modal(ModalKind::MergeConflict, owner_window_id);
    vec![Effect::ShowNotice {
        text: format!(
            "线上新版本与本地存在 {} 项冲突，请在合并面板逐项裁决后应用",
            count.max(1)
        ),
        tone: "warn".into(),
    }]
}

fn finish_pending_merge(state: &mut StudioSessionState) -> Vec<Effect> {
    let Some(pm) = state.pending_merge.clone() else {
        return vec![];
    };
    let m = build_merge(&state.base, &pm.local_orig, &pm.remote, &pm.resolutions);
    if !m.conflicts.is_empty() || !m.graph_errors.is_empty() {
        if let Some(cur) = state.pending_merge.as_mut() {
            cur.conflicts = m.conflicts;
        }
        return vec![];
    }
    let mut merged = pm.local_orig.clone();
    merged.nodes = m.spec.nodes;
    merged.name = m.spec.name.unwrap_or_default();
    merged.max_parallel = m.spec.max_parallel;
    merged.graph_version = pm.remote.graph_version;
    merged.positions = merge3_positions(
        &state.base.positions,
        &pm.local_orig.positions,
        &pm.remote.positions,
    );
    let remote_v = pm.remote.graph_version;
    state.base = pm.remote.clone();
    state.remote = pm.remote;
    state.local = merged;
    state.local_revision += 1;
    state.apply_conflict_remote_version = None;
    state.pending_merge = None;
    state.banner = None;
    state.modals.remove(&ModalKind::MergeConflict);
    vec![
        Effect::PushUndoSnapshot,
        Effect::RefreshInstanceRuntime,
        Effect::ShowNotice {
            text: format!(
                "三方合并完成并已应用到画布（基于线上图 v{}），本地画布编辑完整保留，请确认后保存/运行",
                remote_v
            ),
            tone: "ok".into(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;
    use workstation_domain::WorkflowNodeSpec;

    fn make_node(id: &str, cmd: &str) -> WorkflowNodeSpec {
        WorkflowNodeSpec {
            id: id.into(),
            title: id.into(),
            kind: "command".into(),
            goal: None,
            cwd: None,
            driver_kind: None,
            isolation_mode: None,
            verify_commands: vec![],
            command: Some(cmd.into()),
            mobile: None,
            depends_on: vec![],
            optional: None,
            timeout_sec: Some(60),
            autonomy_profile: None,
            protected_paths: vec![],
            locked: None,
            origin: None,
            notes: None,
            auto_retry: None,
            on_failure: None,
        }
    }

    fn loaded_state(mode: &str, doc_key: &str) -> StudioSessionState {
        let mut s = StudioSessionState::new("reducer-test");
        let snap = DocSnapshot {
            nodes: vec![make_node("a", "echo 1")],
            positions: HashMap::from([("a".into(), (10.0, 20.0))]),
            name: "demo".into(),
            max_parallel: Some(3),
            graph_version: 1,
            updated_at: 100,
        };
        reduce(
            &mut s,
            StudioEvent::DocLoaded {
                snapshot: snap,
                doc_key: doc_key.into(),
                mode: mode.into(),
            },
        );
        s
    }

    #[test]
    fn layout_save_deduplicates_inflight_and_reschedules_when_moved_again() {
        // Template mode ignores SaveLayout
        let mut tpl = loaded_state("template", "tpl_1");
        assert!(reduce(&mut tpl, StudioEvent::Intent(StudioIntent::SaveLayout)).is_empty());

        let mut s = loaded_state("instance", "task_1");
        let mark_fx = reduce(&mut s, StudioEvent::Intent(StudioIntent::MarkLayoutDirty));
        assert!(s.layout_save_requested);
        assert_eq!(mark_fx, vec![Effect::ScheduleLayoutSave { after_ms: 1400 }]);

        // Move node and save layout
        let mut snap1 = s.local.clone();
        snap1.positions.insert("a".into(), (120.0, 80.0));
        reduce(
            &mut s,
            StudioEvent::LocalDocEdited {
                snapshot: snap1,
                commit_undo: false,
            },
        );
        let eff1 = reduce(&mut s, StudioEvent::Intent(StudioIntent::SaveLayout));
        assert_eq!(eff1.len(), 1);
        let Effect::LayoutSaveRpc {
            request_id: id1, ..
        } = eff1[0]
        else {
            panic!("expected LayoutSaveRpc");
        };

        // Duplicate SaveLayout with identical positions is deduplicated
        assert!(reduce(&mut s, StudioEvent::Intent(StudioIntent::SaveLayout)).is_empty());

        // Move node again while first save is in flight
        let mut snap2 = s.local.clone();
        snap2.positions.insert("a".into(), (240.0, 160.0));
        reduce(
            &mut s,
            StudioEvent::LocalDocEdited {
                snapshot: snap2,
                commit_undo: false,
            },
        );

        // Stale request_id ack is ignored
        assert!(
            reduce(
                &mut s,
                StudioEvent::LayoutSaveAck {
                    request_id: 9999,
                    ok: true,
                }
            )
            .is_empty()
        );

        // First ack advances base.positions to (120, 80) and schedules immediate follow-up
        let ack1 = reduce(
            &mut s,
            StudioEvent::LayoutSaveAck {
                request_id: id1,
                ok: true,
            },
        );
        assert_eq!(s.base.positions.get("a"), Some(&(120.0, 80.0)));
        assert_eq!(ack1, vec![Effect::ScheduleLayoutSave { after_ms: 0 }]);

        // Follow-up save fails (ok: false) -> base does not advance
        let eff2 = reduce(&mut s, StudioEvent::Intent(StudioIntent::SaveLayout));
        let Effect::LayoutSaveRpc {
            request_id: id2, ..
        } = eff2[0]
        else {
            panic!("expected second LayoutSaveRpc");
        };
        let ack2 = reduce(
            &mut s,
            StudioEvent::LayoutSaveAck {
                request_id: id2,
                ok: false,
            },
        );
        assert!(ack2.is_empty());
        assert_eq!(s.base.positions.get("a"), Some(&(120.0, 80.0)));
        assert!(s.layout_needs_save());
    }

    #[test]
    fn undo_and_redo_transitions_restore_snapshots_and_clear_redo_on_new_edit() {
        let mut s = loaded_state("template", "tpl_undo");

        // Empty stacks are no-ops
        assert!(reduce(&mut s, StudioEvent::Intent(StudioIntent::Undo)).is_empty());
        assert!(reduce(&mut s, StudioEvent::Intent(StudioIntent::Redo)).is_empty());
        assert_eq!(s.local_revision, 0);

        let mut snap1 = s.local.clone();
        snap1.nodes[0].command = Some("echo 2".into());
        reduce(
            &mut s,
            StudioEvent::LocalDocEdited {
                snapshot: snap1,
                commit_undo: true,
            },
        );
        let mut snap2 = s.local.clone();
        snap2.nodes[0].command = Some("echo 3".into());
        reduce(
            &mut s,
            StudioEvent::LocalDocEdited {
                snapshot: snap2,
                commit_undo: true,
            },
        );
        assert_eq!(s.undo_stack.len(), 2);
        assert!(s.redo_stack.is_empty());

        // Undo twice
        reduce(&mut s, StudioEvent::Intent(StudioIntent::Undo));
        assert_eq!(s.local.nodes[0].command.as_deref(), Some("echo 2"));
        assert_eq!(s.redo_stack.len(), 1);

        reduce(&mut s, StudioEvent::Intent(StudioIntent::Undo));
        assert_eq!(s.local.nodes[0].command.as_deref(), Some("echo 1"));
        assert_eq!(s.redo_stack.len(), 2);

        // Redo once
        reduce(&mut s, StudioEvent::Intent(StudioIntent::Redo));
        assert_eq!(s.local.nodes[0].command.as_deref(), Some("echo 2"));
        assert_eq!(s.undo_stack.len(), 1);
        assert_eq!(s.redo_stack.len(), 1);

        // New edit with commit_undo clears redo stack
        let mut snap3 = s.local.clone();
        snap3.nodes[0].command = Some("echo branch".into());
        reduce(
            &mut s,
            StudioEvent::LocalDocEdited {
                snapshot: snap3,
                commit_undo: true,
            },
        );
        assert!(s.redo_stack.is_empty());
        assert_eq!(s.local.nodes[0].command.as_deref(), Some("echo branch"));
    }

    #[test]
    fn draft_and_apply_error_and_conflict_recovery_paths() {
        // 1. Draft VERSION_CONFLICT sets conflict state, banner, and warn notice (non-silent)
        let mut s = loaded_state("template", "tpl_err");
        let mut edited = s.local.clone();
        edited.nodes[0].command = Some("echo local".into());
        reduce(
            &mut s,
            StudioEvent::LocalDocEdited {
                snapshot: edited,
                commit_undo: false,
            },
        );
        let eff = reduce(
            &mut s,
            StudioEvent::Intent(StudioIntent::SaveDraft {
                force: false,
                silent: false,
            }),
        );
        let Effect::SaveDraftRpc {
            request_id: rid1, ..
        } = eff[0]
        else {
            panic!("expected SaveDraftRpc");
        };
        let conflict_fx = reduce(
            &mut s,
            StudioEvent::DraftSaveAck {
                request_id: rid1,
                result: Err(WireFailure::new("VERSION_CONFLICT", "")
                    .with_details(Some(json!({ "expected": 100, "actual": 250 })))),
            },
        );
        assert_eq!(s.draft_conflict, Some((100, 250)));
        assert_eq!(s.banner_kind_code(), "draft_conflict");
        assert!(matches!(
            conflict_fx.as_slice(),
            [Effect::ShowNotice { tone, .. }] if tone == "warn"
        ));

        // Non-force save is blocked while conflict exists
        assert!(
            reduce(
                &mut s,
                StudioEvent::Intent(StudioIntent::SaveDraft {
                    force: false,
                    silent: false,
                })
            )
            .is_empty()
        );

        // Force save with non-conflict error emits bad notice
        let eff_force = reduce(
            &mut s,
            StudioEvent::Intent(StudioIntent::SaveDraft {
                force: true,
                silent: false,
            }),
        );
        let Effect::SaveDraftRpc {
            request_id: rid2, ..
        } = eff_force[0]
        else {
            panic!("expected forced SaveDraftRpc");
        };
        let err_fx = reduce(
            &mut s,
            StudioEvent::DraftSaveAck {
                request_id: rid2,
                result: Err(WireFailure::new("INTERNAL", "disk full")),
            },
        );
        assert_eq!(
            err_fx,
            vec![Effect::ShowNotice {
                text: "保存草稿失败: disk full".into(),
                tone: "bad".into(),
            }]
        );

        // 2. Apply VERSION_CONFLICT sets InstanceConflict banner; non-conflict emits bad notice
        let mut inst = loaded_state("instance", "task_err");
        let apply_eff = reduce(
            &mut inst,
            StudioEvent::Intent(StudioIntent::Apply {
                start: false,
                opts: Default::default(),
            }),
        );
        let Effect::ApplySpecRpc {
            request_id: arid1, ..
        } = apply_eff[0]
        else {
            panic!("expected ApplySpecRpc");
        };
        let apply_conflict_fx = reduce(
            &mut inst,
            StudioEvent::ApplyCompleted {
                request_id: arid1,
                result: Err(WireFailure::new("VERSION_CONFLICT", "stale")
                    .with_details(Some(json!({ "actual": 4 })))),
            },
        );
        assert_eq!(inst.apply_conflict_remote_version, Some(4));
        assert_eq!(inst.banner_kind_code(), "instance_conflict");
        assert!(matches!(
            apply_conflict_fx.as_slice(),
            [Effect::ShowNotice { tone, .. }] if tone == "warn"
        ));

        let apply_eff2 = reduce(
            &mut inst,
            StudioEvent::Intent(StudioIntent::Apply {
                start: false,
                opts: Default::default(),
            }),
        );
        let Effect::ApplySpecRpc {
            request_id: arid2, ..
        } = apply_eff2[0]
        else {
            panic!("expected second ApplySpecRpc");
        };
        let apply_err_fx = reduce(
            &mut inst,
            StudioEvent::ApplyCompleted {
                request_id: arid2,
                result: Err(WireFailure::new("BAD_SPEC", "cycle detected")),
            },
        );
        assert_eq!(
            apply_err_fx,
            vec![Effect::ShowNotice {
                text: "应用图变更失败: cycle detected".into(),
                tone: "bad".into(),
            }]
        );

        // 3. RemoteGraphFetchFailed emits warn notice
        let fetch_err = reduce(
            &mut inst,
            StudioEvent::RemoteGraphFetchFailed {
                message: "timeout".into(),
            },
        );
        assert_eq!(
            fetch_err,
            vec![Effect::ShowNotice {
                text: "读取线上最新图失败: timeout".into(),
                tone: "warn".into(),
            }]
        );
    }
}
