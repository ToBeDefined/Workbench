use super::need_scope;
use super::registry::{RpcCapabilityModule, RpcContext, RpcFuture};
use super::security::{check_remote_verify_commands, reject_remote_mobile_build_override};
use crate::types::*;
use serde_json::{Value, json};

pub(super) struct MobileCapability;

pub(super) static MOBILE_CAPABILITY: MobileCapability = MobileCapability;

const METHODS: &[&str] = &[
    "mobile.devices",
    "mobile.runs",
    "mobile.artifact",
    "mobile.verify",
    "mobile.boot",
    "mobile.shutdown",
];

impl RpcCapabilityModule for MobileCapability {
    fn id(&self) -> &'static str {
        "mobile"
    }

    fn display_name(&self) -> &'static str {
        "Mobile Verification"
    }

    fn description(&self) -> &'static str {
        "Mobile device/simulator discovery, lifecycle, and visual verification runs"
    }

    fn required_scopes(&self) -> &'static [&'static str] {
        &["evidence:read", "task:submit", "local:control"]
    }

    fn methods(&self) -> &'static [&'static str] {
        METHODS
    }

    fn dispatch<'a>(
        &'a self,
        ctx: &'a RpcContext<'a>,
        method: &'a str,
        params: Value,
    ) -> RpcFuture<'a> {
        Box::pin(async move {
            let state = ctx.state;
            let auth = ctx.auth;
            match method {
                "mobile.devices" => {
                    need_scope(auth, "evidence:read")?;
                    let tools = crate::app_runtime::mobile_tool_bins(&state.config);
                    Ok(crate::app_runtime::mobile_list_devices(
                        &state.store,
                        params.get("platform").and_then(Value::as_str),
                        &tools,
                        auth.full,
                    )
                    .await)
                }
                "mobile.runs" => {
                    need_scope(auth, "evidence:read")?;
                    let tid = params
                        .get("taskId")
                        .and_then(Value::as_str)
                        .map(|s| s.to_string());
                    let lim = params.get("limit").and_then(Value::as_i64).unwrap_or(20);
                    Ok(json!({ "runs": state.store.list_mobile_runs(tid, lim).await }))
                }
                "mobile.artifact" => {
                    need_scope(auth, "evidence:read")?;
                    handle_mobile_artifact(state, &params).await
                }
                "mobile.verify" => {
                    need_scope(auth, "task:submit")?;
                    handle_mobile_verify(state, auth, &params).await
                }
                "mobile.boot" => {
                    need_scope(auth, "local:control")?;
                    let dk = parse_device_key(&params)?;
                    let tools = crate::app_runtime::mobile_tool_bins(&state.config);
                    Ok(json!({ "ok": crate::app_runtime::mobile_boot_device(dk, &tools).await? }))
                }
                "mobile.shutdown" => {
                    need_scope(auth, "local:control")?;
                    let dk = parse_device_key(&params)?;
                    let tools = crate::app_runtime::mobile_tool_bins(&state.config);
                    Ok(
                        json!({ "ok": crate::app_runtime::mobile_shutdown_device(dk, &tools).await? }),
                    )
                }
                _ => Err(
                    RpcError::new("METHOD_NOT_FOUND", format!("unknown method '{}'", method))
                        .with_reason("method_not_found"),
                ),
            }
        })
    }
}

fn parse_device_key(params: &Value) -> RpcResult<&str> {
    params
        .get("deviceKey")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid("deviceKey required"))
}

fn resolve_mobile_verify_spec(
    params: &Value,
    task_spec: Option<workstation_domain::MobileVerifySpec>,
    has_task_id: bool,
) -> RpcResult<(workstation_domain::MobileVerifySpec, bool)> {
    let inline_spec = params.get("spec").is_some();
    let m_spec: workstation_domain::MobileVerifySpec = if let Some(sv) = params.get("spec") {
        serde_json::from_value(sv.clone())
            .map_err(|e| RpcError::invalid(format!("invalid mobile spec: {}", e)))?
    } else if has_task_id {
        if let Some(ms) = task_spec {
            ms
        } else {
            return Err(RpcError::invalid(
                "no mobileSpec on task and no spec param provided",
            ));
        }
    } else {
        return Err(RpcError::invalid("either taskId or spec is required"));
    };
    workstation_application::validate_mobile_spec(&m_spec).map_err(RpcError::invalid)?;
    Ok((m_spec, inline_spec))
}

fn resolve_mobile_verify_policy_profile(auth: &super::ConnAuth, task_profile: &str) -> String {
    if auth.full && workstation_application::policy::autonomy_rank(task_profile) < 3 {
        "A3".to_string()
    } else {
        task_profile.to_string()
    }
}

async fn handle_mobile_artifact(state: &crate::AppState, params: &Value) -> RpcResult<Value> {
    let pstr = params
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid("path required"))?
        .to_string();
    let artifacts_dir = state.store.artifacts_dir();
    tokio::task::spawn_blocking(move || -> RpcResult<Value> {
        let base_dir = std::fs::canonicalize(artifacts_dir)
            .map_err(|_| RpcError::not_found("artifacts dir not found"))?;
        let canon = std::fs::canonicalize(&pstr)
            .map_err(|_| RpcError::not_found("screenshot artifact not found"))?;
        if !canon.starts_with(&base_dir) {
            return Err(RpcError::forbidden(
                "artifact path must be inside workstation-server artifacts dir",
            ));
        }
        if canon.extension().and_then(|s| s.to_str()) != Some("png") {
            return Err(RpcError::invalid(
                "only png screenshot artifacts are served",
            ));
        }
        let meta = std::fs::metadata(&canon).map_err(RpcError::internal)?;
        if meta.len() > 12 * 1024 * 1024 {
            return Err(RpcError::invalid("screenshot file exceeds 12MB"));
        }
        use base64::Engine;
        let bytes = std::fs::read(&canon).map_err(RpcError::internal)?;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
        Ok(json!({
            "path": canon.to_string_lossy(),
            "bytes": bytes.len(),
            "base64": b64
        }))
    })
    .await
    .map_err(RpcError::internal)?
}

async fn handle_mobile_verify(
    state: &crate::AppState,
    auth: &super::ConnAuth,
    params: &Value,
) -> RpcResult<Value> {
    let tid_opt = params
        .get("taskId")
        .and_then(Value::as_str)
        .map(|s| s.to_string());
    let mut task_rec = None;
    if let Some(tid) = &tid_opt {
        task_rec = state.store.get_task(tid).await?.or(None);
        if task_rec.is_none() {
            return Err(RpcError::not_found("task not found"));
        }
    }
    let task_spec = if params.get("spec").is_none() {
        if let Some(tid) = &tid_opt {
            state.store.get_task_mobile_spec(tid).await
        } else {
            None
        }
    } else {
        None
    };
    let (m_spec, inline_spec) = resolve_mobile_verify_spec(params, task_spec, tid_opt.is_some())?;
    if inline_spec {
        reject_remote_mobile_build_override(auth, &m_spec)?;
    }
    let explicit_cwd = params
        .get("cwd")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let cwd_p = if let Some(c) = explicit_cwd {
        crate::workspace::resolve_allowed_workspace_root(state, auth, c).await?
    } else if let Some(t) = task_rec.as_ref() {
        let eff = t.effective_cwd.trim();
        let wt_root = state.config.home.join("worktrees");
        if let (Ok(canon_eff), Ok(canon_wt)) =
            (std::fs::canonicalize(eff), std::fs::canonicalize(&wt_root))
            && canon_eff.starts_with(&canon_wt)
            && !crate::drivers::has_sensitive_dir_component(&canon_eff)
        {
            canon_eff
        } else {
            crate::workspace::resolve_allowed_workspace_root(state, auth, eff).await?
        }
    } else {
        crate::workspace::resolve_allowed_workspace_root(state, auth, ".").await?
    };
    let cwd_str = cwd_p.to_string_lossy().into_owned();
    let task_profile = task_rec
        .as_ref()
        .map(|t| t.autonomy_profile.as_str())
        .unwrap_or("A2");
    if !inline_spec
        && let Some(bc) = m_spec
            .build_command
            .as_deref()
            .filter(|s| !s.trim().is_empty())
    {
        check_remote_verify_commands(auth, &[bc.to_string()], &cwd_str, task_profile)?;
    }
    let policy_profile = resolve_mobile_verify_policy_profile(auth, task_profile);
    let run_task_id = tid_opt.unwrap_or_else(|| format!("adhoc_{}", &new_id("mvr")[..10]));
    let st_c = state.store.clone();
    let tools = crate::app_runtime::mobile_tool_bins(&state.config);
    if params
        .get("background")
        .and_then(Value::as_bool)
        .unwrap_or(true)
    {
        let bg_tid = run_task_id.clone();
        tokio::spawn(async move {
            let r = crate::app_runtime::mobile_run_verify_with_policy(
                &st_c,
                &bg_tid,
                &cwd_p,
                &m_spec,
                &tools,
                &policy_profile,
            )
            .await;
            st_c.record_mobile_adhoc_done(&bg_tid, r.passed).await.ok();
        });
        Ok(json!({ "started": true, "taskId": run_task_id }))
    } else {
        let r = crate::app_runtime::mobile_run_verify_with_policy(
            &st_c,
            &run_task_id,
            &cwd_p,
            &m_spec,
            &tools,
            &policy_profile,
        )
        .await;
        Ok(crate::app_runtime::mobile_to_value(&r))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AppState;
    use crate::server::registry::{local_test_auth, remote_test_auth};
    use crate::store::test_launch_req;

    #[tokio::test]
    async fn mobile_runs_artifact_confinement_and_remote_verify_guard_work() {
        let (dir, state) = AppState::for_test().await;
        let ws = tempfile::tempdir().unwrap();
        state
            .store
            .import_pool_slots(vec![ws.path().to_string_lossy().into_owned()], vec![], None)
            .await
            .unwrap();
        let (task, _) = state
            .store
            .create_task(&test_launch_req("mobile rpc test", ws.path()), "autonomy")
            .await
            .unwrap();
        state
            .store
            .insert_mobile_run(
                "mr-1",
                &task.id,
                "ios",
                "sim-1",
                "passed",
                "all checks passed",
                &json!({ "id": "mr-1", "screenshots": [] }),
            )
            .await
            .unwrap();

        let local_auth = local_test_auth();
        let local_ctx = RpcContext {
            state: &state,
            auth: &local_auth,
        };

        let runs = MOBILE_CAPABILITY
            .dispatch(&local_ctx, "mobile.runs", json!({ "taskId": task.id }))
            .await
            .unwrap();
        assert_eq!(runs["runs"].as_array().unwrap().len(), 1);
        assert_eq!(runs["runs"][0]["id"], "mr-1");

        // Artifact serving enforces artifacts_dir confinement and .png extension.
        let artifacts_dir = state.store.artifacts_dir();
        std::fs::create_dir_all(&artifacts_dir).unwrap();
        let png_path = artifacts_dir.join("shot.png");
        std::fs::write(&png_path, b"fakepng").unwrap();

        let served = MOBILE_CAPABILITY
            .dispatch(
                &local_ctx,
                "mobile.artifact",
                json!({ "path": png_path.to_string_lossy() }),
            )
            .await
            .unwrap();
        assert_eq!(served["bytes"], 7);

        let outside = dir.path().join("outside.png");
        std::fs::write(&outside, b"nope").unwrap();
        let escaped = MOBILE_CAPABILITY
            .dispatch(
                &local_ctx,
                "mobile.artifact",
                json!({ "path": outside.to_string_lossy() }),
            )
            .await
            .unwrap_err();
        assert_eq!(escaped.code, "POLICY_DENIED");

        // Remote mobile.verify rejects inline buildCommand override.
        let remote_auth = remote_test_auth(&["task:submit"]);
        let remote_ctx = RpcContext {
            state: &state,
            auth: &remote_auth,
        };
        let blocked = MOBILE_CAPABILITY
            .dispatch(
                &remote_ctx,
                "mobile.verify",
                json!({
                    "taskId": task.id,
                    "spec": {
                        "platform": "ios",
                        "appBundleId": "com.example.app",
                        "buildCommand": "xcodebuild test"
                    }
                }),
            )
            .await
            .unwrap_err();
        assert_eq!(blocked.code, "POLICY_DENIED");
        assert_eq!(blocked.reason_code.as_deref(), Some("local_only"));
    }

    #[test]
    fn mobile_pure_helpers_validate_params_specs_and_policy_profiles() {
        assert_eq!(
            parse_device_key(&json!({ "deviceKey": "ios:sim-1" })).unwrap(),
            "ios:sim-1"
        );
        let missing_key = parse_device_key(&json!({})).unwrap_err();
        assert_eq!(missing_key.code, "INVALID_INPUT");

        // Policy profile elevation applies only to local UDS auth when profile < A3.
        let local = local_test_auth();
        let remote = remote_test_auth(&["task:submit"]);
        assert_eq!(resolve_mobile_verify_policy_profile(&local, "A1"), "A3");
        assert_eq!(resolve_mobile_verify_policy_profile(&local, "A2"), "A3");
        assert_eq!(resolve_mobile_verify_policy_profile(&local, "A3"), "A3");
        assert_eq!(resolve_mobile_verify_policy_profile(&remote, "A2"), "A2");
        assert_eq!(resolve_mobile_verify_policy_profile(&remote, "A1"), "A1");

        // Spec resolution edge cases.
        let err_neither = resolve_mobile_verify_spec(&json!({}), None, false).unwrap_err();
        assert_eq!(err_neither.code, "INVALID_INPUT");
        let err_no_task_spec = resolve_mobile_verify_spec(&json!({}), None, true).unwrap_err();
        assert_eq!(err_no_task_spec.code, "INVALID_INPUT");
        let err_bad_spec =
            resolve_mobile_verify_spec(&json!({ "spec": "not-an-object" }), None, false)
                .unwrap_err();
        assert_eq!(err_bad_spec.code, "INVALID_INPUT");

        let (inline_spec, is_inline) = resolve_mobile_verify_spec(
            &json!({
                "spec": {
                    "platform": "ios",
                    "appBundleId": "com.example.app"
                }
            }),
            None,
            false,
        )
        .unwrap();
        assert!(is_inline);
        assert_eq!(inline_spec.platform, "ios");

        let (from_task, is_inline_task) =
            resolve_mobile_verify_spec(&json!({}), Some(inline_spec), true).unwrap();
        assert!(!is_inline_task);
        assert_eq!(from_task.platform, "ios");
    }

    #[tokio::test]
    async fn mobile_methods_enforce_scopes_validation_and_not_found() {
        use crate::server::registry::{
            assert_missing_scopes_rejected, assert_rpc_err, dispatch_local,
        };

        let (_dir, state) = AppState::for_test().await;

        // Table-driven scope enforcement across all 6 mobile methods.
        let scope_cases: Vec<(&str, Value, &[&str])> = vec![
            ("mobile.devices", json!({}), &["task:read"]),
            ("mobile.runs", json!({}), &["task:read"]),
            ("mobile.artifact", json!({}), &["task:read"]),
            ("mobile.verify", json!({}), &["evidence:read"]),
            ("mobile.boot", json!({}), &["task:submit"]),
            ("mobile.shutdown", json!({}), &["task:submit"]),
        ];
        assert_missing_scopes_rejected(&MOBILE_CAPABILITY, &state, &scope_cases).await;

        // Invalid parameters for all parameter-validating methods.
        let invalid_cases = [
            ("mobile.artifact", json!({})),
            ("mobile.verify", json!({})),
            ("mobile.verify", json!({ "spec": "bad" })),
            ("mobile.boot", json!({})),
            ("mobile.shutdown", json!({})),
        ];
        for (method, params) in invalid_cases {
            let err = dispatch_local(&MOBILE_CAPABILITY, &state, method, params)
                .await
                .unwrap_err();
            assert_rpc_err(&err, "INVALID_INPUT", None);
        }

        // Missing entity error mapping.
        let missing_task = dispatch_local(
            &MOBILE_CAPABILITY,
            &state,
            "mobile.verify",
            json!({ "taskId": "task_does_not_exist" }),
        )
        .await
        .unwrap_err();
        assert_rpc_err(&missing_task, "NOT_FOUND", None);

        let missing_artifact = dispatch_local(
            &MOBILE_CAPABILITY,
            &state,
            "mobile.artifact",
            json!({ "path": "/nonexistent/artifact.png" }),
        )
        .await
        .unwrap_err();
        assert_rpc_err(&missing_artifact, "NOT_FOUND", None);

        // Non-png artifact rejected with INVALID_INPUT.
        let artifacts_dir = state.store.artifacts_dir();
        std::fs::create_dir_all(&artifacts_dir).unwrap();
        let txt_path = artifacts_dir.join("notes.txt");
        std::fs::write(&txt_path, b"hello").unwrap();
        let bad_ext = dispatch_local(
            &MOBILE_CAPABILITY,
            &state,
            "mobile.artifact",
            json!({ "path": txt_path.to_string_lossy() }),
        )
        .await
        .unwrap_err();
        assert_rpc_err(&bad_ext, "INVALID_INPUT", None);

        // Task without mobileSpec rejects mobile.verify when no inline spec is provided.
        let ws = tempfile::tempdir().unwrap();
        let (task, _) = state
            .store
            .create_task(&test_launch_req("no mobile spec", ws.path()), "autonomy")
            .await
            .unwrap();
        let no_spec = dispatch_local(
            &MOBILE_CAPABILITY,
            &state,
            "mobile.verify",
            json!({ "taskId": task.id }),
        )
        .await
        .unwrap_err();
        assert_rpc_err(&no_spec, "INVALID_INPUT", None);

        // Unknown method returns METHOD_NOT_FOUND.
        let unknown = dispatch_local(&MOBILE_CAPABILITY, &state, "mobile.unknown", json!({}))
            .await
            .unwrap_err();
        assert_rpc_err(&unknown, "METHOD_NOT_FOUND", Some("method_not_found"));
    }
}
