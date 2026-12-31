use serde_json::{json, Value};
use workstation_cmd_guard::ShellAnalysis;

#[derive(Debug, Clone, PartialEq)]
pub struct PolicyDecision {
    pub allowed_without_gate: bool,
    pub risk_class: String,
    pub reason: String,
    pub action_digest: String,
}

pub fn autonomy_rank(profile: &str) -> u8 {
    match profile {
        "A1" => 1,
        "A2" => 2,
        "A3" => 3,
        "A4" => 4,
        _ => 2,
    }
}

pub fn evaluate_shell_with_analysis(command: &str, cwd: &str, autonomy_profile: &str) -> (PolicyDecision, ShellAnalysis) {
    let analysis = workstation_cmd_guard::analyze(command);
    let action = json!({ "kind": "shell", "command": command, "cwd": cwd });
    let decision = classify_analysis(command, cwd, autonomy_profile, &analysis, action);
    (decision, analysis)
}

pub fn evaluate_shell(command: &str, cwd: &str, autonomy_profile: &str) -> PolicyDecision {
    evaluate_shell_with_analysis(command, cwd, autonomy_profile).0
}

pub fn classify_analysis(
    _command: &str,
    _cwd: &str,
    autonomy_profile: &str,
    analysis: &ShellAnalysis,
    action: Value,
) -> PolicyDecision {
    let mut risk = "low";
    let mut required_rank: u8 = 2;
    let mut reason = "常规本地命令".to_string();

    if !analysis.parse_ok {
        let hard_parse_err = analysis
            .reason
            .as_deref()
            .map(|r| r.contains("syntax error") || r.contains("failed to parse") || r.contains("empty command") || r.contains("complexity limit"))
            .unwrap_or(false);
        if hard_parse_err {
            risk = "high";
            required_rank = 4;
            reason = format!(
                "命令语法无法安全解析，默认拒绝执行: {}",
                analysis.reason.as_deref().unwrap_or("parse failed")
            );
        } else {
            risk = "medium";
            required_rank = 3;
            reason = "命令语法解析不完整，需人工确认".into();
        }
    }

    for sig in &analysis.risk_signals {
        let s = sig.as_str();
        if s.contains("rm_rf") || s.contains("recursive_force") || s.contains("sudo") || s.contains("mkfs") || s.contains("diskutil") {
            risk = "critical";
            required_rank = 5;
            reason = format!("高危破坏性命令信号: {}", sig);
        } else if s.contains("force_push") || s.contains("git_push_force") || s.contains("reset_hard") || s == "git_reset" {
            if risk != "critical" {
                risk = "high";
                required_rank = required_rank.max(4);
                reason = format!("高风险 git 操作信号: {}", sig);
            }
        } else if matches!(s, "pipe_to_shell" | "eval_usage" | "process_substitution" | "dynamic_program_name" | "complexity_limit_exceeded") {
            if risk != "critical" {
                risk = "high";
                required_rank = required_rank.max(4);
                reason = format!("高风险 Shell 执行信号: {}", sig);
            }
        } else if risk != "critical" {
            if required_rank < 3 {
                required_rank = 3;
                risk = "medium";
            }
            if reason == "常规本地命令" {
                reason = format!("命令风险信号: {}", sig);
            }
        }
    }

    for (idx, prog) in analysis.invocations.iter().enumerate() {
        let sub = prog.subcommand.as_deref().unwrap_or("");
        if prog.program == "git" {
            if sub == "push" {
                let args = &prog.argv;
                let force = args.iter().any(|a| a == "--force" || a == "-f" || a.starts_with("--force-with-lease"));
                if force {
                    risk = "high";
                    required_rank = required_rank.max(4);
                    reason = "git force push 需要人工裁决".into();
                } else {
                    risk = "high";
                    required_rank = required_rank.max(4);
                    reason = "推送到远端仓库属于外部可见动作，需要人工裁决".into();
                }
            } else if sub == "merge" || sub == "rebase" {
                risk = "medium";
                required_rank = required_rank.max(3);
            }
        } else if matches!(prog.program.as_str(), "curl" | "wget" | "gh" | "glab" | "npm" | "pnpm" | "yarn" | "brew" | "cargo" | "pip" | "pip3") {
            if prog.program == "gh" || prog.program == "glab" {
                if prog.argv.iter().any(|a| a == "merge" || a == "pr" && prog.argv.iter().any(|b| b == "merge")) {
                    risk = "critical";
                    required_rank = 5;
                    reason = "远端合并 MR 必须由人工执行，绝不自动合并".into();
                } else if risk != "critical" {
                    required_rank = required_rank.max(3);
                    risk = "medium";
                }
            } else if !analysis.network_urls.is_empty() && risk != "critical" {
                required_rank = required_rank.max(3);
                risk = "medium";
            }
            let _ = idx;
        } else if matches!(prog.program.as_str(), "rm" | "unlink" | "shred" | "chmod" | "chown") && risk != "critical" {
            if prog.program == "rm" {
                let has_r = prog.argv.iter().skip(1).any(|a| {
                    a == "-r" || a == "-R" || a == "--recursive"
                        || (a.starts_with('-') && !a.starts_with("--") && (a.contains('r') || a.contains('R')))
                });
                let has_f = prog.argv.iter().skip(1).any(|a| {
                    a == "-f" || a == "--force"
                        || (a.starts_with('-') && !a.starts_with("--") && a.contains('f'))
                });
                if has_r && has_f {
                    risk = "critical";
                    required_rank = 5;
                    reason = "高危破坏性命令: rm -rf 禁止自动执行".into();
                    continue;
                }
            }
            risk = "medium";
            required_rank = required_rank.max(3);
        }
    }

    if !analysis.redirect_targets.is_empty() && risk == "low" {
        risk = "medium";
        required_rank = required_rank.max(2);
    }
    if !analysis.network_urls.is_empty() && required_rank < 3 {
        required_rank = 3;
        risk = "medium";
    }

    let profile_rank = autonomy_rank(autonomy_profile);
    let allowed = required_rank <= profile_rank && risk != "critical";
    PolicyDecision {
        allowed_without_gate: allowed,
        risk_class: risk.to_string(),
        reason,
        action_digest: crate::types::action_digest(&action),
    }
}

pub fn gate_choices_for(risk_class: &str) -> Vec<crate::types::GateChoice> {
    use crate::types::GateChoice;
    match risk_class {
        "critical" | "high" => vec![
            GateChoice { id: "allow_once".into(), label: "仅批准本次".into() },
            GateChoice { id: "reject_once".into(), label: "拒绝".into() },
        ],
        _ => vec![
            GateChoice { id: "allow_once".into(), label: "批准一次".into() },
            GateChoice { id: "allow_session".into(), label: "本任务内允许同类操作".into() },
            GateChoice { id: "reject_once".into(), label: "拒绝".into() },
        ],
    }
}
