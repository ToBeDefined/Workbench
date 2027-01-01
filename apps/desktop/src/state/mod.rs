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
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

mod diff_code;
mod gates;
mod gitlab;
mod launch;
mod mobile_pool;
mod settings;
pub mod studio_bridge;
mod task;
mod workflow_edit;
pub mod workflow_studio;

pub use workflow_edit::{node_status_zh, remove_bypass_preview, toggle_dep_in_list};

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

const MAX_NOTIFIED_EVENTS: usize = 512;
pub const FALLBACK_POLL_INTERVAL_MS: u64 = 3_000;
pub const HEALTHY_PUSH_POLL_INTERVAL_MS: u64 = 20_000;

#[derive(Default)]
pub struct EventDedup {
    seen: std::collections::HashSet<String>,
    order: std::collections::VecDeque<String>,
}

impl EventDedup {
    pub fn insert_if_new(&mut self, key: &str) -> bool {
        if key.is_empty() || self.seen.contains(key) {
            return false;
        }
        let owned = key.to_string();
        self.seen.insert(owned.clone());
        self.order.push_back(owned);
        while self.order.len() > MAX_NOTIFIED_EVENTS {
            if let Some(old) = self.order.pop_front() {
                self.seen.remove(&old);
            }
        }
        true
    }
}

pub struct StoreInfra {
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
    pub last_seen_seq: Arc<std::sync::Mutex<i64>>,
    pub timeline_raw_events: Mutex<TimelineRawStore>,
    pub timeline_open_tools: Mutex<std::collections::HashMap<String, usize>>,
    pub timeline_latest_seq: AtomicI64,
    pub timeline_fallback_seq: AtomicI64,
    pub timeline_req_seq: AtomicU64,
    pub mission_req_seq: AtomicU64,
    pub diff_loaded_task_id: Mutex<String>,
    pub studio_history: Mutex<workflow_studio::StudioUndoHistory>,
    pub studio_drag: Mutex<Option<workflow_studio::StudioDragState>>,
    pub studio_coalesce: Mutex<(String, u64)>,
    pub studio_autosave_due_ms: AtomicU64,
    pub studio_layout_due_ms: AtomicU64,
    pub studio_last_poll_ms: AtomicU64,
    pub studio_last_val_edit_ms: AtomicU64,
    pub studio_last_val_req_ms: AtomicU64,
    pub studio_val_inflight: AtomicBool,
    pub studio_val_dirty: AtomicBool,
    pub studio_doc_epoch: AtomicU64,
    pub studio_req_seq: AtomicU64,
    pub studio_tpl_seq: AtomicU64,
    pub studio_rt_seq: AtomicU64,
}

#[derive(Clone)]
pub struct Store {
    pub infra: Arc<StoreInfra>,

    pub connected: Signal<bool>,
    pub conn_mode: Signal<String>,
    pub conn_endpoint: Signal<String>,
    pub active_scopes: Signal<String>,
    pub capabilities: Signal<workstation_desktop_core::CapabilityState>,
    pub last_conn_error: Signal<String>,
    pub notice: Signal<String>,
    pub notice_tone: Signal<String>,
    pub notice_seq: Signal<u64>,
    pub toast_visible: Signal<bool>,
    pub theme_epoch: Signal<u64>,
    pub theme_modal_open: Signal<bool>,
    pub theme_id: Signal<String>,

    pub active_tab: Signal<String>,
    pub sidebar_open: Signal<bool>,
    pub selected_id: Signal<String>,
    pub overview: Signal<Arc<Overview>>,
    pub overview_state: Signal<LoadState<()>>,
    pub task_search: Signal<String>,
    pub task_filter: Signal<String>,
    pub board_filter: Signal<String>,
    pub utility_open: Signal<bool>,

    pub ledger: Signal<Arc<Mission>>,
    pub ledger_state: Signal<LoadState<()>>,
    pub detail_tab: Signal<String>,
    pub timeline: Signal<Arc<Vec<Arc<TimelineItem>>>>,
    pub timeline_state: Signal<LoadState<()>>,
    pub timeline_has_more: Signal<bool>,
    pub timeline_oldest_seq: Signal<i64>,
    pub timeline_loading_older: Signal<bool>,
    pub stream_text: Signal<String>,
    pub steer_text: Signal<String>,
    pub steer_mode: Signal<String>,
    pub cancel_confirm_task_id: Signal<String>,

    pub busy_gate: Signal<String>,
    pub cancel_modal_open: Signal<bool>,
    pub cancel_target_id: Signal<String>,
    pub cancel_target_title: Signal<String>,
    pub rewind_modal_open: Signal<bool>,
    pub rewind_target_checkpoint: Signal<Option<Checkpoint>>,
    pub rewind_busy: Signal<bool>,

    pub wf_graph_nodes: Signal<Vec<WorkflowNode>>,
    pub wf_graph_version: Signal<i64>,
    pub wf_max_parallel: Signal<String>,
    pub wf_graph_supported: Signal<bool>,
    pub wf_graph_error: Signal<String>,
    pub wf_node_modal_open: Signal<bool>,
    pub wf_edit_target_id: Signal<String>,
    pub wf_node_id: Signal<String>,
    pub wf_node_title: Signal<String>,
    pub wf_node_kind: Signal<String>,
    pub wf_node_goal: Signal<String>,
    pub wf_node_command: Signal<String>,
    pub wf_node_deps: Signal<String>,
    pub wf_node_reset_rerun: Signal<bool>,
    pub wf_remove_open: Signal<bool>,
    pub wf_remove_target_id: Signal<String>,
    pub wf_remove_preview: Signal<String>,
    pub wf_busy: Signal<bool>,
    pub wf_studio: workflow_studio::WorkflowStudioState,

    pub diff_files: Signal<Arc<Vec<Arc<DiffFile>>>>,
    pub diff_patch: Signal<Arc<String>>,
    pub diff_summary: Signal<String>,
    pub diff_sel: Signal<usize>,
    pub diff_all_files: Signal<bool>,
    pub diff_layout: Signal<String>,
    pub diff_loading: Signal<bool>,
    pub diff_state: Signal<LoadState<()>>,
    pub diff_mutating: Signal<bool>,
    pub diff_discard_target: Signal<String>,
    pub diff_discard_untracked: Signal<bool>,
    pub diff_review_open: Signal<bool>,
    pub diff_review_line_range: Signal<String>,
    pub diff_review_input: Signal<String>,
    pub diff_review_queue: Signal<Vec<DiffReviewComment>>,
    pub diff_review_sending: Signal<bool>,

    pub resources: Signal<Resources>,
    pub resources_state: Signal<LoadState<()>>,
    pub pool_path: Signal<String>,
    pub pool_subtab: Signal<String>,

    pub mobile_devices: Signal<Vec<MobileDevice>>,
    pub mobile_platform_filter: Signal<String>,
    pub mobile_runs: Signal<Vec<MobileRun>>,
    pub mobile_all_runs: Signal<Vec<MobileRun>>,
    pub mobile_sel_run: Signal<usize>,
    pub mobile_sel_shot: Signal<usize>,
    pub mobile_sel_from_all: Signal<bool>,
    pub mobile_shot_uri: Signal<String>,
    pub shot_zoom_open: Signal<bool>,
    pub mobile_adhoc_cwd: Signal<String>,
    pub mobile_adhoc_assert: Signal<String>,
    pub mobile_adhoc_steps: Signal<String>,
    pub mobile_busy: Signal<bool>,
    pub mobile_runs_state: Signal<LoadState<()>>,

    pub ctx_subtab: Signal<String>,
    pub capsule_driver: Signal<String>,
    pub capsule_md: Signal<String>,
    pub capsule_meta: Signal<String>,
    pub capsule_loading: Signal<bool>,
    pub capsule_state: Signal<LoadState<()>>,

    pub composer_open: Signal<bool>,
    pub composer_advanced_open: Signal<bool>,
    pub launch_goal: Signal<String>,
    pub launch_cwd: Signal<String>,
    pub recent_repos: Signal<Vec<String>>,
    pub launch_verify: Signal<String>,
    pub launch_protected: Signal<String>,
    pub launch_mode: Signal<String>,
    pub launch_tpl_choice: Signal<String>,
    pub launch_iso: Signal<String>,
    pub launch_auto: Signal<String>,
    pub launch_driver: Signal<String>,
    pub launch_acp_cmd: Signal<String>,
    pub launch_max_attempts: Signal<String>,
    pub launch_budget: Signal<String>,
    pub launch_mobile_on: Signal<bool>,
    pub launch_mobile_plat: Signal<String>,
    pub launch_mobile_assert: Signal<String>,
    pub launch_busy: Signal<bool>,

    pub omni_open: Signal<bool>,
    pub omni_goal: Signal<String>,
    pub omni_mode: Signal<String>,
    pub omni_warroom: Signal<bool>,

    pub mr_project_id: Signal<String>,
    pub mr_state_filter: Signal<String>,
    pub mr_search: Signal<String>,
    pub mr_list: Signal<Vec<MRItem>>,
    pub mr_projects: Signal<Vec<GitLabProject>>,
    pub mr_sel: Signal<i64>,
    pub mr_detail: Signal<MRItem>,
    pub mr_files: Signal<Arc<Vec<Arc<DiffFile>>>>,
    pub mr_patch: Signal<Arc<String>>,
    pub mr_summary: Signal<String>,
    pub mr_all_files: Signal<bool>,
    pub mr_diff_sel: Signal<usize>,
    pub mr_diff_layout: Signal<String>,
    pub mr_loading: Signal<bool>,
    pub mr_state: Signal<LoadState<()>>,
    pub gitlab_config: Signal<GitLabConfig>,
    pub mr_draft_open: Signal<bool>,
    pub mr_draft_provider: Signal<String>,
    pub mr_draft_branch_loading: Signal<bool>,
    pub mr_draft_detached: Signal<bool>,
    pub mr_draft_dirty_count: Signal<i64>,
    pub mr_draft_ahead: Signal<i64>,
    pub mr_draft_behind: Signal<i64>,
    pub mr_draft_remote_url: Signal<String>,
    pub mr_draft_source: Signal<String>,
    pub mr_draft_target: Signal<String>,
    pub mr_draft_commit_msg: Signal<String>,
    pub mr_draft_do_commit: Signal<bool>,
    pub mr_draft_do_push: Signal<bool>,
    pub mr_draft_title: Signal<String>,
    pub mr_draft_desc: Signal<String>,
    pub mr_draft_busy: Signal<bool>,
    pub mr_draft_step_status: Signal<String>,
    pub mr_draft_url: Signal<String>,
    pub mr_draft_result: Signal<String>,

    pub code_root: Signal<String>,
    pub code_root_input: Signal<String>,
    pub code_subdir: Signal<String>,
    pub code_parent: Signal<String>,
    pub code_entries: Signal<Vec<RepoEntry>>,
    pub code_sel_path: Signal<String>,
    pub code_file_content: Signal<String>,
    pub code_file_info: Signal<String>,
    pub code_err: Signal<String>,
    pub code_loading: Signal<bool>,
    pub code_state: Signal<LoadState<()>>,

    pub local_socket_input: Signal<String>,
    pub remote_url: Signal<String>,
    pub remote_token: Signal<String>,
    pub remote_ca_path: Signal<String>,
    pub remote_insecure: Signal<bool>,
    pub doctor_report: Signal<Option<DoctorReport>>,
    pub doctor_health: Signal<Option<SystemHealth>>,
    pub doctor_error: Signal<String>,
    pub doctor_busy: Signal<bool>,
    pub dpop_jwk: Signal<String>,
    pub dpop_jkt: Signal<String>,
    pub mint_preset: Signal<String>,
    pub minted_token: Signal<String>,
    pub mint_status: Signal<String>,
    pub mint_busy: Signal<bool>,
    pub gl_base_url: Signal<String>,
    pub gl_token: Signal<String>,
    pub gl_status: Signal<String>,
    pub gl_busy: Signal<bool>,
    pub policy_rules: Signal<Vec<PolicyRule>>,
    pub policy_rule_scope: Signal<String>,
    pub policy_rule_workspace: Signal<String>,
    pub policy_rule_command: Signal<String>,
    pub policy_rule_status: Signal<String>,
    pub policy_rule_busy: Signal<bool>,
    pub step_up_open: Signal<bool>,
    pub step_up_code: Signal<String>,
    pub step_up_error: Signal<String>,
    pub step_up_busy: Signal<bool>,
    pub dev_diagnostics: Signal<bool>,

    pub diff_window_open: Signal<bool>,
    pub board_window_open: Signal<bool>,
    pub term_window_open: Signal<bool>,
    pub terminal_cwd: Signal<String>,
    pub terminal_session: Signal<u64>,
}

impl Store {
    pub fn new(default_socket: String) -> Self {
        Self::build(Some(default_socket), None, default_notifier())
    }

    pub fn with_transport(transport: Arc<dyn RpcTransport>) -> Self {
        Self::build(None, Some(transport), default_notifier())
    }

    pub fn with_transport_and_notifier(
        transport: Arc<dyn RpcTransport>,
        notifier: Arc<dyn Notifier>,
    ) -> Self {
        Self::build(None, Some(transport), notifier)
    }

    fn build(
        socket: Option<String>,
        preset_transport: Option<Arc<dyn RpcTransport>>,
        notifier: Arc<dyn Notifier>,
    ) -> Self {
        let (push_tx, push_rx) = mpsc::channel();
        let (tagged_push_tx, tagged_push_rx) = mpsc::channel();
        let dpop_dir = default_dpop_dir();
        let (dpop, dpop_ephemeral_warning) = match DPoPKey::load_or_create(&dpop_dir) {
            Ok(key) => (Arc::new(key), None),
            Err(e) => {
                log::warn!(
                    "failed to load or persist DPoP key in {:?}: {e}; using ephemeral session key",
                    dpop_dir
                );
                (
                    Arc::new(DPoPKey::generate_ephemeral()),
                    Some(format!(
                        "设备 DPoP 密钥无法持久化，已改用临时会话密钥（重启后已签发的远程 Token 将失效）: {e}"
                    )),
                )
            }
        };
        let persisted = DesktopConfig::load_default();
        let env_socket_override = ["WORKSTATION_CORE_SOCKET"]
            .iter()
            .find_map(|k| std::env::var(k).ok().filter(|v| !v.trim().is_empty()));
        let local_socket = if env_socket_override.is_some() {
            socket.unwrap_or_else(default_local_socket)
        } else if !persisted.local_socket_path.trim().is_empty() {
            persisted.local_socket_path.clone()
        } else {
            socket.unwrap_or_else(default_local_socket)
        };
        let dpop_jwk = dpop.public_jwk_json();
        let dpop_jkt = dpop.thumbprint();
        let infra = Arc::new(StoreInfra {
            transport: Mutex::new(preset_transport),
            local_client: Mutex::new(None),
            local_socket: Mutex::new(local_socket.clone()),
            dpop,
            notifier,
            notified_events: Mutex::new(EventDedup::default()),
            push_tx,
            push_rx: Mutex::new(push_rx),
            tagged_push_tx,
            tagged_push_rx: Mutex::new(tagged_push_rx),
            dirty_overview: AtomicBool::new(true),
            dirty_mission: AtomicBool::new(true),
            dirty_timeline: AtomicBool::new(true),
            dirty_resources: AtomicBool::new(false),
            first_dirty_ms: AtomicU64::new(now_ms()),
            last_dirty_ms: AtomicU64::new(now_ms()),
            pending_connect_notice: AtomicBool::new(false),
            toast_expire_ms: AtomicU64::new(0),
            pending_gate: Mutex::new(None),
            gate_note_signals: Mutex::new(std::collections::HashMap::new()),
            wf_graph_req_seq: AtomicU64::new(0),
            started: AtomicBool::new(false),
            intervals_started: AtomicBool::new(false),
            conn_epoch: AtomicU64::new(1),
            transport_gen: AtomicU64::new(1),
            domain_sub_epoch: AtomicU64::new(0),
            domain_push_active_epoch: AtomicU64::new(0),
            hub_push_active_epoch: AtomicU64::new(0),
            stream_sub_keys: Mutex::new(std::collections::HashSet::new()),
            last_poll_ms: AtomicU64::new(0),
            last_shot_req: Mutex::new(String::new()),
            last_seen_seq: Arc::new(std::sync::Mutex::new(0)),
            timeline_raw_events: Mutex::new(TimelineRawStore::new()),
            timeline_open_tools: Mutex::new(std::collections::HashMap::new()),
            timeline_latest_seq: AtomicI64::new(0),
            timeline_fallback_seq: AtomicI64::new(0),
            timeline_req_seq: AtomicU64::new(0),
            mission_req_seq: AtomicU64::new(0),
            diff_loaded_task_id: Mutex::new(String::new()),
            studio_history: Mutex::new(workflow_studio::StudioUndoHistory::default()),
            studio_drag: Mutex::new(None),
            studio_coalesce: Mutex::new((String::new(), 0)),
            studio_autosave_due_ms: AtomicU64::new(0),
            studio_layout_due_ms: AtomicU64::new(0),
            studio_last_poll_ms: AtomicU64::new(0),
            studio_last_val_edit_ms: AtomicU64::new(0),
            studio_last_val_req_ms: AtomicU64::new(0),
            studio_val_inflight: AtomicBool::new(false),
            studio_val_dirty: AtomicBool::new(false),
            studio_doc_epoch: AtomicU64::new(0),
            studio_req_seq: AtomicU64::new(0),
            studio_tpl_seq: AtomicU64::new(0),
            studio_rt_seq: AtomicU64::new(0),
        });
        let store = Self {
            infra,
            connected: signal(false),
            conn_mode: signal("uds".to_string()),
            conn_endpoint: signal(local_socket.clone()),
            active_scopes: signal("本机全权 (local UDS)".to_string()),
            capabilities: signal(workstation_desktop_core::CapabilityState::default()),
            last_conn_error: signal(String::new()),
            notice: signal(String::new()),
            notice_tone: signal("info".to_string()),
            notice_seq: signal(0_u64),
            toast_visible: signal(false),
            theme_epoch: signal(0_u64),
            theme_modal_open: signal(false),
            theme_id: signal(crate::theme::active_id().to_string()),

            active_tab: signal("task".to_string()),
            sidebar_open: signal(true),
            selected_id: signal(String::new()),
            overview: signal(Arc::new(Overview::default())),
            overview_state: signal(LoadState::Idle),
            task_search: signal(String::new()),
            task_filter: signal("all".to_string()),
            board_filter: signal("all".to_string()),
            utility_open: signal(false),

            ledger: signal(Arc::new(Mission::default())),
            ledger_state: signal(LoadState::Idle),
            detail_tab: signal("session".to_string()),
            timeline: signal(Arc::new(Vec::<Arc<TimelineItem>>::new())),
            timeline_state: signal(LoadState::Idle),
            timeline_has_more: signal(false),
            timeline_oldest_seq: signal(0_i64),
            timeline_loading_older: signal(false),
            stream_text: signal(String::new()),
            steer_text: signal(String::new()),
            steer_mode: signal("auto".to_string()),
            cancel_confirm_task_id: signal(String::new()),

            busy_gate: signal(String::new()),
            cancel_modal_open: signal(false),
            cancel_target_id: signal(String::new()),
            cancel_target_title: signal(String::new()),
            rewind_modal_open: signal(false),
            rewind_target_checkpoint: signal(None),
            rewind_busy: signal(false),

            wf_graph_nodes: signal(Vec::new()),
            wf_graph_version: signal(0),
            wf_max_parallel: signal("3".to_string()),
            wf_graph_supported: signal(false),
            wf_graph_error: signal(String::new()),
            wf_node_modal_open: signal(false),
            wf_edit_target_id: signal(String::new()),
            wf_node_id: signal(String::new()),
            wf_node_title: signal(String::new()),
            wf_node_kind: signal("command".to_string()),
            wf_node_goal: signal(String::new()),
            wf_node_command: signal(String::new()),
            wf_node_deps: signal(String::new()),
            wf_node_reset_rerun: signal(false),
            wf_remove_open: signal(false),
            wf_remove_target_id: signal(String::new()),
            wf_remove_preview: signal(String::new()),
            wf_busy: signal(false),
            wf_studio: workflow_studio::WorkflowStudioState::new(),

            diff_files: signal(Arc::new(Vec::<Arc<DiffFile>>::new())),
            diff_patch: signal(Arc::new(String::new())),
            diff_summary: signal(String::new()),
            diff_sel: signal(0_usize),
            diff_all_files: signal(false),
            diff_layout: signal("split".to_string()),
            diff_loading: signal(false),
            diff_state: signal(LoadState::Idle),
            diff_mutating: signal(false),
            diff_discard_target: signal(String::new()),
            diff_discard_untracked: signal(false),
            diff_review_open: signal(false),
            diff_review_line_range: signal(String::new()),
            diff_review_input: signal(String::new()),
            diff_review_queue: signal(Vec::<DiffReviewComment>::new()),
            diff_review_sending: signal(false),

            resources: signal(Resources::default()),
            resources_state: signal(LoadState::Idle),
            pool_path: signal(String::new()),
            pool_subtab: signal("pool".to_string()),

            mobile_devices: signal(Vec::<MobileDevice>::new()),
            mobile_platform_filter: signal("ios".to_string()),
            mobile_runs: signal(Vec::<MobileRun>::new()),
            mobile_all_runs: signal(Vec::<MobileRun>::new()),
            mobile_sel_run: signal(0_usize),
            mobile_sel_shot: signal(0_usize),
            mobile_sel_from_all: signal(false),
            mobile_shot_uri: signal(String::new()),
            shot_zoom_open: signal(false),
            mobile_adhoc_cwd: signal(String::new()),
            mobile_adhoc_assert: signal(String::new()),
            mobile_adhoc_steps: signal(String::new()),
            mobile_busy: signal(false),
            mobile_runs_state: signal(LoadState::Idle),

            ctx_subtab: signal("plan".to_string()),
            capsule_driver: signal("omp-rpc".to_string()),
            capsule_md: signal(String::new()),
            capsule_meta: signal(String::new()),
            capsule_loading: signal(false),
            capsule_state: signal(LoadState::Idle),

            composer_open: signal(false),
            composer_advanced_open: signal(false),
            launch_goal: signal(String::new()),
            launch_cwd: signal(String::new()),
            recent_repos: signal(persisted.recent_repos.clone()),
            launch_verify: signal(String::new()),
            launch_protected: signal(String::new()),
            launch_mode: signal("autonomy".to_string()),
            launch_tpl_choice: signal(String::new()),
            launch_iso: signal("auto".to_string()),
            launch_auto: signal("A2".to_string()),
            launch_driver: signal("omp-rpc".to_string()),
            launch_acp_cmd: signal(String::new()),
            launch_max_attempts: signal("4".to_string()),
            launch_budget: signal(String::new()),
            launch_mobile_on: signal(false),
            launch_mobile_plat: signal("ios".to_string()),
            launch_mobile_assert: signal(String::new()),
            launch_busy: signal(false),

            omni_open: signal(false),
            omni_goal: signal(String::new()),
            omni_mode: signal("autonomy".to_string()),
            omni_warroom: signal(false),

            mr_project_id: signal(String::new()),
            mr_state_filter: signal("opened".to_string()),
            mr_search: signal(String::new()),
            mr_list: signal(Vec::<MRItem>::new()),
            mr_projects: signal(Vec::<GitLabProject>::new()),
            mr_sel: signal(0_i64),
            mr_detail: signal(MRItem::default()),
            mr_files: signal(Arc::new(Vec::<Arc<DiffFile>>::new())),
            mr_patch: signal(Arc::new(String::new())),
            mr_summary: signal(String::new()),
            mr_all_files: signal(false),
            mr_diff_sel: signal(0_usize),
            mr_diff_layout: signal("split".to_string()),
            mr_loading: signal(false),
            mr_state: signal(LoadState::Idle),
            gitlab_config: signal(GitLabConfig::default()),
            mr_draft_open: signal(false),
            mr_draft_provider: signal("gitlab".to_string()),
            mr_draft_branch_loading: signal(false),
            mr_draft_detached: signal(false),
            mr_draft_dirty_count: signal(0_i64),
            mr_draft_ahead: signal(0_i64),
            mr_draft_behind: signal(0_i64),
            mr_draft_remote_url: signal(String::new()),
            mr_draft_source: signal(String::new()),
            mr_draft_target: signal("main".to_string()),
            mr_draft_commit_msg: signal(String::new()),
            mr_draft_do_commit: signal(true),
            mr_draft_do_push: signal(true),
            mr_draft_title: signal(String::new()),
            mr_draft_desc: signal(String::new()),
            mr_draft_busy: signal(false),
            mr_draft_step_status: signal(String::new()),
            mr_draft_url: signal(String::new()),
            mr_draft_result: signal(String::new()),

            code_root: signal(String::new()),
            code_root_input: signal(String::new()),
            code_subdir: signal(String::new()),
            code_parent: signal(String::new()),
            code_entries: signal(Vec::<RepoEntry>::new()),
            code_sel_path: signal(String::new()),
            code_file_content: signal(String::new()),
            code_file_info: signal(String::new()),
            code_err: signal(String::new()),
            code_loading: signal(false),
            code_state: signal(LoadState::Idle),

            local_socket_input: signal(local_socket),
            remote_url: signal(persisted.remote_url.clone()),
            remote_token: signal(String::new()),
            remote_ca_path: signal(persisted.remote_ca_path.clone()),
            remote_insecure: signal(persisted.remote_insecure),
            doctor_report: signal(None),
            doctor_health: signal(None),
            doctor_error: signal(String::new()),
            doctor_busy: signal(false),
            dpop_jwk: signal(dpop_jwk),
            dpop_jkt: signal(dpop_jkt),
            mint_preset: signal("operator".to_string()),
            minted_token: signal(String::new()),
            mint_status: signal(String::new()),
            mint_busy: signal(false),
            gl_base_url: signal(String::new()),
            gl_token: signal(String::new()),
            gl_status: signal(String::new()),
            gl_busy: signal(false),
            policy_rules: signal(Vec::new()),
            policy_rule_scope: signal("workspace".to_string()),
            policy_rule_workspace: signal(String::new()),
            policy_rule_command: signal(String::new()),
            policy_rule_status: signal(String::new()),
            policy_rule_busy: signal(false),
            step_up_open: signal(false),
            step_up_code: signal(String::new()),
            step_up_error: signal(String::new()),
            step_up_busy: signal(false),
            dev_diagnostics: signal(persisted.dev_diagnostics),

            diff_window_open: signal(false),
            board_window_open: signal(false),
            term_window_open: signal(false),
            terminal_cwd: signal(String::new()),
            terminal_session: signal(0_u64),
        };
        if let Some(warning) = dpop_ephemeral_warning {
            store.set_notice(warning, "warn");
        }
        store
    }

    pub fn transport(&self) -> Option<Arc<dyn RpcTransport>> {
        self.infra.transport.lock().unwrap().clone()
    }

    pub fn effective_tab(&self) -> String {
        let tab = self.active_tab.get();
        if tab == "task" && self.selected_id.get().is_empty() {
            "board".to_string()
        } else {
            tab
        }
    }

    pub fn set_notice(&self, msg: impl Into<String>, tone: &str) {
        self.notice.set(msg.into());
        self.notice_tone.set(tone.to_string());
        self.notice_seq.update(|n| *n += 1);
        let ttl = if tone == "bad" { 4600 } else { 3400 };
        self.infra
            .toast_expire_ms
            .store(now_ms() + ttl, Ordering::SeqCst);
        self.toast_visible.set(true);
    }

    pub fn dismiss_toast(&self) {
        self.infra.toast_expire_ms.store(0, Ordering::SeqCst);
        self.toast_visible.set(false);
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

    pub fn start_engine_loops(&self) {
        self.start_intervals_only();
        self.connect_local_with_persist(&self.local_socket_path(), false);
    }

    pub fn start_engine_loops_with(&self, transport: Arc<dyn RpcTransport>) {
        self.start_intervals_only();
        self.infra.transport_gen.fetch_add(1, Ordering::SeqCst);
        self.reset_push_health();
        self.close_active_transports();
        self.infra.transport.lock().unwrap().replace(transport);
        self.connected.set(true);
        self.last_conn_error.set(String::new());
        self.infra
            .last_dirty_ms
            .store(now_ms().saturating_sub(1000), Ordering::SeqCst);
        self.subscribe_streams_if_needed();
        self.refresh_capabilities();
        self.refresh_all();
    }

    pub fn refresh_capabilities(&self) {
        let epoch = self.infra.conn_epoch.load(Ordering::SeqCst);
        self.capabilities.update(|cap| {
            workstation_desktop_core::reduce_capabilities(
                cap,
                workstation_desktop_core::CapabilityEvent::FetchStarted { epoch },
            );
        });
        self.rpc_silent::<CapabilityManifest, _>(
            "system.capabilities",
            json!({}),
            8,
            move |st, res| {
                st.capabilities.update(|cap| match res {
                    Ok(manifest) => {
                        workstation_desktop_core::reduce_capabilities(
                            cap,
                            workstation_desktop_core::CapabilityEvent::FetchSucceeded {
                                epoch,
                                manifest,
                            },
                        );
                    }
                    Err(e) => {
                        workstation_desktop_core::reduce_capabilities(
                            cap,
                            workstation_desktop_core::CapabilityEvent::FetchFailed {
                                epoch,
                                code: e.code,
                                message: e.message,
                            },
                        );
                    }
                });
            },
        );
    }

    pub fn has_capability(&self, capability_id: &str) -> bool {
        self.capabilities.get().has_capability(capability_id)
    }

    pub fn driver_options(&self, compact: bool) -> Vec<(String, String)> {
        self.capabilities.get().driver_options(compact)
    }

    pub fn studio_driver_options(&self, include_inherit: bool) -> Vec<(String, String)> {
        self.capabilities
            .get()
            .studio_driver_options(include_inherit)
    }

    fn start_intervals_only(&self) {
        if self.infra.intervals_started.swap(true, Ordering::SeqCst) {
            return;
        }
        let st = self.clone();
        set_interval(Duration::from_millis(110), move || {
            st.engine_tick();
        });
    }

    fn engine_tick(&self) {
        self.tick_pushes();
        self.tick_refresh_coalescer();
        self.tick_poll_fallback();
        self.tick_workflow_studio();
    }

    pub fn tick_pushes(&self) {
        let current_gen = self.infra.transport_gen.load(Ordering::SeqCst);
        let mut events: Vec<(String, Value)> = Vec::new();
        {
            let rx = self.infra.tagged_push_rx.lock().unwrap();
            for (ev_gen, ch, data) in rx.try_iter().take(1000) {
                if ev_gen == current_gen {
                    events.push((ch, data));
                }
            }
        }
        {
            let rx = self.infra.push_rx.lock().unwrap();
            events.extend(rx.try_iter().take(1000));
        }
        if events.is_empty() {
            return;
        }
        let sel = self.selected_id.get();
        let out = {
            let mut seq_guard = self.infra.last_seen_seq.lock().unwrap();
            crate::store_logic::reduce_push_batch(events, &sel, &mut seq_guard)
        };

        for lc in out.lifecycle_events {
            match lc {
                ConnectionEvent::Connecting => {
                    if self.conn_mode.get() == "wss" && !self.connected.get() {
                        self.active_scopes.set("正在完成 DPoP 鉴权…".to_string());
                    }
                }
                ConnectionEvent::Connected { scopes } => {
                    let was_connected = self.connected.get();
                    self.connected.set(true);
                    self.last_conn_error.set(String::new());
                    let mode = self.conn_mode.get();
                    if mode == "wss" {
                        self.active_scopes.set(if scopes.is_empty() {
                            "已鉴权（服务器未返回 scope 列表）".to_string()
                        } else {
                            scopes.join(", ")
                        });
                    } else {
                        self.active_scopes.set("本机全权 (local UDS)".to_string());
                    }
                    let should_notify = self
                        .infra
                        .pending_connect_notice
                        .swap(false, Ordering::SeqCst);
                    if should_notify || !was_connected {
                        if mode == "wss" {
                            self.set_notice("远程 WSS 已连接并完成 DPoP 设备绑定鉴权", "ok");
                        } else if should_notify {
                            self.set_notice("已连接到本地 UDS 服务", "ok");
                        }
                    }
                }
                ConnectionEvent::Failed { error } => {
                    self.reset_push_health();
                    let prev_err = self.last_conn_error.get();
                    self.last_conn_error.set(error.clone());
                    let mode = self.conn_mode.get();
                    if mode == "wss" {
                        self.active_scopes.set(format!("连接失败: {error}"));
                    }
                    let had_pending = self
                        .infra
                        .pending_connect_notice
                        .swap(false, Ordering::SeqCst);
                    if had_pending || prev_err != error {
                        if mode == "wss" {
                            self.set_notice(format!("远程连接失败: {error}"), "bad");
                        } else if had_pending {
                            self.set_notice(format!("本地连接失败: {error}"), "bad");
                        }
                    }
                }
                ConnectionEvent::Disconnected { reason } => {
                    self.reset_push_health();
                    self.connected.set(false);
                    self.set_dock_badge(0);
                    if let Some(r) = reason
                        && !r.is_empty()
                        && self.last_conn_error.get().is_empty()
                    {
                        self.last_conn_error.set(r);
                    }
                }
            }
        }

        if let Some(err) = out.conn_error {
            self.last_conn_error.set(err);
        }
        if let Some(conn) = out.status_conn {
            self.connected.set(conn);
            if conn {
                self.last_conn_error.set(String::new());
            } else {
                self.reset_push_health();
                self.set_dock_badge(0);
            }
        }
        if !out.notifications.is_empty() {
            let ov = self.overview.get();
            for ev in out.notifications {
                let should_send = self
                    .infra
                    .notified_events
                    .lock()
                    .unwrap()
                    .insert_if_new(&ev.dedup_key);
                if should_send {
                    let body = Self::enrich_notification_body(&ov, &ev);
                    self.infra
                        .notifier
                        .notify(&ev.title, &body, ev.sound.as_deref());
                }
            }
        }
        if out.clear_stream {
            self.stream_text.set(String::new());
        }
        if !out.text_delta.is_empty() {
            self.stream_text.update(|s| s.push_str(&out.text_delta));
        }
        if out.opened {
            self.connected.set(true);
            let epoch = self.infra.conn_epoch.fetch_add(1, Ordering::SeqCst) + 1;
            self.reset_push_health();
            self.capabilities.update(|cap| {
                workstation_desktop_core::reduce_capabilities(
                    cap,
                    workstation_desktop_core::CapabilityEvent::ConnectionReset { epoch },
                );
            });
            self.infra.stream_sub_keys.lock().unwrap().clear();
            // Reset incremental timeline cursor on connection open/reconnect so next refresh does a full tail snapshot.
            self.infra.timeline_latest_seq.store(0, Ordering::SeqCst);
            self.infra.timeline_fallback_seq.store(0, Ordering::SeqCst);
            self.infra.timeline_raw_events.lock().unwrap().clear();
            self.infra.timeline_open_tools.lock().unwrap().clear();
            self.infra.last_poll_ms.store(now_ms(), Ordering::SeqCst);
            self.subscribe_streams_if_needed();
            self.refresh_capabilities();
        }
        if out.dirty_overview || out.dirty_mission || out.dirty_timeline || out.dirty_resources {
            self.mark_dirty_scoped(
                out.dirty_overview,
                out.dirty_mission,
                out.dirty_timeline,
                out.dirty_resources,
            );
        }
    }

    pub fn tick_refresh_coalescer(&self) {
        if self.toast_visible.get() && now_ms() >= self.infra.toast_expire_ms.load(Ordering::SeqCst)
        {
            self.toast_visible.set(false);
        }
        let dirty_o = self.infra.dirty_overview.load(Ordering::SeqCst);
        let dirty_m = self.infra.dirty_mission.load(Ordering::SeqCst);
        let dirty_t = self.infra.dirty_timeline.load(Ordering::SeqCst);
        let dirty_r = self.infra.dirty_resources.load(Ordering::SeqCst);
        if !(dirty_o || dirty_m || dirty_t || dirty_r) {
            return;
        }
        let now = now_ms();
        let last = self.infra.last_dirty_ms.load(Ordering::SeqCst);
        let first = self.infra.first_dirty_ms.load(Ordering::SeqCst);
        let debounce_elapsed = now.saturating_sub(last) >= 180;
        let max_window_elapsed = first > 0 && now.saturating_sub(first) >= 600;
        if !(debounce_elapsed || max_window_elapsed) {
            return;
        }
        self.infra.first_dirty_ms.store(0, Ordering::SeqCst);
        if dirty_o {
            self.infra.dirty_overview.store(false, Ordering::SeqCst);
            self.refresh_overview();
        }
        let has_sel = !self.selected_id.get().is_empty();
        if dirty_m {
            self.infra.dirty_mission.store(false, Ordering::SeqCst);
            if has_sel {
                self.refresh_ledger();
            }
        }
        if dirty_t {
            self.infra.dirty_timeline.store(false, Ordering::SeqCst);
            if has_sel {
                self.load_timeline();
            }
        }
        if dirty_r {
            self.infra.dirty_resources.store(false, Ordering::SeqCst);
            if self.active_tab.get() == "pool" {
                self.refresh_resources();
                self.load_mobile_devices();
            }
        }
    }

    pub(crate) fn reset_push_health(&self) {
        self.infra
            .domain_push_active_epoch
            .store(0, Ordering::SeqCst);
        self.infra.hub_push_active_epoch.store(0, Ordering::SeqCst);
    }

    pub fn push_streams_healthy(&self) -> bool {
        let epoch = self.infra.conn_epoch.load(Ordering::SeqCst);
        epoch > 0
            && self.infra.domain_push_active_epoch.load(Ordering::SeqCst) == epoch
            && self.infra.hub_push_active_epoch.load(Ordering::SeqCst) == epoch
    }

    pub fn poll_fallback_interval_ms(&self) -> u64 {
        if self.push_streams_healthy() {
            HEALTHY_PUSH_POLL_INTERVAL_MS
        } else {
            FALLBACK_POLL_INTERVAL_MS
        }
    }

    pub fn should_skip_fallback_ledger_poll(&self, selected_id: &str) -> bool {
        if selected_id.is_empty() {
            return true;
        }
        let ledger = self.ledger.get_untracked();
        if ledger.task.id == selected_id && !ledger.task.status.is_empty() {
            let terminal = is_terminal_task_status(&ledger.task.status)
                || matches!(
                    ledger.task.status.as_str(),
                    "stagnated" | "budget_exhausted"
                );
            return terminal && !ledger.steer_queue.turn_in_flight;
        }
        false
    }

    pub fn tick_poll_fallback(&self) {
        if !self.connected.get_untracked() {
            return;
        }
        let now = now_ms();
        let last_poll = self.infra.last_poll_ms.load(Ordering::SeqCst);
        if now.saturating_sub(last_poll) < self.poll_fallback_interval_ms() {
            return;
        }
        if self.infra.dirty_overview.load(Ordering::SeqCst)
            || self.infra.dirty_mission.load(Ordering::SeqCst)
            || self.infra.dirty_timeline.load(Ordering::SeqCst)
        {
            return;
        }
        self.infra.last_poll_ms.store(now, Ordering::SeqCst);
        self.refresh_overview();
        let sel = self.selected_id.get_untracked();
        if self.active_tab.get_untracked() == "task"
            && !sel.is_empty()
            && !self.should_skip_fallback_ledger_poll(&sel)
        {
            self.refresh_ledger();
        }
    }

    pub fn subscribe_streams_if_needed(&self) {
        let Some(_tr) = self.transport() else { return };
        if !self.connected.get() {
            return;
        }
        let epoch = self.infra.conn_epoch.load(Ordering::SeqCst);

        if self.infra.domain_sub_epoch.load(Ordering::SeqCst) != epoch {
            self.infra.domain_sub_epoch.store(epoch, Ordering::SeqCst);
            let after_seq = *self.infra.last_seen_seq.lock().unwrap();
            let seed_tid = {
                let s = self.selected_id.get();
                if !s.is_empty() {
                    s
                } else {
                    self.overview
                        .get()
                        .missions
                        .first()
                        .map(|m| m.id.clone())
                        .unwrap_or_default()
                }
            };
            self.rpc_silent::<Value, _>(
                "context.events",
                json!({"taskId": seed_tid, "limit": 1, "tail": true}),
                10,
                move |st, res| {
                    let mut cursor = after_seq;
                    if let Ok(v) = res
                        && let Some(evs) = v.get("events").and_then(Value::as_array)
                        && let Some(last_ev) = evs.last()
                        && let Some(sq) = last_ev.get("seq").and_then(Value::as_i64)
                    {
                        cursor = cursor.max(sq);
                    }
                    *st.infra.last_seen_seq.lock().unwrap() = cursor;
                    let params = json!({
                        "channel": "workstation_domain_events",
                        "subscriptionId": format!("workstation_domain_events_{epoch}"),
                        "method": "events.subscribe",
                        "params": {"channel": "workstation_domain_events"},
                        "afterSeq": cursor,
                    });
                    if let Some(tr_b) = st.transport() {
                        let st_err = st.clone();
                        rpc_spawn(async move {
                            match blocking(move || {
                                tr_b.call("bridge.subscribe", params, Duration::from_secs(10))
                            })
                            .await
                            {
                                Ok(Ok(_)) => {
                                    if st_err.infra.conn_epoch.load(Ordering::SeqCst) == epoch {
                                        st_err
                                            .infra
                                            .domain_push_active_epoch
                                            .store(epoch, Ordering::SeqCst);
                                    }
                                }
                                Ok(Err(e)) => {
                                    log::warn!(
                                        "bridge.subscribe failed (will retry on reconnect): {e}"
                                    );
                                    let _ = st_err.infra.domain_sub_epoch.compare_exchange(
                                        epoch,
                                        0,
                                        Ordering::SeqCst,
                                        Ordering::SeqCst,
                                    );
                                    let _ = st_err.infra.domain_push_active_epoch.compare_exchange(
                                        epoch,
                                        0,
                                        Ordering::SeqCst,
                                        Ordering::SeqCst,
                                    );
                                }
                                Err(e) => {
                                    log::warn!("bridge.subscribe task error: {e}");
                                    let _ = st_err.infra.domain_sub_epoch.compare_exchange(
                                        epoch,
                                        0,
                                        Ordering::SeqCst,
                                        Ordering::SeqCst,
                                    );
                                    let _ = st_err.infra.domain_push_active_epoch.compare_exchange(
                                        epoch,
                                        0,
                                        Ordering::SeqCst,
                                        Ordering::SeqCst,
                                    );
                                }
                            }
                        });
                    }
                },
            );
            self.rpc_silent::<Value, _>(
                "live.subscribe",
                json!({"channel": "workstation_hub_push", "topic": "overview"}),
                10,
                move |st, res| match res {
                    Ok(_) => {
                        if st.infra.conn_epoch.load(Ordering::SeqCst) == epoch {
                            st.infra
                                .hub_push_active_epoch
                                .store(epoch, Ordering::SeqCst);
                        }
                    }
                    Err(e) => {
                        log::warn!(
                            "live.subscribe(overview) failed (will retry on reconnect): {e}"
                        );
                        let _ = st.infra.hub_push_active_epoch.compare_exchange(
                            epoch,
                            0,
                            Ordering::SeqCst,
                            Ordering::SeqCst,
                        );
                    }
                },
            );
        }

        let tid = self.selected_id.get();
        if tid.is_empty() {
            return;
        }
        let key = format!("{epoch}:{tid}");
        let already = {
            let mut set = self.infra.stream_sub_keys.lock().unwrap();
            if set.contains(&key) {
                true
            } else {
                set.insert(key.clone());
                false
            }
        };
        if already {
            return;
        }
        let ch_name = format!("workstation_stream:{tid}");
        let topic = format!("task_stream:{tid}");
        self.rpc_silent::<Value, _>(
            "live.subscribe",
            json!({"channel": ch_name, "topic": topic}),
            10,
            move |st, res| {
                if let Err(e) = res {
                    log::warn!("live.subscribe({topic}) failed: {e}");
                    st.infra.stream_sub_keys.lock().unwrap().remove(&key);
                }
            },
        );
    }

    pub fn local_socket_path(&self) -> String {
        self.infra.local_socket.lock().unwrap().clone()
    }

    fn close_active_transports(&self) {
        let prev_transport = self.infra.transport.lock().unwrap().take();
        let prev_local = self.infra.local_client.lock().unwrap().take();
        if let Some(prev) = prev_transport {
            prev.close();
        }
        if let Some(prev) = prev_local {
            prev.close();
        }
    }

    pub fn persist_connection_config(&self, mode: &str) {
        let mut cfg = DesktopConfig::load_default();
        cfg.transport_mode = if mode == "wss" {
            "wss".to_string()
        } else {
            "uds".to_string()
        };
        cfg.local_socket_path = self.local_socket_path();
        cfg.remote_url = self.remote_url.get().trim().to_string();
        cfg.remote_ca_path = self.remote_ca_path.get().trim().to_string();
        cfg.remote_insecure = self.remote_insecure.get();
        cfg.recent_repos = self.recent_repos.get();
        cfg.dev_diagnostics = self.dev_diagnostics.get();
        let _ = cfg.save_default();
    }

    pub fn set_dev_diagnostics(&self, enabled: bool) {
        self.dev_diagnostics.set(enabled);
        if !enabled {
            set_fps_enabled(false);
        }
        let mut cfg = DesktopConfig::load_default();
        cfg.dev_diagnostics = enabled;
        let _ = cfg.save_default();
    }

    pub fn most_recent_valid_repo(&self) -> Option<String> {
        self.recent_repos
            .get()
            .into_iter()
            .find(|p| !p.trim().is_empty() && std::path::Path::new(p.trim()).is_dir())
    }

    pub fn record_recent_repo(&self, path: &str) {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return;
        }
        let mut cfg = DesktopConfig::load_default();
        cfg.recent_repos = self.recent_repos.get();
        cfg.record_recent_repo(trimmed);
        self.recent_repos.set(cfg.recent_repos.clone());
        let _ = cfg.save_default();
    }

    pub fn select_recent_repo(&self, path: &str) {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return;
        }
        self.launch_cwd.set(trimmed.to_string());
        self.record_recent_repo(trimmed);
    }

    pub fn recent_repo_candidates(&self) -> Vec<String> {
        let mut out = Vec::new();
        for p in self.recent_repos.get() {
            let t = p.trim();
            if !t.is_empty() && !out.iter().any(|x| x == t) {
                out.push(t.to_string());
            }
        }
        for m in &self.overview.get().missions {
            let dir = if !m.effective_cwd.trim().is_empty() {
                m.effective_cwd.trim()
            } else {
                m.cwd.trim()
            };
            if !dir.is_empty() && !out.iter().any(|x| x == dir) {
                out.push(dir.to_string());
            }
        }
        out.truncate(8);
        out
    }

    pub fn retry_connection(&self) {
        if self.conn_mode.get() == "wss" {
            self.connect_remote();
        } else {
            let sock = self.local_socket_input.get();
            self.connect_local(&sock);
        }
    }

    fn make_transport_callbacks(&self, tgen: u64) -> (LifecycleCallback, PushCallback) {
        let infra_push = Arc::clone(&self.infra);
        let infra_lc = Arc::clone(&self.infra);
        let push_cb: PushCallback = Arc::new(move |channel, data| {
            if infra_push.transport_gen.load(Ordering::SeqCst) == tgen {
                let _ = infra_push.tagged_push_tx.send((tgen, channel, data));
            }
        });
        let lifecycle_cb: LifecycleCallback = Arc::new(move |ev| {
            if infra_lc.transport_gen.load(Ordering::SeqCst) != tgen {
                return;
            }
            let payload = match ev {
                ConnectionEvent::Connecting => json!({"kind": "connecting"}),
                ConnectionEvent::Connected { scopes } => {
                    json!({"kind": "connected", "scopes": scopes})
                }
                ConnectionEvent::Failed { error } => json!({"kind": "failed", "error": error}),
                ConnectionEvent::Disconnected { reason } => {
                    json!({"kind": "disconnected", "reason": reason})
                }
            };
            let _ = infra_lc.tagged_push_tx.send((
                tgen,
                "workstation_nsh_lifecycle".to_string(),
                payload,
            ));
        });
        (lifecycle_cb, push_cb)
    }

    pub fn connect_local(&self, socket_path: &str) {
        self.connect_local_with_persist(socket_path, true);
    }

    fn connect_local_with_persist(&self, socket_path: &str, persist: bool) {
        let path = if socket_path.trim().is_empty() {
            default_local_socket()
        } else {
            socket_path.trim().to_string()
        };
        *self.infra.local_socket.lock().unwrap() = path.clone();
        self.local_socket_input.set(path.clone());
        *self.infra.last_seen_seq.lock().unwrap() = 0;
        self.infra.domain_sub_epoch.store(0, Ordering::SeqCst);
        self.reset_push_health();
        self.infra.stream_sub_keys.lock().unwrap().clear();

        let tgen = self.infra.transport_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let epoch = self.infra.conn_epoch.fetch_add(1, Ordering::SeqCst) + 1;
        self.capabilities.update(|cap| {
            workstation_desktop_core::reduce_capabilities(
                cap,
                workstation_desktop_core::CapabilityEvent::ConnectionReset { epoch },
            );
        });
        self.close_active_transports();
        self.connected.set(false);
        self.set_dock_badge(0);
        self.last_conn_error.set(String::new());
        self.infra
            .pending_connect_notice
            .store(persist, Ordering::SeqCst);

        let (lifecycle_cb, push_cb) = self.make_transport_callbacks(tgen);
        let client = UdsClient::new_with_lifecycle(path.clone(), lifecycle_cb, push_cb);
        let tr: Arc<dyn RpcTransport> = client.clone();
        self.infra.local_client.lock().unwrap().replace(client);
        self.infra.transport.lock().unwrap().replace(tr);
        self.conn_mode.set("uds".to_string());
        self.conn_endpoint.set(path);
        self.active_scopes.set("本机全权 (local UDS)".to_string());
        if persist {
            self.persist_connection_config("uds");
            self.set_notice("正在连接本地 UDS 服务…", "info");
        }
        self.infra
            .last_dirty_ms
            .store(now_ms().saturating_sub(1000), Ordering::SeqCst);
        self.mark_dirty(true);
    }

    pub fn connect_remote(&self) {
        let raw_url = self.remote_url.get().trim().to_string();
        let token = self.remote_token.get().trim().to_string();
        if raw_url.is_empty() || token.is_empty() {
            let msg = "远程连接需要填写 wss:// 地址与 Token（可点下方一键签发 Token）";
            self.last_conn_error.set(msg.to_string());
            self.set_notice(msg, "warn");
            return;
        }
        if let Err(e) = WsClient::validate_url(&raw_url) {
            let msg = format!("创建远程连接失败: {e}");
            self.last_conn_error.set(msg.clone());
            self.set_notice(msg, "bad");
            return;
        }
        let ca_path = self.remote_ca_path.get().trim().to_string();
        let ca_pem = if ca_path.is_empty() {
            None
        } else {
            match std::fs::read(&ca_path) {
                Ok(b) => Some(b),
                Err(e) => {
                    let msg = format!("读取 CA 证书失败: {e}");
                    self.last_conn_error.set(msg.clone());
                    self.set_notice(msg, "bad");
                    return;
                }
            }
        };
        let tgen = self.infra.transport_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let epoch = self.infra.conn_epoch.fetch_add(1, Ordering::SeqCst) + 1;
        self.capabilities.update(|cap| {
            workstation_desktop_core::reduce_capabilities(
                cap,
                workstation_desktop_core::CapabilityEvent::ConnectionReset { epoch },
            );
        });
        self.close_active_transports();
        self.connected.set(false);
        self.set_dock_badge(0);
        self.last_conn_error.set(String::new());
        self.active_scopes.set("正在完成 DPoP 鉴权…".to_string());
        *self.infra.last_seen_seq.lock().unwrap() = 0;
        self.infra.domain_sub_epoch.store(0, Ordering::SeqCst);
        self.reset_push_health();
        self.infra.stream_sub_keys.lock().unwrap().clear();
        self.infra
            .pending_connect_notice
            .store(true, Ordering::SeqCst);

        let (lifecycle_cb, push_cb) = self.make_transport_callbacks(tgen);
        match WsClient::new_with_lifecycle(
            &raw_url,
            &token,
            self.infra.dpop.clone(),
            ca_pem,
            self.remote_insecure.get(),
            lifecycle_cb,
            push_cb,
        ) {
            Ok(ws) => {
                let tr: Arc<dyn RpcTransport> = ws;
                self.infra.transport.lock().unwrap().replace(tr);
                self.conn_mode.set("wss".to_string());
                self.conn_endpoint.set(raw_url);
                self.persist_connection_config("wss");
                self.set_notice("正在连接远程服务器并完成 DPoP 设备绑定鉴权…", "info");
            }
            Err(e) => {
                let msg = format!("创建远程连接失败: {e}");
                self.last_conn_error.set(msg.clone());
                self.set_notice(msg, "bad");
            }
        }
    }

    pub fn rpc_do<T, F>(&self, method: &str, params: Value, timeout_secs: u64, apply: F)
    where
        T: DeserializeOwned + 'static,
        F: FnOnce(Store, T) + 'static,
    {
        let Some(tr) = self.transport() else {
            self.set_notice("尚未配置 Server 连接", "bad");
            return;
        };
        let method_s = method.to_string();
        let method_err = method.to_string();
        let st = self.clone();
        rpc_spawn(async move {
            let join =
                blocking(move || tr.call(&method_s, params, Duration::from_secs(timeout_secs)))
                    .await;
            match join {
                Ok(Ok(v)) => match serde_json::from_value::<T>(v) {
                    Ok(val) => apply(st, val),
                    Err(e) => {
                        st.connected.set(true);
                        st.set_notice(format!("{method_err} 响应解析失败: {e}"), "bad");
                    }
                },
                Ok(Err(e)) => st.set_notice(format!("{method_err}: {e}"), "bad"),
                Err(e) => st.set_notice(format!("后台任务异常: {e}"), "bad"),
            }
        });
    }

    pub fn rpc_silent<T, F>(&self, method: &str, params: Value, timeout_secs: u64, apply: F)
    where
        T: DeserializeOwned + 'static,
        F: FnOnce(Store, Result<T, RpcError>) + 'static,
    {
        let Some(tr) = self.transport() else {
            apply(
                self.clone(),
                Err(RpcError::new("BRIDGE_UNAVAILABLE", "未连接")),
            );
            return;
        };
        let method_s = method.to_string();
        let st = self.clone();
        rpc_spawn(async move {
            let join =
                blocking(move || tr.call(&method_s, params, Duration::from_secs(timeout_secs)))
                    .await;
            let out = match join {
                Ok(Ok(v)) => serde_json::from_value::<T>(v)
                    .map_err(|e| RpcError::new("DECODE_ERROR", e.to_string())),
                Ok(Err(e)) => Err(e),
                Err(e) => Err(RpcError::new("JOIN_ERROR", e.to_string())),
            };
            apply(st, out);
        });
    }

    pub fn run_self_test_rpc(socket_path: &str) -> Result<Value, RpcError> {
        let client = UdsClient::new(
            socket_path,
            Arc::new(|_| {}),
            Arc::new(|_, _| {}),
            Arc::new(|| {}),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while !client.is_connected() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        let health: Value =
            call_typed(&*client, "system.health", json!({}), Duration::from_secs(5))?;
        let engine = health.get("engine").and_then(Value::as_str).unwrap_or("");
        if engine != "rust-workstation-server" {
            return Err(RpcError::new(
                "ENGINE_MISMATCH",
                format!("expected rust-workstation-server, got {engine}"),
            ));
        }
        let ov: Overview = call_typed(
            &*client,
            "workstation.overview",
            json!({"limit": 10}),
            Duration::from_secs(5),
        )?;
        let res: Resources = call_typed(
            &*client,
            "workstation.resources",
            json!({}),
            Duration::from_secs(10),
        )?;
        let out = json!({
            "ok": true,
            "engine": engine,
            "pid": std::process::id(),
            "tasks": ov.missions.len(),
            "attention": ov.attention.total,
            "poolSlots": res.pool_slots.len(),
            "ui": "NSH (Native Shell) pure Rust, zero WebView, zero QuickJS",
        });
        client.close();
        Ok(out)
    }
}

pub fn default_local_socket() -> String {
    if let Ok(v) = std::env::var("WORKSTATION_CORE_SOCKET")
        && !v.is_empty()
    {
        return v;
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    format!("{home}/.workstation/workstation.sock")
}

pub(crate) fn rpc_spawn<F>(future: F) -> Spawned<F::Output>
where
    F: std::future::Future<Output = ()> + 'static,
{
    Owner::detached().run(|| spawn(future))
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn pty_spawn(cwd: &str, cols: u16, rows: u16) -> std::io::Result<Arc<PtySession>> {
    PtySession::spawn_shell(cwd, cols, rows)
}

#[cfg(test)]
mod signal_perf_tests {
    use super::*;
    use crate::views::task_nav::{filter_missions, has_matching_mission};
    use crate::views::task_workspace::{current_task_lifecycle_state, pipeline_now};
    use nsh_core::element::Size;
    use nsh_engine::{Clock, EngineConfig, Root};
    use nsh_testing::Headless;
    use std::sync::OnceLock;
    use std::sync::atomic::AtomicUsize;

    fn make_large_overview(mission_count: usize) -> Overview {
        let missions = (0..mission_count)
            .map(|i| TaskSummary {
                id: format!("task_{i:03}"),
                title: format!("Autonomous mission #{i}"),
                objective: format!("Refactor subsystem {i} with full verification"),
                status: if i % 5 == 0 {
                    "waiting_gate".to_string()
                } else if i % 3 == 0 {
                    "running".to_string()
                } else {
                    "done".to_string()
                },
                mode: "autonomy".to_string(),
                driver_kind: "omp-rpc".to_string(),
                autonomy_profile: "A2".to_string(),
                spent_usd: 0.05 * (i as f64),
                attempt: 1,
                max_attempts: 4,
                updated_at: 10_000 + i as i64,
                cwd: format!("/workspace/repo_{i}"),
                effective_cwd: format!("/workspace/repo_{i}"),
                phase_text: "running checks".to_string(),
                archived_at: if i >= mission_count.saturating_sub(5) {
                    Some(12_000)
                } else {
                    None
                },
                ..TaskSummary::default()
            })
            .collect();
        Overview {
            attention: AttentionBlock::default(),
            missions,
            open_gates: Vec::new(),
            stats: OverviewStats {
                active_tasks: 30,
                open_gates: 20,
                done_tasks: 50,
                failed_tasks: 0,
                attention_count: 20,
            },
        }
    }

    fn make_large_mission(task_id: &str, checkpoint_count: usize) -> Mission {
        let checkpoints = (0..checkpoint_count)
            .map(|i| Checkpoint {
                id: format!("cp_{i:03}"),
                task_id: task_id.to_string(),
                run_id: format!("run_{i:03}"),
                attempt: (i + 1) as i64,
                tree_oid: format!("oid_{i:03}"),
                tree_hash: format!("hash_{i:03}"),
                ref_name: format!("refs/workstation/{i}"),
                created_at: 20_000 + i as i64,
            })
            .collect();
        Mission {
            task: TaskRecord {
                id: task_id.to_string(),
                title: "Large 50-checkpoint mission".to_string(),
                objective: "Benchmark Arc signal sharing".to_string(),
                status: "running".to_string(),
                mode: "autonomy".to_string(),
                driver_kind: "omp-rpc".to_string(),
                cwd: "/workspace/repo_0".to_string(),
                effective_cwd: "/workspace/repo_0".to_string(),
                isolation_mode: "in-place".to_string(),
                autonomy_profile: "A2".to_string(),
                attempt: 2,
                max_attempts: 4,
                ..TaskRecord::default()
            },
            mode: "autonomy".to_string(),
            phase_text: "Executing verification".to_string(),
            is_git_repo: true,
            checkpoints,
            mobile_runs: vec![MobileRun {
                id: "mrun_1".to_string(),
                task_id: task_id.to_string(),
                platform: "ios".to_string(),
                status: "passed".to_string(),
                passed: true,
                summary: "iOS smoke passed".to_string(),
                ..MobileRun::default()
            }],
            ..Mission::default()
        }
    }

    struct StaticFixtureTransport {
        overview_json: Value,
        mission_json: Value,
    }

    impl RpcTransport for StaticFixtureTransport {
        fn call(
            &self,
            method: &str,
            _params: Value,
            _timeout: Duration,
        ) -> Result<Value, RpcError> {
            match method {
                "workstation.overview" => Ok(self.overview_json.clone()),
                "workstation.mission" => Ok(self.mission_json.clone()),
                "context.events" => Ok(json!({"events": []})),
                "bridge.subscribe" | "live.subscribe" => Ok(json!({"ok": true})),
                _ => Ok(json!({})),
            }
        }
        fn is_connected(&self) -> bool {
            true
        }
        fn kind_label(&self) -> String {
            "static-fixture".to_string()
        }
        fn endpoint_label(&self) -> String {
            "mock://static-fixture".to_string()
        }
        fn close(&self) {}
    }

    #[derive(Default)]
    struct PerfCounters {
        ov_writes: AtomicUsize,
        ov_state_writes: AtomicUsize,
        ledger_writes: AtomicUsize,
        ledger_state_writes: AtomicUsize,
        mobile_writes: AtomicUsize,
        lifecycle_fires: AtomicUsize,
    }

    type StoreAction = Box<dyn FnOnce(&Store) + Send + 'static>;

    fn perf_counters() -> &'static PerfCounters {
        static COUNTERS: OnceLock<PerfCounters> = OnceLock::new();
        COUNTERS.get_or_init(PerfCounters::default)
    }

    fn perf_action_slot() -> &'static Mutex<Option<StoreAction>> {
        static SLOT: OnceLock<Mutex<Option<StoreAction>>> = OnceLock::new();
        SLOT.get_or_init(|| Mutex::new(None))
    }

    #[component]
    fn PerfRoot() -> impl IntoElement {
        let ov_fixture = make_large_overview(100);
        let mission_fixture = make_large_mission("task_000", 50);
        let transport = Arc::new(StaticFixtureTransport {
            overview_json: serde_json::to_value(&ov_fixture).unwrap(),
            mission_json: serde_json::to_value(&mission_fixture).unwrap(),
        });
        let st = Store::with_transport(transport);
        let c = perf_counters();

        let st_ov = st.clone();
        effect(move || {
            let _ = st_ov.overview.get();
            c.ov_writes.fetch_add(1, Ordering::SeqCst);
        });
        let st_ovs = st.clone();
        effect(move || {
            let _ = st_ovs.overview_state.get();
            c.ov_state_writes.fetch_add(1, Ordering::SeqCst);
        });
        let st_l = st.clone();
        effect(move || {
            let _ = st_l.ledger.get();
            c.ledger_writes.fetch_add(1, Ordering::SeqCst);
        });
        let st_ls = st.clone();
        effect(move || {
            let _ = st_ls.ledger_state.get();
            c.ledger_state_writes.fetch_add(1, Ordering::SeqCst);
        });
        let st_m = st.clone();
        effect(move || {
            let _ = st_m.mobile_runs.get();
            c.mobile_writes.fetch_add(1, Ordering::SeqCst);
        });
        let st_lc = st.clone();
        effect(move || {
            let _ = current_task_lifecycle_state(&st_lc);
            c.lifecycle_fires.fetch_add(1, Ordering::SeqCst);
        });

        let st_act = st.clone();
        view().w_full().h_full().child(
            nsh_base::button()
                .test_id("btn-perf-action")
                .on_press(move || {
                    if let Some(act) = perf_action_slot().lock().unwrap().take() {
                        act(&st_act);
                    }
                })
                .child(text("run")),
        )
    }

    fn run_on_perf(app: &mut Headless, f: impl FnOnce(&Store) + Send + 'static) {
        *perf_action_slot().lock().unwrap() = Some(Box::new(f));
        app.press("id:btn-perf-action")
            .expect("press perf action button");
        app.settle();
    }

    fn pump_perf(app: &mut Headless) {
        for _ in 0..8 {
            app.run_for(Duration::from_millis(40)).ok();
            app.settle();
            std::thread::sleep(Duration::from_millis(12));
        }
    }

    fn perf_serial_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    #[test]
    fn arc_signals_eq_guards_and_view_helpers_avoid_clone_churn() {
        let _serial = perf_serial_lock().lock().unwrap_or_else(|e| e.into_inner());
        let mut cfg = EngineConfig::new(Root::of::<PerfRoot>());
        cfg.viewport = Size::new(px(800.0), px(600.0));
        cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000));
        let mut app = Headless::start(cfg).expect("start headless instrumentation harness");
        app.first_render().expect("first render");

        // Initial load transitions Idle -> Loading -> Ready and populates Arc snapshots.
        run_on_perf(&mut app, |st| {
            st.selected_id.set("task_000".to_string());
            st.refresh_overview();
            st.refresh_ledger();
        });
        pump_perf(&mut app);

        let ov_arc_slot: Arc<Mutex<Option<Arc<Overview>>>> = Arc::new(Mutex::new(None));
        let ledger_arc_slot: Arc<Mutex<Option<Arc<Mission>>>> = Arc::new(Mutex::new(None));
        let ov_s = ov_arc_slot.clone();
        let l_s = ledger_arc_slot.clone();
        run_on_perf(&mut app, move |st| {
            assert_eq!(st.overview.get_untracked().missions.len(), 100);
            assert_eq!(st.ledger.get_untracked().checkpoints.len(), 50);
            assert_eq!(st.overview_state.get_untracked(), LoadState::Ready(()));
            assert_eq!(st.ledger_state.get_untracked(), LoadState::Ready(()));
            *ov_s.lock().unwrap() = Some(st.overview.get_untracked());
            *l_s.lock().unwrap() = Some(st.ledger.get_untracked());
        });

        let c = perf_counters();
        let base_ov_writes = c.ov_writes.load(Ordering::SeqCst);
        let base_ov_state_writes = c.ov_state_writes.load(Ordering::SeqCst);
        let base_ledger_writes = c.ledger_writes.load(Ordering::SeqCst);
        let base_ledger_state_writes = c.ledger_state_writes.load(Ordering::SeqCst);
        let base_mobile_writes = c.mobile_writes.load(Ordering::SeqCst);

        // Repeat 5 identical polls: zero signal writes and identical Arc allocations.
        for _ in 0..5 {
            run_on_perf(&mut app, |st| {
                st.refresh_overview();
                st.refresh_ledger();
            });
            pump_perf(&mut app);
        }

        let ov_before = ov_arc_slot.lock().unwrap().clone().unwrap();
        let ledger_before = ledger_arc_slot.lock().unwrap().clone().unwrap();

        let ov_chk = ov_before.clone();
        let l_chk = ledger_before.clone();
        run_on_perf(&mut app, move |st| {
            assert!(Arc::ptr_eq(&st.overview.get_untracked(), &ov_chk));
            assert!(Arc::ptr_eq(&st.ledger.get_untracked(), &l_chk));

            // Verify O(1) Arc handle sharing across repeated reads and helpers.
            for _ in 0..25 {
                let ov_read = st.overview.get_untracked();
                let ledger_read = st.ledger.get_untracked();
                assert!(Arc::ptr_eq(&ov_read, &ov_chk));
                assert!(Arc::ptr_eq(&ledger_read, &l_chk));
                let stages = pipeline_now(st);
                assert_eq!(stages[0], crate::store_logic::StageState::Done);
                assert!(st.checkpoint_by_id("cp_049").is_some());
            }

            // Verify has_matching_mission matches !filter_missions().is_empty() across filters and search queries.
            for filter in ["all", "active", "gates", "archived"] {
                st.task_filter.set(filter.to_string());
                for query in ["", "mission #42", "nonexistent-xyz-query"] {
                    st.task_search.set(query.to_string());
                    assert_eq!(
                        has_matching_mission(st),
                        !filter_missions(st).is_empty(),
                        "has_matching_mission mismatch for filter={filter} query={query}"
                    );
                }
            }
        });

        assert_eq!(c.ov_writes.load(Ordering::SeqCst), base_ov_writes);
        assert_eq!(
            c.ov_state_writes.load(Ordering::SeqCst),
            base_ov_state_writes
        );
        assert_eq!(c.ledger_writes.load(Ordering::SeqCst), base_ledger_writes);
        assert_eq!(
            c.ledger_state_writes.load(Ordering::SeqCst),
            base_ledger_state_writes
        );
        assert_eq!(c.mobile_writes.load(Ordering::SeqCst), base_mobile_writes);

        // Verify current_task_lifecycle_state does NOT subscribe to st.overview when ledger matches selected_id.
        let lc_before_unrelated_ov = c.lifecycle_fires.load(Ordering::SeqCst);
        let ov_clone_base = ov_before.clone();
        run_on_perf(&mut app, move |st| {
            let mut modified_ov = (*ov_clone_base).clone();
            modified_ov.stats.active_tasks += 1;
            st.overview.set(Arc::new(modified_ov));
        });
        app.settle();
        assert_eq!(
            c.lifecycle_fires.load(Ordering::SeqCst),
            lc_before_unrelated_ov,
            "current_task_lifecycle_state should not re-run on unrelated overview updates when ledger has selected task"
        );
    }

    struct FailingBridgeTransport {
        last_err: Option<String>,
    }

    impl RpcTransport for FailingBridgeTransport {
        fn call(
            &self,
            method: &str,
            _params: Value,
            _timeout: Duration,
        ) -> Result<Value, RpcError> {
            Err(RpcError::new(
                "BRIDGE_UNAVAILABLE",
                format!("{method}: WSS 尚未连接或正在重连"),
            ))
        }

        fn is_connected(&self) -> bool {
            false
        }

        fn kind_label(&self) -> String {
            "远程 WSS".to_string()
        }

        fn endpoint_label(&self) -> String {
            "wss://test.local/ws".to_string()
        }

        fn last_error(&self) -> Option<String> {
            self.last_err.clone()
        }

        fn close(&self) {}
    }

    #[test]
    fn refresh_overview_bridge_unavailable_preserves_exact_transport_error() {
        let _serial = perf_serial_lock().lock().unwrap_or_else(|e| e.into_inner());
        let mut cfg = EngineConfig::new(Root::of::<PerfRoot>());
        cfg.viewport = Size::new(px(800.0), px(600.0));
        cfg.clock = Clock::manual(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000));
        let mut app = Headless::start(cfg).expect("start headless harness");
        app.first_render().expect("first render");

        // Case 1: transport.last_error() holds the exact WSS auth.login failure while
        // workstation.overview returns generic BRIDGE_UNAVAILABLE during backoff.
        run_on_perf(&mut app, |st| {
            st.infra
                .transport
                .lock()
                .unwrap()
                .replace(Arc::new(FailingBridgeTransport {
                    last_err: Some("WSS auth.login failed: invalid token".to_string()),
                }));
            st.last_conn_error.set(String::new());
            st.refresh_overview();
        });
        pump_perf(&mut app);
        run_on_perf(&mut app, |st| {
            assert_eq!(
                st.last_conn_error.get_untracked(),
                "WSS auth.login failed: invalid token",
                "BRIDGE_UNAVAILABLE must surface transport.last_error() instead of generic reconnecting message"
            );
        });

        // Case 2: transport.last_error() is None, but last_conn_error already holds an exact error.
        run_on_perf(&mut app, |st| {
            st.infra
                .transport
                .lock()
                .unwrap()
                .replace(Arc::new(FailingBridgeTransport { last_err: None }));
            st.last_conn_error
                .set("WSS auth.login failed: existing".to_string());
            st.refresh_overview();
        });
        pump_perf(&mut app);
        run_on_perf(&mut app, |st| {
            assert_eq!(
                st.last_conn_error.get_untracked(),
                "WSS auth.login failed: existing",
                "BRIDGE_UNAVAILABLE must not clobber existing last_conn_error"
            );
        });
    }
}
