use super::{DraftMrResult, DraftStepStatus, LoadState};
use crate::types::*;
use nsh_core::prelude::Signal;
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Clone)]
pub struct ConnectionThemeStore {
    pub(super) connected: Signal<bool>,
    pub(super) conn_state: Signal<workstation_desktop_core::ConnectionState>,
    pub(super) conn_mode: Signal<String>,
    pub(super) conn_endpoint: Signal<String>,
    pub(super) active_scopes: Signal<String>,
    pub(super) capabilities: Signal<workstation_desktop_core::CapabilityState>,
    pub(super) last_conn_error: Signal<String>,
    pub(super) notice: Signal<String>,
    pub(super) notice_tone: Signal<String>,
    pub(super) toast_visible: Signal<bool>,
    pub(super) theme_epoch: Signal<u64>,
    pub(super) theme_modal_open: Signal<bool>,
    pub(super) shortcuts_modal_open: Signal<bool>,
    pub(super) theme_id: Signal<String>,
}

#[derive(Clone)]
pub struct NavigationStore {
    pub(super) active_tab: Signal<String>,
    pub(super) sidebar_open: Signal<bool>,
    pub(super) selected_id: Signal<String>,
    pub(super) overview: Signal<Arc<Overview>>,
    pub(super) overview_state: Signal<LoadState<()>>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub task_search: Signal<String>,
    pub(super) sidebar_search_focus_seq: Signal<u64>,
    pub(super) task_filter: Signal<String>,
    pub(super) board_filter: Signal<String>,
}

#[derive(Clone)]
pub struct MissionStore {
    pub(super) ledger: Signal<Arc<Mission>>,
    pub(super) ledger_state: Signal<LoadState<()>>,
    pub(super) detail_tab: Signal<String>,
    pub(super) timeline: Signal<Arc<Vec<Arc<TimelineItem>>>>,
    pub(super) timeline_state: Signal<LoadState<()>>,
    pub(super) timeline_has_more: Signal<bool>,
    pub(super) timeline_oldest_seq: Signal<i64>,
    pub(super) timeline_loading_older: Signal<bool>,
    pub(super) highlighted_event_seq: Signal<i64>,
    pub(super) stream_text: Signal<String>,
    pub(super) stream_thought: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub steer_text: Signal<String>,
    pub(super) steer_mode: Signal<String>,
    pub(super) steer_attachments: Signal<Vec<workstation_desktop_core::ComposerAttachment>>,
    pub(super) steer_mention_open: Signal<bool>,
    pub(super) mention_files: Signal<Vec<String>>,
    pub(super) mention_diffs: Signal<Vec<String>>,
    pub(super) mention_loading: Signal<bool>,
    pub(super) task_commands: Signal<Vec<workstation_desktop_core::SlashCommandMeta>>,
}

#[derive(Clone)]
pub struct GatesRewindStore {
    pub(super) busy_gate: Signal<String>,
    pub(super) focused_gate_id: Signal<String>,
    pub(super) gate_input_error_id: Signal<String>,
    pub(super) gate_input_error: Signal<String>,
    pub(super) plan_revise_open: Signal<bool>,
    pub(super) cancel_modal_open: Signal<bool>,
    pub(super) cancel_target_id: Signal<String>,
    pub(super) cancel_target_title: Signal<String>,
    pub(super) rewind_modal_open: Signal<bool>,
    pub(super) rewind_target_checkpoint: Signal<Option<Checkpoint>>,
    pub(super) rewind_busy: Signal<bool>,
    pub(super) fork_modal_open: Signal<bool>,
    pub(super) fork_target_checkpoint: Signal<Option<Checkpoint>>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub fork_title: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub fork_prompt: Signal<String>,
    pub(super) fork_busy: Signal<bool>,
    pub(super) lifecycle_busy: Signal<BTreeMap<String, &'static str>>,
}

#[derive(Clone)]
pub struct WorkflowGraphStore {
    pub(super) wf_graph_nodes: Signal<Vec<NodeViewDto>>,
    pub(super) wf_graph_version: Signal<i64>,
    pub(super) wf_max_parallel: Signal<String>,
    pub(super) wf_graph_supported: Signal<bool>,
    pub(super) wf_graph_error: Signal<String>,
    pub(super) wf_node_modal_open: Signal<bool>,
    pub(super) wf_edit_target_id: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub wf_node_id: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub wf_node_title: Signal<String>,
    pub(super) wf_node_kind: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub wf_node_goal: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub wf_node_command: Signal<String>,
    pub(super) wf_node_deps: Signal<String>,
    pub(super) wf_node_reset_rerun: Signal<bool>,
    pub(super) wf_remove_open: Signal<bool>,
    pub(super) wf_remove_target_id: Signal<String>,
    pub(super) wf_remove_preview: Signal<String>,
    pub(super) wf_busy: Signal<bool>,
}

#[derive(Clone)]
pub struct DiffReviewStore {
    pub(super) diff_files: Signal<Arc<Vec<Arc<DiffFileEntry>>>>,
    pub(super) diff_patch: Signal<Arc<String>>,
    pub(super) diff_summary: Signal<String>,
    pub(super) diff_sel: Signal<usize>,
    pub(super) diff_all_files: Signal<bool>,
    pub(super) diff_layout: Signal<String>,
    pub(super) diff_loading: Signal<bool>,
    pub(super) diff_error: Signal<String>,
    pub(super) diff_mutating: Signal<bool>,
    pub(super) diff_discard_target: Signal<String>,
    pub(super) diff_discard_untracked: Signal<bool>,
    pub(super) diff_discard_hunk_header: Signal<String>,
    pub(super) diff_discard_hunk_patch: Signal<String>,
    pub(super) diff_review_open: Signal<bool>,
    pub(super) diff_review_confirm_clear: Signal<bool>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub diff_review_line_range: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub diff_review_input: Signal<String>,
    pub(super) diff_review_queue: Signal<Vec<DiffReviewComment>>,
    pub(super) diff_review_sending: Signal<bool>,
    pub(super) diff_apply_busy: Signal<bool>,
    pub(super) diff_apply_feedback: Signal<Option<ApplyToBaseFeedback>>,
    pub(super) workspace_path_menu_open: Signal<bool>,
    pub(super) code_path_menu_open: Signal<bool>,
    pub(super) detected_editors: Signal<Vec<crate::editor::DetectedEditor>>,
}

#[derive(Clone)]
pub struct ResourcesPoolStore {
    pub(super) resources: Signal<Resources>,
    pub(super) resources_state: Signal<LoadState<()>>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub pool_path: Signal<String>,
    pub(super) pool_subtab: Signal<String>,
}

#[derive(Clone)]
pub struct MobileStore {
    pub(super) mobile_devices: Signal<Vec<MobileDevice>>,
    pub(super) mobile_devices_state: Signal<LoadState<()>>,
    pub(super) mobile_device_busy: Signal<BTreeMap<String, &'static str>>,
    pub(super) mobile_platform_filter: Signal<String>,
    pub(super) mobile_runs: Signal<Vec<MobileRun>>,
    pub(super) mobile_all_runs: Signal<Vec<MobileRun>>,
    pub(super) mobile_all_runs_state: Signal<LoadState<()>>,
    pub(super) mobile_sel_run: Signal<usize>,
    pub(super) mobile_sel_shot: Signal<usize>,
    pub(super) mobile_sel_from_all: Signal<bool>,
    pub(super) mobile_shot_uri: Signal<String>,
    pub(super) mobile_all_sel_run: Signal<usize>,
    pub(super) mobile_all_sel_shot: Signal<usize>,
    pub(super) mobile_all_shot_uri: Signal<String>,
    pub(super) shot_zoom_open: Signal<bool>,
    pub(super) mobile_busy: Signal<bool>,
    pub(super) mobile_runs_state: Signal<LoadState<()>>,
}

#[derive(Clone)]
pub struct ContextCapsuleStore {
    pub(super) ctx_subtab: Signal<String>,
    pub(super) capsule_driver: Signal<String>,
    pub(super) capsule_md: Signal<String>,
    pub(super) capsule_meta: Signal<String>,
    pub(super) capsule_loading: Signal<bool>,
    pub(super) task_instructions: Signal<TaskInstructionsResp>,
    pub(super) task_instructions_loading: Signal<bool>,
    pub(super) task_instructions_error: Signal<String>,
}

#[derive(Clone)]
pub struct LaunchComposerStore {
    pub(super) composer_open: Signal<bool>,
    pub(super) composer_advanced_open: Signal<bool>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub launch_goal: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub launch_cwd: Signal<String>,
    pub(super) launch_attachments: Signal<Vec<workstation_desktop_core::ComposerAttachment>>,
    pub(super) launch_mention_open: Signal<bool>,
    pub(super) recent_repos: Signal<Vec<String>>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub launch_verify: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub launch_protected: Signal<String>,
    pub(super) launch_mode: Signal<String>,
    pub(super) launch_plan_mode: Signal<bool>,
    pub(super) launch_tpl_choice: Signal<String>,
    pub(super) launch_iso: Signal<String>,
    pub(super) launch_auto: Signal<String>,
    pub(super) launch_driver: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub launch_acp_cmd: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub launch_model: Signal<String>,
    pub(super) launch_reasoning_effort: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub launch_max_attempts: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub launch_budget: Signal<String>,
    pub(super) launch_mobile_on: Signal<bool>,
    pub(super) launch_mobile_plat: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub launch_mobile_assert: Signal<String>,
    pub(super) launch_busy: Signal<bool>,
}

#[derive(Clone)]
pub struct OmniboxStore {
    pub(super) omni_open: Signal<bool>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub omni_goal: Signal<String>,
    pub(super) omni_mode: Signal<String>,
    pub(super) omni_warroom: Signal<bool>,
    /// Form text-input binding (`ui_kit::text_field_on_change`).
    pub omni_query: Signal<String>,
    pub(super) omni_dispatch_mode: Signal<bool>,
    pub(super) omni_selected_idx: Signal<usize>,
    pub(super) omni_remote_tasks: Signal<Vec<TaskSearchTaskHit>>,
    pub(super) omni_remote_events: Signal<Vec<TaskSearchEventHit>>,
    pub(super) omni_searching: Signal<bool>,
    pub(super) omni_attachments: Signal<Vec<workstation_desktop_core::ComposerAttachment>>,
    pub(super) omni_mention_open: Signal<bool>,
}

#[derive(Clone)]
pub struct GitLabMrStore {
    pub(super) mr_provider: Signal<String>,
    pub(super) mr_gh_repo: Signal<String>,
    pub(super) mr_gh_auth_error: Signal<String>,
    pub(super) mr_checks: Signal<Vec<PrCheckItem>>,
    pub(super) mr_checks_loading: Signal<bool>,
    pub(super) mr_comments: Signal<Vec<PrCommentItem>>,
    pub(super) mr_comments_loading: Signal<bool>,
    pub(super) mr_steer_sending: Signal<bool>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub mr_project_id: Signal<String>,
    pub(super) mr_state_filter: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub mr_search: Signal<String>,
    pub(super) mr_list: Signal<Vec<MRItem>>,
    pub(super) mr_projects: Signal<Vec<GitLabProject>>,
    pub(super) mr_sel: Signal<i64>,
    pub(super) mr_detail: Signal<MRItem>,
    pub(super) mr_files: Signal<Arc<Vec<Arc<DiffFileEntry>>>>,
    pub(super) mr_patch: Signal<Arc<String>>,
    pub(super) mr_summary: Signal<String>,
    pub(super) mr_all_files: Signal<bool>,
    pub(super) mr_diff_sel: Signal<usize>,
    pub(super) mr_diff_layout: Signal<String>,
    pub(super) mr_diff_loading: Signal<bool>,
    pub(super) mr_diff_error: Signal<String>,
    pub(super) mr_loading: Signal<bool>,
    pub(super) gitlab_config: Signal<GitLabConfig>,
    pub(super) mr_draft_open: Signal<bool>,
    pub(super) mr_draft_provider: Signal<String>,
    pub(super) mr_draft_branch_loading: Signal<bool>,
    pub(super) mr_draft_detached: Signal<bool>,
    pub(super) mr_draft_dirty_count: Signal<i64>,
    pub(super) mr_draft_ahead: Signal<i64>,
    pub(super) mr_draft_behind: Signal<i64>,
    pub(super) mr_draft_remote_url: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub mr_draft_source: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub mr_draft_target: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub mr_draft_commit_msg: Signal<String>,
    pub(super) mr_draft_do_commit: Signal<bool>,
    pub(super) mr_draft_do_push: Signal<bool>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub mr_draft_title: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub mr_draft_desc: Signal<String>,
    pub(super) mr_draft_busy: Signal<bool>,
    pub(super) mr_draft_step_status: Signal<DraftStepStatus>,
    pub(super) mr_draft_url: Signal<String>,
    pub(super) mr_draft_result: Signal<DraftMrResult>,
}

#[derive(Clone)]
pub struct CodeBrowserStore {
    pub(super) code_root: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub code_root_input: Signal<String>,
    pub(super) code_subdir: Signal<String>,
    pub(super) code_entries: Signal<Vec<RepoEntry>>,
    pub(super) code_sel_path: Signal<String>,
    pub(super) code_file_content: Signal<String>,
    pub(super) code_file_info: Signal<String>,
    pub(super) code_err: Signal<String>,
    pub(super) code_loading: Signal<bool>,
}

#[derive(Clone)]
pub struct SettingsAuthStore {
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub local_socket_input: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub remote_url: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub remote_token: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub remote_ca_path: Signal<String>,
    pub(super) remote_insecure: Signal<bool>,
    pub(super) doctor_report: Signal<Option<DoctorReport>>,
    pub(super) doctor_health: Signal<Option<SystemHealth>>,
    pub(super) doctor_error: Signal<String>,
    pub(super) doctor_busy: Signal<bool>,
    pub(super) dpop_jwk: Signal<String>,
    pub(super) dpop_jkt: Signal<String>,
    pub(super) mint_preset: Signal<String>,
    pub(super) minted_token: Signal<String>,
    pub(super) mint_status: Signal<String>,
    pub(super) mint_busy: Signal<bool>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub gl_base_url: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub gl_token: Signal<String>,
    pub(super) gl_status: Signal<String>,
    pub(super) gl_busy: Signal<bool>,
    pub(super) policy_rules: Signal<Vec<PolicyRuleRecord>>,
    pub(super) policy_rule_scope: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub policy_rule_workspace: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub policy_rule_command: Signal<String>,
    pub(super) policy_rule_status: Signal<String>,
    pub(super) policy_rule_status_tone: Signal<String>,
    pub(super) policy_rule_busy: Signal<bool>,
    pub(super) settings_section: Signal<String>,
    pub(super) settings_advanced_protocol_open: Signal<bool>,
    pub(super) mcp_servers: Signal<Vec<McpServerEntry>>,
    pub(super) mcp_edit_id: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub mcp_name: Signal<String>,
    pub(super) mcp_transport: Signal<String>,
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
    pub(super) mcp_enabled: Signal<bool>,
    pub(super) mcp_status: Signal<String>,
    pub(super) mcp_busy: Signal<bool>,
    pub(super) step_up_open: Signal<bool>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub step_up_code: Signal<String>,
    pub(super) step_up_error: Signal<String>,
    pub(super) step_up_busy: Signal<bool>,
    pub(super) dev_diagnostics: Signal<bool>,
    pub(super) default_models: Signal<BTreeMap<String, String>>,
    pub(super) default_reasoning_efforts: Signal<BTreeMap<String, String>>,
    pub(super) settings_model_driver: Signal<String>,
    /// Form text-input two-way binding (`ui_kit::labeled_text_field`).
    pub settings_default_model: Signal<String>,
    pub(super) settings_default_reasoning: Signal<String>,
    pub(super) settings_model_status: Signal<String>,
}

#[derive(Clone)]
pub struct WindowControlsStore {
    pub(super) diff_window_open: Signal<bool>,
    pub(super) board_window_open: Signal<bool>,
    pub(super) term_window_open: Signal<bool>,
}
