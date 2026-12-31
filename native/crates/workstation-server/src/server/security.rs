use super::ConnAuth;
use crate::drivers;
use crate::types::{RpcError, RpcResult};
use serde_json::Value;

pub(super) fn is_readable_setting_key(k: &str) -> bool {
    matches!(
        k,
        "gitlab.baseUrl" | "gitlab.projectId" | "ui.defaultTab" | "workflow.maxParallel"
    )
}

pub(super) fn is_writable_setting_key(k: &str) -> bool {
    matches!(
        k,
        "gitlab.projectId" | "ui.defaultTab" | "workflow.maxParallel"
    )
}

pub(super) fn reject_remote_driver_overrides(
    auth: &ConnAuth,
    driver_kind: Option<&str>,
    driver_command: Option<&str>,
) -> RpcResult<()> {
    if auth.full {
        return Ok(());
    }
    if driver_command
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
    {
        return Err(RpcError::forbidden(
            "custom driverCommand is not allowed on remote sessions (requires local UDS auth.full)",
        )
        .with_reason("local_only"));
    }
    if let Some(dk) = driver_kind.map(str::trim).filter(|s| !s.is_empty())
        && !drivers::is_allowlisted_driver_kind(dk)
    {
        return Err(RpcError::forbidden(format!(
            "custom driverKind '{}' is not allowed on remote sessions (requires local UDS auth.full)",
            dk
        ))
        .with_reason("local_only"));
    }
    Ok(())
}

fn reject_remote_relative_subpath(raw: &str, label: &str) -> RpcResult<()> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let path = std::path::Path::new(trimmed);
    if path.is_absolute()
        || path.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        })
        || drivers::has_sensitive_dir_component(path)
    {
        return Err(RpcError::forbidden(format!(
            "{} '{}' must stay within the workspace root",
            label, trimmed
        ))
        .with_reason("workspace_root_forbidden"));
    }
    Ok(())
}

pub(super) fn reject_remote_mobile_build_override(
    auth: &ConnAuth,
    spec: &crate::mobile::MobileVerifySpec,
) -> RpcResult<()> {
    if auth.full {
        return Ok(());
    }
    if spec
        .build_command
        .as_deref()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
    {
        return Err(RpcError::forbidden(
            "custom mobile.buildCommand is not allowed on remote sessions (requires local UDS auth.full)",
        )
        .with_reason("local_only"));
    }
    if let Some(ws) = spec.workspace.as_deref() {
        reject_remote_relative_subpath(ws, "mobile.workspace")?;
    }
    if let Some(pr) = spec.project.as_deref() {
        reject_remote_relative_subpath(pr, "mobile.project")?;
    }
    Ok(())
}

pub(super) fn reject_remote_workflow_node_overrides(
    auth: &ConnAuth,
    node: &workstation_domain::WorkflowNodeSpec,
) -> RpcResult<()> {
    if auth.full {
        return Ok(());
    }
    if let Some(cwd) = node.cwd.as_deref() {
        reject_remote_relative_subpath(cwd, "workflow node cwd")?;
    }
    if let Some(dk) = node
        .driver_kind
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && !drivers::is_allowlisted_driver_kind(dk)
    {
        return Err(RpcError::forbidden(format!(
            "custom workflow node driverKind '{}' is not allowed on remote sessions (requires local UDS auth.full)",
            dk
        ))
        .with_reason("local_only"));
    }
    if node
        .command
        .as_deref()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
    {
        return Err(RpcError::forbidden(
            "custom workflow command node overrides are not allowed on remote sessions (requires local UDS auth.full)",
        )
        .with_reason("local_only"));
    }
    if !node.verify_commands.is_empty() {
        return Err(RpcError::forbidden(
            "custom workflow node verifyCommands are not allowed on remote sessions (requires local UDS auth.full)",
        )
        .with_reason("local_only"));
    }
    if let Some(ms) = node.mobile.as_ref() {
        reject_remote_mobile_build_override(auth, ms)?;
    }
    Ok(())
}

pub(super) fn reject_remote_workflow_spec_overrides(
    auth: &ConnAuth,
    spec: &crate::workflow::WorkflowSpec,
) -> RpcResult<()> {
    if auth.full {
        return Ok(());
    }
    for node in &spec.nodes {
        reject_remote_workflow_node_overrides(auth, node)?;
    }
    Ok(())
}

pub(super) fn reject_remote_workflow_mutate_overrides(
    auth: &ConnAuth,
    req: &workstation_protocol::WorkflowMutateRequest,
) -> RpcResult<()> {
    if auth.full {
        return Ok(());
    }
    for op in &req.ops {
        match op {
            workstation_domain::GraphOp::AddNode { node, .. } => {
                reject_remote_workflow_node_overrides(auth, node)?;
            }
            workstation_domain::GraphOp::UpdateNode { patch, .. } => {
                if let Some(cwd) = patch.get("cwd").and_then(Value::as_str) {
                    reject_remote_relative_subpath(cwd, "workflow node cwd")?;
                }
                if patch
                    .get("command")
                    .and_then(Value::as_str)
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(false)
                {
                    return Err(RpcError::forbidden(
                        "custom workflow command node overrides are not allowed on remote sessions (requires local UDS auth.full)",
                    )
                    .with_reason("local_only"));
                }
                if patch
                    .get("verifyCommands")
                    .and_then(Value::as_array)
                    .map(|a| !a.is_empty())
                    .unwrap_or(false)
                {
                    return Err(RpcError::forbidden(
                        "custom workflow node verifyCommands are not allowed on remote sessions (requires local UDS auth.full)",
                    )
                    .with_reason("local_only"));
                }
                if let Some(dk) = patch
                    .get("driverKind")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    && !drivers::is_allowlisted_driver_kind(dk)
                {
                    return Err(RpcError::forbidden(format!(
                        "custom workflow node driverKind '{}' is not allowed on remote sessions (requires local UDS auth.full)",
                        dk
                    ))
                    .with_reason("local_only"));
                }
                if let Some(mob) = patch.get("mobile") {
                    if mob
                        .get("buildCommand")
                        .or_else(|| mob.get("build_command"))
                        .and_then(Value::as_str)
                        .map(|s| !s.trim().is_empty())
                        .unwrap_or(false)
                    {
                        return Err(RpcError::forbidden(
                            "custom mobile.buildCommand is not allowed on remote sessions (requires local UDS auth.full)",
                        )
                        .with_reason("local_only"));
                    }
                    if let Some(ws) = mob.get("workspace").and_then(Value::as_str) {
                        reject_remote_relative_subpath(ws, "mobile.workspace")?;
                    }
                    if let Some(pr) = mob.get("project").and_then(Value::as_str) {
                        reject_remote_relative_subpath(pr, "mobile.project")?;
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

pub(super) fn check_remote_verify_commands(
    auth: &ConnAuth,
    commands: &[String],
    cwd: &str,
    autonomy_profile: &str,
) -> RpcResult<()> {
    if auth.full {
        return Ok(());
    }
    for cmd in commands {
        let (decision, analysis) =
            crate::policy::evaluate_shell_with_analysis(cmd, cwd, autonomy_profile);
        if !decision.allowed_without_gate || !analysis.parse_ok {
            return Err(RpcError::forbidden(format!(
                "command '{}' blocked by shell policy on remote session (risk={}): {}",
                cmd, decision.risk_class, decision.reason
            ))
            .with_reason("command_policy_denied"));
        }
    }
    Ok(())
}
