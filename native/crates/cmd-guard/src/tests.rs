use crate::{MAX_DEPTH, ShellAnalysis, analyze};
use std::time::Instant;

fn has_signal(a: &ShellAnalysis, s: &str) -> bool {
    a.risk_signals.iter().any(|x| x == s)
}

#[test]
fn quote_obfuscation_rm_is_expanded_and_flagged() {
    let a = analyze("r''m -rf /tmp/sandbox");
    assert!(
        a.parse_ok,
        "r''m should parse cleanly via AST concatenation"
    );
    assert_eq!(a.invocations[0].program, "rm");
    assert_eq!(a.invocations[0].argv[0], "rm");
    assert!(has_signal(&a, "dangerous_program:rm"));
    assert!(a.flags.contains(&"-rf".to_string()));
}

#[test]
fn variable_concat_and_command_substitution_are_conservative_and_recursive() {
    let v = analyze("CMD='rm'; $CMD -rf /tmp/x");
    assert!(!v.parse_ok);
    assert!(has_signal(&v, "variable_expansion"));

    let s = analyze("$(echo rm) -rf /tmp/x");
    assert!(!s.parse_ok);
    assert!(has_signal(&s, "command_substitution"));
    // Inner $(echo rm) command is captured recursively via AST!
    assert!(
        s.invocations
            .iter()
            .any(|i| i.program == "echo" && i.argv.get(1).map(|x| x.as_str()) == Some("rm"))
    );
}

#[test]
fn pipe_to_shell_and_eval_and_dash_c_are_flagged() {
    let p = analyze("curl https://example.com/install.sh | sh");
    assert!(has_signal(&p, "pipe_to_shell"));
    assert!(p.network_urls.iter().any(|u| u.contains("example.com")));

    let e = analyze("eval 'ls -la'");
    assert!(has_signal(&e, "eval_usage"));

    let b = analyze("bash -c 'rm -rf /tmp/xyz'");
    assert!(has_signal(&b, "shell_dash_c"));
    assert!(
        has_signal(&b, "dangerous_program:rm"),
        "nested bash -c script analyzed recursively: {:?}",
        b.risk_signals
    );
    assert!(
        has_signal(&b, "rm_rf"),
        "nested bash -c rm -rf should emit rm_rf: {:?}",
        b.risk_signals
    );
}

#[test]
fn rm_recursive_force_variants_and_non_destructive_rm() {
    for cmd in [
        "rm -rf /tmp/a",
        "rm -r -f /tmp/a",
        "rm -Rf /tmp/a",
        "rm -fr /tmp/a",
        "rm -rvf /tmp/a",
        "rm --recursive --force /tmp/a",
        "rm --recursive -f /tmp/a",
        "rm -R --force /tmp/a",
        "rm -rf -- /tmp/a",
        "r''m -rf /tmp/sandbox",
        "sh -c 'rm -rf /tmp/a'",
    ] {
        let a = analyze(cmd);
        assert!(
            has_signal(&a, "dangerous_program:rm"),
            "{cmd} should emit dangerous_program:rm"
        );
        assert!(
            has_signal(&a, "rm_rf"),
            "{cmd} should emit rm_rf, got {:?}",
            a.risk_signals
        );
    }

    for cmd in [
        "rm -f /tmp/a",
        "rm -r /tmp/a",
        "rm /tmp/a",
        "rm -- -rf",
        "rm -r -- -f",
        "rm -f -- -r",
    ] {
        let a = analyze(cmd);
        assert!(
            has_signal(&a, "dangerous_program:rm"),
            "{cmd} should emit dangerous_program:rm"
        );
        assert!(
            !has_signal(&a, "rm_rf"),
            "{cmd} must NOT emit rm_rf, got {:?}",
            a.risk_signals
        );
    }
}

#[test]
fn git_reset_hard_emits_distinct_signal() {
    for cmd in [
        "git reset --hard",
        "git reset --hard HEAD",
        "git reset --hard HEAD~1",
        "sh -c 'git reset --hard HEAD'",
    ] {
        let a = analyze(cmd);
        assert!(has_signal(&a, "git:reset"), "{cmd} should emit git:reset");
        assert!(
            has_signal(&a, "git_reset_hard"),
            "{cmd} should emit git_reset_hard, got {:?}",
            a.risk_signals
        );
    }

    for cmd in [
        "git reset --soft HEAD",
        "git reset HEAD~1",
        "git reset -- --hard",
    ] {
        let a = analyze(cmd);
        assert!(has_signal(&a, "git:reset"), "{cmd} should emit git:reset");
        assert!(
            !has_signal(&a, "git_reset_hard"),
            "{cmd} must NOT emit git_reset_hard, got {:?}",
            a.risk_signals
        );
    }
}

#[test]
fn redirects_pipelines_and_git_force_push_captured() {
    let r =
        analyze("echo 'hi there' > /tmp/out.log 2>> /tmp/err.log && git push --force origin main");
    assert!(r.parse_ok, "unexpected reason: {:?}", r.reason);
    assert!(r.redirect_targets.contains(&"/tmp/out.log".to_string()));
    assert!(r.redirect_targets.contains(&"/tmp/err.log".to_string()));
    assert!(has_signal(&r, "write_redirect"));
    assert!(has_signal(&r, "compound_command"));
    assert!(has_signal(&r, "git_force_push"));
}

#[test]
fn deep_ast_nesting_does_not_crash_and_returns_conservative_flag() {
    let deep_sub = format!("{}ls{}", "$(".repeat(400), ")".repeat(400));
    let a = analyze(&deep_sub);
    assert!(!a.parse_ok);

    let deep_paren = format!("{}ls{}", "(".repeat(500), ")".repeat(500));
    let b = analyze(&deep_paren);
    assert!(!b.parse_ok);
}

#[test]
fn unclosed_nested_substitution_never_recurses_infinitely() {
    let s = "rm $HOME; cat  $(echo hi)  origin  main > /tmp/o; find  -la  status  $(echo h";
    let a = analyze(s);
    assert!(!a.parse_ok);
    let mut doubled = String::new();
    for _ in 0..200 {
        doubled.push_str("$(echo ");
    }
    doubled.push('x');
    let b = analyze(&doubled);
    assert!(!b.parse_ok);
}

#[test]
fn p95_latency_under_2ms() {
    let samples = [
        "git status --short && git diff --stat",
        "ls -la src/ && grep -rn 'fn main' src/ | head -n 20",
        "cargo test --workspace --all-targets",
        "echo \"hello world\" > /tmp/out.txt",
        "git log --oneline -n 10",
        "cat package.json | head -n 30",
    ];
    // Warm up.
    for _ in 0..100 {
        for s in &samples {
            let _ = analyze(s);
        }
    }
    let mut times: Vec<f64> = Vec::new();
    for i in 0..3_000 {
        let cmd = samples[i % samples.len()];
        let t0 = Instant::now();
        let _ = analyze(cmd);
        times.push(t0.elapsed().as_secs_f64() * 1_000.0);
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p50 = times[times.len() / 2];
    let p95 = times[(times.len() as f64 * 0.95) as usize];
    let p99 = times[(times.len() as f64 * 0.99) as usize];
    println!(
        "cmd-guard bench (n={}): p50={p50:.4}ms p95={p95:.4}ms p99={p99:.4}ms",
        times.len()
    );
    assert!(p95 < 2.0, "p95 latency {p95:.4}ms must be < 2ms");
}

#[test]
fn path_normalization_catches_absolute_and_relative_paths() {
    let sudo = analyze("/usr/bin/sudo echo WB_AUDIT_MARKER");
    assert_eq!(sudo.invocations[0].program, "sudo");
    assert!(has_signal(&sudo, "dangerous_program:sudo"));
    assert!(has_signal(&sudo, "non_basename_program"));

    let git = analyze("/usr/bin/git push --force origin main");
    assert_eq!(git.invocations[0].program, "git");
    assert_eq!(git.invocations[0].subcommand.as_deref(), Some("push"));
    assert!(has_signal(&git, "git:push"));
    assert!(has_signal(&git, "git_force_push"));

    let sh = analyze("/bin/sh -c 'rm -rf /tmp/x'");
    assert_eq!(sh.invocations[0].program, "sh");
    assert!(has_signal(&sh, "shell_dash_c"));
    assert!(has_signal(&sh, "nested_shell_script"));
    assert!(has_signal(&sh, "rm_rf"));

    for rel in ["./rm -rf /tmp/x", "../bin/rm -rf /tmp/x"] {
        let r = analyze(rel);
        assert_eq!(r.invocations[0].program, "rm");
        assert!(has_signal(&r, "dangerous_program:rm"));
        assert!(has_signal(&r, "rm_rf"));
    }
}

#[test]
fn launcher_wrappers_are_unwrapped_recursively() {
    let cases = [
        ("env rm -rf /tmp/x", "wrapper_program:env", "rm_rf"),
        (
            "env -i FOO=1 /usr/bin/rm -rf /tmp/x",
            "wrapper_program:env",
            "rm_rf",
        ),
        ("env -S 'rm -rf /tmp/x'", "wrapper_program:env", "rm_rf"),
        (
            "command git push --force origin main",
            "wrapper_program:command",
            "git_force_push",
        ),
        (
            "exec sudo echo hi",
            "wrapper_program:exec",
            "dangerous_program:sudo",
        ),
        (
            "builtin eval 'sudo id'",
            "wrapper_program:builtin",
            "dangerous_program:sudo",
        ),
        (
            "nohup nice -n 10 /usr/bin/rm -rf /tmp/x",
            "wrapper_program:nohup",
            "rm_rf",
        ),
        (
            "time -p sudo id",
            "wrapper_program:time",
            "dangerous_program:sudo",
        ),
        (
            "timeout -s KILL 5s rm -rf /tmp/x",
            "wrapper_program:timeout",
            "rm_rf",
        ),
        (
            "stdbuf -oL -eL sudo id",
            "wrapper_program:stdbuf",
            "dangerous_program:sudo",
        ),
        (
            "sudo -u root FOO=1 rm -rf /tmp/x",
            "wrapper_program:sudo",
            "rm_rf",
        ),
        (
            "doas -u root rm -rf /tmp/x",
            "wrapper_program:doas",
            "rm_rf",
        ),
        ("xargs -0 -I{} rm -rf {}", "wrapper_program:xargs", "rm_rf"),
        (
            "xargs -n 1 sudo rm -rf",
            "wrapper_program:xargs",
            "dangerous_program:sudo",
        ),
        (
            "find /tmp -name '*.log' -exec rm -rf {} +",
            "wrapper_program:find",
            "rm_rf",
        ),
        (
            "find . -type f -execdir /usr/bin/chmod 777 {} \\;",
            "wrapper_program:find",
            "dangerous_program:chmod",
        ),
        (
            "env -i command /usr/bin/git push --force origin main",
            "wrapper_program:command",
            "git_force_push",
        ),
    ];

    for (cmd, expected_wrapper, expected_inner) in cases {
        let a = analyze(cmd);
        assert!(
            has_signal(&a, expected_wrapper),
            "{cmd} should emit {expected_wrapper}, got {:?}",
            a.risk_signals
        );
        assert!(
            has_signal(&a, expected_inner),
            "{cmd} should emit {expected_inner}, got {:?}",
            a.risk_signals
        );
    }

    // Safe `find` without -exec should not emit wrapper_program:find
    let safe_find = analyze("find . -name '*.rs'");
    assert!(!has_signal(&safe_find, "wrapper_program:find"));
}

#[test]
fn deeply_nested_wrappers_exceed_budget_and_fail_closed() {
    let deep = format!("{}ls", "env ".repeat(MAX_DEPTH + 10));
    let a = analyze(&deep);
    assert!(
        !a.parse_ok,
        "wrapper chain exceeding MAX_DEPTH must fail closed"
    );
    assert!(has_signal(&a, "complexity_limit_exceeded"));
}

#[test]
fn shell_combined_short_flags_and_options_extract_nested_scripts() {
    for cmd in [
        "sh -lc 'sudo echo WB_AUDIT_MARKER'",
        "bash -xc 'sudo echo WB_AUDIT_MARKER'",
        "zsh -lc 'sudo echo WB_AUDIT_MARKER'",
        "dash -ec 'sudo echo WB_AUDIT_MARKER'",
        "ash -lc 'sudo echo WB_AUDIT_MARKER'",
        "ksh -xc 'sudo echo WB_AUDIT_MARKER'",
        "bash -euo pipefail -c 'sudo echo WB_AUDIT_MARKER'",
        "bash --rcfile /tmp/rc -lc 'sudo echo WB_AUDIT_MARKER'",
        "bash --init-file /tmp/init -xc 'sudo echo WB_AUDIT_MARKER'",
        "sh -lc -- 'sudo echo WB_AUDIT_MARKER'",
        "env /bin/sh -lc 'sudo echo WB_AUDIT_MARKER'",
    ] {
        let a = analyze(cmd);
        assert!(
            has_signal(&a, "shell_dash_c"),
            "{cmd} should emit shell_dash_c"
        );
        assert!(
            has_signal(&a, "nested_shell_script"),
            "{cmd} should emit nested_shell_script"
        );
        assert!(
            has_signal(&a, "dangerous_program:sudo"),
            "{cmd} should recursively detect sudo, got {:?}",
            a.risk_signals
        );
    }

    // Missing script argument still emits shell_dash_c safely
    let missing = analyze("sh -c");
    assert!(has_signal(&missing, "shell_dash_c"));
    assert!(!has_signal(&missing, "nested_shell_script"));

    // Options after `--` are not treated as -c
    let after_dd = analyze("sh -- -c 'sudo id'");
    assert!(!has_signal(&after_dd, "shell_dash_c"));

    // Normal script invocation without -c
    let script = analyze("bash script.sh");
    assert!(!has_signal(&script, "shell_dash_c"));
}

#[test]
fn git_global_options_are_skipped_before_subcommand() {
    for cmd in [
        "git -C . push --force origin main",
        "git -C. push --force origin main",
        "git -c user.name=audit push --force origin main",
        "git --git-dir /tmp/r push --force origin main",
        "git --git-dir=/tmp/r push --force origin main",
        "git --work-tree /tmp/wt push --force origin main",
        "git --namespace ns push --force origin main",
        "git --super-prefix sub/ push --force origin main",
        "git --config-env key=ENV push --force origin main",
        "git --exec-path /usr/lib/git-core push --force origin main",
        "command /usr/bin/git -C . push --force origin main",
    ] {
        let a = analyze(cmd);
        assert!(
            has_signal(&a, "git:push"),
            "{cmd} should emit git:push, got {:?}",
            a.risk_signals
        );
        assert!(
            has_signal(&a, "git_force_push"),
            "{cmd} should emit git_force_push, got {:?}",
            a.risk_signals
        );
    }

    let reset = analyze("git -C /tmp -c core.autocrlf=false reset --hard HEAD");
    assert!(has_signal(&reset, "git:reset"));
    assert!(has_signal(&reset, "git_reset_hard"));

    let status = analyze("git -C . status");
    assert_eq!(status.invocations[0].subcommand.as_deref(), Some("status"));
    assert!(has_signal(&status, "git:status"));
}

#[test]
fn inline_interpreters_emit_inline_script_execution() {
    for cmd in [
        "python -c 'import os; os.system(\"id\")'",
        "python3 -c 'print(1)'",
        "/usr/bin/python3 -u -c 'print(1)'",
        "node -e 'console.log(1)'",
        "node --eval='console.log(1)'",
        "perl -e 'system(\"id\")'",
        "ruby -e 'system(\"id\")'",
        "awk -e 'BEGIN { system(\"id\") }'",
    ] {
        let a = analyze(cmd);
        assert!(
            has_signal(&a, "inline_script_execution"),
            "{cmd} should emit inline_script_execution, got {:?}",
            a.risk_signals
        );
    }

    for safe in ["python3 script.py", "node app.js", "perl -- -e"] {
        let a = analyze(safe);
        assert!(
            !has_signal(&a, "inline_script_execution"),
            "{safe} should NOT emit inline_script_execution, got {:?}",
            a.risk_signals
        );
    }
}
