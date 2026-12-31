use crate::policy;
use crate::types::*;
use serde_json::{Value, json};

pub(super) fn first_command_token(cmd: &str) -> String {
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

pub(super) fn executable_available(exe: &str) -> bool {
    if exe.trim().is_empty() {
        return false;
    }
    let p = std::path::Path::new(exe);
    if exe.contains('/') {
        return p.is_file();
    }
    if let Ok(path_env) = std::env::var("PATH") {
        for dir in path_env.split(':').filter(|s| !s.is_empty()) {
            if std::path::Path::new(dir).join(exe).is_file() {
                return true;
            }
        }
    }
    false
}

pub(super) fn is_allow_choice(c: &str) -> bool {
    matches!(
        c.to_lowercase().as_str(),
        "allow_once" | "allow_session" | "allow_workspace" | "allow_always"
    )
}

pub(super) fn risk_severity(r: &str) -> u8 {
    match r {
        "critical" => 4,
        "high" => 3,
        "medium" => 2,
        _ => 1,
    }
}

pub(super) fn extract_command_candidates(
    explicit_cmd: &str,
    title: &str,
    summary: &str,
) -> Vec<String> {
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
        // Extract backtick-quoted command snippets (common in approval titles)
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

pub(super) fn worst_policy_decision_with_rules(
    explicit_cmd: &str,
    title: &str,
    summary: &str,
    cwd: &str,
    prof: &str,
    rules: &[PolicyRuleRecord],
) -> (policy::PolicyDecision, String, bool) {
    let cands = extract_command_candidates(explicit_cmd, title, summary);
    let mut best: Option<(policy::PolicyDecision, String, bool, (u8, u8))> = None;
    let mut explicit_matched: Option<(policy::PolicyDecision, String, u8)> = None;
    let mut max_risk_sev = 0u8;
    let trimmed_explicit = explicit_cmd.trim();

    for c in cands {
        let (d, _, matched) = policy::evaluate_shell_with_rules(&c, cwd, prof, rules);
        let sev = risk_severity(&d.risk_class);
        if sev > max_risk_sev {
            max_risk_sev = sev;
        }
        if !trimmed_explicit.is_empty()
            && c == trimmed_explicit
            && matched
            && d.allowed_without_gate
        {
            explicit_matched = Some((d.clone(), c.clone(), sev));
        }
        let score = (sev, if !d.allowed_without_gate { 1u8 } else { 0u8 });
        if best.as_ref().map(|(_, _, _, s)| score > *s).unwrap_or(true) {
            best = Some((d, c, matched, score));
        }
    }

    // If the explicit command cleanly matched a persistent allowlist rule and no other
    // candidate (title/summary) carries a higher risk severity, honor the rule match
    // rather than letting prose titles (e.g. "Allow running command") defeat it.
    if let Some((d, c, sev)) = explicit_matched
        && max_risk_sev <= sev
        && sev < risk_severity("high")
    {
        return (d, c, true);
    }

    let (d, c, matched, _) = best.unwrap();
    (d, c, matched)
}

pub(super) fn looks_allow(o: &str) -> bool {
    let l = o.to_lowercase();
    (l.contains("allow")
        || l.contains("approve")
        || l.contains("yes")
        || l.contains("允许")
        || l.contains("批准")
        || l == "y")
        && !looks_reject(o)
}

pub(super) fn looks_reject(o: &str) -> bool {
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

pub(super) fn pick_omp_option(options: &[String], allow: bool) -> String {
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

pub(super) fn pick_acp_option(options: &[Value], allow: bool) -> Option<String> {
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

pub(super) fn build_choices_from_acp(options: &[Value]) -> (Vec<GateChoice>, Value) {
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
    let mut used: std::collections::HashSet<String> = std::collections::HashSet::new();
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
        let is_allow = if kind.contains("reject") || kind.contains("cancel") || looks_reject(&label)
        {
            false
        } else if kind.contains("allow") || kind.contains("proceed") || looks_allow(&label) {
            true
        } else {
            // Unknown option kind/label: never silently treated as allow; map to explicit optionId but require explicit click
            false
        };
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

fn contains_shell_control_or_subshell(cmd: &str) -> bool {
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

pub(super) fn command_sig(cmd: &str, title: &str) -> Option<String> {
    let trimmed_cmd = cmd.trim();
    if trimmed_cmd.is_empty() {
        let trimmed_title = title.trim();
        if trimmed_title.is_empty() {
            return None;
        }
        return Some(format!("title:{}", sha256_hex(trimmed_title.as_bytes())));
    }
    if contains_shell_control_or_subshell(trimmed_cmd) {
        return None;
    }
    let analysis = workstation_cmd_guard::analyze(trimmed_cmd);
    if !analysis.parse_ok
        || analysis.invocations.len() != 1
        || !analysis.redirect_targets.is_empty()
        || analysis
            .control_operators
            .as_ref()
            .is_some_and(|ops| !ops.is_empty())
        || analysis.risk_signals.iter().any(|s| {
            matches!(
                s.as_str(),
                "compound_command"
                    | "background_job"
                    | "pipe_to_shell"
                    | "command_substitution"
                    | "process_substitution"
                    | "variable_expansion"
                    | "write_redirect"
                    | "eval_usage"
                    | "shell_dash_c"
                    | "nested_shell_script"
                    | "dynamic_program_name"
                    | "complexity_limit_exceeded"
                    | "env_assignment_prefix"
            )
        })
    {
        return None;
    }
    let inv = &analysis.invocations[0];
    if inv.argv.is_empty() {
        return None;
    }
    let canonical = serde_json::to_vec(&inv.argv).ok()?;
    Some(format!("cmd:{}", sha256_hex(&canonical)))
}

pub(super) fn build_repair_prompt(goal: &str, evidence: &str) -> String {
    let evidence_short = truncate_chars(evidence, 4200);
    format!(
        "Core 独立验收未通过（你的自报不能替代独立验证结果）。请根据以下证据修复根因并重新验证。\n原始目标：{}\n\n独立验收证据：\n{}\n\n注意：遵守所有保护路径约束，禁止通过篡改/删除测试断言或降低验收脚本来通过测试。完成后简要说明根因与修复点。",
        truncate_chars(goal, 1500),
        evidence_short
    )
}

pub(super) fn truncate_json(v: &Value, max_chars: usize) -> Value {
    let s = serde_json::to_string(v).unwrap_or_default();
    if s.len() <= max_chars {
        return v.clone();
    }
    Value::String(truncate_chars(&s, max_chars))
}

pub(super) fn short6(s: &str) -> String {
    let v: Vec<char> = s.chars().rev().take(6).collect();
    v.into_iter().rev().collect()
}

pub(super) fn tracing_eprintln(msg: &str) {
    eprintln!("[workstation-supervisor] {}", msg);
}

pub(super) fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

pub(super) fn char_prefix_bytes(s: &str, max_bytes: usize) -> &str {
    &s[..floor_char_boundary(s, max_bytes.min(s.len()))]
}

#[cfg(test)]
mod utf8_boundary_tests {
    use super::{char_prefix_bytes, floor_char_boundary};

    #[test]
    fn multibyte_chinese_prefix_and_drain_never_panic() {
        let text = "已完成首轮实现：独立验证未通过，开始自修复";
        let p = char_prefix_bytes(text, 80);
        assert!(text.starts_with(p));
        assert!(p.len() <= 80);
        let mut buf = text.to_string();
        while buf.len() <= 32 * 1024 {
            buf.push_str(text);
        }
        let keep = floor_char_boundary(&buf, buf.len() - 32 * 1024);
        buf.drain(..keep);
        assert!(buf.len() >= 32 * 1024 && buf.len() <= 32 * 1024 + 4);
        assert!(std::str::from_utf8(buf.as_bytes()).is_ok());
    }
}

#[cfg(test)]
mod command_sig_tests {
    use super::command_sig;

    #[test]
    fn single_simple_command_normalizes_whitespace_and_distinguishes_args() {
        let s1 = command_sig("rm temp.log", "Allow").expect("simple rm should be cacheable");
        let s2 = command_sig("  rm   temp.log  ", "Allow").expect("extra whitespace normalizes");
        let s3 = command_sig("rm other.log", "Allow").expect("different arg should be cacheable");
        let s4 = command_sig("rm temp.log extra.log", "Allow")
            .expect("extra arg should produce distinct signature");
        assert_eq!(s1, s2);
        assert_ne!(s1, s3);
        assert_ne!(s1, s4);
    }

    #[test]
    fn rejects_chaining_pipes_redirects_subshells_substitutions_and_bad_syntax() {
        for cmd in [
            "rm temp.log && echo WB_AUDIT_MARKER",
            "rm temp.log || echo fallback",
            "rm temp.log; echo done",
            "rm temp.log | cat",
            "rm temp.log &",
            "(rm temp.log)",
            "{ rm temp.log; }",
            "rm temp.log > out.txt",
            "rm $(echo temp.log)",
            "rm `echo temp.log`",
            "rm \"$(id)\"",
            "rm $TARGET",
            "FOO=1 rm temp.log",
            "rm temp.log\necho pwn",
            "rm 'unterminated",
        ] {
            assert_eq!(
                command_sig(cmd, "Allow"),
                None,
                "compound/unsafe command '{cmd}' must not be session-cacheable"
            );
        }
    }

    #[test]
    fn empty_command_hashes_full_title_not_two_tokens() {
        let t1 = command_sig("", "run tool alpha").expect("non-empty title fallback");
        let t2 = command_sig("", "run tool beta").expect("non-empty title fallback");
        let t3 = command_sig("   ", "  run tool alpha  ").expect("trimmed title matches");
        assert_eq!(t1, t3);
        assert_ne!(t1, t2);
        assert_eq!(command_sig("", "   "), None);
    }
}
