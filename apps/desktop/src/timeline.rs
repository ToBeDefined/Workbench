use crate::types::TimelineItem;
use serde_json::{Map, Value, json};
use std::collections::HashMap;

pub fn truncate_chars(s: &str, max: usize) -> String {
    let mut chars = s.chars();
    let mut out: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

fn value_text(v: &Value, max: usize) -> String {
    if let Some(s) = v.as_str() {
        let t = s.trim();
        return truncate_chars(t, max);
    }
    if v.is_null() {
        return String::new();
    }
    truncate_chars(&serde_json::to_string(v).unwrap_or_default(), max)
}

pub fn summarize_args(v: &Value, max: usize) -> String {
    if let Some(m) = v.as_object() {
        for k in [
            "command",
            "path",
            "file_path",
            "filePath",
            "pattern",
            "query",
            "url",
        ] {
            if let Some(s) = m.get(k).and_then(Value::as_str)
                && !s.trim().is_empty()
            {
                return truncate_chars(s.trim(), max);
            }
        }
    }
    value_text(v, max)
}

fn first_non_empty(vals: &[&str]) -> String {
    for v in vals {
        if !v.trim().is_empty() {
            return (*v).to_string();
        }
    }
    String::new()
}

pub fn build_timeline(events: &[Value]) -> Vec<TimelineItem> {
    build_timeline_with_open_tools(events).0
}

pub fn build_timeline_with_open_tools(
    events: &[Value],
) -> (Vec<TimelineItem>, HashMap<String, usize>) {
    let mut items: Vec<TimelineItem> = Vec::new();
    let mut tool_pos: HashMap<String, usize> = HashMap::new();
    append_timeline_events(&mut items, &mut tool_pos, events, None);
    (items, tool_pos)
}

pub fn append_timeline_events(
    items: &mut Vec<TimelineItem>,
    tool_pos: &mut HashMap<String, usize>,
    events: &[Value],
    max_items: Option<usize>,
) -> usize {
    let mut fallback_seq: i64 = items
        .iter()
        .map(|it| it.seq)
        .filter(|&s| s < 0)
        .min()
        .unwrap_or(0);
    let mut applied = 0usize;

    for ev in events {
        applied += 1;
        let kind = ev
            .get("type")
            .or_else(|| ev.get("kind"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let ts = ev.get("ts").and_then(Value::as_i64).unwrap_or(0);
        fallback_seq -= 1;
        let seq_raw = ev.get("seq").and_then(Value::as_i64).unwrap_or(0);
        let seq = if seq_raw != 0 { seq_raw } else { fallback_seq };
        let empty = Map::new();
        let pl = ev
            .get("payload")
            .and_then(Value::as_object)
            .unwrap_or(&empty);
        let str_of = |k: &str| pl.get(k).and_then(Value::as_str).unwrap_or("");

        macro_rules! emit {
            ($kind_s:expr, $title:expr, $text:expr, $tone:expr, $icon:expr, $state:expr $(,)?) => {
                items.push(TimelineItem {
                    kind: $kind_s.to_string(),
                    title: $title,
                    text: $text,
                    tone: $tone.to_string(),
                    icon: $icon.to_string(),
                    ts,
                    seq,
                    state: $state.to_string(),
                    checkpoint_id: String::new(),
                    attempt: 0,
                    tree_hash: String::new(),
                })
            };
        }

        match kind {
            "prompt_submitted" => {
                let t = str_of("text");
                if !t.trim().is_empty() {
                    emit!(
                        "user",
                        "你发送的指令".into(),
                        t.to_string(),
                        "accent",
                        "message",
                        ""
                    );
                }
            }
            "prompt_sent" => {
                if pl.get("steered").and_then(Value::as_bool).unwrap_or(false) {
                    let t = first_non_empty(&[str_of("preview"), str_of("text")]);
                    if !t.is_empty() {
                        emit!("user", "插话已送达".into(), t, "accent", "send", "");
                    }
                }
            }
            "prompt_queued" => {
                let t = first_non_empty(&[str_of("preview"), str_of("text")]);
                if !t.is_empty() {
                    emit!(
                        "user",
                        format!("指令已排队（{}）", str_of("mode")),
                        t,
                        "muted",
                        "clock",
                        "",
                    );
                }
            }
            "agent_message" => {
                let t = str_of("text");
                if !t.trim().is_empty() {
                    emit!("agent", "Agent".into(), t.to_string(), "", "sparkles", "");
                }
            }
            "tool_started" => {
                let tn = if str_of("toolName").is_empty() {
                    "工具"
                } else {
                    str_of("toolName")
                };
                let id = {
                    let a = str_of("id");
                    if a.is_empty() {
                        str_of("toolCallId")
                    } else {
                        a
                    }
                };
                if !id.is_empty() {
                    tool_pos.insert(id.to_string(), items.len());
                }
                emit!(
                    "tool",
                    tn.to_string(),
                    summarize_args(pl.get("args").unwrap_or(&Value::Null), 180),
                    "muted",
                    "terminal",
                    "running"
                );
            }
            "tool_finished" => {
                let is_err = pl.get("isError").and_then(Value::as_bool).unwrap_or(false);
                let id = {
                    let a = str_of("id");
                    if a.is_empty() {
                        str_of("toolCallId")
                    } else {
                        a
                    }
                };
                let preview = value_text(
                    pl.get("preview")
                        .or_else(|| pl.get("result"))
                        .unwrap_or(&Value::Null),
                    220,
                );
                if !id.is_empty()
                    && let Some(idx) = tool_pos.remove(id)
                {
                    if let Some(item) = items.get_mut(idx) {
                        item.state = if is_err {
                            "failed".into()
                        } else {
                            "done".into()
                        };
                        if is_err && !preview.is_empty() {
                            item.text = format!("{}\n{}", item.text, preview);
                        }
                    }
                    continue;
                }
                if is_err {
                    let tn = if str_of("toolName").is_empty() {
                        "工具"
                    } else {
                        str_of("toolName")
                    };
                    emit!(
                        "tool_err",
                        format!("{tn} 报错"),
                        truncate_chars(&preview, 200),
                        "bad",
                        "alert",
                        "failed"
                    );
                }
            }
            "verification_completed" => {
                let ver = pl.get("verification").and_then(Value::as_object);
                let summary = ver
                    .and_then(|v| v.get("summary"))
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| str_of("summary"));
                let mut vstatus = str_of("status");
                if vstatus.is_empty()
                    && let Some(v) = ver
                {
                    vstatus = v.get("status").and_then(Value::as_str).unwrap_or("");
                }
                let passed = vstatus == "passed" || vstatus == "succeeded";
                emit!(
                    "verify",
                    if passed {
                        "独立验收通过".into()
                    } else {
                        "独立验收未通过".into()
                    },
                    summary.to_string(),
                    if passed { "ok" } else { "bad" },
                    if passed { "check-circle" } else { "alert" },
                    if passed { "done" } else { "failed" },
                );
            }
            "workspace_failed" => {
                emit!(
                    "error",
                    "工作区准备失败".into(),
                    str_of("error").into(),
                    "bad",
                    "alert",
                    "failed"
                );
            }
            "mobile_verify_started" => {
                emit!(
                    "verify",
                    "开始移动端验证".into(),
                    format!("{} 构建安装与 UI 步骤", str_of("platform").to_uppercase()),
                    "accent",
                    "phone",
                    "running",
                );
            }
            "mobile_verify_completed" => {
                let passed = pl.get("passed").and_then(Value::as_bool).unwrap_or(false);
                emit!(
                    "verify",
                    "移动端验证结果".into(),
                    str_of("summary").into(),
                    if passed { "ok" } else { "bad" },
                    "phone",
                    if passed { "done" } else { "failed" },
                );
            }
            "task_done" => {
                emit!(
                    "done",
                    "任务通过独立验收".into(),
                    str_of("summary").into(),
                    "ok",
                    "check-circle",
                    "done"
                );
            }
            "gate_opened" => {
                let title = pl
                    .get("gate")
                    .and_then(|g| g.get("title"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(|t| format!("待审批：{t}"))
                    .unwrap_or_else(|| "需要人工审批".to_string());
                emit!(
                    "gate",
                    title,
                    "审批横幅已置顶，可直接在上方裁决".into(),
                    "warn",
                    "alert",
                    "open"
                );
            }
            "gate_resolved" => {
                let choice_label = pl
                    .get("choiceLabel")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                emit!(
                    "gate",
                    "门禁已裁决".into(),
                    crate::ui_copy::format_gate_resolved_timeline(str_of("choice"), choice_label),
                    "ok",
                    "check-circle",
                    "done",
                );
            }
            "checkpoint_created" => {
                let cp_id = str_of("id").to_string();
                let attempt = pl.get("attempt").and_then(Value::as_i64).unwrap_or(0);
                let th = str_of("treeHash").to_string();
                let short_th: String = th.chars().take(12).collect();
                items.push(TimelineItem {
                    kind: "checkpoint".to_string(),
                    title: format!("第 {} 轮快照检查点", attempt),
                    text: if short_th.is_empty() {
                        cp_id.clone()
                    } else {
                        format!("treeHash {} · {}", short_th, cp_id)
                    },
                    tone: "accent".to_string(),
                    icon: "history".to_string(),
                    ts,
                    seq,
                    state: "ready".to_string(),
                    checkpoint_id: cp_id,
                    attempt,
                    tree_hash: th,
                });
            }
            "workspace_rewound" => {
                let attempt = pl.get("attempt").and_then(Value::as_i64).unwrap_or(0);
                let th = first_non_empty(&[str_of("restoredTreeHash"), str_of("treeHash")]);
                let short_th: String = th.chars().take(12).collect();
                let removed_n = pl
                    .get("removedFiles")
                    .and_then(Value::as_array)
                    .map(|a| a.len())
                    .unwrap_or(0);
                let summary = if removed_n > 0 {
                    format!(
                        "已恢复至第 {} 轮前快照（treeHash {}，清理 {} 个新增文件）",
                        attempt, short_th, removed_n
                    )
                } else {
                    format!("已恢复至第 {} 轮前快照（treeHash {}）", attempt, short_th)
                };
                emit!(
                    "rewind",
                    format!("工作区已回退（第 {} 轮）", attempt),
                    summary,
                    "ok",
                    "history",
                    "done",
                );
            }
            _ => {}
        }
    }

    if let Some(cap) = max_items
        && items.len() > cap
    {
        let excess = items.len() - cap;
        items.drain(0..excess);
        tool_pos.retain(|_, idx| {
            if *idx >= excess {
                *idx -= excess;
                true
            } else {
                false
            }
        });
    }

    applied
}

pub fn merge_timeline_events(existing: &mut Vec<Value>, incoming: Vec<Value>) {
    if incoming.is_empty() {
        return;
    }
    let mut by_seq: HashMap<i64, Value> = HashMap::new();
    let mut unsequenced: Vec<Value> = Vec::new();
    for ev in existing.drain(..).chain(incoming) {
        let seq = ev.get("seq").and_then(Value::as_i64).unwrap_or(0);
        if seq > 0 {
            by_seq.insert(seq, ev);
        } else {
            unsequenced.push(ev);
        }
    }
    let mut sequenced: Vec<(i64, Value)> = by_seq.into_iter().collect();
    sequenced.sort_by_key(|(seq, _)| *seq);
    existing.extend(sequenced.into_iter().map(|(_, ev)| ev));
    existing.extend(unsequenced);
}

pub fn min_event_seq(events: &[Value]) -> Option<i64> {
    events
        .iter()
        .filter_map(|ev| ev.get("seq").and_then(Value::as_i64))
        .filter(|&seq| seq > 0)
        .min()
}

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

pub fn split_verify_commands(text: &str) -> Vec<String> {
    text.split(['\n', ';', '\r'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

pub fn split_protected_paths(text: &str) -> Vec<String> {
    text.split([',', ';', '\n', '\r'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

pub fn build_mobile_steps_from_text(assert_text: &str, steps_text: &str) -> Vec<Value> {
    let mut steps = Vec::new();
    for raw in steps_text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('{')
            && let Ok(v) = serde_json::from_str::<Value>(line)
        {
            steps.push(v);
            continue;
        }
        if let Some((verb, arg)) = line.split_once(':') {
            let verb = verb.trim();
            let arg = arg.trim();
            match verb {
                "assert_text" | "断言" | "断言文本" => {
                    steps.push(json!({"action": "assert_text", "text": arg, "timeoutMs": 8000}))
                }
                "assert_not_text" => steps.push(json!({"action": "assert_not_text", "text": arg})),
                "tap_text" | "点击" | "点按" => {
                    steps.push(json!({"action": "tap_text", "text": arg}))
                }
                "type_text" | "输入" => steps.push(json!({"action": "type_text", "text": arg})),
                "screenshot" | "截图" => {
                    steps.push(json!({"action": "screenshot", "label": arg}))
                }
                "wait" | "等待" => steps.push(json!({"action": "wait", "ms": 1000})),
                "launch" | "启动" => steps.push(json!({"action": "wait", "ms": 1200})),
                _ => {}
            }
        }
    }
    let at = assert_text.trim();
    if !at.is_empty() {
        steps.push(json!({"action": "assert_text", "text": at, "timeoutMs": 10000}));
        steps.push(json!({"action": "screenshot", "label": "verified_screen"}));
    }
    if steps.is_empty() {
        steps.push(json!({"action": "screenshot", "label": "screen"}));
    }
    steps
}

pub fn format_time_hms(ms: i64) -> String {
    if ms <= 0 {
        return "--:--:--".to_string();
    }
    let secs = ms / 1000;
    let s = secs % 60;
    let m = (secs / 60) % 60;
    let h = (secs / 3600) % 24;
    format!("{h:02}:{m:02}:{s:02}")
}

pub fn driver_label(driver: &str) -> String {
    if let Some(cmd) = driver.strip_prefix("acp:") {
        format!("ACP · {cmd}")
    } else {
        match driver {
            "omp-rpc" => "omp-rpc".to_string(),
            "acp" => "ACP".to_string(),
            "" => "默认 Harness".to_string(),
            other => other.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn timeline_pairs_tool_calls_and_marks_failures() {
        let evs = vec![
            json!({"type": "prompt_submitted", "seq": 1, "ts": 1000, "payload": {"text": "修复登录"}}),
            json!({"type": "tool_started", "seq": 2, "ts": 1100, "payload": {"id": "t1", "toolName": "bash", "args": {"command": "cargo test"}}}),
            json!({"type": "tool_finished", "seq": 3, "ts": 1200, "payload": {"id": "t1", "toolName": "bash", "isError": true, "preview": "assertion failed"}}),
            json!({"type": "agent_message", "seq": 4, "ts": 1300, "payload": {"text": "## 分析\n发现问题"}}),
            json!({"type": "verification_completed", "seq": 5, "ts": 1400, "payload": {"status": "passed", "verification": {"summary": "全部通过"}}}),
        ];
        let items = build_timeline(&evs);
        assert_eq!(items.len(), 4);
        assert_eq!(items[0].kind, "user");
        assert_eq!(items[1].kind, "tool");
        assert_eq!(items[1].state, "failed");
        assert!(items[1].text.contains("cargo test"));
        assert!(items[1].text.contains("assertion failed"));
        assert_eq!(items[2].title, "Agent");
        assert_eq!(items[3].tone, "ok");
    }

    #[test]
    fn mobile_steps_parse_chinese_dsl_and_json() {
        let steps = build_mobile_steps_from_text(
            "欢迎",
            "点击:登录\n输入: hello\n# 注释\n{\"action\":\"wait\",\"ms\":500}",
        );
        assert_eq!(steps.len(), 5);
        assert_eq!(steps[0]["action"], "tap_text");
        assert_eq!(steps[2]["ms"], 500);
        assert_eq!(steps[3]["text"], "欢迎");
        assert_eq!(steps[4]["action"], "screenshot");
    }

    #[test]
    fn truncate_chars_handles_utf8_boundaries() {
        let s = "中文测试abc";
        assert_eq!(truncate_chars(s, 4), "中文测试…");
        assert_eq!(truncate_chars(s, 20), s);
    }

    #[test]
    fn build_timeline_does_not_silently_truncate_past_120_items() {
        let evs: Vec<Value> = (1..=155)
            .map(|i| {
                json!({
                    "type": "agent_message",
                    "seq": i,
                    "ts": 1000 + i,
                    "payload": {"text": format!("step-{i}")}
                })
            })
            .collect();
        let items = build_timeline(&evs);
        assert_eq!(items.len(), 155);
        assert_eq!(items[0].text, "step-1");
        assert_eq!(items[154].text, "step-155");
    }

    #[test]
    fn merge_timeline_events_dedups_sorts_and_pairs_across_page_boundary() {
        let mut raw = vec![
            json!({"type": "tool_finished", "seq": 101, "ts": 2100, "payload": {"id": "t_cross", "toolName": "bash", "isError": false, "preview": "ok"}}),
            json!({"type": "agent_message", "seq": 102, "ts": 2200, "payload": {"text": "after"}}),
        ];
        let older_page = vec![
            json!({"type": "prompt_submitted", "seq": 99, "ts": 1900, "payload": {"text": "start"}}),
            json!({"type": "tool_started", "seq": 100, "ts": 2000, "payload": {"id": "t_cross", "toolName": "bash", "args": {"command": "echo hi"}}}),
            // Duplicate seq 101 to verify dedup
            json!({"type": "tool_finished", "seq": 101, "ts": 2100, "payload": {"id": "t_cross", "toolName": "bash", "isError": false, "preview": "ok"}}),
        ];
        merge_timeline_events(&mut raw, older_page);
        assert_eq!(raw.len(), 4);
        assert_eq!(min_event_seq(&raw), Some(99));

        let items = build_timeline(&raw);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].kind, "user");
        assert_eq!(items[1].kind, "tool");
        assert_eq!(items[1].state, "done");
        assert_eq!(items[2].kind, "agent");
    }

    #[test]
    fn check_newer_stream_terminal_event_only_triggers_on_newer_seq() {
        let evs = vec![
            json!({"type": "agent_message", "seq": 10, "ts": 1000, "payload": {"text": "turn1"}}),
            json!({"type": "tool_started", "seq": 11, "ts": 1100, "payload": {"id": "t1", "toolName": "bash"}}),
        ];
        assert_eq!(check_newer_stream_terminal_event(&evs, 0), (true, 11));
        assert_eq!(check_newer_stream_terminal_event(&evs, 10), (false, 11));
        let evs2 = vec![
            json!({"type": "agent_message", "seq": 10, "ts": 1000, "payload": {"text": "turn1"}}),
            json!({"type": "agent_message", "seq": 12, "ts": 1200, "payload": {"text": "turn2"}}),
        ];
        assert_eq!(check_newer_stream_terminal_event(&evs2, 11), (true, 12));
    }

    #[test]
    fn split_protected_paths_handles_commas_semicolons_and_newlines() {
        assert_eq!(
            split_protected_paths("verify.sh, guard.spec"),
            vec!["verify.sh", "guard.spec"]
        );
        assert_eq!(
            split_protected_paths("verify.sh, guard.spec; tests/e2e.rs\nscripts/check.sh\r\n  "),
            vec![
                "verify.sh",
                "guard.spec",
                "tests/e2e.rs",
                "scripts/check.sh"
            ]
        );
        assert!(split_protected_paths(" , ; \n ").is_empty());
    }

    #[test]
    fn split_verify_commands_preserves_commas_inside_shell_commands() {
        assert_eq!(
            split_verify_commands("cargo test --features a,b\n./verify.sh --tags x,y; echo ok"),
            vec![
                "cargo test --features a,b",
                "./verify.sh --tags x,y",
                "echo ok"
            ]
        );
    }

    #[test]
    fn gate_resolved_uses_choice_label_or_falls_back_to_ui_copy() {
        let evs = vec![
            json!({
                "type": "gate_resolved",
                "seq": 1,
                "ts": 1000,
                "payload": {"gateId": "g1", "choice": "allow_once"}
            }),
            json!({
                "type": "gate_resolved",
                "seq": 2,
                "ts": 2000,
                "payload": {"gateId": "g2", "choice": "allow_once", "choiceLabel": "仅本次放行"}
            }),
            json!({
                "type": "gate_resolved",
                "seq": 3,
                "ts": 3000,
                "payload": {"gateId": "g3", "choice": "allow_for_task"}
            }),
            json!({
                "type": "gate_resolved",
                "seq": 4,
                "ts": 4000,
                "payload": {"gateId": "g4", "choice": "reject_once"}
            }),
            json!({
                "type": "gate_resolved",
                "seq": 5,
                "ts": 5000,
                "payload": {"gateId": "g5", "choice": "future_custom"}
            }),
        ];
        let items = build_timeline(&evs);
        assert_eq!(items.len(), 5);
        assert_eq!(items[0].text, "选择：批准一次");
        assert_eq!(items[1].text, "选择：仅本次放行");
        assert_eq!(items[2].text, "选择：本任务内同类自动允许");
        assert_eq!(items[3].text, "选择：拒绝");
        assert_eq!(items[4].text, "选择：future_custom");
    }

    #[test]
    fn incremental_append_pairs_tools_identically_to_full_build() {
        let batch1 = vec![
            json!({"type": "prompt_submitted", "seq": 1, "ts": 1000, "payload": {"text": "修复测试"}}),
            json!({"type": "tool_started", "seq": 2, "ts": 1100, "payload": {"id": "call_9", "toolName": "bash", "args": {"command": "cargo test"}}}),
        ];
        let batch2 = vec![
            json!({"type": "tool_finished", "seq": 3, "ts": 1200, "payload": {"id": "call_9", "toolName": "bash", "isError": false, "preview": "ok"}}),
            json!({"type": "agent_message", "seq": 4, "ts": 1300, "payload": {"text": "全部通过"}}),
        ];

        let mut full = batch1.clone();
        full.extend(batch2.clone());
        let expected = build_timeline(&full);

        let (mut inc_items, mut open_tools) = build_timeline_with_open_tools(&batch1);
        assert_eq!(inc_items.len(), 2);
        assert_eq!(inc_items[1].state, "running");

        append_timeline_events(&mut inc_items, &mut open_tools, &batch2, None);
        assert_eq!(inc_items, expected);
        assert!(open_tools.is_empty());
    }

    #[test]
    fn incremental_append_caps_at_120_and_preserves_open_tool_indices() {
        let mut items = Vec::new();
        let mut open_tools = HashMap::new();
        let mut evs: Vec<Value> = (1..=125)
            .map(|i| {
                json!({
                    "type": "agent_message",
                    "seq": i,
                    "ts": 1000 + i,
                    "payload": {"text": format!("msg-{i}")}
                })
            })
            .collect();
        evs.push(json!({
            "type": "tool_started",
            "seq": 126,
            "ts": 2000,
            "payload": {"id": "t_cap", "toolName": "bash", "args": {"command": "ls"}}
        }));
        append_timeline_events(&mut items, &mut open_tools, &evs, Some(120));
        assert_eq!(items.len(), 120);
        assert_eq!(items.last().unwrap().kind, "tool");
        assert_eq!(items.last().unwrap().state, "running");

        append_timeline_events(
            &mut items,
            &mut open_tools,
            &[json!({
                "type": "tool_finished",
                "seq": 127,
                "ts": 2100,
                "payload": {"id": "t_cap", "toolName": "bash", "isError": false, "preview": "ok"}
            })],
            Some(120),
        );
        assert_eq!(items.len(), 120);
        assert_eq!(items.last().unwrap().state, "done");
    }
}
