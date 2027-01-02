use std::collections::{HashSet, VecDeque};

use crate::task_state::is_terminal_task_status;

pub const MAX_NOTIFIED_EVENTS: usize = 512;
pub const FALLBACK_POLL_INTERVAL_MS: u64 = 3_000;
pub const HEALTHY_PUSH_POLL_INTERVAL_MS: u64 = 20_000;
pub const COALESCE_DEBOUNCE_MS: u64 = 180;
pub const COALESCE_MAX_WINDOW_MS: u64 = 600;
pub const TOAST_TTL_BAD_MS: u64 = 4_600;
pub const TOAST_TTL_DEFAULT_MS: u64 = 3_400;

/// Bounded FIFO deduplication cache for notification events.
#[derive(Default, Debug, Clone)]
pub struct EventDedup {
    seen: HashSet<String>,
    order: VecDeque<String>,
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

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }
}

pub fn truncate_chars(s: &str, max: usize) -> String {
    let mut chars = s.chars();
    let mut out: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

pub fn resolve_effective_tab(active_tab: &str, selected_id: &str) -> String {
    if active_tab == "task" && selected_id.is_empty() {
        "board".to_string()
    } else {
        active_tab.to_string()
    }
}

/// 解析本机 UDS 路径：环境覆盖 > 持久化配置 > 默认 socket。
pub fn resolve_local_socket(
    socket_override: Option<&str>,
    persisted_socket: &str,
    default_socket: &str,
) -> String {
    if let Some(ov) = socket_override.map(str::trim).filter(|v| !v.is_empty()) {
        return ov.to_string();
    }
    let persisted = persisted_socket.trim();
    if !persisted.is_empty() {
        return persisted.to_string();
    }
    default_socket.to_string()
}

pub fn toast_ttl_ms(tone: &str) -> u64 {
    if tone == "bad" {
        TOAST_TTL_BAD_MS
    } else {
        TOAST_TTL_DEFAULT_MS
    }
}

pub fn should_flush_dirty_window(now_ms: u64, first_dirty_ms: u64, last_dirty_ms: u64) -> bool {
    let debounce_elapsed = now_ms.saturating_sub(last_dirty_ms) >= COALESCE_DEBOUNCE_MS;
    let max_window_elapsed =
        first_dirty_ms > 0 && now_ms.saturating_sub(first_dirty_ms) >= COALESCE_MAX_WINDOW_MS;
    debounce_elapsed || max_window_elapsed
}

/// Studio 服务端预检：距上次编辑至少间隔。
pub const STUDIO_SERVER_VAL_EDIT_GAP_MS: u64 = 750;
/// Studio 服务端预检：距上次请求至少间隔。
pub const STUDIO_SERVER_VAL_REQ_GAP_MS: u64 = 1200;
/// Studio instance runtime 覆盖层轮询间隔。
pub const STUDIO_RUNTIME_POLL_INTERVAL_MS: u64 = 2500;

/// 是否应发起 Studio 服务端权威预检（纯决策，无 IO）。
pub fn should_request_studio_server_validation(
    now_ms: u64,
    val_dirty: bool,
    last_val_edit_ms: u64,
    last_val_req_ms: u64,
) -> bool {
    val_dirty
        && now_ms.saturating_sub(last_val_edit_ms) >= STUDIO_SERVER_VAL_EDIT_GAP_MS
        && now_ms.saturating_sub(last_val_req_ms) >= STUDIO_SERVER_VAL_REQ_GAP_MS
}

/// 是否应轮询 Studio instance runtime 覆盖层。
pub fn should_poll_studio_runtime(now_ms: u64, last_poll_ms: u64) -> bool {
    now_ms.saturating_sub(last_poll_ms) >= STUDIO_RUNTIME_POLL_INTERVAL_MS
}

/// 推送合并刷新的脏范围快照（overview / mission / timeline / resources）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DirtyScope {
    pub overview: bool,
    pub mission: bool,
    pub timeline: bool,
    pub resources: bool,
}

impl DirtyScope {
    pub fn any(self) -> bool {
        self.overview || self.mission || self.timeline || self.resources
    }

    /// 回退轮询是否应跳过（resources 脏不阻塞 fallback）。
    pub fn blocks_fallback_poll(self) -> bool {
        self.overview || self.mission || self.timeline
    }
}

pub fn poll_fallback_interval_ms(push_streams_healthy: bool) -> u64 {
    if push_streams_healthy {
        HEALTHY_PUSH_POLL_INTERVAL_MS
    } else {
        FALLBACK_POLL_INTERVAL_MS
    }
}

pub fn should_skip_fallback_ledger_poll(
    selected_id: &str,
    ledger_task_id: &str,
    ledger_status: &str,
    turn_in_flight: bool,
) -> bool {
    if selected_id.is_empty() {
        return true;
    }
    if ledger_task_id == selected_id && !ledger_status.is_empty() {
        let terminal = is_terminal_task_status(ledger_status)
            || matches!(ledger_status, "stagnated" | "budget_exhausted");
        return terminal && !turn_in_flight;
    }
    false
}

pub fn collect_recent_repo_candidates(
    recent_repos: &[String],
    mission_dirs: &[(&str, &str)],
    max_count: usize,
) -> Vec<String> {
    let mut out = Vec::new();
    for p in recent_repos {
        let t = p.trim();
        if !t.is_empty() && !out.iter().any(|x| x == t) {
            out.push(t.to_string());
        }
    }
    for (effective_cwd, cwd) in mission_dirs {
        let dir = if !effective_cwd.trim().is_empty() {
            effective_cwd.trim()
        } else {
            cwd.trim()
        };
        if !dir.is_empty() && !out.iter().any(|x| x == dir) {
            out.push(dir.to_string());
        }
    }
    out.truncate(max_count);
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverviewErrorResolution {
    pub display_error: String,
    pub show_notice: bool,
}

pub fn resolve_overview_error(
    err_msg: &str,
    is_generic_disconnect: bool,
    transport_err: Option<&str>,
    existing_err: &str,
    overview_empty: bool,
) -> OverviewErrorResolution {
    let transport_err = transport_err.filter(|s| !s.is_empty());
    let had_specific_err = transport_err.is_some() || !existing_err.is_empty();
    let display_error = if is_generic_disconnect {
        if let Some(te) = transport_err {
            te.to_string()
        } else if !existing_err.is_empty() {
            existing_err.to_string()
        } else {
            err_msg.to_string()
        }
    } else {
        err_msg.to_string()
    };
    let show_notice = overview_empty && !(is_generic_disconnect && had_specific_err);
    OverviewErrorResolution {
        display_error,
        show_notice,
    }
}

pub fn format_verify_run_notice(status: &str, summary: &str) -> (String, &'static str) {
    let short = truncate_chars(summary.trim(), 90);
    match status {
        "passed" => (
            if short.is_empty() {
                "验证结果: passed".to_string()
            } else {
                format!("验证通过 (passed): {short}")
            },
            "ok",
        ),
        "none_configured" => ("未配置独立验证命令 (none_configured)".to_string(), "warn"),
        _ => (
            if short.is_empty() {
                format!("验证未通过 ({status})")
            } else {
                format!("验证未通过 ({status}): {short}")
            },
            "bad",
        ),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapsulePreviewVm {
    pub markdown: String,
    pub meta_text: String,
    pub is_empty: bool,
}

pub fn format_capsule_preview(
    summary_md: &str,
    estimated_tokens: i64,
    omitted_count: i64,
) -> CapsulePreviewVm {
    CapsulePreviewVm {
        markdown: summary_md.to_string(),
        meta_text: format!("估算 {estimated_tokens} tokens · 省略 {omitted_count} 条早期历史"),
        is_empty: summary_md.trim().is_empty(),
    }
}

pub fn enrich_notification_body(
    reason: &str,
    gate_title: Option<&str>,
    mission_title: Option<&str>,
    default_body: &str,
) -> String {
    if reason == "gate_opened"
        && let Some(title) = gate_title.filter(|t| !t.trim().is_empty())
    {
        return title.to_string();
    }
    if let Some(title) = mission_title.filter(|t| !t.trim().is_empty()) {
        return format!("{title} · {default_body}");
    }
    default_body.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_dedup_rejects_empty_and_duplicates_and_evicts_oldest() {
        let mut d = EventDedup::default();
        assert!(!d.insert_if_new(""));
        assert!(d.is_empty());

        assert!(d.insert_if_new("k0"));
        assert!(!d.insert_if_new("k0"));
        assert_eq!(d.len(), 1);

        for i in 1..=MAX_NOTIFIED_EVENTS {
            assert!(d.insert_if_new(&format!("k{i}")));
        }
        assert_eq!(d.len(), MAX_NOTIFIED_EVENTS);
        // k0 was evicted when k512 was inserted
        assert!(d.insert_if_new("k0"));
    }

    #[test]
    fn effective_tab_falls_back_to_board_when_task_unselected() {
        assert_eq!(resolve_effective_tab("task", ""), "board");
        assert_eq!(resolve_effective_tab("task", "t1"), "task");
        assert_eq!(resolve_effective_tab("settings", ""), "settings");
    }

    #[test]
    fn resolve_local_socket_prefers_override_then_persisted_then_default() {
        assert_eq!(
            resolve_local_socket(
                Some(" /tmp/ov.sock "),
                "/tmp/persisted.sock",
                "/tmp/default.sock"
            ),
            "/tmp/ov.sock"
        );
        assert_eq!(
            resolve_local_socket(Some("  "), "/tmp/persisted.sock", "/tmp/default.sock"),
            "/tmp/persisted.sock"
        );
        assert_eq!(
            resolve_local_socket(None, "  ", "/tmp/default.sock"),
            "/tmp/default.sock"
        );
    }

    #[test]
    fn toast_ttl_uses_longer_duration_for_bad_tone() {
        assert_eq!(toast_ttl_ms("bad"), TOAST_TTL_BAD_MS);
        assert_eq!(toast_ttl_ms("ok"), TOAST_TTL_DEFAULT_MS);
        assert_eq!(toast_ttl_ms("info"), TOAST_TTL_DEFAULT_MS);
    }

    #[test]
    fn dirty_window_flushes_on_debounce_or_max_window() {
        // Neither elapsed
        assert!(!should_flush_dirty_window(1000, 900, 950));
        // Debounce elapsed (>= 180ms since last)
        assert!(should_flush_dirty_window(1180, 1000, 1000));
        // Max window elapsed (>= 600ms since first) even if last was recent
        assert!(should_flush_dirty_window(1600, 1000, 1590));
        // first_dirty_ms == 0 does not trigger max window
        assert!(!should_flush_dirty_window(2000, 0, 1950));
    }

    #[test]
    fn studio_server_validation_respects_edit_and_request_gaps() {
        assert!(!should_request_studio_server_validation(1_000, false, 0, 0));
        assert!(!should_request_studio_server_validation(
            1_000, true, 900, 0
        ));
        assert!(!should_request_studio_server_validation(
            2_000, true, 1_000, 1_500
        ));
        assert!(should_request_studio_server_validation(
            3_000, true, 2_000, 1_500
        ));
    }

    #[test]
    fn studio_runtime_poll_respects_interval() {
        assert!(!should_poll_studio_runtime(2_000, 0));
        assert!(!should_poll_studio_runtime(2_499, 0));
        assert!(should_poll_studio_runtime(2_500, 0));
    }

    #[test]
    fn dirty_scope_any_and_fallback_blocker() {
        let empty = DirtyScope::default();
        assert!(!empty.any());
        assert!(!empty.blocks_fallback_poll());

        let resources_only = DirtyScope {
            resources: true,
            ..DirtyScope::default()
        };
        assert!(resources_only.any());
        assert!(!resources_only.blocks_fallback_poll());

        let mission = DirtyScope {
            mission: true,
            ..DirtyScope::default()
        };
        assert!(mission.any());
        assert!(mission.blocks_fallback_poll());
    }

    #[test]
    fn fallback_poll_interval_and_skip_ledger_logic() {
        assert_eq!(
            poll_fallback_interval_ms(true),
            HEALTHY_PUSH_POLL_INTERVAL_MS
        );
        assert_eq!(poll_fallback_interval_ms(false), FALLBACK_POLL_INTERVAL_MS);

        assert!(should_skip_fallback_ledger_poll("", "t1", "running", false));
        assert!(should_skip_fallback_ledger_poll("t1", "t1", "done", false));
        assert!(should_skip_fallback_ledger_poll(
            "t1",
            "t1",
            "stagnated",
            false
        ));
        assert!(should_skip_fallback_ledger_poll(
            "t1",
            "t1",
            "budget_exhausted",
            false
        ));
        // Turn in flight overrides terminal skip
        assert!(!should_skip_fallback_ledger_poll("t1", "t1", "done", true));
        // Active task does not skip
        assert!(!should_skip_fallback_ledger_poll(
            "t1", "t1", "running", false
        ));
        // Mismatched ledger task does not skip
        assert!(!should_skip_fallback_ledger_poll("t2", "t1", "done", false));
    }

    #[test]
    fn collect_recent_repo_candidates_dedups_trims_and_truncates() {
        let recent = vec![
            " /a ".to_string(),
            "".to_string(),
            "/b".to_string(),
            "/a".to_string(),
        ];
        let missions = vec![
            ("/b", "/ignored"),
            ("", "/c"),
            (" /d ", "/fallback"),
            ("/e", ""),
            ("/f", ""),
            ("/g", ""),
            ("/h", ""),
            ("/i", ""),
            ("/j", ""),
        ];
        let out = collect_recent_repo_candidates(&recent, &missions, 8);
        assert_eq!(out, vec!["/a", "/b", "/c", "/d", "/e", "/f", "/g", "/h"]);
    }

    #[test]
    fn resolve_overview_error_preserves_specific_transport_or_existing_error() {
        let r1 = resolve_overview_error(
            "BRIDGE_UNAVAILABLE",
            true,
            Some("WSS auth failed"),
            "",
            true,
        );
        assert_eq!(r1.display_error, "WSS auth failed");
        assert!(!r1.show_notice);

        let r2 = resolve_overview_error("BRIDGE_UNAVAILABLE", true, None, "existing err", true);
        assert_eq!(r2.display_error, "existing err");
        assert!(!r2.show_notice);

        let r3 = resolve_overview_error("BRIDGE_UNAVAILABLE", true, None, "", true);
        assert_eq!(r3.display_error, "BRIDGE_UNAVAILABLE");
        assert!(r3.show_notice);

        let r4 = resolve_overview_error("RPC_TIMEOUT", false, Some("ignored"), "old", false);
        assert_eq!(r4.display_error, "RPC_TIMEOUT");
        assert!(!r4.show_notice);
    }

    #[test]
    fn format_verify_run_notice_handles_all_statuses() {
        assert_eq!(
            format_verify_run_notice("passed", ""),
            ("验证结果: passed".to_string(), "ok")
        );
        assert_eq!(
            format_verify_run_notice("passed", "  all 12 tests ok "),
            ("验证通过 (passed): all 12 tests ok".to_string(), "ok")
        );
        assert_eq!(
            format_verify_run_notice("none_configured", ""),
            ("未配置独立验证命令 (none_configured)".to_string(), "warn")
        );
        assert_eq!(
            format_verify_run_notice("failed", "2 tests failed"),
            ("验证未通过 (failed): 2 tests failed".to_string(), "bad")
        );
    }

    #[test]
    fn format_capsule_preview_and_enrich_notification_body() {
        let vm = format_capsule_preview("  ", 1200, 5);
        assert!(vm.is_empty);
        assert_eq!(vm.meta_text, "估算 1200 tokens · 省略 5 条早期历史");

        assert_eq!(
            enrich_notification_body("gate_opened", Some("Approve push"), Some("Task A"), "body"),
            "Approve push"
        );
        assert_eq!(
            enrich_notification_body("task_done", None, Some("Task A"), "body"),
            "Task A · body"
        );
        assert_eq!(
            enrich_notification_body("task_done", None, Some("  "), "body"),
            "body"
        );
    }
}
