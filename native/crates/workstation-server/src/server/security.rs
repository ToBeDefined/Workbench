use super::ConnAuth;
use crate::drivers;
use crate::hub::has_scope;
use crate::types::{RpcError, RpcResult};

pub(super) use workstation_application::security_policy::is_readable_setting_key;
#[cfg(test)]
use workstation_application::security_policy::is_writable_setting_key;

pub(super) fn event_visibility_flags(auth: &ConnAuth) -> (bool, bool) {
    (
        has_scope(&auth.scopes, auth.full, "gate:read"),
        has_scope(&auth.scopes, auth.full, "evidence:read"),
    )
}

pub(super) fn event_visible_to_auth(
    kind: &str,
    include_gates: bool,
    include_evidence: bool,
) -> bool {
    match kind {
        "gate_opened" | "gate_resolved" | "gate_cancelled" | "workflow_approval_requested" => {
            include_gates
        }
        "mobile_verify_completed" => include_evidence,
        _ => true,
    }
}

pub(super) fn check_writable_setting_key(auth: &ConnAuth, k: &str) -> RpcResult<()> {
    workstation_application::security_policy::check_writable_setting_key(auth.full, k).map_err(
        |v| {
            let err = RpcError::forbidden(v.message);
            match v.reason {
                Some(r) => err.with_reason(r),
                None => err,
            }
        },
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
    workstation_application::driver_policy::validate_relative_subpath(raw, label).map_err(|err| {
        match err {
            workstation_application::DriverPolicyError::Invalid(msg) => RpcError::invalid(msg),
            workstation_application::DriverPolicyError::Forbidden { reason, message } => {
                RpcError::forbidden(message).with_reason(reason)
            }
        }
    })
}

pub(super) fn reject_remote_mobile_build_override(
    auth: &ConnAuth,
    spec: &workstation_domain::MobileVerifySpec,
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
    if let Some(app_path) = spec.app_path.as_deref() {
        reject_remote_relative_subpath(app_path, "mobile.appPath")?;
    }
    if let Some(apk_path) = spec.apk_path.as_deref() {
        reject_remote_relative_subpath(apk_path, "mobile.apkPath")?;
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
                let node_patch: workstation_domain::NodePatch =
                    serde_json::from_value(patch.clone()).map_err(|e| {
                        RpcError::invalid(format!("updateNode.patch 格式错误: {}", e))
                    })?;
                if let Some(cwd) = node_patch.cwd.as_deref() {
                    reject_remote_relative_subpath(cwd, "workflow node cwd")?;
                }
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

pub(super) fn reject_remote_pool_reset_cmd(
    auth: &ConnAuth,
    reset_cmd: Option<&str>,
) -> RpcResult<()> {
    if auth.full {
        return Ok(());
    }
    if reset_cmd.map(|s| !s.trim().is_empty()).unwrap_or(false) {
        return Err(RpcError::forbidden(
            "custom pool resetCmd is not allowed on remote sessions (requires local UDS auth.full)",
        )
        .with_reason("local_only"));
    }
    Ok(())
}

pub(super) fn reject_remote_mcp_stdio(
    auth: &ConnAuth,
    transport: &str,
    command: Option<&str>,
) -> RpcResult<()> {
    if auth.full {
        return Ok(());
    }
    let is_stdio = transport.trim().eq_ignore_ascii_case("stdio")
        || command.map(|s| !s.trim().is_empty()).unwrap_or(false);
    if is_stdio {
        return Err(RpcError::forbidden(
            "stdio MCP server configuration is not allowed on remote sessions (requires local UDS auth.full)",
        )
        .with_reason("local_only"));
    }
    Ok(())
}

pub(super) fn reject_remote_launch_mcp_stdio(
    auth: &ConnAuth,
    mcp_servers: &[serde_json::Value],
) -> RpcResult<()> {
    if auth.full {
        return Ok(());
    }
    for entry in mcp_servers {
        if crate::mcp::is_stdio_acp_entry(entry) {
            return Err(RpcError::forbidden(
                "stdio mcpServers overrides are not allowed on remote sessions (requires local UDS auth.full)",
            )
            .with_reason("local_only"));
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
        let (decision, analysis) = workstation_application::policy::evaluate_shell_with_analysis(
            cmd,
            cwd,
            autonomy_profile,
        );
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
    use serde_json::{Value, json};

    fn local_auth() -> ConnAuth {
        ConnAuth {
            scopes: vec!["local:all".into()],
            full: true,
            principal: "local-uds".into(),
            peer: "uds".into(),
        }
    }

    fn remote_auth() -> ConnAuth {
        ConnAuth {
            scopes: vec!["task:submit".into(), "task:read".into()],
            full: false,
            principal: "remote-user".into(),
            peer: "ws:127.0.0.1".into(),
        }
    }

    fn mutate_req(patch: Value) -> workstation_protocol::WorkflowMutateRequest {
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

    fn base_node() -> workstation_domain::WorkflowNodeSpec {
        serde_json::from_value(json!({
            "id": "n1",
            "title": "Build",
            "kind": "agent",
            "goal": "Run build"
        }))
        .unwrap()
    }

    fn mobile_spec(build_command: Option<&str>) -> workstation_domain::MobileVerifySpec {
        serde_json::from_value(json!({
            "platform": "ios",
            "appBundleId": "com.example.app",
            "buildCommand": build_command,
        }))
        .unwrap()
    }

    #[test]
    fn readable_and_writable_setting_keys_enforce_allowlists() {
        for key in [
            "gitlab.baseUrl",
            "gitlab.projectId",
            "ui.defaultTab",
            "workflow.maxParallel",
        ] {
            assert!(is_readable_setting_key(key), "expected readable: {key}");
        }
        assert!(!is_readable_setting_key("gitlab.token"));
        assert!(!is_readable_setting_key("auth.secret"));

        for key in ["gitlab.projectId", "ui.defaultTab", "workflow.maxParallel"] {
            assert!(is_writable_setting_key(key), "expected writable: {key}");
        }
        assert!(!is_writable_setting_key("gitlab.baseUrl"));
        assert!(!is_writable_setting_key("auth.secret"));
    }

    #[test]
    fn reject_remote_driver_overrides_allows_local_and_blocks_disallowed_remote() {
        let local = local_auth();
        let remote = remote_auth();

        assert!(
            reject_remote_driver_overrides(&local, Some("custom-bin"), Some("/bin/sh")).is_ok()
        );
        assert!(reject_remote_driver_overrides(&remote, None, None).is_ok());
        assert!(reject_remote_driver_overrides(&remote, Some("omp-rpc"), Some("   ")).is_ok());

        let err = reject_remote_driver_overrides(&remote, Some("omp-rpc"), Some("evil --run"))
            .unwrap_err();
        assert_eq!(err.code, "POLICY_DENIED");
        assert_eq!(err.reason_code.as_deref(), Some("local_only"));

        let err = reject_remote_driver_overrides(&remote, Some("custom-driver"), None).unwrap_err();
        assert_eq!(err.code, "POLICY_DENIED");
        assert_eq!(err.reason_code.as_deref(), Some("local_only"));
    }

    #[test]
    fn reject_remote_mobile_build_override_blocks_remote_build_command() {
        let local = local_auth();
        let remote = remote_auth();

        let with_cmd = mobile_spec(Some("xcodebuild test"));
        let without_cmd = mobile_spec(None);
        let blank_cmd = mobile_spec(Some("   "));

        assert!(reject_remote_mobile_build_override(&local, &with_cmd).is_ok());
        assert!(reject_remote_mobile_build_override(&remote, &without_cmd).is_ok());
        assert!(reject_remote_mobile_build_override(&remote, &blank_cmd).is_ok());

        let err = reject_remote_mobile_build_override(&remote, &with_cmd).unwrap_err();
        assert_eq!(err.code, "POLICY_DENIED");
        assert_eq!(err.reason_code.as_deref(), Some("local_only"));
    }

    #[test]
    fn reject_remote_mobile_build_override_confines_app_path_and_apk_path() {
        let local = local_auth();
        let remote = remote_auth();

        // Valid relative workspace subpaths and blank paths are allowed remotely
        for (app_path, apk_path) in [
            (Some("build/Demo.app"), None),
            (None, Some("app/build/outputs/apk/debug/app-debug.apk")),
            (Some("   "), Some("")),
        ] {
            let mut spec = mobile_spec(None);
            spec.app_path = app_path.map(str::to_string);
            spec.apk_path = apk_path.map(str::to_string);
            assert!(
                reject_remote_mobile_build_override(&remote, &spec).is_ok(),
                "expected relative mobile artifact path to be allowed: app={:?} apk={:?}",
                app_path,
                apk_path
            );
        }

        // Absolute paths, parent traversal, and sensitive dir components are blocked remotely
        // but remain allowed for local UDS (auth.full = true)
        for bad_path in [
            "/Applications/Evil.app",
            "/tmp/outside.apk",
            "../outside/Evil.app",
            "build/../../etc/passwd",
            ".git/hooks/App.app",
            "build/.ssh/app-debug.apk",
        ] {
            let mut ios_spec = mobile_spec(None);
            ios_spec.app_path = Some(bad_path.into());
            assert!(reject_remote_mobile_build_override(&local, &ios_spec).is_ok());
            let err = reject_remote_mobile_build_override(&remote, &ios_spec).unwrap_err();
            assert_eq!(err.code, "POLICY_DENIED", "appPath={}", bad_path);
            assert_eq!(
                err.reason_code.as_deref(),
                Some("workspace_root_forbidden"),
                "appPath={}",
                bad_path
            );

            let mut android_spec = mobile_spec(None);
            android_spec.platform = "android".into();
            android_spec.apk_path = Some(bad_path.into());
            assert!(reject_remote_mobile_build_override(&local, &android_spec).is_ok());
            let err = reject_remote_mobile_build_override(&remote, &android_spec).unwrap_err();
            assert_eq!(err.code, "POLICY_DENIED", "apkPath={}", bad_path);
            assert_eq!(
                err.reason_code.as_deref(),
                Some("workspace_root_forbidden"),
                "apkPath={}",
                bad_path
            );
        }

        // Workflow node and workflow mutate guards inherit appPath/apkPath confinement
        let mut bad_node = base_node();
        let mut bad_ms = mobile_spec(None);
        bad_ms.app_path = Some("../escape/Evil.app".into());
        bad_node.mobile = Some(bad_ms);
        let err = reject_remote_workflow_node_overrides(&remote, &bad_node).unwrap_err();
        assert_eq!(err.code, "POLICY_DENIED");
        assert_eq!(err.reason_code.as_deref(), Some("workspace_root_forbidden"));

        let bad_mutate = mutate_req(json!({
            "mobile": {
                "op": "set",
                "value": {
                    "platform": "android",
                    "apkPath": "/tmp/outside.apk"
                }
            }
        }));
        let err = reject_remote_workflow_mutate_overrides(&remote, &bad_mutate).unwrap_err();
        assert_eq!(err.code, "POLICY_DENIED");
        assert_eq!(err.reason_code.as_deref(), Some("workspace_root_forbidden"));
        assert!(reject_remote_workflow_mutate_overrides(&local, &bad_mutate).is_ok());
    }

    #[test]
    fn reject_remote_workflow_node_and_spec_overrides_cover_all_fields() {
        let local = local_auth();
        let remote = remote_auth();

        let clean = base_node();
        assert!(reject_remote_workflow_node_overrides(&remote, &clean).is_ok());

        let mut bad_driver = base_node();
        bad_driver.driver_kind = Some("untrusted-driver".into());
        assert!(reject_remote_workflow_node_overrides(&local, &bad_driver).is_ok());
        assert_eq!(
            reject_remote_workflow_node_overrides(&remote, &bad_driver)
                .unwrap_err()
                .reason_code
                .as_deref(),
            Some("local_only")
        );

        let mut bad_cmd = base_node();
        bad_cmd.command = Some("rm -rf /tmp/x".into());
        assert_eq!(
            reject_remote_workflow_node_overrides(&remote, &bad_cmd)
                .unwrap_err()
                .reason_code
                .as_deref(),
            Some("local_only")
        );

        let mut bad_verify = base_node();
        bad_verify.verify_commands = vec!["cargo test".into()];
        assert_eq!(
            reject_remote_workflow_node_overrides(&remote, &bad_verify)
                .unwrap_err()
                .reason_code
                .as_deref(),
            Some("local_only")
        );

        let mut bad_mobile = base_node();
        bad_mobile.mobile = Some(mobile_spec(Some("fastlane build")));
        assert_eq!(
            reject_remote_workflow_node_overrides(&remote, &bad_mobile)
                .unwrap_err()
                .reason_code
                .as_deref(),
            Some("local_only")
        );

        let spec = crate::workflow::WorkflowSpec {
            nodes: vec![clean, bad_cmd],
            ..serde_json::from_value(json!({ "nodes": [] })).unwrap()
        };
        assert!(reject_remote_workflow_spec_overrides(&local, &spec).is_ok());
        assert_eq!(
            reject_remote_workflow_spec_overrides(&remote, &spec)
                .unwrap_err()
                .code,
            "POLICY_DENIED"
        );
    }

    #[test]
    fn reject_remote_workflow_mutate_overrides_checks_add_and_update_ops() {
        let local = local_auth();
        let remote = remote_auth();

        let make_req = |ops: Value| -> workstation_protocol::WorkflowMutateRequest {
            serde_json::from_value(json!({
                "taskId": "task-1",
                "expectedGraphVersion": 1,
                "ops": ops,
            }))
            .unwrap()
        };

        let safe_req = make_req(json!([
            { "op": "updateNode", "nodeId": "n1", "patch": { "title": "Updated", "driverKind": "omp-rpc" } }
        ]));
        assert!(reject_remote_workflow_mutate_overrides(&remote, &safe_req).is_ok());

        for bad_ops in [
            json!([{ "op": "addNode", "node": { "id": "n2", "title": "Cmd", "kind": "command", "command": "echo hi" } }]),
            json!([{ "op": "updateNode", "nodeId": "n1", "patch": { "command": "echo hi" } }]),
            json!([{ "op": "updateNode", "nodeId": "n1", "patch": { "verifyCommands": ["cargo test"] } }]),
            json!([{ "op": "updateNode", "nodeId": "n1", "patch": { "driverKind": "evil-driver" } }]),
            json!([{ "op": "updateNode", "nodeId": "n1", "patch": { "mobile": { "platform": "ios", "buildCommand": "xcodebuild" } } }]),
            json!([{ "op": "updateNode", "nodeId": "n1", "patch": { "mobile": { "op": "set", "value": { "platform": "android", "buildCommand": "gradle assemble" } } } }]),
        ] {
            let req = make_req(bad_ops);
            assert!(reject_remote_workflow_mutate_overrides(&local, &req).is_ok());
            let err = reject_remote_workflow_mutate_overrides(&remote, &req).unwrap_err();
            assert_eq!(err.code, "POLICY_DENIED");
            assert_eq!(err.reason_code.as_deref(), Some("local_only"));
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

    #[test]
    fn check_remote_verify_commands_allows_safe_and_blocks_risky_commands_on_remote() {
        let local = local_auth();
        let remote = remote_auth();

        let safe = vec!["git status".to_string()];
        assert!(check_remote_verify_commands(&remote, &safe, "/tmp", "A2").is_ok());

        let risky = vec!["rm -rf /".to_string()];
        assert!(check_remote_verify_commands(&local, &risky, "/tmp", "A2").is_ok());
        let err = check_remote_verify_commands(&remote, &risky, "/tmp", "A2").unwrap_err();
        assert_eq!(err.code, "POLICY_DENIED");
        assert_eq!(err.reason_code.as_deref(), Some("command_policy_denied"));
    }

    #[test]
    fn event_visible_to_auth_enforces_gate_and_evidence_scopes() {
        let gate_kinds = [
            "gate_opened",
            "gate_resolved",
            "gate_cancelled",
            "workflow_approval_requested",
        ];
        let public_kinds = [
            "task_created",
            "task_status",
            "agent_message",
            "workflow_node_started",
        ];

        for kind in gate_kinds {
            assert!(!event_visible_to_auth(kind, false, false));
            assert!(!event_visible_to_auth(kind, false, true));
            assert!(event_visible_to_auth(kind, true, false));
            assert!(event_visible_to_auth(kind, true, true));
        }

        assert!(!event_visible_to_auth(
            "mobile_verify_completed",
            false,
            false
        ));
        assert!(!event_visible_to_auth(
            "mobile_verify_completed",
            true,
            false
        ));
        assert!(event_visible_to_auth(
            "mobile_verify_completed",
            false,
            true
        ));
        assert!(event_visible_to_auth("mobile_verify_completed", true, true));

        for kind in public_kinds {
            assert!(event_visible_to_auth(kind, false, false));
            assert!(event_visible_to_auth(kind, true, true));
        }

        assert_eq!(event_visibility_flags(&local_auth()), (true, true));
        assert_eq!(event_visibility_flags(&remote_auth()), (false, false));

        let gate_only = ConnAuth {
            scopes: vec!["task:read".into(), "gate:read".into()],
            full: false,
            principal: "gate-viewer".into(),
            peer: "ws:127.0.0.1".into(),
        };
        assert_eq!(event_visibility_flags(&gate_only), (true, false));

        let evidence_only = ConnAuth {
            scopes: vec!["task:read".into(), "evidence:read".into()],
            full: false,
            principal: "evidence-viewer".into(),
            peer: "ws:127.0.0.1".into(),
        };
        assert_eq!(event_visibility_flags(&evidence_only), (false, true));
    }
}
