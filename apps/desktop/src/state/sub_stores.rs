use super::LoadState;
use crate::types::*;
use nsh_core::prelude::Signal;
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Clone)]
pub struct ConnectionThemeStore {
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
    pub theme_id: Signal<String>,
}

#[derive(Clone)]
pub struct NavigationStore {
    pub active_tab: Signal<String>,
    pub sidebar_open: Signal<bool>,
    pub selected_id: Signal<String>,
    pub overview: Signal<Arc<Overview>>,
    pub overview_state: Signal<LoadState<()>>,
    pub task_search: Signal<String>,
    pub task_filter: Signal<String>,
    pub board_filter: Signal<String>,
}

#[derive(Clone)]
pub struct MissionStore {
    pub ledger: Signal<Arc<Mission>>,
    pub ledger_state: Signal<LoadState<()>>,
    pub detail_tab: Signal<String>,
    pub timeline: Signal<Arc<Vec<Arc<TimelineItem>>>>,
    pub timeline_state: Signal<LoadState<()>>,
    pub timeline_has_more: Signal<bool>,
    pub timeline_oldest_seq: Signal<i64>,
    pub timeline_loading_older: Signal<bool>,
    pub stream_text: Signal<String>,
    pub stream_thought: Signal<String>,
    pub steer_text: Signal<String>,
    pub steer_mode: Signal<String>,
    pub steer_attachments: Signal<Vec<workstation_desktop_core::ComposerAttachment>>,
    pub steer_mention_open: Signal<bool>,
    pub mention_files: Signal<Vec<String>>,
    pub mention_diffs: Signal<Vec<String>>,
    pub mention_loading: Signal<bool>,
    pub task_commands: Signal<Vec<workstation_desktop_core::SlashCommandMeta>>,
}

#[derive(Clone)]
pub struct GatesRewindStore {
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
}

#[derive(Clone)]
pub struct WorkflowGraphStore {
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
}

#[derive(Clone)]
pub struct DiffReviewStore {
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
    pub diff_discard_hunk_header: Signal<String>,
    pub diff_discard_hunk_patch: Signal<String>,
    pub diff_review_open: Signal<bool>,
    pub diff_review_confirm_clear: Signal<bool>,
    pub diff_review_line_range: Signal<String>,
    pub diff_review_input: Signal<String>,
    pub diff_review_queue: Signal<Vec<DiffReviewComment>>,
    pub diff_review_sending: Signal<bool>,
    pub diff_apply_busy: Signal<bool>,
    pub diff_apply_feedback: Signal<Option<ApplyToBaseFeedback>>,
    pub workspace_path_menu_open: Signal<bool>,
    pub code_path_menu_open: Signal<bool>,
    pub detected_editors: Signal<Vec<crate::editor::DetectedEditor>>,
}

#[derive(Clone)]
pub struct ResourcesPoolStore {
    pub resources: Signal<Resources>,
    pub resources_state: Signal<LoadState<()>>,
    pub pool_path: Signal<String>,
    pub pool_subtab: Signal<String>,
}

#[derive(Clone)]
pub struct MobileStore {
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
}

#[derive(Clone)]
pub struct ContextCapsuleStore {
    pub ctx_subtab: Signal<String>,
    pub capsule_driver: Signal<String>,
    pub capsule_md: Signal<String>,
    pub capsule_meta: Signal<String>,
    pub capsule_loading: Signal<bool>,
    pub task_instructions: Signal<TaskInstructionsResp>,
    pub task_instructions_loading: Signal<bool>,
    pub task_instructions_error: Signal<String>,
}

#[derive(Clone)]
pub struct LaunchComposerStore {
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
}

#[derive(Clone)]
pub struct OmniboxStore {
    pub omni_open: Signal<bool>,
    pub omni_goal: Signal<String>,
    pub omni_mode: Signal<String>,
    pub omni_warroom: Signal<bool>,
    pub omni_attachments: Signal<Vec<workstation_desktop_core::ComposerAttachment>>,
    pub omni_mention_open: Signal<bool>,
}

#[derive(Clone)]
pub struct GitLabMrStore {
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
}

#[derive(Clone)]
pub struct CodeBrowserStore {
    pub code_root: Signal<String>,
    pub code_root_input: Signal<String>,
    pub code_subdir: Signal<String>,
    pub code_entries: Signal<Vec<RepoEntry>>,
    pub code_sel_path: Signal<String>,
    pub code_file_content: Signal<String>,
    pub code_file_info: Signal<String>,
    pub code_err: Signal<String>,
    pub code_loading: Signal<bool>,
}

#[derive(Clone)]
pub struct SettingsAuthStore {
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
    pub step_up_open: Signal<bool>,
    pub step_up_code: Signal<String>,
    pub step_up_error: Signal<String>,
    pub step_up_busy: Signal<bool>,
    pub dev_diagnostics: Signal<bool>,
    pub default_models: Signal<BTreeMap<String, String>>,
    pub default_reasoning_efforts: Signal<BTreeMap<String, String>>,
    pub settings_model_driver: Signal<String>,
    pub settings_default_model: Signal<String>,
    pub settings_default_reasoning: Signal<String>,
    pub settings_model_status: Signal<String>,
}

#[derive(Clone)]
pub struct WindowControlsStore {
    pub diff_window_open: Signal<bool>,
    pub board_window_open: Signal<bool>,
    pub term_window_open: Signal<bool>,
}
