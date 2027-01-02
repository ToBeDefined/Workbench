#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyViolation {
    pub reason: Option<&'static str>,
    pub message: String,
}

impl PolicyViolation {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            reason: None,
            message: message.into(),
        }
    }

    pub fn with_reason(reason: &'static str, message: impl Into<String>) -> Self {
        Self {
            reason: Some(reason),
            message: message.into(),
        }
    }
}

pub fn is_readable_setting_key(k: &str) -> bool {
    matches!(
        k,
        "gitlab.baseUrl"
            | "gitlab.projectId"
            | "ui.defaultTab"
            | "workflow.maxParallel"
            | "git.allowHooks"
            | "git.allowCustomSshCommand"
            | "model.default"
            | "model.defaultReasoningEffort"
            | "model.ompDefault"
            | "model.acpDefault"
    )
}

pub fn is_writable_setting_key(k: &str) -> bool {
    matches!(
        k,
        "gitlab.projectId"
            | "ui.defaultTab"
            | "workflow.maxParallel"
            | "git.allowHooks"
            | "git.allowCustomSshCommand"
            | "model.default"
            | "model.defaultReasoningEffort"
            | "model.ompDefault"
            | "model.acpDefault"
    )
}

pub fn check_writable_setting_key(is_local_full: bool, k: &str) -> Result<(), PolicyViolation> {
    if !is_writable_setting_key(k) {
        return Err(PolicyViolation::new("setting key not in allowlist"));
    }
    if matches!(k, "git.allowHooks" | "git.allowCustomSshCommand") && !is_local_full {
        return Err(PolicyViolation::with_reason(
            "local_only",
            "git trust settings can only be changed on local UDS (auth.full)",
        ));
    }
    Ok(())
}

pub fn authorize_gate_resolution(
    is_local_full: bool,
    has_elevated_scope: bool,
    gate_kind: &str,
    risk_class: &str,
    choice: &str,
) -> Result<(), PolicyViolation> {
    if !is_local_full && gate_kind == "verify_required" && choice == "provide_and_retry" {
        return Err(PolicyViolation::with_reason(
            "local_only",
            "custom verifyCommands via verify_required gate are not allowed on remote sessions (requires local UDS auth.full)",
        ));
    }
    if !is_local_full && matches!(risk_class, "high" | "critical") && !has_elevated_scope {
        return Err(PolicyViolation::with_reason(
            "step_up_required",
            "high-risk remote gate requires step-up elevation (auth.stepUp)",
        ));
    }
    Ok(())
}

pub fn validate_gate_resolution_input(
    gate_kind: &str,
    choice: &str,
    note: Option<&str>,
    is_secret: Option<bool>,
    prefill: Option<&str>,
) -> Result<(), PolicyViolation> {
    if gate_kind == "input_request" && matches!(choice, "submit" | "allow_once" | "confirm") {
        let trimmed_note = note.map(str::trim).unwrap_or("");
        let has_non_secret_prefill =
            is_secret != Some(true) && prefill.is_some_and(|p| !p.trim().is_empty());
        if trimmed_note.is_empty() && !has_non_secret_prefill {
            let msg = if is_secret == Some(true) {
                "敏感输入不能为空，请在任务工作区填写后再提交"
            } else {
                "输入内容不能为空，请在任务工作区填写后再提交"
            };
            return Err(PolicyViolation::with_reason("empty_gate_input", msg));
        }
    }
    if gate_kind == "verify_required" && choice == "provide_and_retry" {
        let cmds = crate::supervisor_policy::parse_verify_commands_from_note(note.unwrap_or(""));
        if cmds.is_empty() {
            return Err(PolicyViolation::with_reason(
                "empty_verify_commands",
                "补充验收命令不能为空，请至少填写一条可执行命令后再重验",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setting_allowlists_and_git_trust_local_only_work() {
        assert!(is_readable_setting_key("gitlab.baseUrl"));
        assert!(is_readable_setting_key("model.default"));
        assert!(is_readable_setting_key("model.defaultReasoningEffort"));
        assert!(is_readable_setting_key("model.ompDefault"));
        assert!(is_readable_setting_key("model.acpDefault"));
        assert!(is_writable_setting_key("model.default"));
        assert!(is_writable_setting_key("model.defaultReasoningEffort"));
        assert!(is_writable_setting_key("model.ompDefault"));
        assert!(is_writable_setting_key("model.acpDefault"));
        assert!(!is_readable_setting_key("auth.secret"));
        assert!(is_writable_setting_key("ui.defaultTab"));
        assert!(!is_writable_setting_key("gitlab.baseUrl"));

        assert!(check_writable_setting_key(false, "ui.defaultTab").is_ok());
        assert!(check_writable_setting_key(true, "git.allowHooks").is_ok());
        let err = check_writable_setting_key(false, "git.allowHooks").unwrap_err();
        assert_eq!(err.reason, Some("local_only"));
    }

    #[test]
    fn gate_resolution_authorization_enforces_local_only_and_step_up() {
        assert!(
            authorize_gate_resolution(true, false, "verify_required", "high", "provide_and_retry")
                .is_ok()
        );
        let local_err =
            authorize_gate_resolution(false, true, "verify_required", "low", "provide_and_retry")
                .unwrap_err();
        assert_eq!(local_err.reason, Some("local_only"));

        let step_up_err =
            authorize_gate_resolution(false, false, "permission", "high", "approve").unwrap_err();
        assert_eq!(step_up_err.reason, Some("step_up_required"));

        assert!(
            authorize_gate_resolution(false, true, "permission", "critical", "approve").is_ok()
        );
        assert!(authorize_gate_resolution(false, false, "permission", "medium", "approve").is_ok());
    }

    #[test]
    fn gate_resolution_input_validation_rejects_empty_input_bearing_submits() {
        // Secret input_request rejects empty/whitespace note even if prefill is somehow present.
        let secret_err = validate_gate_resolution_input(
            "input_request",
            "submit",
            Some("   "),
            Some(true),
            Some("ignored-secret-prefill"),
        )
        .unwrap_err();
        assert_eq!(secret_err.reason, Some("empty_gate_input"));
        assert!(
            validate_gate_resolution_input(
                "input_request",
                "submit",
                Some("tok-123"),
                Some(true),
                None,
            )
            .is_ok()
        );

        // Non-secret input_request rejects empty note without prefill, allows non-empty prefill.
        for submit_choice in ["submit", "allow_once", "confirm"] {
            let err = validate_gate_resolution_input(
                "input_request",
                submit_choice,
                None,
                Some(false),
                None,
            )
            .unwrap_err();
            assert_eq!(err.reason, Some("empty_gate_input"));
        }
        assert!(
            validate_gate_resolution_input(
                "input_request",
                "submit",
                None,
                Some(false),
                Some("default-value"),
            )
            .is_ok()
        );
        assert!(
            validate_gate_resolution_input("input_request", "cancel", None, Some(true), None)
                .is_ok()
        );

        // verify_required provide_and_retry requires at least one non-empty command.
        let empty_cmd = validate_gate_resolution_input(
            "verify_required",
            "provide_and_retry",
            Some("  ;\n ; "),
            None,
            None,
        )
        .unwrap_err();
        assert_eq!(empty_cmd.reason, Some("empty_verify_commands"));
        assert!(
            validate_gate_resolution_input(
                "verify_required",
                "provide_and_retry",
                Some("cargo test"),
                None,
                None,
            )
            .is_ok()
        );
        assert!(
            validate_gate_resolution_input("verify_required", "abort", None, None, None).is_ok()
        );
        assert!(
            validate_gate_resolution_input(
                "verify_required",
                "accept_unverified",
                None,
                None,
                None,
            )
            .is_ok()
        );

        // Standard permission gates do not require a note.
        assert!(
            validate_gate_resolution_input("permission", "allow_once", None, None, None).is_ok()
        );
    }
}
