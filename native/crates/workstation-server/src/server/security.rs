use super::ConnAuth;
use crate::drivers;
use crate::types::{RpcError, RpcResult};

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
    Ok(())
}

pub(super) fn reject_remote_workflow_node_overrides(
    auth: &ConnAuth,
    node: &workstation_domain::WorkflowNodeSpec,
) -> RpcResult<()> {
    if auth.full {
        return Ok(());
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
                let node_patch: workstation_domain::NodePatch =
                    serde_json::from_value(patch.clone()).map_err(|e| {
                        RpcError::invalid(format!("updateNode.patch 格式错误: {}", e))
                    })?;
                if node_patch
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
                if node_patch
                    .verify_commands
                    .as_ref()
                    .map(|a| !a.is_empty())
                    .unwrap_or(false)
                {
                    return Err(RpcError::forbidden(
                        "custom workflow node verifyCommands are not allowed on remote sessions (requires local UDS auth.full)",
                    )
                    .with_reason("local_only"));
                }
                if let Some(dk) = node_patch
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
                if let Some(workstation_domain::FieldPatch::Set { value: ms }) =
                    node_patch.mobile.as_ref()
                {
                    reject_remote_mobile_build_override(auth, ms)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn remote_auth() -> ConnAuth {
        ConnAuth {
            scopes: vec!["task:submit".into()],
            full: false,
            principal: "remote-user".into(),
            peer: "ws:127.0.0.1:12345".into(),
        }
    }

    fn local_auth() -> ConnAuth {
        ConnAuth {
            scopes: vec!["local:all".into()],
            full: true,
            principal: "principal-local-uds".into(),
            peer: "uds".into(),
        }
    }

    fn mutate_req(patch: serde_json::Value) -> workstation_protocol::WorkflowMutateRequest {
        workstation_protocol::WorkflowMutateRequest {
            task_id: "t1".into(),
            expected_graph_version: None,
            idempotency_key: None,
            reason: None,
            actor: None,
            ops: vec![workstation_domain::GraphOp::UpdateNode {
                node_id: "n1".into(),
                patch,
                reset_to_pending: None,
            }],
        }
    }

    #[test]
    fn reject_remote_mutate_blocks_tagged_and_plain_mobile_build_command() {
        let remote = remote_auth();
        let local = local_auth();

        let tagged = mutate_req(json!({
            "mobile": {
                "op": "set",
                "value": {
                    "platform": "ios",
                    "buildCommand": "echo audit-marker"
                }
            }
        }));
        let err = reject_remote_workflow_mutate_overrides(&remote, &tagged).unwrap_err();
        assert_eq!(err.code, "POLICY_DENIED");
        assert_eq!(err.reason_code.as_deref(), Some("local_only"));
        assert!(reject_remote_workflow_mutate_overrides(&local, &tagged).is_ok());

        let plain = mutate_req(json!({
            "mobile": {
                "platform": "ios",
                "buildCommand": "echo audit-marker"
            }
        }));
        let err = reject_remote_workflow_mutate_overrides(&remote, &plain).unwrap_err();
        assert_eq!(err.code, "POLICY_DENIED");
        assert_eq!(err.reason_code.as_deref(), Some("local_only"));

        // Safe mobile patches (no buildCommand, clear, keep, null) remain allowed remotely.
        for safe_patch in [
            json!({ "mobile": { "op": "set", "value": { "platform": "ios" } } }),
            json!({ "mobile": { "platform": "ios" } }),
            json!({ "mobile": { "op": "clear" } }),
            json!({ "mobile": { "op": "keep" } }),
            json!({ "mobile": null }),
            json!({ "title": "Updated title", "driverKind": "omp-rpc" }),
        ] {
            let req = mutate_req(safe_patch);
            assert!(
                reject_remote_workflow_mutate_overrides(&remote, &req).is_ok(),
                "expected safe patch to be allowed remotely: {:?}",
                req.ops
            );
        }
    }

    #[test]
    fn reject_remote_mutate_blocks_command_verify_and_custom_driver() {
        let remote = remote_auth();
        for forbidden_patch in [
            json!({ "command": "echo hi" }),
            json!({ "verifyCommands": ["cargo test"] }),
            json!({ "driverKind": "custom-evil-driver" }),
        ] {
            let err =
                reject_remote_workflow_mutate_overrides(&remote, &mutate_req(forbidden_patch))
                    .unwrap_err();
            assert_eq!(err.code, "POLICY_DENIED");
            assert_eq!(err.reason_code.as_deref(), Some("local_only"));
        }
    }
}
