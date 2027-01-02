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
mod task;
#[cfg(test)]
mod tests;
mod workflow_edit;
pub mod workflow_studio;

pub use connection::{DesktopPaths, default_local_socket};
pub(crate) use rpc::rpc_spawn;
pub use rpc::{now_ms, pty_spawn};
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

    pub connected: Signal<bool>,
    pub conn_state: Signal<workstation_desktop_core::ConnectionState>,
    pub conn_mode: Signal<String>,
    pub conn_endpoint: Signal<String>,
    pub active_scopes: Signal<String>,
    pub capabilities: Signal<workstation_desktop_core::CapabilityState>,
    pub last_conn_error: Signal<String>,
    pub notice: Signal<String>,
    pub notice_tone: Signal<String>,
    pub toast_visible: Signal<bool>,
    pub theme_epoch: Signal<u64>,
    pub theme_modal_open: Signal<bool>,
    pub shortcuts_modal_open: Signal<bool>,
    pub theme_id: Signal<String>,

    pub active_tab: Signal<String>,
    pub sidebar_open: Signal<bool>,
    pub selected_id: Signal<String>,
    pub overview: Signal<Arc<Overview>>,
    pub overview_state: Signal<LoadState<()>>,
    pub task_search: Signal<String>,
    pub sidebar_search_focus_seq: Signal<u64>,
    pub task_filter: Signal<String>,
    pub board_filter: Signal<String>,

    pub ledger: Signal<Arc<Mission>>,
    pub ledger_state: Signal<LoadState<()>>,
    pub detail_tab: Signal<String>,
    pub timeline: Signal<Arc<Vec<Arc<TimelineItem>>>>,
    pub timeline_state: Signal<LoadState<()>>,
    pub timeline_has_more: Signal<bool>,
    pub timeline_oldest_seq: Signal<i64>,
    pub timeline_loading_older: Signal<bool>,
    pub highlighted_event_seq: Signal<i64>,
    pub stream_text: Signal<String>,
    pub stream_thought: Signal<String>,
    pub steer_text: Signal<String>,
    pub steer_mode: Signal<String>,
    pub steer_attachments: Signal<Vec<workstation_desktop_core::ComposerAttachment>>,
    pub steer_mention_open: Signal<bool>,
    pub mention_files: Signal<Vec<String>>,
    pub mention_diffs: Signal<Vec<String>>,
    pub mention_loading: Signal<bool>,

    pub busy_gate: Signal<String>,
    pub focused_gate_id: Signal<String>,
    pub gate_input_error_id: Signal<String>,
    pub gate_input_error: Signal<String>,
    pub cancel_modal_open: Signal<bool>,
    pub cancel_target_id: Signal<String>,
    pub cancel_target_title: Signal<String>,
    pub rewind_modal_open: Signal<bool>,
    pub rewind_target_checkpoint: Signal<Option<Checkpoint>>,
    pub rewind_busy: Signal<bool>,
    pub fork_modal_open: Signal<bool>,
    pub fork_target_checkpoint: Signal<Option<Checkpoint>>,
    pub fork_title: Signal<String>,
    pub fork_prompt: Signal<String>,
    pub fork_busy: Signal<bool>,
    pub lifecycle_busy: Signal<BTreeMap<String, &'static str>>,

    pub wf_graph_nodes: Signal<Vec<NodeViewDto>>,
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

    pub diff_files: Signal<Arc<Vec<Arc<DiffFileEntry>>>>,
    pub diff_patch: Signal<Arc<String>>,
    pub diff_summary: Signal<String>,
    pub diff_sel: Signal<usize>,
    pub diff_all_files: Signal<bool>,
    pub diff_layout: Signal<String>,
    pub diff_loading: Signal<bool>,
    pub diff_error: Signal<String>,
    pub diff_mutating: Signal<bool>,
    pub diff_discard_target: Signal<String>,
    pub diff_discard_untracked: Signal<bool>,
    pub diff_review_open: Signal<bool>,
    pub diff_review_line_range: Signal<String>,
    pub diff_review_input: Signal<String>,
    pub diff_review_queue: Signal<Vec<DiffReviewComment>>,
    pub diff_review_sending: Signal<bool>,
    pub diff_review_confirm_clear: Signal<bool>,
    pub diff_apply_busy: Signal<bool>,
    pub diff_apply_feedback: Signal<Option<ApplyToBaseFeedback>>,
    pub workspace_path_menu_open: Signal<bool>,
    pub code_path_menu_open: Signal<bool>,
    pub detected_editors: Signal<Vec<crate::editor::DetectedEditor>>,

    pub resources: Signal<Resources>,
    pub resources_state: Signal<LoadState<()>>,
    pub pool_path: Signal<String>,
    pub pool_subtab: Signal<String>,

    pub mobile_devices: Signal<Vec<MobileDevice>>,
    pub mobile_devices_state: Signal<LoadState<()>>,
    pub mobile_device_busy: Signal<BTreeMap<String, &'static str>>,
    pub mobile_platform_filter: Signal<String>,
    pub mobile_runs: Signal<Vec<MobileRun>>,
    pub mobile_all_runs: Signal<Vec<MobileRun>>,
    pub mobile_all_runs_state: Signal<LoadState<()>>,
    pub mobile_sel_run: Signal<usize>,
    pub mobile_sel_shot: Signal<usize>,
    pub mobile_sel_from_all: Signal<bool>,
    pub mobile_shot_uri: Signal<String>,
    pub mobile_all_sel_run: Signal<usize>,
    pub mobile_all_sel_shot: Signal<usize>,
    pub mobile_all_shot_uri: Signal<String>,
    pub shot_zoom_open: Signal<bool>,
    pub mobile_busy: Signal<bool>,
    pub mobile_runs_state: Signal<LoadState<()>>,

    pub ctx_subtab: Signal<String>,
    pub capsule_driver: Signal<String>,
    pub capsule_md: Signal<String>,
    pub capsule_meta: Signal<String>,
    pub capsule_loading: Signal<bool>,

    pub composer_open: Signal<bool>,
    pub composer_advanced_open: Signal<bool>,
    pub launch_goal: Signal<String>,
    pub launch_cwd: Signal<String>,
    pub launch_attachments: Signal<Vec<workstation_desktop_core::ComposerAttachment>>,
    pub launch_mention_open: Signal<bool>,
    pub recent_repos: Signal<Vec<String>>,
    pub launch_verify: Signal<String>,
    pub launch_protected: Signal<String>,
    pub launch_mode: Signal<String>,
    pub launch_tpl_choice: Signal<String>,
    pub launch_iso: Signal<String>,
    pub launch_auto: Signal<String>,
    pub launch_driver: Signal<String>,
    pub launch_acp_cmd: Signal<String>,
    pub launch_model: Signal<String>,
    pub launch_reasoning_effort: Signal<String>,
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
    pub omni_query: Signal<String>,
    pub omni_dispatch_mode: Signal<bool>,
    pub omni_selected_idx: Signal<usize>,
    pub omni_remote_tasks: Signal<Vec<TaskSearchTaskHit>>,
    pub omni_remote_events: Signal<Vec<TaskSearchEventHit>>,
    pub omni_searching: Signal<bool>,
    pub omni_attachments: Signal<Vec<workstation_desktop_core::ComposerAttachment>>,
    pub omni_mention_open: Signal<bool>,

    pub mr_provider: Signal<String>,
    pub mr_gh_repo: Signal<String>,
    pub mr_gh_auth_error: Signal<String>,
    pub mr_checks: Signal<Vec<PrCheckItem>>,
    pub mr_checks_loading: Signal<bool>,
    pub mr_comments: Signal<Vec<PrCommentItem>>,
    pub mr_comments_loading: Signal<bool>,
    pub mr_steer_sending: Signal<bool>,
    pub mr_project_id: Signal<String>,
    pub mr_state_filter: Signal<String>,
    pub mr_search: Signal<String>,
    pub mr_list: Signal<Vec<MRItem>>,
    pub mr_projects: Signal<Vec<GitLabProject>>,
    pub mr_sel: Signal<i64>,
    pub mr_detail: Signal<MRItem>,
    pub mr_files: Signal<Arc<Vec<Arc<DiffFileEntry>>>>,
    pub mr_patch: Signal<Arc<String>>,
    pub mr_summary: Signal<String>,
    pub mr_all_files: Signal<bool>,
    pub mr_diff_sel: Signal<usize>,
    pub mr_diff_layout: Signal<String>,
    pub mr_diff_loading: Signal<bool>,
    pub mr_diff_error: Signal<String>,
    pub mr_loading: Signal<bool>,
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
    pub code_entries: Signal<Vec<RepoEntry>>,
    pub code_sel_path: Signal<String>,
    pub code_file_content: Signal<String>,
    pub code_file_info: Signal<String>,
    pub code_err: Signal<String>,
    pub code_loading: Signal<bool>,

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
    pub policy_rules: Signal<Vec<PolicyRuleRecord>>,
    pub policy_rule_scope: Signal<String>,
    pub policy_rule_workspace: Signal<String>,
    pub policy_rule_command: Signal<String>,
    pub policy_rule_status: Signal<String>,
    pub policy_rule_status_tone: Signal<String>,
    pub policy_rule_busy: Signal<bool>,
    pub settings_section: Signal<String>,
    pub settings_advanced_protocol_open: Signal<bool>,
    pub mcp_servers: Signal<Vec<McpServerEntry>>,
    pub mcp_edit_id: Signal<String>,
    pub mcp_name: Signal<String>,
    pub mcp_transport: Signal<String>,
    pub mcp_command: Signal<String>,
    pub mcp_args: Signal<String>,
    pub mcp_env: Signal<String>,
    pub mcp_url: Signal<String>,
    pub mcp_headers: Signal<String>,
    pub mcp_workspace: Signal<String>,
    pub mcp_enabled: Signal<bool>,
    pub mcp_status: Signal<String>,
    pub mcp_busy: Signal<bool>,
    pub task_instructions: Signal<TaskInstructionsResp>,
    pub task_instructions_loading: Signal<bool>,
    pub task_instructions_error: Signal<String>,
    pub task_commands: Signal<Vec<workstation_desktop_core::SlashCommandMeta>>,
    pub step_up_open: Signal<bool>,
    pub step_up_code: Signal<String>,
    pub step_up_error: Signal<String>,
    pub step_up_busy: Signal<bool>,
    pub dev_diagnostics: Signal<bool>,
    pub default_models: Signal<std::collections::BTreeMap<String, String>>,
    pub default_reasoning_efforts: Signal<std::collections::BTreeMap<String, String>>,
    pub settings_model_driver: Signal<String>,
    pub settings_default_model: Signal<String>,
    pub settings_default_reasoning: Signal<String>,
    pub settings_model_status: Signal<String>,

    pub diff_window_open: Signal<bool>,
    pub board_window_open: Signal<bool>,
    pub term_window_open: Signal<bool>,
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
}
