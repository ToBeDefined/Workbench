use crate::driver_policy::{
    DriverPolicyError, is_allowlisted_driver_kind, validate_relative_subpath,
};
use crate::error::AppError;
use crate::policy::ActorContext;
use workstation_domain::{
    FieldPatch, GraphOp, MobileVerifySpec, NodePatch, WorkflowNodeSpec, WorkflowSpec,
};
use workstation_protocol::WorkflowMutateRequest;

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

pub fn event_visible_to_flags(kind: &str, include_gates: bool, include_evidence: bool) -> bool {
    match kind {
        "gate_opened" | "gate_resolved" | "gate_cancelled" | "workflow_approval_requested" => {
            include_gates
        }
        "mobile_verify_completed" => include_evidence,
        _ => true,
    }
}

fn map_driver_policy_error(err: DriverPolicyError) -> AppError {
    match err {
        DriverPolicyError::Invalid(msg) => AppError::invalid(msg),
        DriverPolicyError::Forbidden { reason, message } => {
            AppError::forbidden_with_reason(message, reason)
        }
    }
}

pub fn reject_remote_driver_overrides(
    actor: &ActorContext,
    driver_kind: Option<&str>,
    driver_command: Option<&str>,
) -> Result<(), AppError> {
    if actor.is_local_full() {
        return Ok(());
    }
    if driver_command
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
    {
        return Err(AppError::forbidden_with_reason(
            "custom driverCommand is not allowed on remote sessions (requires local UDS auth.full)",
            "local_only",
        ));
    }
    if let Some(dk) = driver_kind.map(str::trim).filter(|s| !s.is_empty())
        && !is_allowlisted_driver_kind(dk)
    {
        return Err(AppError::forbidden_with_reason(
            format!(
                "custom driverKind '{}' is not allowed on remote sessions (requires local UDS auth.full)",
                dk
            ),
            "local_only",
        ));
    }
    Ok(())
}

pub fn reject_remote_mobile_build_override(
    actor: &ActorContext,
    spec: &MobileVerifySpec,
) -> Result<(), AppError> {
    if actor.is_local_full() {
        return Ok(());
    }
    if spec
        .build_command
        .as_deref()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
    {
        return Err(AppError::forbidden_with_reason(
            "custom mobile.buildCommand is not allowed on remote sessions (requires local UDS auth.full)",
            "local_only",
        ));
    }
    if let Some(ws) = spec.workspace.as_deref() {
        validate_relative_subpath(ws, "mobile.workspace").map_err(map_driver_policy_error)?;
    }
    if let Some(pr) = spec.project.as_deref() {
        validate_relative_subpath(pr, "mobile.project").map_err(map_driver_policy_error)?;
    }
    if let Some(app_path) = spec.app_path.as_deref() {
        validate_relative_subpath(app_path, "mobile.appPath").map_err(map_driver_policy_error)?;
    }
    if let Some(apk_path) = spec.apk_path.as_deref() {
        validate_relative_subpath(apk_path, "mobile.apkPath").map_err(map_driver_policy_error)?;
    }
    Ok(())
}

pub fn reject_remote_workflow_node_overrides(
    actor: &ActorContext,
    node: &WorkflowNodeSpec,
) -> Result<(), AppError> {
    if actor.is_local_full() {
        return Ok(());
    }
    if let Some(cwd) = node.cwd.as_deref() {
        validate_relative_subpath(cwd, "workflow node cwd").map_err(map_driver_policy_error)?;
    }
    if let Some(dk) = node
        .driver_kind
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && !is_allowlisted_driver_kind(dk)
    {
        return Err(AppError::forbidden_with_reason(
            format!(
                "custom workflow node driverKind '{}' is not allowed on remote sessions (requires local UDS auth.full)",
                dk
            ),
            "local_only",
        ));
    }
    if node
        .command
        .as_deref()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
    {
        return Err(AppError::forbidden_with_reason(
            "custom workflow command node overrides are not allowed on remote sessions (requires local UDS auth.full)",
            "local_only",
        ));
    }
    if !node.verify_commands.is_empty() {
        return Err(AppError::forbidden_with_reason(
            "custom workflow node verifyCommands are not allowed on remote sessions (requires local UDS auth.full)",
            "local_only",
        ));
    }
    if let Some(ms) = node.mobile.as_ref() {
        reject_remote_mobile_build_override(actor, ms)?;
    }
    Ok(())
}

pub fn reject_remote_workflow_spec_overrides(
    actor: &ActorContext,
    spec: &WorkflowSpec,
) -> Result<(), AppError> {
    if actor.is_local_full() {
        return Ok(());
    }
    for node in &spec.nodes {
        reject_remote_workflow_node_overrides(actor, node)?;
    }
    Ok(())
}

pub fn reject_remote_workflow_mutate_overrides(
    actor: &ActorContext,
    req: &WorkflowMutateRequest,
) -> Result<(), AppError> {
    if actor.is_local_full() {
        return Ok(());
    }
    for op in &req.ops {
        match op {
            GraphOp::AddNode { node, .. } => {
                reject_remote_workflow_node_overrides(actor, node)?;
            }
            GraphOp::UpdateNode { patch, .. } => {
                let node_patch: NodePatch = serde_json::from_value(patch.clone())
                    .map_err(|e| AppError::invalid(format!("updateNode.patch 格式错误: {}", e)))?;
                if let Some(cwd) = node_patch.cwd.as_deref() {
                    validate_relative_subpath(cwd, "workflow node cwd")
                        .map_err(map_driver_policy_error)?;
                }
                if node_patch
                    .command
                    .as_deref()
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(false)
                {
                    return Err(AppError::forbidden_with_reason(
                        "custom workflow command node overrides are not allowed on remote sessions (requires local UDS auth.full)",
                        "local_only",
                    ));
                }
                if node_patch
                    .verify_commands
                    .as_ref()
                    .map(|a| !a.is_empty())
                    .unwrap_or(false)
                {
                    return Err(AppError::forbidden_with_reason(
                        "custom workflow node verifyCommands are not allowed on remote sessions (requires local UDS auth.full)",
                        "local_only",
                    ));
                }
                if let Some(dk) = node_patch
                    .driver_kind
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    && !is_allowlisted_driver_kind(dk)
                {
                    return Err(AppError::forbidden_with_reason(
                        format!(
                            "custom workflow node driverKind '{}' is not allowed on remote sessions (requires local UDS auth.full)",
                            dk
                        ),
                        "local_only",
                    ));
                }
                if let Some(FieldPatch::Set { value: ms }) = node_patch.mobile.as_ref() {
                    reject_remote_mobile_build_override(actor, ms)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

pub fn reject_remote_pool_reset_cmd(
    actor: &ActorContext,
    reset_cmd: Option<&str>,
) -> Result<(), AppError> {
    if actor.is_local_full() {
        return Ok(());
    }
    if reset_cmd.map(|s| !s.trim().is_empty()).unwrap_or(false) {
        return Err(AppError::forbidden_with_reason(
            "custom pool resetCmd is not allowed on remote sessions (requires local UDS auth.full)",
            "local_only",
        ));
    }
    Ok(())
}

pub fn reject_remote_mcp_stdio(
    actor: &ActorContext,
    transport: &str,
    command: Option<&str>,
) -> Result<(), AppError> {
    if actor.is_local_full() {
        return Ok(());
    }
    let is_stdio = transport.trim().eq_ignore_ascii_case("stdio")
        || command.map(|s| !s.trim().is_empty()).unwrap_or(false);
    if is_stdio {
        return Err(AppError::forbidden_with_reason(
            "stdio MCP server configuration is not allowed on remote sessions (requires local UDS auth.full)",
            "local_only",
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
