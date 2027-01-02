use crate::config::DesktopConfig;
use crate::dpop::{DPoPKey, default_dpop_dir};
use crate::notify::{Notifier, default_notifier};
use crate::pty::PtySession;
use crate::rpc::{
    ConnectionEvent, LifecycleCallback, PushCallback, RpcError, RpcTransport, UdsClient, WsClient,
    call_typed,
};
use crate::timeline::{
    TimelineRawStore, append_timeline_events_arc, build_mobile_steps_from_text,
    build_timeline_arc_with_open_tools, check_newer_stream_terminal_event, min_event_seq,
    split_protected_paths, split_verify_commands,
};
use crate::types::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use nsh_core::prelude::*;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

mod attachments;
mod builder;
mod connection;
mod diff_code;
mod engine;
mod gates;
mod gitlab;
mod launch;
mod mobile_pool;
mod rpc;
mod settings;
pub mod studio_bridge;
pub mod sub_stores;
mod task;
#[cfg(test)]
mod tests;
mod workflow_edit;
pub mod workflow_studio;

pub use connection::{DesktopPaths, default_local_socket};
pub(crate) use rpc::rpc_spawn;
pub use rpc::{now_ms, pty_spawn};
pub use sub_stores::{
    CodeBrowserStore, ConnectionThemeStore, ContextCapsuleStore, DiffReviewStore, GatesRewindStore,
    GitLabMrStore, LaunchComposerStore, MissionStore, MobileStore, NavigationStore, OmniboxStore,
    ResourcesPoolStore, SettingsAuthStore, WindowControlsStore, WorkflowGraphStore,
};
pub use workflow_edit::{node_status_zh, remove_bypass_preview, toggle_dep_in_list};
pub use workstation_desktop_core::{
    EventDedup, FALLBACK_POLL_INTERVAL_MS, HEALTHY_PUSH_POLL_INTERVAL_MS,
};

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum LoadState<T> {
    #[default]
    Idle,
    Loading,
    Ready(T),
    Empty,
    Error(String),
}

impl<T> LoadState<T> {
    pub fn is_loading(&self) -> bool {
        matches!(self, Self::Loading)
    }

    pub fn is_error(&self) -> bool {
        matches!(self, Self::Error(_))
    }

    pub fn error_message(&self) -> Option<&str> {
        match self {
            Self::Error(msg) => Some(msg.as_str()),
            _ => None,
        }
    }

    pub fn to_panel_state(&self) -> workstation_ui_kit::patterns::PanelState {
        match self {
            Self::Idle => workstation_ui_kit::patterns::PanelState::Idle,
            Self::Loading => workstation_ui_kit::patterns::PanelState::Loading,
            Self::Ready(_) => workstation_ui_kit::patterns::PanelState::Ready,
            Self::Empty => workstation_ui_kit::patterns::PanelState::Empty,
            Self::Error(msg) => workstation_ui_kit::patterns::PanelState::Error(msg.clone()),
        }
    }
}

pub type PendingGate = workstation_desktop_core::GatePendingAction;

pub struct StoreInfra {
    pub config_dir: std::path::PathBuf,
    pub default_socket: String,
    pub detected_editors_override: Option<Vec<crate::editor::DetectedEditor>>,
    pub transport: Mutex<Option<Arc<dyn RpcTransport>>>,
    pub local_client: Mutex<Option<Arc<UdsClient>>>,
    pub local_socket: Mutex<String>,
    pub dpop: Arc<DPoPKey>,
    pub notifier: Arc<dyn Notifier>,
    pub notified_events: Mutex<EventDedup>,
    pub push_tx: mpsc::Sender<(String, Value)>,
    pub push_rx: Mutex<mpsc::Receiver<(String, Value)>>,
    pub tagged_push_tx: mpsc::Sender<(u64, String, Value)>,
    pub tagged_push_rx: Mutex<mpsc::Receiver<(u64, String, Value)>>,
    pub dirty_overview: AtomicBool,
    pub dirty_mission: AtomicBool,
    pub dirty_timeline: AtomicBool,
    pub dirty_resources: AtomicBool,
    pub first_dirty_ms: AtomicU64,
    pub last_dirty_ms: AtomicU64,
    pub pending_connect_notice: AtomicBool,
    pub toast_expire_ms: AtomicU64,
    pub pending_gate: Mutex<Option<PendingGate>>,
    pub gate_note_signals: Mutex<std::collections::HashMap<String, Signal<String>>>,
    pub wf_graph_req_seq: AtomicU64,
    pub started: AtomicBool,
    pub intervals_started: AtomicBool,
    pub conn_epoch: AtomicU64,
    pub transport_gen: AtomicU64,
    pub domain_sub_epoch: AtomicU64,
    pub domain_push_active_epoch: AtomicU64,
    pub hub_push_active_epoch: AtomicU64,
    pub stream_sub_keys: Mutex<std::collections::HashSet<String>>,
    pub last_poll_ms: AtomicU64,
    pub last_shot_req: Mutex<String>,
    pub last_all_shot_req: Mutex<String>,
    pub shot_req_seq: AtomicU64,
    pub all_shot_req_seq: AtomicU64,
    pub shot_path_cache: Mutex<std::collections::HashMap<String, std::path::PathBuf>>,
    pub last_seen_seq: Arc<std::sync::Mutex<i64>>,
    pub timeline_raw_events: Mutex<TimelineRawStore>,
    pub timeline_open_tools: Mutex<std::collections::HashMap<String, usize>>,
    pub timeline_latest_seq: AtomicI64,
    pub timeline_fallback_seq: AtomicI64,
    pub timeline_req_seq: AtomicU64,
    pub mission_req_seq: AtomicU64,
    pub diff_loaded_task_id: Mutex<String>,
    pub diff_loaded_paths: Mutex<std::collections::HashSet<String>>,
    pub diff_patch_loaded: AtomicBool,
    pub diff_req_seq: AtomicU64,
    pub diff_file_req_seq: AtomicU64,
    pub mention_loaded_key: Mutex<String>,
    pub studio_history: Mutex<workflow_studio::StudioUndoHistory>,
    pub studio_drag: Mutex<Option<workflow_studio::StudioDragState>>,
    pub studio_autosave_due_ms: AtomicU64,
    pub studio_layout_due_ms: AtomicU64,
    pub studio_local_val_due_ms: AtomicU64,
    pub studio_last_poll_ms: AtomicU64,
    pub studio_last_val_edit_ms: AtomicU64,
    pub studio_last_val_req_ms: AtomicU64,
    pub studio_val_inflight: AtomicBool,
    pub studio_val_dirty: AtomicBool,
    pub studio_doc_epoch: AtomicU64,
    pub studio_req_seq: AtomicU64,
    pub studio_tpl_seq: AtomicU64,
    pub studio_rt_seq: AtomicU64,
    pub studio_history_seq: AtomicU64,
    pub omni_search_due_ms: AtomicU64,
    pub omni_search_req_seq: AtomicU64,
    pub omni_last_sent_query: Mutex<String>,
    pub mr_last_poll_ms: AtomicU64,
}

#[derive(Clone)]
pub struct Store {
    pub infra: Arc<StoreInfra>,

    pub conn: ConnectionThemeStore,
    pub nav: NavigationStore,
    pub mission: MissionStore,
    pub gates: GatesRewindStore,
    pub wf: WorkflowGraphStore,
    pub wf_studio: workflow_studio::WorkflowStudioState,
    pub diff: DiffReviewStore,
    pub pool: ResourcesPoolStore,
    pub mobile: MobileStore,
    pub capsule: ContextCapsuleStore,
    pub launch: LaunchComposerStore,
    pub omni: OmniboxStore,
    pub mr: GitLabMrStore,
    pub code: CodeBrowserStore,
    pub settings: SettingsAuthStore,
    pub windows: WindowControlsStore,
}

impl Store {
    pub fn conn(&self) -> &ConnectionThemeStore {
        &self.conn
    }

    pub fn nav(&self) -> &NavigationStore {
        &self.nav
    }

    pub fn mission(&self) -> &MissionStore {
        &self.mission
    }

    pub fn gates(&self) -> &GatesRewindStore {
        &self.gates
    }

    pub fn wf(&self) -> &WorkflowGraphStore {
        &self.wf
    }

    pub fn diff(&self) -> &DiffReviewStore {
        &self.diff
    }

    pub fn pool(&self) -> &ResourcesPoolStore {
        &self.pool
    }

    pub fn mobile(&self) -> &MobileStore {
        &self.mobile
    }

    pub fn capsule(&self) -> &ContextCapsuleStore {
        &self.capsule
    }

    pub fn launch(&self) -> &LaunchComposerStore {
        &self.launch
    }

    pub fn omni(&self) -> &OmniboxStore {
        &self.omni
    }

    pub fn mr(&self) -> &GitLabMrStore {
        &self.mr
    }

    pub fn code(&self) -> &CodeBrowserStore {
        &self.code
    }

    pub fn settings(&self) -> &SettingsAuthStore {
        &self.settings
    }

    pub fn windows(&self) -> &WindowControlsStore {
        &self.windows
    }

    pub fn set_connection_state(&self, state: workstation_desktop_core::ConnectionState) {
        self.conn.conn_state.set(state);
        self.conn
            .connected
            .set(state == workstation_desktop_core::ConnectionState::Connected);
    }

    pub fn effective_connection_state(&self) -> workstation_desktop_core::ConnectionState {
        if self.conn.connected.get() {
            workstation_desktop_core::ConnectionState::Connected
        } else if self.conn.conn_state.get()
            == workstation_desktop_core::ConnectionState::Connecting
        {
            workstation_desktop_core::ConnectionState::Connecting
        } else {
            workstation_desktop_core::ConnectionState::Disconnected
        }
    }

    pub fn is_connected(&self) -> bool {
        self.conn.connected.get()
    }

    pub fn active_tab_id(&self) -> String {
        self.nav.active_tab.get()
    }

    pub fn selected_task_id(&self) -> String {
        self.nav.selected_id.get()
    }

    pub fn current_theme_id(&self) -> String {
        self.conn.theme_id.get()
    }

    pub fn current_overview(&self) -> Arc<Overview> {
        self.nav.overview.get()
    }

    pub fn current_ledger(&self) -> Arc<Mission> {
        self.mission.ledger.get()
    }

    pub fn effective_tab(&self) -> String {
        workstation_desktop_core::resolve_effective_tab(
            &self.nav.active_tab.get(),
            &self.nav.selected_id.get(),
        )
    }

    pub fn set_notice(&self, msg: impl Into<String>, tone: &str) {
        self.conn.notice.set(msg.into());
        self.conn.notice_tone.set(tone.to_string());
        let ttl = workstation_desktop_core::toast_ttl_ms(tone);
        self.infra
            .toast_expire_ms
            .store(now_ms() + ttl, Ordering::SeqCst);
        self.conn.toast_visible.set(true);
    }

    pub fn dismiss_toast(&self) {
        self.infra.toast_expire_ms.store(0, Ordering::SeqCst);
        self.conn.toast_visible.set(false);
    }

    pub(super) fn mark_dirty(&self, mission: bool) {
        self.mark_dirty_scoped(true, mission, mission, false);
    }

    pub(super) fn mark_dirty_scoped(
        &self,
        overview: bool,
        mission: bool,
        timeline: bool,
        resources: bool,
    ) {
        if !(overview || mission || timeline || resources) {
            return;
        }
        if overview {
            self.infra.dirty_overview.store(true, Ordering::SeqCst);
        }
        if mission {
            self.infra.dirty_mission.store(true, Ordering::SeqCst);
        }
        if timeline {
            self.infra.dirty_timeline.store(true, Ordering::SeqCst);
        }
        if resources {
            self.infra.dirty_resources.store(true, Ordering::SeqCst);
        }
        let now = now_ms();
        let _ =
            self.infra
                .first_dirty_ms
                .compare_exchange(0, now, Ordering::SeqCst, Ordering::SeqCst);
        self.infra.last_dirty_ms.store(now, Ordering::SeqCst);
    }
}
