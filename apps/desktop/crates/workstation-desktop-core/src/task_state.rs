#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskCandidate {
    pub id: String,
    pub status: String,
    pub archived: bool,
}

pub fn select_auto_task(
    missions: &[TaskCandidate],
    selected_id: &str,
    active_tab: &str,
    task_filter: &str,
) -> Option<String> {
    let has_sel = !selected_id.is_empty();
    let sel_exists = has_sel && missions.iter().any(|m| m.id == selected_id);
    if active_tab != "task" || (has_sel && sel_exists) {
        return None;
    }
    let show_archived = task_filter == "archived";
    missions
        .iter()
        .filter(|m| m.archived == show_archived)
        .find(|m| {
            matches!(
                m.status.as_str(),
                "waiting_gate" | "running" | "repairing" | "verifying"
            )
        })
        .or_else(|| missions.iter().find(|m| m.archived == show_archived))
        .or_else(|| missions.first())
        .map(|m| m.id.clone())
}

pub fn select_first_pending_gate_task(
    missions: &[TaskCandidate],
    open_gate_task_ids: &[Option<String>],
) -> Option<String> {
    missions
        .iter()
        .find(|m| m.status == "waiting_gate")
        .map(|m| m.id.clone())
        .or_else(|| {
            open_gate_task_ids
                .iter()
                .find_map(|id| id.as_ref().filter(|s| !s.is_empty()).cloned())
        })
}

pub fn should_clear_stream(task_status: &str, turn_in_flight: bool) -> bool {
    let is_terminal = matches!(
        task_status,
        "done"
            | "succeeded"
            | "completed"
            | "failed"
            | "cancelled"
            | "canceled"
            | "paused"
            | "stagnated"
    );
    let is_non_streaming = !task_status.is_empty()
        && !matches!(task_status, "running" | "repairing" | "verifying")
        && !turn_in_flight;
    is_terminal || is_non_streaming
}

pub fn task_matches_filter(status: &str, filter: &str) -> bool {
    match filter {
        "active" => matches!(
            status,
            "running" | "repairing" | "verifying" | "waiting_gate" | "ready" | "queued_lease"
        ),
        "gates" | "waiting_gate" => status == "waiting_gate",
        "done" => matches!(status, "done" | "succeeded" | "completed"),
        "failed" => matches!(status, "failed" | "cancelled" | "canceled"),
        _ => true,
    }
}

pub fn is_terminal_task_status(status: &str) -> bool {
    matches!(
        status,
        "done" | "succeeded" | "passed" | "completed" | "failed" | "cancelled" | "canceled"
    )
}

pub fn mission_matches_sidebar_filter(
    title: &str,
    objective: &str,
    cwd: &str,
    status: &str,
    archived: bool,
    query_lower: &str,
    filter: &str,
) -> bool {
    let ok_q = query_lower.is_empty()
        || title.to_lowercase().contains(query_lower)
        || objective.to_lowercase().contains(query_lower)
        || cwd.to_lowercase().contains(query_lower);
    let ok_f = if filter == "archived" {
        archived
    } else {
        !archived && task_matches_filter(status, filter)
    };
    ok_q && ok_f
}

pub fn format_time_ago_cn(now_ms: i64, ts_ms: i64) -> String {
    let diff = (now_ms - ts_ms).max(0) / 1000;
    if diff < 60 {
        "刚刚".to_string()
    } else if diff < 3600 {
        format!("{} 分钟前", diff / 60)
    } else if diff < 86400 {
        format!("{} 小时前", diff / 3600)
    } else {
        format!("{} 天前", diff / 86400)
    }
}

pub fn mission_subtitle(
    phase_text: &str,
    objective: &str,
    status_label: &str,
    min_phase_chars: usize,
    max_chars: usize,
) -> String {
    let source = if !phase_text.is_empty()
        && phase_text != status_label
        && phase_text.chars().count() > min_phase_chars
    {
        phase_text
    } else {
        objective
    };
    crate::store_helpers::truncate_chars(source, max_chars)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskLifecycleActions {
    pub is_active: bool,
    pub is_terminal: bool,
    pub is_retryable: bool,
    pub can_interrupt_and_pause: bool,
    pub can_resume: bool,
    pub can_retry: bool,
    pub can_verify: bool,
    pub can_archive: bool,
    pub can_restore: bool,
    pub can_cancel: bool,
}

pub fn is_active_lifecycle(status: &str, in_flight: bool) -> bool {
    in_flight
        || matches!(
            status,
            "running" | "repairing" | "verifying" | "queued_lease" | "waiting_gate"
        )
}

pub fn is_terminal_lifecycle(status: &str) -> bool {
    matches!(
        status,
        "done"
            | "succeeded"
            | "completed"
            | "failed"
            | "cancelled"
            | "canceled"
            | "stagnated"
            | "budget_exhausted"
    )
}

pub fn is_retryable_lifecycle(status: &str) -> bool {
    matches!(
        status,
        "failed" | "cancelled" | "canceled" | "stagnated" | "budget_exhausted"
    )
}

pub fn derive_task_lifecycle_actions(
    status: &str,
    archived: bool,
    turn_in_flight: bool,
) -> TaskLifecycleActions {
    let is_active = is_active_lifecycle(status, turn_in_flight);
    let is_terminal = is_terminal_lifecycle(status);
    let is_retryable = is_retryable_lifecycle(status);
    TaskLifecycleActions {
        is_active,
        is_terminal,
        is_retryable,
        can_interrupt_and_pause: is_active,
        can_resume: !is_active && status == "paused",
        can_retry: !is_active && is_retryable,
        can_verify: !is_active && (status == "paused" || status == "ready" || is_terminal),
        can_archive: !is_active && !archived && (is_terminal || status == "ready"),
        can_restore: !is_active && archived,
        can_cancel: is_active || status == "paused" || status == "ready",
    }
}

pub fn task_mode_label_zh(mode: &str) -> &str {
    match mode {
        "autonomy" => "自主闭环",
        "workflow" => "工作流 DAG",
        "session" => "会话模式",
        other => other,
    }
}

pub fn format_model_reasoning_badge(
    model: Option<&str>,
    reasoning_effort: Option<&str>,
) -> Option<String> {
    let model = model
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("default"));
    let effort = reasoning_effort
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("default"));
    match (model, effort) {
        (Some(m), Some(e)) => Some(format!("{m} · {e}")),
        (Some(m), None) => Some(m.to_string()),
        (None, Some(e)) => Some(format!("thinking:{e}")),
        (None, None) => None,
    }
}

pub fn model_presets_for_driver(driver: &str) -> Vec<(String, String)> {
    let d = driver.trim();
    if d == "codex-acp" || d.contains("codex") {
        vec![
            ("".into(), "默认".into()),
            ("gpt-5.3-codex".into(), "gpt-5.3-codex".into()),
            ("o3".into(), "o3".into()),
            ("gpt-4.1".into(), "gpt-4.1".into()),
        ]
    } else if d == "claude-code-acp" || d.contains("claude") {
        vec![
            ("".into(), "默认".into()),
            ("sonnet".into(), "sonnet".into()),
            ("opus".into(), "opus".into()),
            ("haiku".into(), "haiku".into()),
        ]
    } else if d == "omp-rpc" || d.is_empty() || d.contains("omp") {
        vec![
            ("".into(), "默认".into()),
            (
                "anthropic/claude-sonnet-4-5".into(),
                "claude-sonnet-4-5".into(),
            ),
            ("anthropic/claude-opus-4-1".into(), "claude-opus-4-1".into()),
            ("openai/gpt-5.3-codex".into(), "gpt-5.3-codex".into()),
        ]
    } else {
        vec![
            ("".into(), "默认".into()),
            ("gpt-5.3-codex".into(), "gpt-5.3-codex".into()),
            ("claude-sonnet-4-5".into(), "claude-sonnet-4-5".into()),
            ("opus".into(), "opus".into()),
        ]
    }
}

pub fn format_task_header_meta(
    attempt: i64,
    max_attempts: i64,
    spent_usd: f64,
    budget_usd: Option<f64>,
    isolation_mode: &str,
    queued_count: i64,
) -> String {
    let budget = budget_usd
        .map(|b| format!(" / ${b:.2}"))
        .unwrap_or_default();
    format!(
        "尝试 {attempt}/{max_attempts} · ${spent_usd:.3}{budget} · 隔离 {isolation_mode} · 队列 {queued_count}"
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextMeterDisplay {
    pub label: String,
    pub percent: u8,
    pub is_warning: bool,
}

fn format_compact_count(count: i64) -> String {
    let n = count.max(0);
    if n >= 1_000_000 {
        format!("{:.2}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

pub fn format_tokens(tokens: i64) -> String {
    format!("{} tok", format_compact_count(tokens))
}

pub fn format_spend_workspace(spent_usd: f64, budget_usd: Option<f64>, cost_known: bool) -> String {
    let budget = budget_usd
        .map(|b| format!(" / ${b:.2}"))
        .unwrap_or_default();
    if cost_known || spent_usd > 0.0 {
        format!("${spent_usd:.3}{budget}")
    } else {
        format!("N/A{budget}")
    }
}

pub fn format_spend_compact(spent_usd: f64, cost_known: bool, decimals: usize) -> String {
    if cost_known || spent_usd > 0.0 {
        format!("${spent_usd:.decimals$}")
    } else {
        "—".to_string()
    }
}

pub fn format_context_meter(
    context_used: Option<i64>,
    context_size: Option<i64>,
) -> Option<ContextMeterDisplay> {
    let used = context_used?.max(0);
    let size = context_size?;
    if size <= 0 {
        return None;
    }
    let ratio = used as f64 / size as f64;
    let percent = (ratio * 100.0).round().clamp(0.0, 100.0) as u8;
    let is_warning = ratio >= 0.80;
    let label = format!(
        "上下文 {} / {} ({}%)",
        format_compact_count(used),
        format_compact_count(size),
        percent
    );
    Some(ContextMeterDisplay {
        label,
        percent,
        is_warning,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn format_task_header_usage_meta(
    attempt: i64,
    max_attempts: i64,
    spent_usd: f64,
    budget_usd: Option<f64>,
    cost_known: bool,
    total_tokens: i64,
    isolation_mode: &str,
    queued_count: i64,
) -> String {
    let spend = format_spend_workspace(spent_usd, budget_usd, cost_known);
    let tokens = format_tokens(total_tokens);
    format!(
        "尝试 {attempt}/{max_attempts} · {spend} · {tokens} · 隔离 {isolation_mode} · 队列 {queued_count}"
    )
}

pub fn format_steer_queue_status(turn_in_flight: bool, queued_count: i64) -> String {
    if turn_in_flight {
        format!("Turn 进行中 · 队列 {queued_count} 条")
    } else {
        "会话空闲 · 发送将开启新轮次".to_string()
    }
}

pub fn short_digest(d: &str) -> String {
    if d.is_empty() {
        return "无摘要".to_string();
    }
    d.chars().take(12).collect()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GateInputFieldSpec {
    pub is_secret: bool,
    pub is_multiline: bool,
    pub use_prefill: bool,
    pub label: &'static str,
    pub placeholder: &'static str,
    pub height: f32,
}

pub fn derive_gate_input_spec(
    kind: &str,
    is_secret: Option<bool>,
    multiline: Option<bool>,
    prefill: Option<&str>,
) -> GateInputFieldSpec {
    let is_secret = kind == "input_request" && is_secret == Some(true);
    let is_multiline = if matches!(kind, "verify_required" | "plan_approval") {
        true
    } else if is_secret {
        false
    } else {
        multiline.unwrap_or(false)
    };
    let use_prefill = !is_secret;
    let has_prefill = use_prefill && prefill.is_some_and(|s| !s.is_empty());
    let label = if kind == "verify_required" {
        "补充验收命令"
    } else if kind == "plan_approval" {
        "修改计划意见（可选，点击「修改计划」时提交）"
    } else if is_secret {
        "敏感输入（已掩码，不落盘）"
    } else if is_multiline {
        "多行输入内容"
    } else {
        "门禁回复内容"
    };
    let placeholder = if kind == "verify_required" {
        "每行一条，如 cargo test 或 ./verify.sh"
    } else if kind == "plan_approval" {
        "输入需要调整的模块、边界条件或约束，Agent 将保持只读重新规划…"
    } else if is_secret {
        "输入敏感内容（不会保存到日志或数据库）"
    } else if has_prefill {
        "输入回复文本（留空则使用预填内容）"
    } else {
        "输入回复文本"
    };
    let height = if matches!(kind, "verify_required" | "plan_approval") {
        54.0
    } else if is_multiline {
        72.0
    } else {
        36.0
    };
    GateInputFieldSpec {
        is_secret,
        is_multiline,
        use_prefill,
        label,
        placeholder,
        height,
    }
}

pub fn timeline_event_glyph(kind: &str, tone: &str) -> &'static str {
    match kind {
        "done" => "✓",
        "rewind" => "↺",
        "verify" if tone == "ok" => "✓",
        "verify" => "✕",
        "error" => "!",
        "gate" => "◆",
        _ => "•",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolStatusBadge {
    pub is_running: bool,
    pub is_failed: bool,
    pub label: &'static str,
    pub tone: &'static str,
}

pub fn derive_tool_status_badge(state: &str, kind: &str) -> ToolStatusBadge {
    let is_running = state == "running";
    let is_failed = state == "failed" || kind == "tool_err";
    let (label, tone) = if is_failed {
        ("失败", "bad")
    } else if is_running {
        ("运行中", "accent")
    } else {
        ("完成", "ok")
    };
    ToolStatusBadge {
        is_running,
        is_failed,
        label,
        tone,
    }
}

pub fn should_auto_scroll_timeline(
    prev_tid: &str,
    prev_tail_seq: i64,
    prev_len: usize,
    cur_tid: &str,
    cur_tail_seq: i64,
    cur_len: usize,
) -> bool {
    let task_changed = prev_tid != cur_tid;
    let appended_at_tail = !task_changed
        && cur_len > 0
        && (prev_len == 0 || (cur_tail_seq != 0 && cur_tail_seq > prev_tail_seq));
    task_changed || appended_at_tail
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DagNodeActionsVm {
    pub can_steer_child: bool,
    pub can_edit: bool,
    pub can_retry: bool,
    pub can_remove: bool,
}

pub fn derive_dag_node_actions(
    status: &str,
    graph_editable: bool,
    has_child: bool,
) -> DagNodeActionsVm {
    let editable_status = matches!(
        status,
        "pending" | "failed" | "done" | "skipped" | "cancelled"
    );
    let retryable_status = matches!(
        status,
        "done" | "failed" | "skipped" | "waiting_gate" | "cancelled"
    );
    let removable_status = status != "running" && status != "removed";
    DagNodeActionsVm {
        can_steer_child: has_child && status == "running",
        can_edit: graph_editable && editable_status,
        can_retry: graph_editable && retryable_status,
        can_remove: graph_editable && removable_status,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationCardVm {
    pub passed: bool,
    pub title: String,
    pub summary: String,
    pub commands_joined: String,
}

pub fn derive_verification_card_vm(
    attempt: i64,
    status: &str,
    verification_status: &str,
    verification_summary: &str,
    commands: &[String],
) -> VerificationCardVm {
    let passed = status == "passed" || verification_status == "passed";
    let summary = if verification_summary.is_empty() {
        status.to_string()
    } else {
        verification_summary.to_string()
    };
    VerificationCardVm {
        passed,
        title: format!(
            "第 {attempt} 次验收 · {}",
            if passed { "通过" } else { "未通过" }
        ),
        summary,
        commands_joined: commands.join(" && "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_filter_matches_expected_statuses() {
        for s in ["running", "repairing", "verifying", "waiting_gate", "ready"] {
            assert!(
                task_matches_filter(s, "active"),
                "expected active to match {s}"
            );
        }
        for s in ["done", "failed", "cancelled", "paused"] {
            assert!(
                !task_matches_filter(s, "active"),
                "expected active not to match {s}"
            );
        }
    }

    #[test]
    fn other_filters_and_terminal_status() {
        assert!(task_matches_filter("waiting_gate", "waiting_gate"));
        assert!(!task_matches_filter("running", "waiting_gate"));
        assert!(task_matches_filter("done", "done"));
        assert!(task_matches_filter("failed", "failed"));
        assert!(task_matches_filter("cancelled", "failed"));
        assert!(task_matches_filter("canceled", "failed"));
        assert!(task_matches_filter("anything", "all"));

        assert!(is_terminal_task_status("done"));
        assert!(is_terminal_task_status("failed"));
        assert!(is_terminal_task_status("cancelled"));
        assert!(!is_terminal_task_status("running"));
        assert!(!is_terminal_task_status("paused"));
        assert!(!is_terminal_task_status("waiting_gate"));
    }

    fn cand(id: &str, status: &str, archived: bool) -> TaskCandidate {
        TaskCandidate {
            id: id.into(),
            status: status.into(),
            archived,
        }
    }

    #[test]
    fn select_auto_task_preserves_existing_selection_or_non_task_tab() {
        let missions = vec![cand("t1", "done", false), cand("t2", "running", false)];
        assert_eq!(select_auto_task(&missions, "t1", "task", "all"), None);
        // Missing selection on another tab does not auto-switch
        assert_eq!(
            select_auto_task(&missions, "missing", "settings", "all"),
            None
        );
        // Empty selection on another tab (e.g. fresh launch before overview RPC completes)
        // must not auto-switch back to task tab
        assert_eq!(select_auto_task(&missions, "", "settings", "all"), None);
        // Missing selection on task tab re-selects highest-priority active task
        assert_eq!(
            select_auto_task(&missions, "missing", "task", "all"),
            Some("t2".into())
        );
    }

    #[test]
    fn select_auto_task_prioritizes_active_statuses_and_respects_archived_filter() {
        let missions = vec![
            cand("t_done", "done", false),
            cand("t_arch_run", "running", true),
            cand("t_gate", "waiting_gate", false),
        ];
        assert_eq!(
            select_auto_task(&missions, "", "task", "active"),
            Some("t_gate".into())
        );
        assert_eq!(
            select_auto_task(&missions, "", "task", "archived"),
            Some("t_arch_run".into())
        );

        // Fallback to first matching archive flag, then first overall
        let only_done = vec![cand("t_arch", "done", true), cand("t_act", "done", false)];
        assert_eq!(
            select_auto_task(&only_done, "", "task", "active"),
            Some("t_act".into())
        );
        let only_archived = vec![cand("t_arch", "done", true)];
        assert_eq!(
            select_auto_task(&only_archived, "", "task", "active"),
            Some("t_arch".into())
        );
        assert_eq!(select_auto_task(&[], "", "task", "active"), None);
    }

    #[test]
    fn select_first_pending_gate_task_prefers_waiting_gate_mission_then_open_gates() {
        let missions = vec![
            cand("t1", "running", false),
            cand("t2", "waiting_gate", false),
        ];
        assert_eq!(
            select_first_pending_gate_task(&missions, &[Some("t3".into())]),
            Some("t2".into())
        );

        let no_waiting = vec![cand("t1", "running", false)];
        assert_eq!(
            select_first_pending_gate_task(
                &no_waiting,
                &[None, Some("".into()), Some("t9".into())]
            ),
            Some("t9".into())
        );
        assert_eq!(select_first_pending_gate_task(&no_waiting, &[None]), None);
    }

    #[test]
    fn should_clear_stream_handles_terminal_active_and_turn_in_flight() {
        for status in [
            "done",
            "succeeded",
            "completed",
            "failed",
            "cancelled",
            "canceled",
            "paused",
            "stagnated",
        ] {
            assert!(
                should_clear_stream(status, true),
                "terminal status {status} should always clear stream"
            );
            assert!(should_clear_stream(status, false));
        }

        for status in ["running", "repairing", "verifying"] {
            assert!(!should_clear_stream(status, false));
            assert!(!should_clear_stream(status, true));
        }

        // Non-streaming non-terminal status clears only when turn_in_flight is false
        assert!(should_clear_stream("waiting_gate", false));
        assert!(!should_clear_stream("waiting_gate", true));

        // Empty status does not clear
        assert!(!should_clear_stream("", false));
    }

    #[test]
    fn mission_matches_sidebar_filter_covers_search_and_archive() {
        assert!(mission_matches_sidebar_filter(
            "Build iOS App",
            "Run tests",
            "/repo/ios",
            "running",
            false,
            "ios",
            "active"
        ));
        assert!(!mission_matches_sidebar_filter(
            "Build iOS App",
            "Run tests",
            "/repo/ios",
            "running",
            true,
            "ios",
            "active"
        ));
        assert!(mission_matches_sidebar_filter(
            "Build iOS App",
            "Run tests",
            "/repo/ios",
            "done",
            true,
            "tests",
            "archived"
        ));
        assert!(!mission_matches_sidebar_filter(
            "Build iOS App",
            "Run tests",
            "/repo/ios",
            "done",
            false,
            "nonexistent",
            "all"
        ));
    }

    #[test]
    fn format_time_ago_cn_buckets_seconds_minutes_hours_days() {
        let base = 1_700_000_000_000_i64;
        assert_eq!(format_time_ago_cn(base, base + 5_000), "刚刚");
        assert_eq!(format_time_ago_cn(base, base - 30_000), "刚刚");
        assert_eq!(format_time_ago_cn(base, base - 120_000), "2 分钟前");
        assert_eq!(format_time_ago_cn(base, base - 7_200_000), "2 小时前");
        assert_eq!(format_time_ago_cn(base, base - 172_800_000), "2 天前");
    }

    #[test]
    fn mission_subtitle_prefers_informative_phase_else_objective() {
        assert_eq!(
            mission_subtitle("执行独立验证阶段", "obj", "运行中", 4, 48),
            "执行独立验证阶段"
        );
        // Same as status label -> falls back to objective
        assert_eq!(
            mission_subtitle("运行中", "Refactor store", "运行中", 2, 48),
            "Refactor store"
        );
        // Too short phase -> falls back to objective and truncates
        assert_eq!(mission_subtitle("ok", "1234567890", "完成", 4, 5), "12345…");
    }

    #[test]
    fn derive_task_lifecycle_actions_covers_all_states() {
        let active = derive_task_lifecycle_actions("running", false, false);
        assert!(active.can_interrupt_and_pause);
        assert!(active.can_cancel);
        assert!(!active.can_resume);
        assert!(!active.can_retry);
        assert!(!active.can_verify);
        assert!(!active.can_archive);
        assert!(!active.can_restore);

        let paused = derive_task_lifecycle_actions("paused", false, false);
        assert!(!paused.can_interrupt_and_pause);
        assert!(paused.can_resume);
        assert!(paused.can_verify);
        assert!(paused.can_cancel);
        assert!(!paused.can_archive);

        let failed = derive_task_lifecycle_actions("failed", false, false);
        assert!(failed.can_retry);
        assert!(failed.can_verify);
        assert!(failed.can_archive);
        assert!(!failed.can_cancel);

        let archived = derive_task_lifecycle_actions("done", true, false);
        assert!(archived.can_restore);
        assert!(!archived.can_archive);
        assert!(archived.can_verify);

        // Turn in flight makes even done task active
        let in_flight = derive_task_lifecycle_actions("done", false, true);
        assert!(in_flight.is_active);
        assert!(in_flight.can_interrupt_and_pause);
        assert!(!in_flight.can_archive);
    }

    #[test]
    fn header_and_steer_and_digest_formatters() {
        assert_eq!(task_mode_label_zh("autonomy"), "自主闭环");
        assert_eq!(task_mode_label_zh("workflow"), "工作流 DAG");
        assert_eq!(task_mode_label_zh("session"), "会话模式");
        assert_eq!(task_mode_label_zh("custom"), "custom");

        assert_eq!(
            format_task_header_meta(2, 4, 0.125, Some(5.0), "worktree", 3),
            "尝试 2/4 · $0.125 / $5.00 · 隔离 worktree · 队列 3"
        );
        assert_eq!(
            format_task_header_meta(1, 3, 0.0, None, "in-place", 0),
            "尝试 1/3 · $0.000 · 隔离 in-place · 队列 0"
        );

        assert_eq!(
            format_steer_queue_status(true, 2),
            "Turn 进行中 · 队列 2 条"
        );
        assert_eq!(
            format_steer_queue_status(false, 0),
            "会话空闲 · 发送将开启新轮次"
        );

        assert_eq!(short_digest(""), "无摘要");
        assert_eq!(short_digest("abcdef0123456789"), "abcdef012345");
    }

    #[test]
    fn usage_spend_tokens_and_context_meter_formatters() {
        assert_eq!(format_tokens(0), "0 tok");
        assert_eq!(format_tokens(850), "850 tok");
        assert_eq!(format_tokens(12_340), "12.3k tok");
        assert_eq!(format_tokens(1_250_000), "1.25M tok");

        assert_eq!(
            format_spend_workspace(0.125, Some(5.0), true),
            "$0.125 / $5.00"
        );
        assert_eq!(format_spend_workspace(0.0, None, true), "$0.000");
        assert_eq!(format_spend_workspace(0.0, None, false), "N/A");
        assert_eq!(format_spend_workspace(0.0, Some(2.5), false), "N/A / $2.50");

        assert_eq!(format_spend_compact(0.125, true, 2), "$0.12");
        assert_eq!(format_spend_compact(0.125, true, 3), "$0.125");
        assert_eq!(format_spend_compact(0.0, false, 2), "—");
        assert_eq!(format_spend_compact(0.0, false, 3), "—");

        assert_eq!(
            format_task_header_usage_meta(2, 4, 0.125, Some(5.0), true, 12_500, "worktree", 1),
            "尝试 2/4 · $0.125 / $5.00 · 12.5k tok · 隔离 worktree · 队列 1"
        );
        assert_eq!(
            format_task_header_usage_meta(1, 3, 0.0, None, false, 420, "in-place", 0),
            "尝试 1/3 · N/A · 420 tok · 隔离 in-place · 队列 0"
        );

        assert_eq!(format_context_meter(None, Some(200_000)), None);
        assert_eq!(format_context_meter(Some(1000), None), None);
        assert_eq!(format_context_meter(Some(1000), Some(0)), None);

        let normal = format_context_meter(Some(53_000), Some(200_000)).unwrap();
        assert_eq!(normal.label, "上下文 53.0k / 200.0k (27%)");
        assert_eq!(normal.percent, 27);
        assert!(!normal.is_warning);

        let warn_exact = format_context_meter(Some(160_000), Some(200_000)).unwrap();
        assert_eq!(warn_exact.label, "上下文 160.0k / 200.0k (80%)");
        assert_eq!(warn_exact.percent, 80);
        assert!(warn_exact.is_warning);

        let warn_high = format_context_meter(Some(184_000), Some(200_000)).unwrap();
        assert_eq!(warn_high.percent, 92);
        assert!(warn_high.is_warning);
    }

    #[test]
    fn derive_gate_input_spec_handles_verify_secret_multiline_and_prefill() {
        let vr = derive_gate_input_spec("verify_required", None, None, None);
        assert!(vr.is_multiline);
        assert!(!vr.is_secret);
        assert_eq!(vr.label, "补充验收命令");
        assert_eq!(vr.height, 54.0);

        let secret = derive_gate_input_spec("input_request", Some(true), Some(true), Some("x"));
        assert!(secret.is_secret);
        assert!(!secret.is_multiline);
        assert!(!secret.use_prefill);
        assert_eq!(secret.height, 36.0);

        let multi = derive_gate_input_spec("input_request", Some(false), Some(true), Some("hi"));
        assert!(!multi.is_secret);
        assert!(multi.is_multiline);
        assert!(multi.use_prefill);
        assert_eq!(multi.placeholder, "输入回复文本（留空则使用预填内容）");
        assert_eq!(multi.height, 72.0);
    }

    #[test]
    fn timeline_glyph_tool_badge_scroll_dag_and_verification_vms() {
        assert_eq!(timeline_event_glyph("done", "ok"), "✓");
        assert_eq!(timeline_event_glyph("rewind", "info"), "↺");
        assert_eq!(timeline_event_glyph("verify", "ok"), "✓");
        assert_eq!(timeline_event_glyph("verify", "bad"), "✕");
        assert_eq!(timeline_event_glyph("error", "bad"), "!");
        assert_eq!(timeline_event_glyph("gate", "warn"), "◆");
        assert_eq!(timeline_event_glyph("other", "info"), "•");

        let running = derive_tool_status_badge("running", "tool");
        assert_eq!((running.label, running.tone), ("运行中", "accent"));
        let failed = derive_tool_status_badge("done", "tool_err");
        assert_eq!((failed.label, failed.tone), ("失败", "bad"));
        let ok = derive_tool_status_badge("done", "tool");
        assert_eq!((ok.label, ok.tone), ("完成", "ok"));

        assert!(should_auto_scroll_timeline("t1", 10, 5, "t2", 1, 1));
        assert!(should_auto_scroll_timeline("t1", 10, 5, "t1", 11, 6));
        assert!(!should_auto_scroll_timeline("t1", 10, 5, "t1", 10, 6));

        let dag_running = derive_dag_node_actions("running", true, true);
        assert!(dag_running.can_steer_child);
        assert!(!dag_running.can_edit);
        assert!(!dag_running.can_retry);
        assert!(!dag_running.can_remove);

        let dag_failed = derive_dag_node_actions("failed", true, false);
        assert!(!dag_failed.can_steer_child);
        assert!(dag_failed.can_edit);
        assert!(dag_failed.can_retry);
        assert!(dag_failed.can_remove);

        let v_pass = derive_verification_card_vm(
            2,
            "passed",
            "",
            "",
            &["cargo fmt".into(), "cargo test".into()],
        );
        assert!(v_pass.passed);
        assert_eq!(v_pass.title, "第 2 次验收 · 通过");
        assert_eq!(v_pass.summary, "passed");
        assert_eq!(v_pass.commands_joined, "cargo fmt && cargo test");

        let plan_gate_spec = derive_gate_input_spec("plan_approval", None, None, None);
        assert!(!plan_gate_spec.is_secret);
        assert!(plan_gate_spec.is_multiline);
        assert!(plan_gate_spec.label.contains("修改计划"));
    }

    #[test]
    fn model_reasoning_badge_and_presets() {
        assert_eq!(format_model_reasoning_badge(None, None), None);
        assert_eq!(
            format_model_reasoning_badge(Some(""), Some("default")),
            None
        );
        assert_eq!(
            format_model_reasoning_badge(Some("gpt-5.3-codex"), Some("high")),
            Some("gpt-5.3-codex · high".to_string())
        );
        assert_eq!(
            format_model_reasoning_badge(Some("sonnet"), Some("default")),
            Some("sonnet".to_string())
        );
        assert_eq!(
            format_model_reasoning_badge(None, Some("medium")),
            Some("thinking:medium".to_string())
        );

        let codex = model_presets_for_driver("codex-acp");
        assert_eq!(codex[0].0, "");
        assert!(codex.iter().any(|(id, _)| id == "gpt-5.3-codex"));
        let claude = model_presets_for_driver("claude-code-acp");
        assert!(claude.iter().any(|(id, _)| id == "sonnet"));
        let omp = model_presets_for_driver("omp-rpc");
        assert!(
            omp.iter()
                .any(|(id, _)| id == "anthropic/claude-sonnet-4-5")
        );
    }
}
