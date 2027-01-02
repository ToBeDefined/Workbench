use crate::rpc::ConnectionEvent;
use crate::types::TaskSummary;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushNotificationEvent {
    pub dedup_key: String,
    pub reason: String,
    pub gate_id: String,
    pub task_id: String,
    pub title: String,
    pub body: String,
    pub sound: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveUsageUpdate {
    pub total_tokens: Option<i64>,
    pub spent_usd: Option<f64>,
    pub cost_known: bool,
    pub context_used: Option<i64>,
    pub context_size: Option<i64>,
}

pub const STREAM_THOUGHT_MAX_BYTES: usize = 32 * 1024;

/// Appends `delta` to `buf` while keeping the total byte length bounded to `max_bytes`
/// (retaining the latest UTF-8-aligned suffix when truncated).
pub fn append_bounded_thought(buf: &mut String, delta: &str, max_bytes: usize) {
    if delta.is_empty() || max_bytes == 0 {
        if max_bytes == 0 {
            buf.clear();
        }
        return;
    }
    buf.push_str(delta);
    if buf.len() > max_bytes {
        let mut cut = buf.len() - max_bytes;
        while cut < buf.len() && !buf.is_char_boundary(cut) {
            cut += 1;
        }
        buf.drain(..cut);
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct PushBatchOutcome {
    pub text_delta: String,
    pub thought_delta: String,
    pub clear_stream: bool,
    pub live_usage: Option<LiveUsageUpdate>,
    pub dirty_overview: bool,
    pub dirty_mission: bool,
    pub dirty_timeline: bool,
    pub dirty_resources: bool,
    pub status_conn: Option<bool>,
    pub conn_state: Option<workstation_desktop_core::ConnectionState>,
    pub conn_error: Option<String>,
    pub opened: bool,
    pub lifecycle_events: Vec<ConnectionEvent>,
    pub any_events: bool,
    pub notifications: Vec<PushNotificationEvent>,
}

fn is_resource_event(kind: &str) -> bool {
    matches!(
        kind,
        "pool_changed"
            | "pool_exhausted"
            | "device_busy"
            | "device_released"
            | "pool_imported"
            | "mobile_device_changed"
    )
}

fn is_overview_domain_event(kind: &str) -> bool {
    matches!(
        kind,
        "" | "task_created"
            | "task_started"
            | "task_status_changed"
            | "task_done"
            | "task_failed"
            | "task_cancelled"
            | "task_canceled"
            | "task_paused"
            | "task_resumed"
            | "task_updated"
            | "task_title_changed"
            | "title_changed"
            | "gate_opened"
            | "gate_resolved"
            | "budget"
            | "budget_updated"
            | "budget_exceeded"
            | "stagnation"
            | "stagnation_detected"
            | "workspace_failed"
            | "workspace_rewound"
            | "task_forked"
            | "verification_completed"
            | "agent_message"
            | "workflow_updated"
            | "workflow_node_done"
            | "workflow_node_failed"
            | "workflow_approval_requested"
            | "workflow_gate_consumed"
            | "infra_paused"
    )
}

fn parse_lifecycle_event(data: &Value) -> Option<ConnectionEvent> {
    let kind = data.get("kind").and_then(Value::as_str)?;
    match kind {
        "connecting" => Some(ConnectionEvent::Connecting),
        "connected" => {
            let scopes = data
                .get("scopes")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            Some(ConnectionEvent::Connected { scopes })
        }
        "failed" => {
            let error = data
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            Some(ConnectionEvent::Failed { error })
        }
        "disconnected" => {
            let reason = data
                .get("reason")
                .and_then(Value::as_str)
                .map(str::to_string);
            Some(ConnectionEvent::Disconnected { reason })
        }
        _ => None,
    }
}

fn non_empty_str(val: Option<&Value>) -> &str {
    val.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("")
}

fn extract_notification(reason: &str, data: &Value) -> Option<PushNotificationEvent> {
    if !matches!(
        reason,
        "gate_opened" | "task_done" | "stagnation" | "budget"
    ) {
        return None;
    }
    let payload = data.get("payload").unwrap_or(data);
    let gate_obj = payload.get("gate").or_else(|| data.get("gate"));

    let gate_id = [
        non_empty_str(data.get("gateId")),
        non_empty_str(payload.get("gateId")),
        non_empty_str(gate_obj.and_then(|g| g.get("id"))),
    ]
    .into_iter()
    .find(|s| !s.is_empty())
    .unwrap_or("")
    .to_string();

    let task_id = [
        non_empty_str(data.get("taskId")),
        non_empty_str(payload.get("taskId")),
        non_empty_str(gate_obj.and_then(|g| g.get("taskId"))),
    ]
    .into_iter()
    .find(|s| !s.is_empty())
    .unwrap_or("")
    .to_string();

    let detail_title = [
        non_empty_str(gate_obj.and_then(|g| g.get("title"))),
        non_empty_str(payload.get("title")),
        non_empty_str(data.get("title")),
    ]
    .into_iter()
    .find(|s| !s.is_empty())
    .unwrap_or("");

    let detail_summary = [
        non_empty_str(gate_obj.and_then(|g| g.get("summary"))),
        non_empty_str(payload.get("summary")),
        non_empty_str(data.get("summary")),
    ]
    .into_iter()
    .find(|s| !s.is_empty())
    .unwrap_or("");

    let dedup_key = match reason {
        "gate_opened" => {
            if !gate_id.is_empty() {
                format!("gate_opened:{gate_id}")
            } else if !task_id.is_empty() {
                format!("gate_opened:task:{task_id}")
            } else {
                "gate_opened".to_string()
            }
        }
        "task_done" => {
            if !task_id.is_empty() {
                format!("task_done:{task_id}")
            } else {
                "task_done".to_string()
            }
        }
        "stagnation" => {
            if !gate_id.is_empty() {
                format!("stagnation:{gate_id}")
            } else if !task_id.is_empty() {
                format!("stagnation:{task_id}")
            } else {
                "stagnation".to_string()
            }
        }
        "budget" => {
            if !gate_id.is_empty() {
                format!("budget:{gate_id}")
            } else if !task_id.is_empty() {
                format!("budget:{task_id}")
            } else {
                "budget".to_string()
            }
        }
        _ => return None,
    };

    let (title, default_body, sound) = match reason {
        "gate_opened" => (
            "Workstation · 待审批门禁".to_string(),
            if !detail_title.is_empty() {
                detail_title.to_string()
            } else if !detail_summary.is_empty() {
                detail_summary.to_string()
            } else {
                "有新的审批门禁等待你裁决".to_string()
            },
            Some("Glass".to_string()),
        ),
        "task_done" => (
            "Workstation · 任务已完成".to_string(),
            if !detail_summary.is_empty() {
                detail_summary.to_string()
            } else if !detail_title.is_empty() {
                detail_title.to_string()
            } else {
                "任务已通过独立验收".to_string()
            },
            Some("Hero".to_string()),
        ),
        "stagnation" => (
            "Workstation · 自动修复停滞".to_string(),
            if !detail_summary.is_empty() {
                detail_summary.to_string()
            } else if !detail_title.is_empty() {
                detail_title.to_string()
            } else {
                "连续出现相同失败特征，已暂停等待人工介入".to_string()
            },
            Some("Basso".to_string()),
        ),
        "budget" => (
            "Workstation · 预算或轮次达上限".to_string(),
            if !detail_summary.is_empty() {
                detail_summary.to_string()
            } else if !detail_title.is_empty() {
                detail_title.to_string()
            } else {
                "任务已达自动修复轮次或预算上限，等待决策".to_string()
            },
            Some("Basso".to_string()),
        ),
        _ => return None,
    };

    Some(PushNotificationEvent {
        dedup_key,
        reason: reason.to_string(),
        gate_id,
        task_id,
        title,
        body: default_body,
        sound,
    })
}

pub fn reduce_push_batch(
    events: Vec<(String, Value)>,
    selected_id: &str,
    last_seen_seq: &mut i64,
) -> PushBatchOutcome {
    let mut out = PushBatchOutcome {
        any_events: !events.is_empty(),
        ..Default::default()
    };
    for (channel, data) in events {
        match channel.as_str() {
            "workstation_nsh_lifecycle" => {
                if let Some(ev) = parse_lifecycle_event(&data) {
                    match &ev {
                        ConnectionEvent::Connecting => {
                            out.conn_state =
                                Some(workstation_desktop_core::ConnectionState::Connecting);
                        }
                        ConnectionEvent::Connected { .. } => {
                            out.status_conn = Some(true);
                            out.conn_state =
                                Some(workstation_desktop_core::ConnectionState::Connected);
                            out.opened = true;
                            out.conn_error = Some(String::new());
                            out.dirty_overview = true;
                            out.dirty_mission = true;
                            out.dirty_timeline = true;
                        }
                        ConnectionEvent::Failed { error } => {
                            out.conn_state =
                                Some(workstation_desktop_core::ConnectionState::Disconnected);
                            out.conn_error = Some(error.clone());
                        }
                        ConnectionEvent::Disconnected { .. } => {
                            out.status_conn = Some(false);
                            out.conn_state =
                                Some(workstation_desktop_core::ConnectionState::Disconnected);
                        }
                    }
                    out.lifecycle_events.push(ev);
                }
            }
            "workstation_nsh_status" => {
                if let Some(conn) = data.get("connected").and_then(Value::as_bool) {
                    out.status_conn = Some(conn);
                    out.conn_state = Some(if conn {
                        workstation_desktop_core::ConnectionState::Connected
                    } else {
                        workstation_desktop_core::ConnectionState::Disconnected
                    });
                }
            }
            "workstation_nsh_error" => {
                if let Some(err) = data.get("error").and_then(Value::as_str) {
                    out.conn_error = Some(err.to_string());
                }
            }
            "workstation_nsh_open" => {
                out.opened = true;
                out.conn_state = Some(workstation_desktop_core::ConnectionState::Connected);
                out.conn_error = Some(String::new());
                out.dirty_overview = true;
                out.dirty_mission = true;
                out.dirty_timeline = true;
            }
            "workstation_domain_events" => {
                if let Some(seq) = data.get("seq").and_then(Value::as_i64)
                    && seq > *last_seen_seq
                {
                    *last_seen_seq = seq;
                }
                let kind = data
                    .get("type")
                    .and_then(Value::as_str)
                    .or_else(|| data.get("kind").and_then(Value::as_str))
                    .unwrap_or("");
                let tid = non_empty_str(
                    data.get("taskId")
                        .or_else(|| data.get("payload").and_then(|p| p.get("taskId"))),
                );
                let is_selected = !selected_id.is_empty() && !tid.is_empty() && tid == selected_id;

                if is_resource_event(kind) {
                    out.dirty_resources = true;
                }
                if is_overview_domain_event(kind) {
                    out.dirty_overview = true;
                }
                if is_selected {
                    if !matches!(kind, "text_delta" | "thought_delta") {
                        out.dirty_timeline = true;
                    }
                    if !matches!(kind, "text_delta" | "thought_delta" | "tool_started") {
                        out.dirty_mission = true;
                    }
                    if matches!(
                        kind,
                        "agent_message"
                            | "task_done"
                            | "task_failed"
                            | "task_cancelled"
                            | "task_canceled"
                            | "workspace_failed"
                    ) {
                        out.text_delta.clear();
                        out.thought_delta.clear();
                        out.clear_stream = true;
                    }
                }
                if let Some(ev) = extract_notification(kind, &data) {
                    out.notifications.push(ev);
                }
            }
            "workstation_hub_push" => {
                if let Some(topic) = data.get("_topic").and_then(Value::as_str)
                    && let Some(tid) = topic.strip_prefix("task_stream:")
                {
                    if tid == selected_id && !selected_id.is_empty() {
                        match data.get("kind").and_then(Value::as_str) {
                            Some("text_delta") => {
                                if let Some(txt) = data.get("text").and_then(Value::as_str) {
                                    out.text_delta.push_str(txt);
                                }
                            }
                            Some("thought_delta") => {
                                if let Some(txt) = data.get("text").and_then(Value::as_str) {
                                    out.thought_delta.push_str(txt);
                                }
                            }
                            Some(
                                "stream_end" | "turn_end" | "turn_settled" | "turn_completed"
                                | "turn_error",
                            ) => {
                                out.text_delta.clear();
                                out.thought_delta.clear();
                                out.clear_stream = true;
                            }
                            Some("usage_update") => {
                                out.live_usage = Some(LiveUsageUpdate {
                                    total_tokens: data
                                        .get("totalTokens")
                                        .or_else(|| data.get("tokens"))
                                        .and_then(Value::as_i64),
                                    spent_usd: data
                                        .get("spentUsd")
                                        .or_else(|| data.get("costUsd"))
                                        .and_then(Value::as_f64),
                                    cost_known: data
                                        .get("costKnown")
                                        .and_then(Value::as_bool)
                                        .unwrap_or(false),
                                    context_used: data.get("contextUsed").and_then(Value::as_i64),
                                    context_size: data.get("contextSize").and_then(Value::as_i64),
                                });
                            }
                            _ => {}
                        }
                    }
                    continue;
                }
                let reason = data.get("reason").and_then(Value::as_str).unwrap_or("");
                if let Some(ev) = extract_notification(reason, &data) {
                    out.notifications.push(ev);
                }
                if is_resource_event(reason) {
                    out.dirty_resources = true;
                    if reason == "pool_exhausted" {
                        out.dirty_overview = true;
                    }
                } else {
                    out.dirty_overview = true;
                }
            }
            ch if ch.starts_with("workstation_stream:") => {
                let ch_tid = ch.trim_start_matches("workstation_stream:");
                if ch_tid == selected_id && !selected_id.is_empty() {
                    match data.get("kind").and_then(Value::as_str) {
                        Some("text_delta") => {
                            if let Some(txt) = data.get("text").and_then(Value::as_str) {
                                out.text_delta.push_str(txt);
                            }
                        }
                        Some("thought_delta") => {
                            if let Some(txt) = data.get("text").and_then(Value::as_str) {
                                out.thought_delta.push_str(txt);
                            }
                        }
                        Some(
                            "stream_end" | "turn_end" | "turn_settled" | "turn_completed"
                            | "turn_error",
                        ) => {
                            out.text_delta.clear();
                            out.thought_delta.clear();
                            out.clear_stream = true;
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    out
}

pub fn mission_status_rank(status: &str) -> u8 {
    match status {
        "waiting_gate" => 0,
        "running" | "repairing" | "verifying" => 1,
        "ready" | "queued" | "queued_lease" | "paused" => 2,
        "failed" | "stagnated" => 3,
        "done" | "succeeded" | "completed" | "cancelled" | "canceled" => 4,
        _ => 2,
    }
}

pub fn sort_missions_for_sidebar(mut missions: Vec<TaskSummary>) -> Vec<TaskSummary> {
    missions.sort_by(|a, b| {
        mission_status_rank(&a.status)
            .cmp(&mission_status_rank(&b.status))
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| b.attempt.cmp(&a.attempt))
    });
    missions
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnterAction {
    OmniLaunch,
    ComposerLaunch,
    SteerSubmit,
    None,
}

pub fn resolve_mod_enter_action(
    omni_open: bool,
    composer_open: bool,
    active_tab: &str,
    has_task: bool,
) -> EnterAction {
    if omni_open {
        EnterAction::OmniLaunch
    } else if composer_open {
        EnterAction::ComposerLaunch
    } else if active_tab == "task" && has_task {
        EnterAction::SteerSubmit
    } else {
        EnterAction::None
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShellModalState {
    pub cancel_modal_open: bool,
    pub shortcuts_modal_open: bool,
    pub theme_modal_open: bool,
    pub omni_open: bool,
    pub composer_open: bool,
    pub step_up_open: bool,
    pub mr_draft_open: bool,
    pub shot_zoom_open: bool,
    pub wf_node_modal_open: bool,
    pub wf_remove_open: bool,
    pub rewind_modal_open: bool,
    pub fork_modal_open: bool,
    pub diff_discard_open: bool,
    pub workflow_studio_active: bool,
    pub studio_blocking_modal: bool,
}

impl ShellModalState {
    /// Returns true when any desktop modal or Workflow Studio blocking modal is open,
    /// which must block `mod+enter` steer submission and single-key global shortcuts.
    pub fn has_blocking_modal(&self) -> bool {
        self.cancel_modal_open
            || self.shortcuts_modal_open
            || self.theme_modal_open
            || self.omni_open
            || self.composer_open
            || self.step_up_open
            || self.mr_draft_open
            || self.shot_zoom_open
            || self.wf_node_modal_open
            || self.wf_remove_open
            || self.rewind_modal_open
            || self.fork_modal_open
            || self.diff_discard_open
            || self.studio_blocking_modal
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EscapeAction {
    DismissCancelModal,
    CloseShortcutsModal,
    CloseThemeModal,
    CloseOmni,
    CloseComposer,
    CloseStepUp,
    CloseMrDraft,
    CloseShotZoom,
    CloseWfNodeModal,
    CancelWfRemove,
    CancelRewind,
    CancelFork,
    CancelDiscardDiffFile,
    WorkflowStudio,
    None,
}

pub fn resolve_escape_action(state: ShellModalState) -> EscapeAction {
    if state.cancel_modal_open {
        EscapeAction::DismissCancelModal
    } else if state.shortcuts_modal_open {
        EscapeAction::CloseShortcutsModal
    } else if state.theme_modal_open {
        EscapeAction::CloseThemeModal
    } else if state.omni_open {
        EscapeAction::CloseOmni
    } else if state.composer_open {
        EscapeAction::CloseComposer
    } else if state.step_up_open {
        EscapeAction::CloseStepUp
    } else if state.mr_draft_open {
        EscapeAction::CloseMrDraft
    } else if state.shot_zoom_open {
        EscapeAction::CloseShotZoom
    } else if state.wf_node_modal_open {
        EscapeAction::CloseWfNodeModal
    } else if state.wf_remove_open {
        EscapeAction::CancelWfRemove
    } else if state.rewind_modal_open {
        EscapeAction::CancelRewind
    } else if state.fork_modal_open {
        EscapeAction::CancelFork
    } else if state.diff_discard_open {
        EscapeAction::CancelDiscardDiffFile
    } else if state.workflow_studio_active || state.studio_blocking_modal {
        EscapeAction::WorkflowStudio
    } else {
        EscapeAction::None
    }
}

/// Resolves single-key `1`–`5` task detail sub-tab shortcuts when on the task workspace
/// with an active task and no blocking modal open.
pub fn resolve_detail_tab_shortcut(
    key: &str,
    effective_tab: &str,
    has_task: bool,
    modal_state: ShellModalState,
) -> Option<&'static str> {
    if effective_tab != "task" || !has_task || modal_state.has_blocking_modal() {
        return None;
    }
    match key {
        "1" => Some("session"),
        "2" => Some("changes"),
        "3" => Some("verify"),
        "4" => Some("context"),
        "5" => Some("terminal"),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PaletteSection {
    Actions,
    Views,
    Tasks,
    TranscriptMatches,
}

impl PaletteSection {
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Actions => "快捷操作",
            Self::Views => "视图切换",
            Self::Tasks => "任务",
            Self::TranscriptMatches => "对话与事件记录",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteAction {
    QuickDispatch(String),
    NewTaskComposer,
    ToggleSidebar,
    FocusSidebarSearch,
    OpenThemePicker,
    OpenShortcuts,
    SwitchView(String),
    SelectTask(String),
    JumpToEvent { task_id: String, seq: i64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteItem {
    pub id: String,
    pub section: PaletteSection,
    pub title: String,
    pub subtitle: String,
    pub shortcut: Option<&'static str>,
    pub badge: Option<String>,
    pub action: PaletteAction,
}

fn score_text_match(
    query_lower: &str,
    primary: &str,
    secondary: &str,
    keywords: &str,
) -> Option<u32> {
    if query_lower.is_empty() {
        return Some(100);
    }
    let p = primary.to_lowercase();
    let s = secondary.to_lowercase();
    let k = keywords.to_lowercase();
    if p == query_lower {
        return Some(0);
    }
    if p.starts_with(query_lower) {
        return Some(10);
    }
    if p.contains(query_lower) {
        return Some(25);
    }
    if s.contains(query_lower) {
        return Some(45);
    }
    if k.contains(query_lower) {
        return Some(60);
    }
    let tokens: Vec<&str> = query_lower.split_whitespace().collect();
    if tokens.len() > 1 {
        let combined = format!("{p} {s} {k}");
        if tokens.iter().all(|tok| combined.contains(tok)) {
            return Some(70);
        }
    }
    None
}

pub fn clamp_palette_selection(selected: usize, len: usize) -> usize {
    if len == 0 { 0 } else { selected.min(len - 1) }
}

pub fn step_palette_selection(selected: usize, delta: isize, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    let cur = selected.min(len - 1) as isize;
    let next = (cur + delta).rem_euclid(len as isize);
    next as usize
}

/// Builds ranked and grouped command palette items across Actions, Views, Tasks,
/// and remote FTS5 Transcript Matches.
pub fn build_palette_items(
    raw_query: &str,
    missions: &[TaskSummary],
    remote_tasks: &[crate::types::TaskSearchTaskHit],
    remote_events: &[crate::types::TaskSearchEventHit],
) -> Vec<PaletteItem> {
    let q = raw_query.trim();
    let q_lower = q.to_lowercase();
    let mut out = Vec::new();

    // 1. Actions
    struct StaticCmd {
        id: &'static str,
        title: &'static str,
        subtitle: &'static str,
        keywords: &'static str,
        shortcut: Option<&'static str>,
        action: PaletteAction,
    }
    let static_actions = [
        StaticCmd {
            id: "act-quick-dispatch",
            title: "快速派发任务",
            subtitle: "在当前弹窗中用一句话派发 Super-agent 任务",
            keywords: "quick dispatch launch task run omni 派发 快速 新建",
            shortcut: Some("⌘K"),
            action: PaletteAction::QuickDispatch(q.to_string()),
        },
        StaticCmd {
            id: "act-new-task",
            title: "新建任务（完整配置）",
            subtitle: "打开完整新建任务弹窗（工作区隔离、验收命令、驱动等）",
            keywords: "new task composer create 完整 新建 任务",
            shortcut: Some("⌘N"),
            action: PaletteAction::NewTaskComposer,
        },
        StaticCmd {
            id: "act-toggle-sidebar",
            title: "折叠 / 展开侧栏",
            subtitle: "切换左侧任务导航栏显示状态",
            keywords: "sidebar toggle nav 侧栏 导航",
            shortcut: Some("⌘B"),
            action: PaletteAction::ToggleSidebar,
        },
        StaticCmd {
            id: "act-focus-sidebar-search",
            title: "聚焦侧栏任务搜索",
            subtitle: "展开侧栏并将焦点移至任务搜索框",
            keywords: "search filter sidebar find 搜索 侧栏 筛选",
            shortcut: Some("⌘⇧F"),
            action: PaletteAction::FocusSidebarSearch,
        },
        StaticCmd {
            id: "act-theme",
            title: "切换主题色板",
            subtitle: "打开 7 套暗色与亮色主题选择器",
            keywords: "theme appearance color palette 主题 外观 配色",
            shortcut: None,
            action: PaletteAction::OpenThemePicker,
        },
        StaticCmd {
            id: "act-shortcuts",
            title: "查看键盘快捷键",
            subtitle: "打开全局与任务工作台快捷键速查表",
            keywords: "shortcuts keymap help cheatsheet 快捷键 帮助 ?",
            shortcut: Some("?"),
            action: PaletteAction::OpenShortcuts,
        },
    ];

    let mut matched_actions: Vec<(u32, PaletteItem)> = Vec::new();
    for cmd in static_actions {
        if let Some(score) = score_text_match(&q_lower, cmd.title, cmd.subtitle, cmd.keywords) {
            matched_actions.push((
                score,
                PaletteItem {
                    id: cmd.id.to_string(),
                    section: PaletteSection::Actions,
                    title: cmd.title.to_string(),
                    subtitle: cmd.subtitle.to_string(),
                    shortcut: cmd.shortcut,
                    badge: Some("操作".to_string()),
                    action: cmd.action,
                },
            ));
        }
    }
    matched_actions.sort_by_key(|(score, _)| *score);
    out.extend(matched_actions.into_iter().map(|(_, item)| item));

    // 2. Views
    let static_views = [
        (
            "view-task",
            "任务工作台",
            "当前任务会话、Diff、验证、上下文与终端",
            "task workspace session diff 任务 工作台",
            None,
            "task",
        ),
        (
            "view-board",
            "任务看板",
            "按状态总览全部任务与待审批门禁",
            "board kanban overview 看板 总览",
            None,
            "board",
        ),
        (
            "view-studio",
            "工作流编排",
            "可视化编辑与发布多节点 DAG 工作流模板",
            "workflow studio dag template 工作流 编排",
            None,
            "workflow_studio",
        ),
        (
            "view-pool",
            "资源与设备",
            "并行目录池槽位、租约与移动模拟器设备",
            "pool device mobile simulator 资源 设备 池",
            None,
            "pool",
        ),
        (
            "view-mr",
            "GitLab MR",
            "浏览与审查项目 Merge Requests",
            "mr merge request gitlab 审查",
            None,
            "mr",
        ),
        (
            "view-code",
            "代码浏览",
            "在工作区内浏览与查看源码文件",
            "code browser files editor 代码 文件",
            None,
            "code",
        ),
        (
            "view-settings",
            "连接与设置",
            "本地 UDS / 远程 WSS、主题、策略规则与诊断",
            "settings preferences config connection 设置 连接",
            Some("⌘,"),
            "settings",
        ),
    ];
    let mut matched_views: Vec<(u32, PaletteItem)> = Vec::new();
    for (id, title, subtitle, keywords, shortcut, tab_id) in static_views {
        if let Some(score) = score_text_match(&q_lower, title, subtitle, keywords) {
            matched_views.push((
                score,
                PaletteItem {
                    id: id.to_string(),
                    section: PaletteSection::Views,
                    title: title.to_string(),
                    subtitle: subtitle.to_string(),
                    shortcut,
                    badge: Some("视图".to_string()),
                    action: PaletteAction::SwitchView(tab_id.to_string()),
                },
            ));
        }
    }
    matched_views.sort_by_key(|(score, _)| *score);
    out.extend(matched_views.into_iter().map(|(_, item)| item));

    // 3. Tasks (local instant matches + deduped remote task hits)
    let mut seen_task_ids = std::collections::HashSet::new();
    let mut matched_tasks: Vec<(u32, i64, PaletteItem)> = Vec::new();
    for m in missions {
        if let Some(score) = score_text_match(&q_lower, &m.title, &m.objective, &m.cwd) {
            seen_task_ids.insert(m.id.clone());
            let sub = if !m.objective.is_empty() && m.objective != m.title {
                crate::timeline::truncate_chars(&m.objective, 80)
            } else {
                crate::timeline::truncate_chars(&m.cwd, 80)
            };
            matched_tasks.push((
                score,
                m.updated_at,
                PaletteItem {
                    id: format!("task-{}", m.id),
                    section: PaletteSection::Tasks,
                    title: if m.title.is_empty() {
                        m.id.clone()
                    } else {
                        m.title.clone()
                    },
                    subtitle: sub,
                    shortcut: None,
                    badge: Some(crate::types::status_label_zh(&m.status).to_string()),
                    action: PaletteAction::SelectTask(m.id.clone()),
                },
            ));
        }
    }
    for rt in remote_tasks {
        if seen_task_ids.insert(rt.task_id.clone()) {
            matched_tasks.push((
                80,
                rt.updated_at,
                PaletteItem {
                    id: format!("task-{}", rt.task_id),
                    section: PaletteSection::Tasks,
                    title: if rt.title.is_empty() {
                        rt.task_id.clone()
                    } else {
                        rt.title.clone()
                    },
                    subtitle: crate::timeline::truncate_chars(&rt.snippet, 80),
                    shortcut: None,
                    badge: Some(crate::types::status_label_zh(&rt.status).to_string()),
                    action: PaletteAction::SelectTask(rt.task_id.clone()),
                },
            ));
        }
    }
    matched_tasks.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));
    let task_limit = if q.is_empty() { 6 } else { 10 };
    out.extend(
        matched_tasks
            .into_iter()
            .take(task_limit)
            .map(|(_, _, item)| item),
    );

    // 4. Transcript Matches (remote FTS5 event hits)
    if !q.is_empty() {
        for ev in remote_events.iter().take(12) {
            let title = if !ev.task_title.is_empty() {
                ev.task_title.clone()
            } else {
                ev.task_id.clone()
            };
            out.push(PaletteItem {
                id: format!("ev-{}-{}", ev.task_id, ev.seq),
                section: PaletteSection::TranscriptMatches,
                title,
                subtitle: crate::timeline::truncate_chars(&ev.snippet, 120),
                shortcut: None,
                badge: Some(format!("{} #{}", ev.kind, ev.seq)),
                action: PaletteAction::JumpToEvent {
                    task_id: ev.task_id.clone(),
                    seq: ev.seq,
                },
            });
        }
    }

    // Always provide a quick-dispatch fallback when a non-empty query has no quick-dispatch action yet.
    if !q.is_empty() && !out.iter().any(|it| it.id == "act-quick-dispatch") {
        out.push(PaletteItem {
            id: "act-quick-dispatch-fallback".to_string(),
            section: PaletteSection::Actions,
            title: format!(
                "快速派发任务：「{}」",
                crate::timeline::truncate_chars(q, 48)
            ),
            subtitle: "切换到快速派发模式并预填当前输入作为任务目标".to_string(),
            shortcut: Some("↵"),
            badge: Some("派发".to_string()),
            action: PaletteAction::QuickDispatch(q.to_string()),
        });
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn push_reducer_routes_stream_by_channel_task_and_never_mixes_tasks() {
        let mut last_seq = 10;
        let out = reduce_push_batch(
            vec![
                (
                    "workstation_stream:task_B".to_string(),
                    json!({"kind": "text_delta", "text": "SHOULD_NOT_APPEAR"}),
                ),
                (
                    "workstation_stream:task_A".to_string(),
                    json!({"kind": "text_delta", "text": "你好"}),
                ),
                (
                    "workstation_stream:task_A".to_string(),
                    json!({"kind": "text_delta", "text": "世界"}),
                ),
            ],
            "task_A",
            &mut last_seq,
        );
        assert_eq!(out.text_delta, "你好世界");
        assert!(
            !out.dirty_mission,
            "streaming delta updates bubble without refetching timeline"
        );
    }

    #[test]
    fn push_reducer_routes_hub_push_topic_task_stream_and_overview() {
        let mut last_seq = 0;
        let out = reduce_push_batch(
            vec![
                (
                    "workstation_hub_push".to_string(),
                    json!({"_topic": "task_stream:task_B", "kind": "text_delta", "text": "IGNORE"}),
                ),
                (
                    "workstation_hub_push".to_string(),
                    json!({"_topic": "task_stream:task_A", "kind": "text_delta", "text": "chunk1"}),
                ),
                (
                    "workstation_hub_push".to_string(),
                    json!({"_topic": "overview", "reason": "gate_opened"}),
                ),
            ],
            "task_A",
            &mut last_seq,
        );
        assert_eq!(out.text_delta, "chunk1");
        assert!(out.dirty_overview);
        assert!(!out.dirty_mission);
        assert_eq!(out.notifications.len(), 1);
        assert_eq!(out.notifications[0].reason, "gate_opened");
    }

    #[test]
    fn push_reducer_extracts_notifications_with_matching_dedup_keys_across_channels() {
        let mut last_seq = 0;
        let out = reduce_push_batch(
            vec![
                (
                    "workstation_hub_push".to_string(),
                    json!({"_topic": "overview", "reason": "gate_opened", "gateId": "g_42"}),
                ),
                (
                    "workstation_domain_events".to_string(),
                    json!({"seq": 5, "type": "gate_opened", "taskId": "t_1", "payload": {"gate": {"id": "g_42", "title": "Allow push"}}}),
                ),
                (
                    "workstation_hub_push".to_string(),
                    json!({"_topic": "overview", "reason": "task_done", "taskId": "t_1"}),
                ),
                (
                    "workstation_hub_push".to_string(),
                    json!({"_topic": "overview", "reason": "stagnation", "taskId": "t_2"}),
                ),
                (
                    "workstation_hub_push".to_string(),
                    json!({"_topic": "overview", "reason": "budget", "taskId": "t_3"}),
                ),
                (
                    "workstation_hub_push".to_string(),
                    json!({"_topic": "overview", "reason": "verifying", "taskId": "t_4"}),
                ),
            ],
            "t_1",
            &mut last_seq,
        );
        let keys: Vec<&str> = out
            .notifications
            .iter()
            .map(|n| n.dedup_key.as_str())
            .collect();
        assert_eq!(
            keys,
            vec![
                "gate_opened:g_42",
                "gate_opened:g_42",
                "task_done:t_1",
                "stagnation:t_2",
                "budget:t_3",
            ]
        );
    }

    #[test]
    fn persisted_agent_message_clears_live_stream_bubble_and_handles_type_or_kind() {
        let mut seq = 0;
        let catchup = reduce_push_batch(
            vec![(
                "workstation_domain_events".to_string(),
                json!({"seq": 99, "taskId": "task_A", "type": "agent_message"}),
            )],
            "task_A",
            &mut seq,
        );
        assert_eq!(seq, 99);
        assert!(catchup.clear_stream);
        assert!(catchup.dirty_overview && catchup.dirty_mission);

        let other_task = reduce_push_batch(
            vec![(
                "workstation_domain_events".to_string(),
                json!({"seq": 100, "taskId": "task_B", "kind": "agent_message"}),
            )],
            "task_A",
            &mut seq,
        );
        assert!(!other_task.clear_stream);
    }

    #[test]
    fn stream_end_on_task_stream_clears_stream_and_respects_batch_order() {
        let mut seq = 0;
        let ended = reduce_push_batch(
            vec![
                (
                    "workstation_stream:task_A".to_string(),
                    json!({"kind": "text_delta", "text": "stale chunk"}),
                ),
                (
                    "workstation_stream:task_A".to_string(),
                    json!({"kind": "stream_end", "reason": "turn_settled"}),
                ),
            ],
            "task_A",
            &mut seq,
        );
        assert!(ended.clear_stream);
        assert!(ended.text_delta.is_empty());

        let next_turn = reduce_push_batch(
            vec![
                (
                    "workstation_hub_push".to_string(),
                    json!({"_topic": "task_stream:task_A", "kind": "stream_end", "reason": "turn_settled"}),
                ),
                (
                    "workstation_hub_push".to_string(),
                    json!({"_topic": "task_stream:task_A", "kind": "text_delta", "text": "fresh"}),
                ),
            ],
            "task_A",
            &mut seq,
        );
        assert!(next_turn.clear_stream);
        assert_eq!(next_turn.text_delta, "fresh");
    }

    #[test]
    fn sidebar_sort_puts_pending_gates_first_then_active_then_ready_then_done() {
        let mk = |id: &str, status: &str, updated: i64| TaskSummary {
            id: id.to_string(),
            status: status.to_string(),
            updated_at: updated,
            ..Default::default()
        };
        let input = vec![
            mk("done1", "done", 900),
            mk("ready1", "ready", 500),
            mk("run1", "running", 100),
            mk("gate1", "waiting_gate", 50),
            mk("gate2", "waiting_gate", 200),
        ];
        let sorted: Vec<String> = sort_missions_for_sidebar(input)
            .into_iter()
            .map(|m| m.id)
            .collect();
        assert_eq!(sorted, vec!["gate2", "gate1", "run1", "ready1", "done1"]);
    }

    #[test]
    fn hundred_stream_deltas_trigger_zero_dirty_flags() {
        let mut seq = 10;
        let mut batch = Vec::new();
        for i in 0..50 {
            batch.push((
                "workstation_stream:task_A".to_string(),
                json!({"kind": "text_delta", "text": format!("t{i}")}),
            ));
            batch.push((
                "workstation_hub_push".to_string(),
                json!({"_topic": "task_stream:task_A", "kind": "thought_delta", "text": format!("think{i}")}),
            ));
        }
        let out = reduce_push_batch(batch, "task_A", &mut seq);
        assert!(!out.text_delta.is_empty());
        assert!(!out.thought_delta.is_empty());
        assert!(!out.dirty_overview);
        assert!(!out.dirty_mission);
        assert!(!out.dirty_timeline);
        assert!(!out.dirty_resources);
    }

    #[test]
    fn push_reducer_accumulates_thought_delta_on_both_channels_and_clears_on_turn_settled_and_agent_message()
     {
        let mut seq = 0;
        let accumulated = reduce_push_batch(
            vec![
                (
                    "workstation_hub_push".to_string(),
                    json!({"_topic": "task_stream:task_B", "kind": "thought_delta", "text": "IGNORE_OTHER"}),
                ),
                (
                    "workstation_hub_push".to_string(),
                    json!({"_topic": "task_stream:task_A", "kind": "thought_delta", "text": "step 1; "}),
                ),
                (
                    "workstation_stream:task_A".to_string(),
                    json!({"kind": "thought_delta", "text": "step 2"}),
                ),
            ],
            "task_A",
            &mut seq,
        );
        assert_eq!(accumulated.thought_delta, "step 1; step 2");
        assert!(!accumulated.clear_stream);
        assert!(!accumulated.dirty_timeline);

        // turn_settled clears accumulated thought_delta
        let settled = reduce_push_batch(
            vec![
                (
                    "workstation_hub_push".to_string(),
                    json!({"_topic": "task_stream:task_A", "kind": "thought_delta", "text": "stale"}),
                ),
                (
                    "workstation_hub_push".to_string(),
                    json!({"_topic": "task_stream:task_A", "kind": "turn_settled"}),
                ),
            ],
            "task_A",
            &mut seq,
        );
        assert!(settled.clear_stream);
        assert!(settled.thought_delta.is_empty());

        // agent_message domain event clears accumulated thought_delta
        let finalized = reduce_push_batch(
            vec![
                (
                    "workstation_stream:task_A".to_string(),
                    json!({"kind": "thought_delta", "text": "thinking before reply"}),
                ),
                (
                    "workstation_domain_events".to_string(),
                    json!({"seq": 42, "taskId": "task_A", "type": "agent_message"}),
                ),
            ],
            "task_A",
            &mut seq,
        );
        assert!(finalized.clear_stream);
        assert!(finalized.thought_delta.is_empty());
    }

    #[test]
    fn append_bounded_thought_enforces_byte_limit_on_utf8_boundaries() {
        let mut buf = String::new();
        // Multi-byte UTF-8 characters (3 bytes each)
        for _ in 0..10 {
            append_bounded_thought(&mut buf, "思考过程", 16);
            assert!(buf.len() <= 16, "buffer exceeded max_bytes: {}", buf.len());
        }
        assert!(buf.ends_with("思考过程"));

        // Exact 32 KiB bound check
        let mut big = String::new();
        let chunk = "x".repeat(5_000);
        for _ in 0..10 {
            append_bounded_thought(&mut big, &chunk, STREAM_THOUGHT_MAX_BYTES);
        }
        assert_eq!(big.len(), STREAM_THOUGHT_MAX_BYTES);
    }

    #[test]
    fn unselected_task_domain_events_never_dirty_selected_mission_or_timeline() {
        let mut seq = 0;
        let out = reduce_push_batch(
            vec![
                (
                    "workstation_domain_events".to_string(),
                    json!({"seq": 21, "taskId": "task_B", "type": "tool_started"}),
                ),
                (
                    "workstation_domain_events".to_string(),
                    json!({"seq": 22, "taskId": "task_B", "type": "task_done"}),
                ),
            ],
            "task_A",
            &mut seq,
        );
        assert_eq!(seq, 22);
        assert!(
            out.dirty_overview,
            "task_done for task_B updates sidebar overview"
        );
        assert!(!out.dirty_mission, "task_B must not dirty task_A mission");
        assert!(!out.dirty_timeline, "task_B must not dirty task_A timeline");
        assert!(!out.dirty_resources);
    }

    #[test]
    fn tool_events_for_selected_task_dirty_timeline_only_and_pool_events_dirty_resources() {
        let mut seq = 0;
        let tool_out = reduce_push_batch(
            vec![(
                "workstation_domain_events".to_string(),
                json!({"seq": 31, "taskId": "task_A", "type": "tool_started"}),
            )],
            "task_A",
            &mut seq,
        );
        assert!(tool_out.dirty_timeline);
        assert!(!tool_out.dirty_mission);
        assert!(!tool_out.dirty_overview);
        assert!(!tool_out.dirty_resources);

        let pool_out = reduce_push_batch(
            vec![(
                "workstation_hub_push".to_string(),
                json!({"_topic": "overview", "reason": "device_busy"}),
            )],
            "task_A",
            &mut seq,
        );
        assert!(pool_out.dirty_resources);
        assert!(!pool_out.dirty_overview);
        assert!(!pool_out.dirty_mission);
        assert!(!pool_out.dirty_timeline);
    }

    #[test]
    fn structured_lifecycle_events_update_outcome() {
        let mut seq = 0;
        let out = reduce_push_batch(
            vec![
                (
                    "workstation_nsh_lifecycle".to_string(),
                    json!({"kind": "connecting"}),
                ),
                (
                    "workstation_nsh_lifecycle".to_string(),
                    json!({"kind": "connected", "scopes": ["task:read", "gate:resolve"]}),
                ),
            ],
            "task_A",
            &mut seq,
        );
        assert!(out.opened);
        assert_eq!(out.status_conn, Some(true));
        assert!(out.dirty_overview && out.dirty_mission && out.dirty_timeline);
        assert_eq!(
            out.lifecycle_events,
            vec![
                ConnectionEvent::Connecting,
                ConnectionEvent::Connected {
                    scopes: vec!["task:read".to_string(), "gate:resolve".to_string()],
                },
            ]
        );
    }

    #[test]
    fn mod_enter_action_prioritizes_open_modals_over_steer() {
        assert_eq!(
            resolve_mod_enter_action(true, true, "task", true),
            EnterAction::OmniLaunch
        );
        assert_eq!(
            resolve_mod_enter_action(false, true, "task", true),
            EnterAction::ComposerLaunch
        );
        assert_eq!(
            resolve_mod_enter_action(false, false, "task", true),
            EnterAction::SteerSubmit
        );
        assert_eq!(
            resolve_mod_enter_action(false, false, "settings", true),
            EnterAction::None
        );
        assert_eq!(
            resolve_mod_enter_action(false, false, "task", false),
            EnterAction::None
        );
    }

    #[test]
    fn escape_action_respects_modal_precedence_and_studio_fallback() {
        assert_eq!(
            resolve_escape_action(ShellModalState::default()),
            EscapeAction::None
        );
        assert!(!ShellModalState::default().has_blocking_modal());

        let mut state = ShellModalState {
            cancel_modal_open: true,
            shortcuts_modal_open: true,
            theme_modal_open: true,
            omni_open: true,
            composer_open: true,
            step_up_open: true,
            mr_draft_open: true,
            shot_zoom_open: true,
            wf_node_modal_open: true,
            wf_remove_open: true,
            rewind_modal_open: true,
            fork_modal_open: true,
            diff_discard_open: true,
            workflow_studio_active: true,
            studio_blocking_modal: true,
        };

        assert_eq!(
            resolve_escape_action(state),
            EscapeAction::DismissCancelModal
        );
        state.cancel_modal_open = false;
        assert_eq!(
            resolve_escape_action(state),
            EscapeAction::CloseShortcutsModal
        );
        state.shortcuts_modal_open = false;
        assert_eq!(resolve_escape_action(state), EscapeAction::CloseThemeModal);
        state.theme_modal_open = false;
        assert_eq!(resolve_escape_action(state), EscapeAction::CloseOmni);
        state.omni_open = false;
        assert_eq!(resolve_escape_action(state), EscapeAction::CloseComposer);
        state.composer_open = false;
        assert_eq!(resolve_escape_action(state), EscapeAction::CloseStepUp);
        state.step_up_open = false;
        assert_eq!(resolve_escape_action(state), EscapeAction::CloseMrDraft);
        state.mr_draft_open = false;
        assert_eq!(resolve_escape_action(state), EscapeAction::CloseShotZoom);
        state.shot_zoom_open = false;
        assert_eq!(resolve_escape_action(state), EscapeAction::CloseWfNodeModal);
        state.wf_node_modal_open = false;
        assert_eq!(resolve_escape_action(state), EscapeAction::CancelWfRemove);
        state.wf_remove_open = false;
        assert_eq!(resolve_escape_action(state), EscapeAction::CancelRewind);
        state.rewind_modal_open = false;
        assert_eq!(resolve_escape_action(state), EscapeAction::CancelFork);
        state.fork_modal_open = false;
        assert_eq!(
            resolve_escape_action(state),
            EscapeAction::CancelDiscardDiffFile
        );
        state.diff_discard_open = false;
        assert_eq!(resolve_escape_action(state), EscapeAction::WorkflowStudio);
        state.studio_blocking_modal = false;
        assert!(!state.has_blocking_modal());
        assert_eq!(resolve_escape_action(state), EscapeAction::WorkflowStudio);
        state.workflow_studio_active = false;
        assert_eq!(resolve_escape_action(state), EscapeAction::None);
    }

    #[test]
    fn every_blocking_modal_has_an_escape_dismissal_action() {
        let cases: [(&str, ShellModalState, EscapeAction); 14] = [
            (
                "cancel_modal_open",
                ShellModalState {
                    cancel_modal_open: true,
                    ..Default::default()
                },
                EscapeAction::DismissCancelModal,
            ),
            (
                "shortcuts_modal_open",
                ShellModalState {
                    shortcuts_modal_open: true,
                    ..Default::default()
                },
                EscapeAction::CloseShortcutsModal,
            ),
            (
                "theme_modal_open",
                ShellModalState {
                    theme_modal_open: true,
                    ..Default::default()
                },
                EscapeAction::CloseThemeModal,
            ),
            (
                "omni_open",
                ShellModalState {
                    omni_open: true,
                    ..Default::default()
                },
                EscapeAction::CloseOmni,
            ),
            (
                "composer_open",
                ShellModalState {
                    composer_open: true,
                    ..Default::default()
                },
                EscapeAction::CloseComposer,
            ),
            (
                "step_up_open",
                ShellModalState {
                    step_up_open: true,
                    ..Default::default()
                },
                EscapeAction::CloseStepUp,
            ),
            (
                "mr_draft_open",
                ShellModalState {
                    mr_draft_open: true,
                    ..Default::default()
                },
                EscapeAction::CloseMrDraft,
            ),
            (
                "shot_zoom_open",
                ShellModalState {
                    shot_zoom_open: true,
                    ..Default::default()
                },
                EscapeAction::CloseShotZoom,
            ),
            (
                "wf_node_modal_open",
                ShellModalState {
                    wf_node_modal_open: true,
                    ..Default::default()
                },
                EscapeAction::CloseWfNodeModal,
            ),
            (
                "wf_remove_open",
                ShellModalState {
                    wf_remove_open: true,
                    ..Default::default()
                },
                EscapeAction::CancelWfRemove,
            ),
            (
                "rewind_modal_open",
                ShellModalState {
                    rewind_modal_open: true,
                    ..Default::default()
                },
                EscapeAction::CancelRewind,
            ),
            (
                "fork_modal_open",
                ShellModalState {
                    fork_modal_open: true,
                    ..Default::default()
                },
                EscapeAction::CancelFork,
            ),
            (
                "diff_discard_open",
                ShellModalState {
                    diff_discard_open: true,
                    ..Default::default()
                },
                EscapeAction::CancelDiscardDiffFile,
            ),
            (
                "studio_blocking_modal",
                ShellModalState {
                    studio_blocking_modal: true,
                    ..Default::default()
                },
                EscapeAction::WorkflowStudio,
            ),
        ];

        for (name, state, expected) in cases {
            assert!(
                state.has_blocking_modal(),
                "{name} must block mod+enter steer submission"
            );
            let action = resolve_escape_action(state);
            assert_ne!(
                action,
                EscapeAction::None,
                "{name} blocks mod+enter so it must also have an Escape dismissal action"
            );
            assert_eq!(action, expected, "{name} resolved to unexpected action");
        }
    }

    #[test]
    fn detail_tab_shortcut_resolves_1_to_5_and_respects_context_and_modals() {
        let clear = ShellModalState::default();
        assert_eq!(
            resolve_detail_tab_shortcut("1", "task", true, clear),
            Some("session")
        );
        assert_eq!(
            resolve_detail_tab_shortcut("2", "task", true, clear),
            Some("changes")
        );
        assert_eq!(
            resolve_detail_tab_shortcut("3", "task", true, clear),
            Some("verify")
        );
        assert_eq!(
            resolve_detail_tab_shortcut("4", "task", true, clear),
            Some("context")
        );
        assert_eq!(
            resolve_detail_tab_shortcut("5", "task", true, clear),
            Some("terminal")
        );
        assert_eq!(resolve_detail_tab_shortcut("6", "task", true, clear), None);
        assert_eq!(resolve_detail_tab_shortcut("1", "board", true, clear), None);
        assert_eq!(resolve_detail_tab_shortcut("1", "task", false, clear), None);

        let blocked = ShellModalState {
            shortcuts_modal_open: true,
            ..Default::default()
        };
        assert_eq!(
            resolve_detail_tab_shortcut("2", "task", true, blocked),
            None
        );
    }

    #[test]
    fn palette_selection_clamps_and_steps_with_wraparound() {
        assert_eq!(clamp_palette_selection(5, 0), 0);
        assert_eq!(clamp_palette_selection(5, 3), 2);
        assert_eq!(clamp_palette_selection(1, 3), 1);

        assert_eq!(step_palette_selection(0, 1, 0), 0);
        assert_eq!(step_palette_selection(0, 1, 3), 1);
        assert_eq!(step_palette_selection(2, 1, 3), 0);
        assert_eq!(step_palette_selection(0, -1, 3), 2);
        assert_eq!(step_palette_selection(2, -1, 3), 1);
    }

    #[test]
    fn build_palette_items_groups_ranks_dedupes_and_provides_quick_dispatch() {
        use crate::types::{TaskSearchEventHit, TaskSearchTaskHit};
        let missions = vec![
            TaskSummary {
                id: "t_local".to_string(),
                title: "Fix OAuth callback".to_string(),
                objective: "Repair token refresh".to_string(),
                status: "running".to_string(),
                updated_at: 200,
                ..Default::default()
            },
            TaskSummary {
                id: "t_other".to_string(),
                title: "Update README".to_string(),
                objective: "Docs cleanup".to_string(),
                status: "done".to_string(),
                updated_at: 100,
                ..Default::default()
            },
        ];
        let remote_tasks = vec![
            TaskSearchTaskHit {
                task_id: "t_local".to_string(),
                title: "Fix OAuth callback".to_string(),
                status: "running".to_string(),
                updated_at: 200,
                snippet: "duplicate should be deduped".to_string(),
                ..Default::default()
            },
            TaskSearchTaskHit {
                task_id: "t_remote".to_string(),
                title: "Archived OAuth audit".to_string(),
                status: "done".to_string(),
                updated_at: 150,
                snippet: "OAuth audit trail".to_string(),
                ..Default::default()
            },
        ];
        let remote_events = vec![TaskSearchEventHit {
            task_id: "t_local".to_string(),
            task_title: "Fix OAuth callback".to_string(),
            seq: 42,
            kind: "agent_message".to_string(),
            ts: 1700,
            snippet: "OAuth callback returned 401".to_string(),
            ..Default::default()
        }];

        // Empty query returns actions, views, and tasks, but no remote transcript matches.
        let empty = build_palette_items("", &missions, &remote_tasks, &remote_events);
        assert!(empty.iter().any(|it| it.section == PaletteSection::Actions));
        assert!(empty.iter().any(|it| it.section == PaletteSection::Views));
        assert!(empty.iter().any(|it| it.section == PaletteSection::Tasks));
        assert!(
            !empty
                .iter()
                .any(|it| it.section == PaletteSection::TranscriptMatches)
        );

        // Query "oauth" returns deduped tasks, transcript match, and quick-dispatch fallback.
        let items = build_palette_items("oauth", &missions, &remote_tasks, &remote_events);
        let task_ids: Vec<&str> = items
            .iter()
            .filter_map(|it| match &it.action {
                PaletteAction::SelectTask(id) => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(task_ids, vec!["t_local", "t_remote"]);
        assert!(items.iter().any(|it| {
            it.section == PaletteSection::TranscriptMatches
                && it.action
                    == PaletteAction::JumpToEvent {
                        task_id: "t_local".to_string(),
                        seq: 42,
                    }
        }));
        assert!(
            items
                .iter()
                .any(|it| { it.action == PaletteAction::QuickDispatch("oauth".to_string()) })
        );
    }

    #[test]
    fn registered_shell_and_palette_keystrokes_parse_without_panicking() {
        for combo in [
            "mod+k",
            "mod+n",
            "mod+b",
            "mod+,",
            "mod+shift+f",
            "mod+/",
            "shift+/",
            "mod+enter",
            "escape",
            "1",
            "2",
            "3",
            "4",
            "5",
            "up",
            "down",
            "enter",
        ] {
            assert!(
                nsh_core::keymap::Keystroke::parse_with(combo, true).is_ok(),
                "shortcut '{combo}' must be a valid nsh-core keystroke"
            );
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageState {
    Pending,
    Active,
    Done,
    Blocked,
    Failed,
}

pub const PIPELINE_STAGE_LABELS: [&str; 4] = ["方案设计", "编码实现", "独立验证", "交付发布"];

fn pipeline_hint_stage(h: &str) -> Option<usize> {
    if [
        "验证",
        "测试",
        "验收",
        "verify",
        "xcodebuild",
        "gradlew",
        "test -",
    ]
    .iter()
    .any(|k| h.contains(k))
    {
        return Some(2);
    }
    if [
        "git push",
        "推送",
        "门禁",
        "merge",
        "合并到",
        "交付",
        "draft mr",
    ]
    .iter()
    .any(|k| h.contains(k))
    {
        return Some(3);
    }
    if [
        "设计", "方案", "规划", "分析", "调研", "拆解", "plan", "design",
    ]
    .iter()
    .any(|k| h.contains(k))
    {
        return Some(0);
    }
    if [
        "实现",
        "编码",
        "重构",
        "自修复",
        "implement",
        "self-heal",
        "repair",
    ]
    .iter()
    .any(|k| h.contains(k))
    {
        return Some(1);
    }
    None
}

pub fn mission_pipeline(status: &str, hint: &str) -> [StageState; 4] {
    use StageState::*;
    let h = hint.to_lowercase();
    let idx = pipeline_hint_stage(&h);
    match status {
        "done" | "succeeded" | "completed" => [Done, Done, Done, Done],
        "verifying" => [Done, Done, Active, Pending],
        "repairing" => [Done, Active, Pending, Pending],
        "ready" => [Active, Pending, Pending, Pending],
        "queued" | "queued_lease" | "pending" | "" => [Pending, Pending, Pending, Pending],
        "failed" | "error" => {
            let i = idx.unwrap_or(1);
            std::array::from_fn(|s| {
                if s < i {
                    Done
                } else if s == i {
                    Failed
                } else {
                    Pending
                }
            })
        }
        "waiting_gate" | "paused" | "stagnated" => {
            let i = idx.unwrap_or(1);
            std::array::from_fn(|s| {
                if s < i {
                    Done
                } else if s == i {
                    Blocked
                } else {
                    Pending
                }
            })
        }
        _ => {
            let i = idx.unwrap_or(1);
            std::array::from_fn(|s| {
                if s < i {
                    Done
                } else if s == i {
                    Active
                } else {
                    Pending
                }
            })
        }
    }
}

#[cfg(test)]
mod pipeline_tests {
    use super::*;

    #[test]
    fn pipeline_done_completes_all_stages() {
        assert_eq!(
            mission_pipeline("done", ""),
            [
                StageState::Done,
                StageState::Done,
                StageState::Done,
                StageState::Done
            ]
        );
    }

    #[test]
    fn pipeline_running_and_repair_and_verify_stages() {
        assert_eq!(
            mission_pipeline("running", "正在编码实现 SwiftUI 页面"),
            [
                StageState::Done,
                StageState::Active,
                StageState::Pending,
                StageState::Pending
            ]
        );
        assert_eq!(
            mission_pipeline("verifying", "运行独立验收"),
            [
                StageState::Done,
                StageState::Done,
                StageState::Active,
                StageState::Pending
            ]
        );
        assert_eq!(
            mission_pipeline("repairing", "自修复第 2 轮"),
            [
                StageState::Done,
                StageState::Active,
                StageState::Pending,
                StageState::Pending
            ]
        );
    }

    #[test]
    fn pipeline_gate_delivery_and_verify_block_at_right_node() {
        let push_gate = mission_pipeline("waiting_gate", "允许推送 git push origin release/v2.4");
        assert_eq!(push_gate[3], StageState::Blocked);
        assert_eq!(push_gate[2], StageState::Done);

        let test_gate = mission_pipeline("waiting_gate", "xcodebuild test -scheme Pay");
        assert_eq!(test_gate[2], StageState::Blocked);
        assert_eq!(test_gate[1], StageState::Done);
    }

    #[test]
    fn pipeline_failed_marks_failed_node_and_queued_all_pending() {
        let failed = mission_pipeline("failed", "独立验证未通过 ./verify.sh");
        assert_eq!(failed[2], StageState::Failed);
        assert_eq!(failed[1], StageState::Done);
        assert_eq!(
            mission_pipeline("queued", ""),
            [
                StageState::Pending,
                StageState::Pending,
                StageState::Pending,
                StageState::Pending
            ]
        );
    }

    #[test]
    fn push_reducer_captures_live_usage_update_for_selected_task() {
        let mut seq = 0;
        let out = reduce_push_batch(
            vec![
                (
                    "workstation_hub_push".into(),
                    serde_json::json!({
                        "_topic": "task_stream:task_OTHER",
                        "kind": "usage_update",
                        "totalTokens": 99999,
                        "spentUsd": 9.99,
                        "costKnown": true,
                        "contextUsed": 50000,
                        "contextSize": 200000
                    }),
                ),
                (
                    "workstation_hub_push".into(),
                    serde_json::json!({
                        "_topic": "task_stream:task_A",
                        "kind": "usage_update",
                        "totalTokens": 12400,
                        "spentUsd": 0.145,
                        "costKnown": true,
                        "contextUsed": 164000,
                        "contextSize": 200000
                    }),
                ),
            ],
            "task_A",
            &mut seq,
        );
        let usage = out
            .live_usage
            .expect("live_usage captured for selected task");
        assert_eq!(usage.total_tokens, Some(12400));
        assert_eq!(usage.spent_usd, Some(0.145));
        assert!(usage.cost_known);
        assert_eq!(usage.context_used, Some(164000));
        assert_eq!(usage.context_size, Some(200000));
    }
}
