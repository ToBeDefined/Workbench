use super::actor_from_auth;
use super::need_scope;
use super::registry::{RpcCapabilityModule, RpcContext, RpcFuture};
use crate::types::*;
use serde_json::Value;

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
            let actor = actor_from_auth(auth);
            match method {
                "mobile.devices" => {
                    need_scope(auth, "evidence:read")?;
                    let platform = params
                        .get("platform")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    state
                        .app_runtime
                        .mobile
                        .devices(platform, &actor)
                        .await
                        .map_err(RpcError::from)
                }

                "mobile.runs" => {
                    need_scope(auth, "evidence:read")?;
                    let tid = params
                        .get("taskId")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let lim = params.get("limit").and_then(Value::as_i64).unwrap_or(20);
                    state
                        .app_runtime
                        .mobile
                        .runs(tid, lim)
                        .await
                        .map_err(RpcError::from)
                }

                "mobile.artifact" => {
                    need_scope(auth, "evidence:read")?;
                    let path = params
                        .get("path")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("path required"))?;
                    state
                        .app_runtime
                        .mobile
                        .artifact(path)
                        .await
                        .map_err(RpcError::from)
                }

                "mobile.verify" => {
                    need_scope(auth, "task:submit")?;
                    let req = parse_mobile_verify_request(&params)?;
                    state
                        .app_runtime
                        .mobile
                        .verify(req, &actor)
                        .await
                        .map_err(RpcError::from)
                }

                "mobile.boot" => {
                    need_scope(auth, "local:control")?;
                    let dk = params
                        .get("deviceKey")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("deviceKey required"))?;
                    state
                        .app_runtime
                        .mobile
                        .boot(dk)
                        .await
                        .map_err(RpcError::from)
                }

                "mobile.shutdown" => {
                    need_scope(auth, "local:control")?;
                    let dk = params
                        .get("deviceKey")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("deviceKey required"))?;
                    state
                        .app_runtime
                        .mobile
                        .shutdown(dk)
                        .await
                        .map_err(RpcError::from)
                }

                _ => Err(
                    RpcError::new("METHOD_NOT_FOUND", format!("unknown method '{}'", method))
                        .with_reason("method_not_found"),
                ),
            }
        })
    }
}

fn parse_mobile_verify_request(
    params: &Value,
) -> RpcResult<workstation_application::MobileVerifyRequest> {
    let inline_spec = match params.get("spec") {
        Some(sv) => Some(
            serde_json::from_value(sv.clone())
                .map_err(|e| RpcError::invalid(format!("invalid mobile spec: {}", e)))?,
        ),
        None => None,
    };
    Ok(workstation_application::MobileVerifyRequest {
        task_id: params
            .get("taskId")
            .and_then(Value::as_str)
            .map(str::to_string),
        inline_spec,
        explicit_cwd: params
            .get("cwd")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        background: params
            .get("background")
            .and_then(Value::as_bool)
            .unwrap_or(true),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AppState;
    use crate::server::registry::{local_test_auth, remote_test_auth};
    use crate::store::test_launch_req;
    use serde_json::json;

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
