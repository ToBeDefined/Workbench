use crate::store::Store;
use crate::types::*;
use workstation_application::policy;

pub(crate) use workstation_application::supervisor_policy::floor_char_boundary;
pub(super) use workstation_application::supervisor_policy::{
    build_choices_from_acp, build_repair_prompt, char_prefix_bytes,
    contains_shell_control_or_subshell, extract_command_candidates, first_command_token,
    is_allow_choice, pick_acp_option, pick_omp_option, risk_severity, short6, truncate_json,
};

/// 读取任务快照；仓储错误视为缺失，供 UI gate 旁路快速失败。
pub(super) async fn get_task_opt(store: &Store, task_id: &str) -> Option<TaskRecord> {
    store.repos.tasks.get_task(task_id).await.ok().flatten()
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

pub(super) fn tracing_eprintln(msg: &str) {
    eprintln!("[workstation-supervisor] {}", msg);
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
