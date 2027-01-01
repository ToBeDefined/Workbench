use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

pub const ALLOWED_ACP_BINARIES: &[&str] =
    &["claude-code-acp", "codex-acp", "gemini-acp", "omp-acp"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriverPolicyError {
    Invalid(String),
    Forbidden {
        reason: &'static str,
        message: String,
    },
}

pub fn is_allowlisted_driver_kind(kind: &str) -> bool {
    matches!(kind, "omp-rpc" | "acp-v1" | "acp")
}

pub fn validate_driver_binary_policy(
    driver_kind: &str,
    command: Option<&str>,
    server_default_omp: Option<&str>,
    allow_custom_binary: bool,
    extra_allowed_acp_bins: &[&str],
) -> Result<(), DriverPolicyError> {
    if let Some(raw) = command {
        if raw.contains('\0') {
            return Err(DriverPolicyError::Forbidden {
                reason: "driver_binary_not_allowed",
                message: "driver command contains null byte".to_string(),
            });
        }
        if raw.trim().is_empty() {
            return Err(DriverPolicyError::Invalid(
                "empty driver command".to_string(),
            ));
        }
    }
    if allow_custom_binary {
        return Ok(());
    }
    let is_acp = driver_kind.starts_with("acp");
    if !is_acp {
        if driver_kind != "omp-rpc" {
            return Err(DriverPolicyError::Forbidden {
                reason: "driver_kind_not_allowed",
                message: format!("driverKind '{}' is not in server allowlist", driver_kind),
            });
        }
        if let Some(cmd) = command.map(str::trim).filter(|s| !s.is_empty()) {
            let matches_server_default = server_default_omp
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|def| def == cmd)
                .unwrap_or(false);
            if !matches_server_default && cmd != "omp" {
                return Err(DriverPolicyError::Forbidden {
                    reason: "driver_binary_not_allowed",
                    message: format!(
                        "driver binary '{}' is not allowed for non-local sessions (requires auth.full)",
                        cmd
                    ),
                });
            }
        }
        return Ok(());
    }

    if !is_allowlisted_driver_kind(driver_kind) {
        return Err(DriverPolicyError::Forbidden {
            reason: "driver_kind_not_allowed",
            message: format!(
                "ACP driverKind '{}' is not in server allowlist (requires auth.full)",
                driver_kind
            ),
        });
    }

    if let Some(raw) = command.map(str::trim).filter(|s| !s.is_empty()) {
        let parts: Vec<&str> = raw.split_whitespace().collect();
        if parts.len() != 1 {
            return Err(DriverPolicyError::Forbidden {
                reason: "driver_binary_not_allowed",
                message:
                    "custom ACP driver arguments are not allowed for non-local sessions (requires auth.full)"
                        .to_string(),
            });
        }
        let prog = parts[0];
        let allowed_exact = extra_allowed_acp_bins
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .any(|a| a == prog);
        let allowed_builtin =
            !prog.contains('/') && !prog.contains('\\') && ALLOWED_ACP_BINARIES.contains(&prog);
        if !allowed_builtin && !allowed_exact {
            return Err(DriverPolicyError::Forbidden {
                reason: "driver_binary_not_allowed",
                message: format!(
                    "ACP driver binary '{}' is not in server allowlist (requires auth.full)",
                    prog
                ),
            });
        }
    }
    Ok(())
}

pub fn sanitize_driver_env<I, K, V>(
    base_vars: I,
    extra: &HashMap<String, String>,
) -> Vec<(String, String)>
where
    I: IntoIterator<Item = (K, V)>,
    K: Into<String>,
    V: Into<String>,
{
    let mut out = Vec::new();
    for (k, v) in base_vars {
        let k = k.into();
        if k.starts_with("PI_") || k.starts_with("OMP_") {
            continue;
        }
        out.push((k, v.into()));
    }
    out.push(("GIT_TERMINAL_PROMPT".into(), "0".into()));
    out.push(("GIT_PAGER".into(), "cat".into()));
    for (k, v) in extra {
        out.push((k.clone(), v.clone()));
    }
    out
}

pub fn has_sensitive_dir_component(p: &Path) -> bool {
    p.components().any(|c| {
        if let std::path::Component::Normal(os) = c {
            let s = os.to_string_lossy();
            matches!(
                s.as_ref(),
                ".git" | ".ssh" | ".gnupg" | ".aws" | ".kube" | ".docker"
            )
        } else {
            false
        }
    })
}

pub fn validate_relative_subpath(raw: &str, label: &str) -> Result<(), DriverPolicyError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let path = Path::new(trimmed);
    if path.is_absolute()
        || path.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        })
        || has_sensitive_dir_component(path)
    {
        return Err(DriverPolicyError::Forbidden {
            reason: "workspace_root_forbidden",
            message: format!(
                "{} '{}' must stay within the workspace root",
                label, trimmed
            ),
        });
    }
    Ok(())
}

pub fn extract_assistant_text(msg: &Value) -> (String, i64) {
    let mut out = String::new();
    match msg.get("content") {
        Some(Value::String(s)) => out.push_str(s),
        Some(Value::Array(arr)) => {
            for b in arr {
                if b.get("type").and_then(Value::as_str) == Some("text")
                    && let Some(t) = b.get("text").and_then(Value::as_str)
                {
                    out.push_str(t);
                }
            }
        }
        _ => {}
    }
    let usage = msg.get("usage").or_else(|| msg.get("usageTokens"));
    let tokens = usage
        .and_then(|u| u.get("totalTokens").or_else(|| u.get("total_tokens")))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    (out, tokens)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn allowlisted_driver_kind_and_binary_validation_enforce_policy() {
        assert!(is_allowlisted_driver_kind("omp-rpc"));
        assert!(is_allowlisted_driver_kind("acp-v1"));
        assert!(is_allowlisted_driver_kind("acp"));
        assert!(!is_allowlisted_driver_kind("custom"));

        assert!(validate_driver_binary_policy("omp-rpc", Some("omp"), None, false, &[]).is_ok());
        assert!(
            validate_driver_binary_policy(
                "omp-rpc",
                Some("/opt/omp"),
                Some("/opt/omp"),
                false,
                &[]
            )
            .is_ok()
        );
        assert!(matches!(
            validate_driver_binary_policy("omp-rpc", Some("/bin/sh"), None, false, &[]),
            Err(DriverPolicyError::Forbidden {
                reason: "driver_binary_not_allowed",
                ..
            })
        ));
        assert!(matches!(
            validate_driver_binary_policy("omp-rpc", Some("  "), None, true, &[]),
            Err(DriverPolicyError::Invalid(_))
        ));
        assert!(
            validate_driver_binary_policy("acp-v1", Some("codex-acp"), None, false, &[]).is_ok()
        );
        assert!(
            validate_driver_binary_policy("acp-v1", Some("my-acp"), None, false, &["my-acp"])
                .is_ok()
        );
        assert!(matches!(
            validate_driver_binary_policy("acp-v1", Some("codex-acp --flag"), None, false, &[]),
            Err(DriverPolicyError::Forbidden {
                reason: "driver_binary_not_allowed",
                ..
            })
        ));
    }

    #[test]
    fn sanitize_env_strips_pi_and_omp_and_sets_git_defaults() {
        let mut extra = HashMap::new();
        extra.insert("CUSTOM".to_string(), "1".to_string());
        let env = sanitize_driver_env(
            [
                ("PATH", "/usr/bin"),
                ("PI_SECRET", "drop"),
                ("OMP_TOKEN", "drop"),
            ],
            &extra,
        );
        assert!(env.iter().any(|(k, v)| k == "PATH" && v == "/usr/bin"));
        assert!(
            !env.iter()
                .any(|(k, _)| k == "PI_SECRET" || k == "OMP_TOKEN")
        );
        assert!(
            env.iter()
                .any(|(k, v)| k == "GIT_TERMINAL_PROMPT" && v == "0")
        );
        assert!(env.iter().any(|(k, v)| k == "GIT_PAGER" && v == "cat"));
        assert!(env.iter().any(|(k, v)| k == "CUSTOM" && v == "1"));
    }

    #[test]
    fn relative_subpath_and_sensitive_dir_checks_block_escapes() {
        assert!(validate_relative_subpath("", "cwd").is_ok());
        assert!(validate_relative_subpath("apps/ios", "cwd").is_ok());
        assert!(validate_relative_subpath("/etc/passwd", "cwd").is_err());
        assert!(validate_relative_subpath("../escape", "cwd").is_err());
        assert!(validate_relative_subpath("foo/.ssh/id_rsa", "cwd").is_err());
        assert!(has_sensitive_dir_component(Path::new("/repo/.git/config")));
        assert!(!has_sensitive_dir_component(Path::new("/repo/src/lib.rs")));
    }

    #[test]
    fn extract_assistant_text_handles_string_and_blocks_and_usage() {
        let (t1, tok1) = extract_assistant_text(&json!({
            "content": "hello",
            "usage": { "totalTokens": 42 }
        }));
        assert_eq!(t1, "hello");
        assert_eq!(tok1, 42);

        let (t2, tok2) = extract_assistant_text(&json!({
            "content": [
                { "type": "text", "text": "part1 " },
                { "type": "tool_use", "name": "bash" },
                { "type": "text", "text": "part2" }
            ],
            "usageTokens": { "total_tokens": 99 }
        }));
        assert_eq!(t2, "part1 part2");
        assert_eq!(tok2, 99);
    }
}
