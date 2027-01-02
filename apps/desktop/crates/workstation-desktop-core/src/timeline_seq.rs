//! Mission 时间线 seq / 分页窗口纯决策（零 IO）。
//!
//! 宿主 `state/task` 只负责 RPC 与 Signal 投影；游标推进、增量过滤、
//! 是否继续加载更早页等裁决全部落在本模块，便于单测与 Feature Slice 收敛。

use serde_json::Value;

/// 首次拉取 / 向前翻页 / 跳转窗口的默认 limit。
pub const TIMELINE_PAGE_LIMIT: u64 = 160;
/// 增量尾随拉取 limit。
pub const TIMELINE_INCREMENTAL_LIMIT: u64 = 200;
/// 跳转到目标 seq 时，向后多取的窗口（beforeSeq = target + WINDOW）。
pub const TIMELINE_JUMP_WINDOW: i64 = 80;

/// 计算跳转到 `target_seq` 时 RPC 的 `beforeSeq`。
pub fn timeline_jump_before_seq(target_seq: i64) -> i64 {
    target_seq.saturating_add(TIMELINE_JUMP_WINDOW)
}

/// 是否应发起「加载更早事件」请求。
pub fn should_load_older_timeline(
    task_id: &str,
    before_seq: i64,
    loading_older: bool,
    has_more: bool,
) -> bool {
    !task_id.is_empty() && before_seq > 0 && !loading_older && has_more
}

/// 全量/合并重建后是否应更新 `timeline_has_more`。
///
/// 仅当本批事件推进了（或首次建立）最小 seq 游标时才采纳服务端 `hasMore`，
/// 避免尾随增量覆盖「仍有更早页」标记。
pub fn should_update_timeline_has_more(prev_min: Option<i64>, incoming_min: Option<i64>) -> bool {
    match (prev_min, incoming_min) {
        (None, _) => true,
        (Some(pm), Some(im)) => im <= pm,
        (Some(_), None) => false,
    }
}

/// 增量拉取时，事件是否相对 `prev_latest` 为新鲜（含无 seq 事件）。
pub fn is_fresh_timeline_event_seq(seq: i64, prev_latest: i64) -> bool {
    seq == 0 || seq > prev_latest
}

/// 从事件批中取最小正 seq；全为 0 / 缺失时返回 `None`。
pub fn min_event_seq(events: &[Value]) -> Option<i64> {
    events
        .iter()
        .filter_map(|ev| ev.get("seq").and_then(Value::as_i64))
        .filter(|&seq| seq > 0)
        .min()
}

/// 批内最新 seq，以及是否出现「比 prev 更新的流式终态事件」需清 stream 缓冲。
pub fn check_newer_stream_terminal_event(events: &[Value], prev_latest_seq: i64) -> (bool, i64) {
    let mut max_seq = prev_latest_seq;
    let mut should_clear = false;
    for ev in events {
        let seq = ev.get("seq").and_then(Value::as_i64).unwrap_or(0);
        if seq > max_seq {
            max_seq = seq;
        }
        if seq > prev_latest_seq {
            let kind = ev
                .get("type")
                .or_else(|| ev.get("kind"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if matches!(
                kind,
                "agent_message"
                    | "task_done"
                    | "task_failed"
                    | "task_cancelled"
                    | "task_canceled"
                    | "workspace_failed"
            ) {
                should_clear = true;
            }
        }
    }
    (should_clear, max_seq)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn jump_before_seq_adds_window_and_saturates() {
        assert_eq!(timeline_jump_before_seq(10), 10 + TIMELINE_JUMP_WINDOW);
        assert_eq!(timeline_jump_before_seq(i64::MAX), i64::MAX);
        assert_eq!(timeline_jump_before_seq(0), TIMELINE_JUMP_WINDOW);
    }

    #[test]
    fn load_older_requires_task_cursor_and_idle_has_more() {
        assert!(!should_load_older_timeline("", 5, false, true));
        assert!(!should_load_older_timeline("t1", 0, false, true));
        assert!(!should_load_older_timeline("t1", 5, true, true));
        assert!(!should_load_older_timeline("t1", 5, false, false));
        assert!(should_load_older_timeline("t1", 5, false, true));
    }

    #[test]
    fn has_more_updates_only_when_min_seq_advances_backward_or_first_page() {
        assert!(should_update_timeline_has_more(None, Some(10)));
        assert!(should_update_timeline_has_more(None, None));
        assert!(should_update_timeline_has_more(Some(20), Some(10)));
        assert!(should_update_timeline_has_more(Some(20), Some(20)));
        assert!(!should_update_timeline_has_more(Some(20), Some(30)));
        assert!(!should_update_timeline_has_more(Some(20), None));
    }

    #[test]
    fn fresh_event_seq_includes_unsequenced_and_newer() {
        assert!(is_fresh_timeline_event_seq(0, 10));
        assert!(is_fresh_timeline_event_seq(11, 10));
        assert!(!is_fresh_timeline_event_seq(10, 10));
        assert!(!is_fresh_timeline_event_seq(9, 10));
    }

    #[test]
    fn min_event_seq_ignores_zero_and_missing() {
        let evs = vec![
            json!({"seq": 0}),
            json!({"type": "x"}),
            json!({"seq": 12}),
            json!({"seq": 7}),
        ];
        assert_eq!(min_event_seq(&evs), Some(7));
        assert_eq!(min_event_seq(&[json!({"seq": 0})]), None);
        assert_eq!(min_event_seq(&[]), None);
    }

    #[test]
    fn stream_terminal_clear_only_on_newer_terminal_kinds() {
        let evs = vec![
            json!({"type": "agent_message", "seq": 10}),
            json!({"type": "tool_started", "seq": 11}),
        ];
        assert_eq!(check_newer_stream_terminal_event(&evs, 0), (true, 11));
        assert_eq!(check_newer_stream_terminal_event(&evs, 10), (false, 11));

        let evs2 = vec![
            json!({"kind": "task_failed", "seq": 12}),
            json!({"type": "tool_finished", "seq": 13}),
        ];
        assert_eq!(check_newer_stream_terminal_event(&evs2, 11), (true, 13));
        assert_eq!(check_newer_stream_terminal_event(&evs2, 13), (false, 13));
    }
}
