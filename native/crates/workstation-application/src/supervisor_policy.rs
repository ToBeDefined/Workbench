use serde_json::{Value, json};
use std::collections::HashSet;
use workstation_domain::model::truncate_chars;
use workstation_protocol::GateChoice;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SupervisorLifecycleError {
    InvalidState {
        reason: &'static str,
        message: String,
    },
}

pub fn pause_target_status(mode: &str) -> &'static str {
    pause_target_task_status(mode).as_str()
}

pub fn pause_target_task_status(mode: &str) -> workstation_domain::TaskStatus {
    if mode == "session" {
        workstation_domain::TaskStatus::Ready
    } else {
        workstation_domain::TaskStatus::Paused
    }
}

pub fn validate_pause_transition(
    task_id: &str,
    status: &str,
) -> Result<(), SupervisorLifecycleError> {
    if matches!(status, "done" | "failed" | "cancelled") {
        return Err(SupervisorLifecycleError::InvalidState {
            reason: "invalid_task_state",
            message: format!("task '{}' is '{}' and cannot be paused", task_id, status),
        });
    }
    Ok(())
}

pub fn validate_resume_transition(
    task_id: &str,
    status: &str,
) -> Result<(), SupervisorLifecycleError> {
    if status != "paused" {
        return Err(SupervisorLifecycleError::InvalidState {
            reason: "invalid_task_state",
            message: format!(
                "task '{}' is '{}' and cannot be resumed (must be paused)",
                task_id, status
            ),
        });
    }
    Ok(())
}

pub fn plan_retry_transition(
    task_id: &str,
    status: &str,
    attempt: i64,
    max_attempts: i64,
) -> Result<i64, SupervisorLifecycleError> {
    if !matches!(
        status,
        "failed" | "cancelled" | "stagnated" | "budget_exhausted"
    ) {
        return Err(SupervisorLifecycleError::InvalidState {
            reason: "invalid_task_state",
            message: format!(
                "task '{}' is '{}' and cannot be retried (must be failed, cancelled, stagnated, or budget_exhausted)",
                task_id, status
            ),
        });
    }
    let next_max_attempts = if attempt >= max_attempts {
        (attempt + 1).max(max_attempts + 1).clamp(1, 50)
    } else {
        max_attempts
    };
    Ok(next_max_attempts)
}

pub fn validate_archive_transition(
    task_id: &str,
    status: &str,
    turn_in_flight: bool,
) -> Result<(), SupervisorLifecycleError> {
    let is_active_status = matches!(
        status,
        "running" | "repairing" | "verifying" | "queued_lease" | "waiting_gate"
    );
    let is_terminal_status = matches!(
        status,
        "done" | "failed" | "cancelled" | "stagnated" | "budget_exhausted"
    );
    if is_active_status || (!is_terminal_status && turn_in_flight) {
        return Err(SupervisorLifecycleError::InvalidState {
            reason: "invalid_task_state",
            message: format!(
                "cannot archive active task '{}' in status '{}'; pause or cancel it first",
                task_id, status
            ),
        });
    }
    Ok(())
}

pub fn partition_steers(steers: Vec<(String, String)>) -> (Vec<String>, Vec<String>) {
    let (non_interrupt, interrupt_items): (Vec<_>, Vec<_>) = steers
        .into_iter()
        .partition(|(_, txt)| !txt.starts_with("__INTERRUPT__"));
    let interrupt_texts: Vec<String> = interrupt_items
        .into_iter()
        .map(|(_, txt)| txt.trim_start_matches("__INTERRUPT__").to_string())
        .collect();
    let normal_texts: Vec<String> = non_interrupt.into_iter().map(|(_, t)| t).collect();
    (interrupt_texts, normal_texts)
}

pub fn build_repair_prompt(goal: &str, evidence: &str) -> String {
    let evidence_short = truncate_chars(evidence, 4200);
    format!(
        "Core 独立验收未通过（你的自报不能替代独立验证结果）。请根据以下证据修复根因并重新验证。\n原始目标：{}\n\n独立验收证据：\n{}\n\n注意：遵守所有保护路径约束，禁止通过篡改/删除测试断言或降低验收脚本来通过测试。完成后简要说明根因与修复点。",
        truncate_chars(goal, 1500),
        evidence_short
    )
}

pub fn build_turn_prompt(
    objective: &str,
    next_prompt: &str,
    interrupt_texts: &[String],
    normal_texts: &[String],
    repair_evidence: Option<&str>,
) -> String {
    if !interrupt_texts.is_empty() {
        format!(
            "用户要求打断重来。请立即按以下最新指令调整实现（不要继续旧方向）：\n{}",
            interrupt_texts.join("\n")
        )
    } else if !normal_texts.is_empty() {
        if let Some(ev) = repair_evidence {
            format!(
                "用户插话指令（优先遵守）：\n{}\n\n当前仍有待通过的独立验收信息供参考：\n{}",
                normal_texts.join("\n\n"),
                truncate_chars(ev, 2000)
            )
        } else {
            normal_texts.join("\n\n")
        }
    } else if let Some(ev) = repair_evidence {
        build_repair_prompt(objective, ev)
    } else {
        next_prompt.to_string()
    }
}

pub fn is_plan_write_blocked(plan_mode: bool, plan_phase: Option<&str>) -> bool {
    plan_mode && matches!(plan_phase, Some("planning" | "awaiting_plan_approval"))
}

pub fn is_in_planning_phase(plan_mode: bool, plan_phase: Option<&str>) -> bool {
    plan_mode && plan_phase == Some("planning")
}

pub fn build_plan_mode_prompt(base_prompt: &str, revision_feedback: Option<&str>) -> String {
    let header = "[只读规划模式 / READ-ONLY PLAN MODE]\n\
当前任务处于只读方案规划阶段。在用户明确批准计划之前，Supervisor 会拒绝所有文件写入与变更类 Shell 命令。\n\
请只使用只读工具/命令调研代码库，产出清晰的分步实施计划（涉及模块、改动点、风险与验证方案），不要尝试修改工作区文件。";
    if let Some(fb) = revision_feedback.map(str::trim).filter(|s| !s.is_empty()) {
        format!(
            "{header}\n\n用户对上一版计划提出了以下修改意见，请据此重新审视并更新分步计划（仍保持只读，不修改文件）：\n{fb}\n\n原始任务目标：\n{}",
            truncate_chars(base_prompt, 4000)
        )
    } else {
        format!("{header}\n\n任务目标：\n{base_prompt}")
    }
}

pub fn build_plan_approved_prompt(objective: &str) -> String {
    format!(
        "用户已批准上述执行计划，只读写入限制现已解除。请按照已确认的计划开始实施代码改动并完成验证。\n\n原始任务目标：\n{}",
        truncate_chars(objective, 3000)
    )
}

pub fn is_stagnated(repeat_fail: i64, tree_same: bool) -> bool {
    repeat_fail >= 3 || (tree_same && repeat_fail >= 2)
}

pub fn compute_stagnation_retry_max_attempts(attempt: i64, max_attempts: i64) -> i64 {
    (max_attempts + 10).max(attempt + 5)
}

pub fn compute_budget_continue_max_attempts(attempt: i64) -> i64 {
    attempt + 5
}

pub fn parse_verify_commands_from_note(note: &str) -> Vec<String> {
    note.lines()
        .flat_map(|l| l.split(';'))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn resolve_switched_driver_kind(
    target_driver_kind: &str,
    resolved_cmd: Option<&str>,
    allow_custom_override: bool,
) -> String {
    let is_acp = target_driver_kind.starts_with("acp");
    if is_acp {
        if !allow_custom_override {
            "acp-v1".into()
        } else if target_driver_kind == "acp" || target_driver_kind == "acp-v1" {
            format!("acp:{}", resolved_cmd.unwrap_or("claude-code-acp"))
        } else {
            target_driver_kind.to_string()
        }
    } else {
        "omp-rpc".into()
    }
}

pub fn first_command_token(cmd: &str) -> String {
    let t = cmd.trim();
    if let Some(rest) = t.strip_prefix('"')
        && let Some(end) = rest.find('"')
    {
        return rest[..end].to_string();
    }
    if let Some(rest) = t.strip_prefix('\'')
        && let Some(end) = rest.find('\'')
    {
        return rest[..end].to_string();
    }
    t.split_whitespace().next().unwrap_or(t).to_string()
}

pub fn is_allow_choice(c: &str) -> bool {
    matches!(
        c.to_lowercase().as_str(),
        "allow_once" | "allow_session" | "allow_workspace" | "allow_always"
    )
}

pub fn risk_severity(r: &str) -> u8 {
    match r {
        "critical" => 4,
        "high" => 3,
        "medium" => 2,
        _ => 1,
    }
}

pub fn extract_command_candidates(explicit_cmd: &str, title: &str, summary: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |s: &str| {
        let t = s.trim();
        if !t.is_empty() && !out.iter().any(|x| x == t) {
            out.push(t.to_string());
        }
    };
    if !explicit_cmd.trim().is_empty() {
        push(explicit_cmd);
    }
    push(title);
    if !summary.trim().is_empty() {
        push(summary);
    }
    for src in [title, summary] {
        if let Some(pos) = src.find(": ") {
            let tail = src[pos + 2..].trim();
            if !tail.is_empty() {
                push(tail);
            }
        }
        let mut rest = src;
        while let Some(a) = rest.find('`') {
            let after = &rest[a + 1..];
            if let Some(b) = after.find('`') {
                push(&after[..b]);
                rest = &after[b + 1..];
            } else {
                break;
            }
        }
    }
    if out.is_empty() {
        out.push(title.to_string());
    }
    out
}

pub fn looks_allow(o: &str) -> bool {
    let l = o.to_lowercase();
    (l.contains("allow")
        || l.contains("approve")
        || l.contains("yes")
        || l.contains("允许")
        || l.contains("批准")
        || l == "y")
        && !looks_reject(o)
}

pub fn looks_reject(o: &str) -> bool {
    let l = o.to_lowercase();
    l.contains("reject")
        || l.contains("deny")
        || l == "no"
        || l.starts_with("no ")
        || l.contains("cancel")
        || l.contains("abort")
        || l.contains("拒绝")
        || l.contains("取消")
        || l.contains("never")
        || l.contains("不允许")
        || l.contains("不要")
}

pub fn classify_ui_dialog_is_permission(
    method: &str,
    approval_flag: Option<bool>,
    command: &str,
    options: &[String],
) -> bool {
    if approval_flag == Some(true) || method == "confirm" {
        true
    } else if approval_flag == Some(false) {
        false
    } else {
        method == "select"
            && (!command.is_empty() || options.iter().any(|o| looks_allow(o) || looks_reject(o)))
    }
}

pub fn build_omp_permission_choices(
    method: &str,
    risk_class: &str,
    can_allow_workspace: bool,
) -> Vec<GateChoice> {
    if matches!(risk_class, "high" | "critical") {
        return vec![
            GateChoice {
                id: "allow_once".into(),
                label: "仅批准本次".to_string(),
            },
            GateChoice {
                id: "reject_once".into(),
                label: "拒绝".to_string(),
            },
        ];
    }
    if method == "confirm" {
        let mut choices = vec![GateChoice {
            id: "allow_once".into(),
            label: "确认".to_string(),
        }];
        if can_allow_workspace {
            choices.push(GateChoice {
                id: "allow_workspace".into(),
                label: "当前工作区始终允许".to_string(),
            });
        }
        choices.push(GateChoice {
            id: "reject_once".into(),
            label: "取消".to_string(),
        });
        return choices;
    }
    let mut choices = vec![
        GateChoice {
            id: "allow_once".into(),
            label: "批准一次".to_string(),
        },
        GateChoice {
            id: "allow_session".into(),
            label: "本任务内允许同类低风险操作".to_string(),
        },
    ];
    if can_allow_workspace {
        choices.push(GateChoice {
            id: "allow_workspace".into(),
            label: "当前工作区始终允许".to_string(),
        });
    }
    choices.push(GateChoice {
        id: "reject_once".into(),
        label: "拒绝".to_string(),
    });
    choices
}

pub fn pick_omp_option(options: &[String], allow: bool) -> String {
    if allow {
        if let Some(o) = options.iter().find(|o| {
            looks_allow(o)
                && !o.to_lowercase().contains("always")
                && !o.to_lowercase().contains("session")
        }) {
            return o.clone();
        }
        if let Some(o) = options.iter().find(|o| looks_allow(o)) {
            return o.clone();
        }
        options.first().cloned().unwrap_or_else(|| "yes".into())
    } else {
        if let Some(o) = options.iter().find(|o| looks_reject(o)) {
            return o.clone();
        }
        options.last().cloned().unwrap_or_else(|| "no".into())
    }
}

pub fn pick_acp_option(options: &[Value], allow: bool) -> Option<String> {
    let mut fallback = None;
    for o in options {
        let oid = o.get("optionId").and_then(Value::as_str)?;
        let kind = o
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        let name = o.get("name").and_then(Value::as_str).unwrap_or("");
        let good = if allow {
            kind.contains("allow") || kind.contains("proceed") || looks_allow(name)
        } else {
            kind.contains("reject") || kind.contains("cancel") || looks_reject(name)
        };
        if good {
            if allow && kind.contains("always") {
                if fallback.is_none() {
                    fallback = Some(oid.to_string());
                }
                continue;
            }
            return Some(oid.to_string());
        }
    }
    fallback
}

pub fn build_choices_from_acp(options: &[Value]) -> (Vec<GateChoice>, Value) {
    if options.is_empty() {
        return (
            vec![
                GateChoice {
                    id: "allow_once".into(),
                    label: "批准".into(),
                },
                GateChoice {
                    id: "reject_once".into(),
                    label: "拒绝".into(),
                },
            ],
            json!({
                "allow_once": { "optionId": Value::Null, "kind": "allow_once", "isAllow": true },
                "reject_once": { "optionId": Value::Null, "kind": "reject_once", "isAllow": false },
            }),
        );
    }
    let mut out: Vec<GateChoice> = Vec::new();
    let mut map = serde_json::Map::new();
    let mut used: HashSet<String> = HashSet::new();
    for (i, o) in options.iter().enumerate() {
        let label = o
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("选项")
            .to_string();
        let kind = o
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        let is_allow =
            !(kind.contains("reject") || kind.contains("cancel") || looks_reject(&label))
                && (kind.contains("allow") || kind.contains("proceed") || looks_allow(&label));
        let base = if !is_allow {
            if kind.contains("reject") || kind.contains("cancel") || looks_reject(&label) {
                "reject_once".to_string()
            } else {
                format!("opt_{}", i)
            }
        } else if kind.contains("always") || kind.contains("session") {
            "allow_session".to_string()
        } else {
            "allow_once".to_string()
        };
        let mut id = base.clone();
        if used.contains(&id) {
            id = format!("{}_{}", base, i);
        }
        used.insert(id.clone());
        let oid = o.get("optionId").cloned().unwrap_or(Value::Null);
        map.insert(
            id.clone(),
            json!({ "optionId": oid, "kind": kind, "isAllow": is_allow }),
        );
        out.push(GateChoice { id, label });
    }
    (out, Value::Object(map))
}

pub fn contains_shell_control_or_subshell(cmd: &str) -> bool {
    if cmd.contains('\n') || cmd.contains('\r') {
        return true;
    }
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = cmd.chars().peekable();
    while let Some(c) = chars.next() {
        if in_single {
            if c == '\'' {
                in_single = false;
            }
            continue;
        }
        if in_double {
            if c == '\\' {
                let _ = chars.next();
                continue;
            }
            if c == '"' {
                in_double = false;
            } else if c == '`' || (c == '$' && chars.peek() == Some(&'(')) {
                return true;
            }
            continue;
        }
        match c {
            '\'' => in_single = true,
            '"' => in_double = true,
            '\\' => {
                let _ = chars.next();
            }
            ';' | '|' | '&' | '(' | ')' | '{' | '}' | '<' | '>' | '`' => return true,
            '$' if chars.peek() == Some(&'(') => return true,
            _ => {}
        }
    }
    in_single || in_double
}

pub fn truncate_json(v: &Value, max_chars: usize) -> Value {
    let s = serde_json::to_string(v).unwrap_or_default();
    if s.len() <= max_chars {
        return v.clone();
    }
    Value::String(truncate_chars(&s, max_chars))
}

pub fn short6(s: &str) -> String {
    let v: Vec<char> = s.chars().rev().take(6).collect();
    v.into_iter().rev().collect()
}

pub fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

pub fn char_prefix_bytes(s: &str, max_bytes: usize) -> &str {
    &s[..floor_char_boundary(s, max_bytes.min(s.len()))]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lifecycle_transition_guards_enforce_state_rules() {
        assert!(validate_pause_transition("t1", "running").is_ok());
        assert!(validate_pause_transition("t1", "done").is_err());
        assert!(validate_resume_transition("t1", "paused").is_ok());
        assert!(validate_resume_transition("t1", "running").is_err());
        assert_eq!(plan_retry_transition("t1", "failed", 3, 3).unwrap(), 4);
        assert_eq!(plan_retry_transition("t1", "stagnated", 1, 5).unwrap(), 5);
        assert!(plan_retry_transition("t1", "running", 1, 5).is_err());
        assert!(validate_archive_transition("t1", "done", false).is_ok());
        assert!(validate_archive_transition("t1", "running", false).is_err());
        assert!(validate_archive_transition("t1", "ready", true).is_err());
        assert!(validate_archive_transition("t1", "ready", false).is_ok());
        assert_eq!(pause_target_status("session"), "ready");
        assert_eq!(pause_target_status("autonomy"), "paused");
    }

    #[test]
    fn steer_partition_and_turn_prompt_precedence() {
        let (ints, norms) = partition_steers(vec![
            ("s1".into(), "normal steer".into()),
            ("s2".into(), "__INTERRUPT__stop and pivot".into()),
        ]);
        assert_eq!(ints, vec!["stop and pivot".to_string()]);
        assert_eq!(norms, vec!["normal steer".to_string()]);

        let p_int = build_turn_prompt("obj", "next", &ints, &norms, Some("ev"));
        assert!(p_int.contains("stop and pivot"));
        let p_norm = build_turn_prompt("obj", "next", &[], &norms, Some("ev"));
        assert!(p_norm.contains("normal steer"));
        assert!(p_norm.contains("ev"));
        let p_rep = build_turn_prompt("obj", "next", &[], &[], Some("ev"));
        assert!(p_rep.contains("obj") && p_rep.contains("ev"));
        assert_eq!(build_turn_prompt("obj", "next", &[], &[], None), "next");
    }

    #[test]
    fn stagnation_and_driver_switch_policies() {
        assert!(!is_stagnated(1, true));
        assert!(is_stagnated(2, true));
        assert!(!is_stagnated(2, false));
        assert!(is_stagnated(3, false));
        assert_eq!(
            resolve_switched_driver_kind("acp", Some("custom-acp"), false),
            "acp-v1"
        );
        assert_eq!(
            resolve_switched_driver_kind("acp", Some("custom-acp"), true),
            "acp:custom-acp"
        );
        assert_eq!(
            resolve_switched_driver_kind("omp-rpc", None, false),
            "omp-rpc"
        );
    }

    #[test]
    fn acp_and_omp_option_selection_and_shell_control_detection() {
        let opts = vec![
            json!({ "optionId": "always", "kind": "allow_always", "name": "Always allow" }),
            json!({ "optionId": "once", "kind": "allow_once", "name": "Allow once" }),
            json!({ "optionId": "deny", "kind": "reject_once", "name": "Deny" }),
        ];
        assert_eq!(pick_acp_option(&opts, true).as_deref(), Some("once"));
        assert_eq!(pick_acp_option(&opts, false).as_deref(), Some("deny"));
        let (choices, _) = build_choices_from_acp(&opts);
        assert_eq!(choices.len(), 3);

        assert!(contains_shell_control_or_subshell("echo a && echo b"));
        assert!(contains_shell_control_or_subshell("echo $(id)"));
        assert!(!contains_shell_control_or_subshell("cargo test --lib"));
        assert_eq!(
            first_command_token("\"/usr/local/bin/omp\" --rpc"),
            "/usr/local/bin/omp"
        );
    }

    #[test]
    fn plan_mode_phase_guards_and_prompt_wrappers() {
        assert!(is_plan_write_blocked(true, Some("planning")));
        assert!(is_plan_write_blocked(true, Some("awaiting_plan_approval")));
        assert!(!is_plan_write_blocked(true, Some("implementing")));
        assert!(!is_plan_write_blocked(true, None));
        assert!(!is_plan_write_blocked(false, Some("planning")));

        assert!(is_in_planning_phase(true, Some("planning")));
        assert!(!is_in_planning_phase(true, Some("awaiting_plan_approval")));
        assert!(!is_in_planning_phase(true, Some("implementing")));
        assert!(!is_in_planning_phase(false, Some("planning")));

        let initial = build_plan_mode_prompt("Refactor auth middleware", None);
        assert!(initial.contains("READ-ONLY PLAN MODE"));
        assert!(initial.contains("Refactor auth middleware"));

        let revised = build_plan_mode_prompt(
            "Refactor auth middleware",
            Some("Keep backward compatibility with legacy JWTs"),
        );
        assert!(revised.contains("READ-ONLY PLAN MODE"));
        assert!(revised.contains("Keep backward compatibility with legacy JWTs"));
        assert!(revised.contains("Refactor auth middleware"));

        let approved = build_plan_approved_prompt("Refactor auth middleware");
        assert!(approved.contains("只读写入限制现已解除"));
        assert!(approved.contains("Refactor auth middleware"));
    }
}
