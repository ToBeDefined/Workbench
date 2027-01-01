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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setting_allowlists_and_git_trust_local_only_work() {
        assert!(is_readable_setting_key("gitlab.baseUrl"));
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
}
