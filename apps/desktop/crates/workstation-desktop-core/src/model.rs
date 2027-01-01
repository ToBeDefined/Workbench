use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use workstation_domain::planner::ApplySpecOptions;
use workstation_domain::{MergeConflict, MergeResolution, WorkflowNodeSpec, WorkflowSpec};

#[derive(Debug, Clone, PartialEq)]
pub struct DocSnapshot {
    pub nodes: Vec<WorkflowNodeSpec>,
    pub positions: HashMap<String, (f64, f64)>,
    pub name: String,
    pub max_parallel: Option<usize>,
    pub graph_version: i64,
    pub updated_at: i64,
}

impl Default for DocSnapshot {
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            positions: HashMap::new(),
            name: String::new(),
            max_parallel: Some(3),
            graph_version: 1,
            updated_at: 0,
        }
    }
}

impl DocSnapshot {
    pub fn spec_eq(&self, other: &Self) -> bool {
        self.nodes == other.nodes
            && self.name == other.name
            && self.max_parallel == other.max_parallel
    }

    pub fn content_eq(&self, other: &Self) -> bool {
        self.spec_eq(other) && self.positions == other.positions
    }

    pub fn to_spec(&self) -> WorkflowSpec {
        WorkflowSpec {
            name: if self.name.trim().is_empty() {
                None
            } else {
                Some(self.name.clone())
            },
            max_parallel: self.max_parallel,
            graph_version: self.graph_version,
            nodes: self.nodes.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ModalKind {
    SaveAs,
    Publish,
    Launch,
    ApplyConfirm,
    RemoveNode,
    CancelLiveNode,
    Discard,
    MergeConflict,
}

impl ModalKind {
    pub const ALL: [ModalKind; 8] = [
        ModalKind::SaveAs,
        ModalKind::Publish,
        ModalKind::Launch,
        ModalKind::ApplyConfirm,
        ModalKind::RemoveNode,
        ModalKind::CancelLiveNode,
        ModalKind::Discard,
        ModalKind::MergeConflict,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::SaveAs => "save_as",
            Self::Publish => "publish",
            Self::Launch => "launch",
            Self::ApplyConfirm => "apply_confirm",
            Self::RemoveNode => "remove_node",
            Self::CancelLiveNode => "cancel_live_node",
            Self::Discard => "discard",
            Self::MergeConflict => "merge_conflict",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModalRecord {
    pub owner_window_id: String,
    pub seq: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BannerKind {
    InstanceConflict {
        base_version: i64,
        remote_version: i64,
    },
    InstanceRemoteAhead {
        remote_version: i64,
    },
    DraftConflict {
        expected: i64,
        actual: i64,
    },
    TemplateHeadConflict {
        expected: i64,
        actual: i64,
    },
    MergeConflicts {
        count: usize,
    },
    LegacyInfo(String),
}

impl BannerKind {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InstanceConflict { .. } => "instance_conflict",
            Self::InstanceRemoteAhead { .. } => "instance_remote_ahead",
            Self::DraftConflict { .. } => "draft_conflict",
            Self::TemplateHeadConflict { .. } => "template_head_conflict",
            Self::MergeConflicts { .. } => "merge_conflicts",
            Self::LegacyInfo(_) => "info",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct BannerState {
    pub kind: BannerKind,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WireFailure {
    pub code: String,
    pub message: String,
    pub details: Option<Value>,
}

impl WireFailure {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            details: None,
        }
    }

    pub fn with_details(mut self, details: Option<Value>) -> Self {
        self.details = details;
        self
    }

    pub fn detail_i64(&self, key: &str) -> Option<i64> {
        self.details
            .as_ref()
            .and_then(|d| d.get(key))
            .and_then(Value::as_i64)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DraftAckOk {
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ApplyAckOk {
    pub graph_version: i64,
    pub noop: bool,
    pub nodes: Vec<WorkflowNodeSpec>,
    pub name: String,
    pub max_parallel: Option<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InFlightSave {
    pub request_id: u64,
    pub sent: DocSnapshot,
    pub sent_local_rev: u64,
    pub silent: bool,
    pub force: bool,
    pub start: bool,
    pub opts: Option<ApplySpecOptions>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PendingMerge {
    pub local_orig: DocSnapshot,
    pub remote: DocSnapshot,
    pub conflicts: Vec<MergeConflict>,
    pub resolutions: BTreeMap<String, MergeResolution>,
    pub owner_window_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum OpKind {
    DraftSave,
    LayoutSave,
    ApplySpec,
    Preflight,
    LoadDoc,
    Publish,
    CreateTemplate,
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StudioIntent {
    SwitchRightTab(String),
    SelectNode {
        node_id: String,
    },
    SelectEdge {
        from: String,
        to: String,
    },
    Deselect,
    DeselectEdge,
    ClearSelectedNode,
    BeginConnect {
        node_id: String,
    },
    CancelConnect,
    ToggleMinimap,
    SetPanZoom {
        pan_x: f64,
        pan_y: f64,
        zoom: f64,
    },
    SetViewport {
        w: f64,
        h: f64,
    },
    MinimapJump {
        gx: f64,
        gy: f64,
        node_w: f64,
        node_h: f64,
    },
    OpenModal {
        kind: ModalKind,
        owner_window_id: String,
    },
    CloseModal {
        kind: ModalKind,
    },
    CloseModalsInWindow {
        window_id: String,
    },
    EscapeInWindow {
        window_id: String,
    },
    DismissBanner,
    MarkLayoutDirty,
    SaveDraft {
        force: bool,
        silent: bool,
    },
    SaveLayout,
    Apply {
        start: bool,
        opts: ApplySpecOptions,
    },
    RebaseAndMerge {
        owner_window_id: String,
    },
    ResolveMergeConflict {
        key: String,
        resolution: MergeResolution,
    },
    Undo,
    Redo,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StudioEvent {
    Intent(StudioIntent),
    DocLoaded {
        snapshot: DocSnapshot,
        doc_key: String,
        mode: String,
    },
    LocalDocEdited {
        snapshot: DocSnapshot,
        commit_undo: bool,
    },
    DraftSaveAck {
        request_id: u64,
        result: Result<DraftAckOk, WireFailure>,
    },
    LayoutSaveAck {
        request_id: u64,
        ok: bool,
    },
    ApplyCompleted {
        request_id: u64,
        result: Result<ApplyAckOk, WireFailure>,
    },
    RemoteGraphFetched {
        remote: DocSnapshot,
        owner_window_id: String,
    },
    RemoteDraftSnapshot {
        snapshot: DocSnapshot,
    },
    RemoteInstancePolled {
        remote: DocSnapshot,
    },
    RemoteGraphFetchFailed {
        message: String,
    },
    BannerRaised {
        kind: BannerKind,
        text: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    SaveDraftRpc {
        request_id: u64,
        sent_snapshot: DocSnapshot,
        force: bool,
        silent: bool,
        expected_updated_at: i64,
        doc_epoch: u64,
    },
    LayoutSaveRpc {
        request_id: u64,
        sent_snapshot: DocSnapshot,
        doc_epoch: u64,
    },
    ApplySpecRpc {
        request_id: u64,
        task_id: String,
        sent_snapshot: DocSnapshot,
        start: bool,
        opts: ApplySpecOptions,
        expected_graph_version: i64,
        doc_epoch: u64,
    },
    FetchRemoteGraph {
        task_id: String,
        owner_window_id: String,
        doc_epoch: u64,
    },
    ScheduleAutosave {
        after_ms: i64,
    },
    ScheduleLayoutSave {
        after_ms: i64,
    },
    PushUndoSnapshot,
    ShowNotice {
        text: String,
        tone: String,
    },
    RefreshTemplates,
    RefreshInstanceAfterApply {
        start: bool,
        graph_version: i64,
        noop: bool,
    },
    RefreshInstanceRuntime,
}
