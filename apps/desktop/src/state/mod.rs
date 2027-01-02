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
mod intents;
mod launch;
mod mobile_pool;
mod rpc;
mod settings;
pub mod studio_bridge;
mod task;
mod terminal;
#[cfg(test)]
mod tests;
mod workflow_edit;
pub mod workflow_studio;

pub use connection::{DesktopPaths, default_local_socket};
pub use gitlab::{DraftMrResult, DraftStepStatus};
pub use intents::{DesktopIntent, DiffTarget};
pub(crate) use rpc::rpc_spawn;
pub use rpc::{now_ms, pty_spawn};
pub use terminal::{
    TerminalCwdState, TerminalService, TerminalStatus, resolve_terminal_cwd_from_parts,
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
    pub mr_last_poll_ms: AtomicU64,
}

#[derive(Clone)]
pub struct Store {
    pub infra: Arc<StoreInfra>,

    connected: Signal<bool>,
    conn_state: Signal<workstation_desktop_core::ConnectionState>,
    conn_mode: Signal<String>,
    conn_endpoint: Signal<String>,
    active_scopes: Signal<String>,
    capabilities: Signal<workstation_desktop_core::CapabilityState>,
    last_conn_error: Signal<String>,
    notice: Signal<String>,
    notice_tone: Signal<String>,
    toast_visible: Signal<bool>,
    theme_epoch: Signal<u64>,
    theme_modal_open: Signal<bool>,
    theme_id: Signal<String>,

    active_tab: Signal<String>,
    sidebar_open: Signal<bool>,
    selected_id: Signal<String>,
    overview: Signal<Arc<Overview>>,
    overview_state: Signal<LoadState<()>>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub task_search: Signal<String>,
    task_filter: Signal<String>,
    board_filter: Signal<String>,

    ledger: Signal<Arc<Mission>>,
    ledger_state: Signal<LoadState<()>>,
    detail_tab: Signal<String>,
    timeline: Signal<Arc<Vec<Arc<TimelineItem>>>>,
    timeline_state: Signal<LoadState<()>>,
    timeline_has_more: Signal<bool>,
    timeline_oldest_seq: Signal<i64>,
    timeline_loading_older: Signal<bool>,
    stream_text: Signal<String>,
    stream_thought: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub steer_text: Signal<String>,
    steer_mode: Signal<String>,
    steer_attachments: Signal<Vec<workstation_desktop_core::ComposerAttachment>>,
    steer_mention_open: Signal<bool>,
    mention_files: Signal<Vec<String>>,
    mention_diffs: Signal<Vec<String>>,
    mention_loading: Signal<bool>,

    busy_gate: Signal<String>,
    focused_gate_id: Signal<String>,
    gate_input_error_id: Signal<String>,
    gate_input_error: Signal<String>,
    cancel_modal_open: Signal<bool>,
    cancel_target_id: Signal<String>,
    cancel_target_title: Signal<String>,
    rewind_modal_open: Signal<bool>,
    rewind_target_checkpoint: Signal<Option<Checkpoint>>,
    rewind_busy: Signal<bool>,
    fork_modal_open: Signal<bool>,
    fork_target_checkpoint: Signal<Option<Checkpoint>>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub fork_title: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub fork_prompt: Signal<String>,
    fork_busy: Signal<bool>,
    lifecycle_busy: Signal<BTreeMap<String, &'static str>>,

    wf_graph_nodes: Signal<Vec<NodeViewDto>>,
    wf_graph_version: Signal<i64>,
    wf_max_parallel: Signal<String>,
    wf_graph_supported: Signal<bool>,
    wf_graph_error: Signal<String>,
    wf_node_modal_open: Signal<bool>,
    wf_edit_target_id: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub wf_node_id: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub wf_node_title: Signal<String>,
    wf_node_kind: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub wf_node_goal: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub wf_node_command: Signal<String>,
    wf_node_deps: Signal<String>,
    wf_node_reset_rerun: Signal<bool>,
    wf_remove_open: Signal<bool>,
    wf_remove_target_id: Signal<String>,
    wf_remove_preview: Signal<String>,
    wf_busy: Signal<bool>,
    pub wf_studio: workflow_studio::WorkflowStudioState,

    diff_files: Signal<Arc<Vec<Arc<DiffFileEntry>>>>,
    diff_patch: Signal<Arc<String>>,
    diff_summary: Signal<String>,
    diff_sel: Signal<usize>,
    diff_all_files: Signal<bool>,
    diff_layout: Signal<String>,
    diff_loading: Signal<bool>,
    diff_error: Signal<String>,
    diff_mutating: Signal<bool>,
    diff_discard_target: Signal<String>,
    diff_discard_untracked: Signal<bool>,
    diff_discard_hunk_header: Signal<String>,
    diff_discard_hunk_patch: Signal<String>,
    diff_review_open: Signal<bool>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub diff_review_line_range: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub diff_review_input: Signal<String>,
    diff_review_queue: Signal<Vec<DiffReviewComment>>,
    diff_review_sending: Signal<bool>,
    diff_review_confirm_clear: Signal<bool>,
    diff_apply_busy: Signal<bool>,
    diff_apply_feedback: Signal<Option<ApplyToBaseFeedback>>,
    workspace_path_menu_open: Signal<bool>,
    code_path_menu_open: Signal<bool>,
    detected_editors: Signal<Vec<crate::editor::DetectedEditor>>,

    resources: Signal<Resources>,
    resources_state: Signal<LoadState<()>>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub pool_path: Signal<String>,
    pool_subtab: Signal<String>,

    mobile_devices: Signal<Vec<MobileDevice>>,
    mobile_devices_state: Signal<LoadState<()>>,
    mobile_device_busy: Signal<BTreeMap<String, &'static str>>,
    mobile_platform_filter: Signal<String>,
    mobile_runs: Signal<Vec<MobileRun>>,
    mobile_all_runs: Signal<Vec<MobileRun>>,
    mobile_all_runs_state: Signal<LoadState<()>>,
    mobile_sel_run: Signal<usize>,
    mobile_sel_shot: Signal<usize>,
    mobile_sel_from_all: Signal<bool>,
    mobile_shot_uri: Signal<String>,
    mobile_all_sel_run: Signal<usize>,
    mobile_all_sel_shot: Signal<usize>,
    mobile_all_shot_uri: Signal<String>,
    shot_zoom_open: Signal<bool>,
    mobile_busy: Signal<bool>,
    mobile_runs_state: Signal<LoadState<()>>,

    ctx_subtab: Signal<String>,
    capsule_driver: Signal<String>,
    capsule_md: Signal<String>,
    capsule_meta: Signal<String>,
    capsule_loading: Signal<bool>,

    composer_open: Signal<bool>,
    composer_advanced_open: Signal<bool>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub launch_goal: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub launch_cwd: Signal<String>,
    launch_attachments: Signal<Vec<workstation_desktop_core::ComposerAttachment>>,
    launch_mention_open: Signal<bool>,
    recent_repos: Signal<Vec<String>>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub launch_verify: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub launch_protected: Signal<String>,
    launch_mode: Signal<String>,
    launch_tpl_choice: Signal<String>,
    launch_iso: Signal<String>,
    launch_auto: Signal<String>,
    launch_driver: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub launch_acp_cmd: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub launch_model: Signal<String>,
    launch_reasoning_effort: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub launch_max_attempts: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub launch_budget: Signal<String>,
    launch_mobile_on: Signal<bool>,
    launch_mobile_plat: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub launch_mobile_assert: Signal<String>,
    launch_busy: Signal<bool>,

    omni_open: Signal<bool>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub omni_goal: Signal<String>,
    omni_mode: Signal<String>,
    omni_warroom: Signal<bool>,
    omni_attachments: Signal<Vec<workstation_desktop_core::ComposerAttachment>>,
    omni_mention_open: Signal<bool>,

    mr_provider: Signal<String>,
    mr_gh_repo: Signal<String>,
    mr_gh_auth_error: Signal<String>,
    mr_checks: Signal<Vec<PrCheckItem>>,
    mr_checks_loading: Signal<bool>,
    mr_comments: Signal<Vec<PrCommentItem>>,
    mr_comments_loading: Signal<bool>,
    mr_steer_sending: Signal<bool>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub mr_project_id: Signal<String>,
    mr_state_filter: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub mr_search: Signal<String>,
    mr_list: Signal<Vec<MRItem>>,
    mr_projects: Signal<Vec<GitLabProject>>,
    mr_sel: Signal<i64>,
    mr_detail: Signal<MRItem>,
    mr_files: Signal<Arc<Vec<Arc<DiffFileEntry>>>>,
    mr_patch: Signal<Arc<String>>,
    mr_summary: Signal<String>,
    mr_all_files: Signal<bool>,
    mr_diff_sel: Signal<usize>,
    mr_diff_layout: Signal<String>,
    mr_diff_loading: Signal<bool>,
    mr_diff_error: Signal<String>,
    mr_loading: Signal<bool>,
    gitlab_config: Signal<GitLabConfig>,
    mr_draft_open: Signal<bool>,
    mr_draft_provider: Signal<String>,
    mr_draft_branch_loading: Signal<bool>,
    mr_draft_detached: Signal<bool>,
    mr_draft_dirty_count: Signal<i64>,
    mr_draft_ahead: Signal<i64>,
    mr_draft_behind: Signal<i64>,
    mr_draft_remote_url: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub mr_draft_source: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub mr_draft_target: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub mr_draft_commit_msg: Signal<String>,
    mr_draft_do_commit: Signal<bool>,
    mr_draft_do_push: Signal<bool>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub mr_draft_title: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub mr_draft_desc: Signal<String>,
    mr_draft_busy: Signal<bool>,
    mr_draft_step_status: Signal<DraftStepStatus>,
    mr_draft_url: Signal<String>,
    mr_draft_result: Signal<DraftMrResult>,

    code_root: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub code_root_input: Signal<String>,
    code_subdir: Signal<String>,
    code_entries: Signal<Vec<RepoEntry>>,
    code_sel_path: Signal<String>,
    code_file_content: Signal<String>,
    code_file_info: Signal<String>,
    code_err: Signal<String>,
    code_loading: Signal<bool>,

    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub local_socket_input: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub remote_url: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub remote_token: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub remote_ca_path: Signal<String>,
    remote_insecure: Signal<bool>,
    doctor_report: Signal<Option<DoctorReport>>,
    doctor_health: Signal<Option<SystemHealth>>,
    doctor_error: Signal<String>,
    doctor_busy: Signal<bool>,
    dpop_jwk: Signal<String>,
    dpop_jkt: Signal<String>,
    mint_preset: Signal<String>,
    minted_token: Signal<String>,
    mint_status: Signal<String>,
    mint_busy: Signal<bool>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub gl_base_url: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub gl_token: Signal<String>,
    gl_status: Signal<String>,
    gl_busy: Signal<bool>,
    policy_rules: Signal<Vec<PolicyRuleRecord>>,
    policy_rule_scope: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub policy_rule_workspace: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub policy_rule_command: Signal<String>,
    policy_rule_status: Signal<String>,
    policy_rule_status_tone: Signal<String>,
    policy_rule_busy: Signal<bool>,
    settings_section: Signal<String>,
    settings_advanced_protocol_open: Signal<bool>,
    mcp_servers: Signal<Vec<McpServerEntry>>,
    mcp_edit_id: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub mcp_name: Signal<String>,
    mcp_transport: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub mcp_command: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub mcp_args: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub mcp_env: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub mcp_url: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub mcp_headers: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub mcp_workspace: Signal<String>,
    mcp_enabled: Signal<bool>,
    mcp_status: Signal<String>,
    mcp_busy: Signal<bool>,
    task_instructions: Signal<TaskInstructionsResp>,
    task_instructions_loading: Signal<bool>,
    task_instructions_error: Signal<String>,
    task_commands: Signal<Vec<workstation_desktop_core::SlashCommandMeta>>,
    step_up_open: Signal<bool>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub step_up_code: Signal<String>,
    step_up_error: Signal<String>,
    step_up_busy: Signal<bool>,
    dev_diagnostics: Signal<bool>,
    default_models: Signal<BTreeMap<String, String>>,
    default_reasoning_efforts: Signal<BTreeMap<String, String>>,
    settings_model_driver: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub settings_default_model: Signal<String>,
    settings_default_reasoning: Signal<String>,
    settings_model_status: Signal<String>,

    diff_window_open: Signal<bool>,
    board_window_open: Signal<bool>,
    term_window_open: Signal<bool>,
}

macro_rules! readonly_signal_getters {
    ($($name:ident : $ty:ty),* $(,)?) => {
        impl Store {
            $(
                pub fn $name(&self) -> ReadSignal<$ty> {
                    self.$name.read_only()
                }
            )*
        }
    };
}

readonly_signal_getters! {
    connected: bool,
    conn_state: workstation_desktop_core::ConnectionState,
    conn_mode: String,
    conn_endpoint: String,
    active_scopes: String,
    capabilities: workstation_desktop_core::CapabilityState,
    last_conn_error: String,
    notice: String,
    notice_tone: String,
    toast_visible: bool,
    theme_epoch: u64,
    theme_modal_open: bool,
    theme_id: String,

    active_tab: String,
    sidebar_open: bool,
    selected_id: String,
    overview: Arc<Overview>,
    overview_state: LoadState<()>,
    task_filter: String,
    board_filter: String,

    ledger: Arc<Mission>,
    ledger_state: LoadState<()>,
    detail_tab: String,
    timeline: Arc<Vec<Arc<TimelineItem>>>,
    timeline_state: LoadState<()>,
    timeline_has_more: bool,
    timeline_oldest_seq: i64,
    timeline_loading_older: bool,
    stream_text: String,
    stream_thought: String,
    steer_mode: String,
    steer_attachments: Vec<workstation_desktop_core::ComposerAttachment>,
    steer_mention_open: bool,
    mention_files: Vec<String>,
    mention_diffs: Vec<String>,
    mention_loading: bool,

    busy_gate: String,
    focused_gate_id: String,
    gate_input_error_id: String,
    gate_input_error: String,
    cancel_modal_open: bool,
    cancel_target_id: String,
    cancel_target_title: String,
    rewind_modal_open: bool,
    rewind_target_checkpoint: Option<Checkpoint>,
    rewind_busy: bool,
    fork_modal_open: bool,
    fork_target_checkpoint: Option<Checkpoint>,
    fork_busy: bool,
    lifecycle_busy: BTreeMap<String, &'static str>,

    wf_graph_nodes: Vec<NodeViewDto>,
    wf_graph_version: i64,
    wf_max_parallel: String,
    wf_graph_supported: bool,
    wf_graph_error: String,
    wf_node_modal_open: bool,
    wf_edit_target_id: String,
    wf_node_kind: String,
    wf_node_deps: String,
    wf_node_reset_rerun: bool,
    wf_remove_open: bool,
    wf_remove_target_id: String,
    wf_remove_preview: String,
    wf_busy: bool,

    diff_files: Arc<Vec<Arc<DiffFileEntry>>>,
    diff_patch: Arc<String>,
    diff_summary: String,
    diff_sel: usize,
    diff_all_files: bool,
    diff_layout: String,
    diff_loading: bool,
    diff_error: String,
    diff_mutating: bool,
    diff_discard_target: String,
    diff_discard_untracked: bool,
    diff_discard_hunk_header: String,
    diff_discard_hunk_patch: String,
    diff_review_open: bool,
    diff_review_confirm_clear: bool,
    diff_review_queue: Vec<DiffReviewComment>,
    diff_review_sending: bool,

    resources: Resources,
    resources_state: LoadState<()>,
    pool_subtab: String,

    mobile_devices: Vec<MobileDevice>,
    mobile_devices_state: LoadState<()>,
    mobile_device_busy: BTreeMap<String, &'static str>,
    mobile_platform_filter: String,
    mobile_runs: Vec<MobileRun>,
    mobile_all_runs: Vec<MobileRun>,
    mobile_all_runs_state: LoadState<()>,
    mobile_sel_run: usize,
    mobile_sel_shot: usize,
    mobile_sel_from_all: bool,
    mobile_shot_uri: String,
    mobile_all_sel_run: usize,
    mobile_all_sel_shot: usize,
    mobile_all_shot_uri: String,
    shot_zoom_open: bool,
    mobile_busy: bool,
    mobile_runs_state: LoadState<()>,

    ctx_subtab: String,
    capsule_driver: String,
    capsule_md: String,
    capsule_meta: String,
    capsule_loading: bool,

    composer_open: bool,
    composer_advanced_open: bool,
    launch_attachments: Vec<workstation_desktop_core::ComposerAttachment>,
    launch_mention_open: bool,
    recent_repos: Vec<String>,
    launch_mode: String,
    launch_tpl_choice: String,
    launch_iso: String,
    launch_auto: String,
    launch_driver: String,
    launch_reasoning_effort: String,
    launch_mobile_on: bool,
    launch_mobile_plat: String,
    launch_busy: bool,

    omni_open: bool,
    omni_mode: String,
    omni_warroom: bool,
    omni_attachments: Vec<workstation_desktop_core::ComposerAttachment>,
    omni_mention_open: bool,

    mr_provider: String,
    mr_gh_repo: String,
    mr_gh_auth_error: String,
    mr_checks: Vec<PrCheckItem>,
    mr_checks_loading: bool,
    mr_comments: Vec<PrCommentItem>,
    mr_comments_loading: bool,
    mr_steer_sending: bool,
    mr_state_filter: String,
    mr_list: Vec<MRItem>,
    mr_projects: Vec<GitLabProject>,
    mr_sel: i64,
    mr_detail: MRItem,
    mr_files: Arc<Vec<Arc<DiffFileEntry>>>,
    mr_patch: Arc<String>,
    mr_summary: String,
    mr_all_files: bool,
    mr_diff_sel: usize,
    mr_diff_layout: String,
    mr_diff_loading: bool,
    mr_diff_error: String,
    mr_loading: bool,
    gitlab_config: GitLabConfig,
    mr_draft_open: bool,
    mr_draft_provider: String,
    mr_draft_branch_loading: bool,
    mr_draft_detached: bool,
    mr_draft_dirty_count: i64,
    mr_draft_ahead: i64,
    mr_draft_behind: i64,
    mr_draft_remote_url: String,
    mr_draft_do_commit: bool,
    mr_draft_do_push: bool,
    mr_draft_busy: bool,
    mr_draft_step_status: DraftStepStatus,
    mr_draft_url: String,
    mr_draft_result: DraftMrResult,

    code_root: String,
    code_subdir: String,
    code_entries: Vec<RepoEntry>,
    code_sel_path: String,
    code_file_content: String,
    code_file_info: String,
    code_err: String,
    code_loading: bool,

    remote_insecure: bool,
    doctor_report: Option<DoctorReport>,
    doctor_health: Option<SystemHealth>,
    doctor_error: String,
    doctor_busy: bool,
    dpop_jwk: String,
    dpop_jkt: String,
    mint_preset: String,
    minted_token: String,
    mint_status: String,
    mint_busy: bool,
    gl_status: String,
    gl_busy: bool,
    policy_rules: Vec<PolicyRuleRecord>,
    policy_rule_scope: String,
    policy_rule_status: String,
    policy_rule_status_tone: String,
    policy_rule_busy: bool,
    settings_section: String,
    settings_advanced_protocol_open: bool,
    mcp_servers: Vec<McpServerEntry>,
    mcp_edit_id: String,
    mcp_transport: String,
    mcp_enabled: bool,
    mcp_status: String,
    mcp_busy: bool,
    task_instructions: TaskInstructionsResp,
    task_instructions_loading: bool,
    task_instructions_error: String,
    task_commands: Vec<workstation_desktop_core::SlashCommandMeta>,
    step_up_open: bool,
    step_up_error: String,
    step_up_busy: bool,
    dev_diagnostics: bool,
    default_models: BTreeMap<String, String>,
    default_reasoning_efforts: BTreeMap<String, String>,
    settings_model_driver: String,
    settings_default_reasoning: String,
    settings_model_status: String,

    diff_window_open: bool,
    board_window_open: bool,
    term_window_open: bool,
    diff_apply_busy: bool,
    diff_apply_feedback: Option<ApplyToBaseFeedback>,
    workspace_path_menu_open: bool,
    code_path_menu_open: bool,
    detected_editors: Vec<crate::editor::DetectedEditor>,
}

impl Store {
    pub fn set_connection_state(&self, state: workstation_desktop_core::ConnectionState) {
        self.conn_state.set(state);
        self.connected
            .set(state == workstation_desktop_core::ConnectionState::Connected);
    }

    pub fn effective_connection_state(&self) -> workstation_desktop_core::ConnectionState {
        if self.connected.get() {
            workstation_desktop_core::ConnectionState::Connected
        } else if self.conn_state.get() == workstation_desktop_core::ConnectionState::Connecting {
            workstation_desktop_core::ConnectionState::Connecting
        } else {
            workstation_desktop_core::ConnectionState::Disconnected
        }
    }

    pub fn effective_tab(&self) -> String {
        workstation_desktop_core::resolve_effective_tab(
            &self.active_tab.get(),
            &self.selected_id.get(),
        )
    }

    pub fn set_notice(&self, msg: impl Into<String>, tone: &str) {
        self.notice.set(msg.into());
        self.notice_tone.set(tone.to_string());
        let ttl = workstation_desktop_core::toast_ttl_ms(tone);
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

    #[doc(hidden)]
    pub fn set_dev_diagnostics_for_test(&self, enabled: bool) {
        self.dev_diagnostics.set(enabled);
    }

    #[doc(hidden)]
    pub fn set_connection_for_test(
        &self,
        conn_mode: Option<&str>,
        connected: Option<bool>,
        last_conn_error: Option<&str>,
    ) {
        if let Some(mode) = conn_mode {
            self.conn_mode.set(mode.to_string());
        }
        if let Some(c) = connected {
            self.connected.set(c);
        }
        if let Some(err) = last_conn_error {
            self.last_conn_error.set(err.to_string());
        }
    }

    #[doc(hidden)]
    pub fn set_conn_endpoint_for_test(&self, endpoint: &str) {
        self.conn_endpoint.set(endpoint.to_string());
    }

    #[doc(hidden)]
    pub fn set_mobile_shot_uri_for_test(&self, uri: &str) {
        self.mobile_shot_uri.set(uri.to_string());
    }

    #[doc(hidden)]
    pub fn set_modal_open_for_test(&self, modal: &str, open: bool) {
        match modal {
            "mr_draft" => self.mr_draft_open.set(open),
            "step_up" => self.step_up_open.set(open),
            "shot_zoom" => self.shot_zoom_open.set(open),
            _ => {}
        }
    }

    #[doc(hidden)]
    pub fn set_selected_id_for_test(&self, id: &str) {
        self.selected_id.set(id.to_string());
    }

    #[doc(hidden)]
    pub fn set_diff_mutating_for_test(&self, mutating: bool) {
        self.diff_mutating.set(mutating);
    }

    #[doc(hidden)]
    pub fn set_ledger_state_for_test(&self, state: LoadState<()>) {
        self.ledger_state.set(state);
    }

    #[doc(hidden)]
    pub fn set_step_up_error_for_test(&self, err: &str) {
        self.step_up_error.set(err.to_string());
    }

    #[doc(hidden)]
    pub fn set_policy_rule_status_for_test(&self, status: &str) {
        self.policy_rule_status.set(status.to_string());
    }
}
