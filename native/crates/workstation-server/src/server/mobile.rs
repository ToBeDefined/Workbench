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
                    let tools = crate::mobile::MobileToolBins::from(&state.config);
                    Ok(crate::mobile::list_mobile_devices(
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
                "mobile.verify" => {
                    need_scope(auth, "task:submit")?;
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
                    let inline_spec = params.get("spec").is_some();
                    let m_spec: crate::mobile::MobileVerifySpec = if let Some(sv) =
                        params.get("spec")
                    {
                        serde_json::from_value(sv.clone())
                            .map_err(|e| RpcError::invalid(format!("invalid mobile spec: {}", e)))?
                    } else if let Some(tid) = &tid_opt {
                        if let Some(ms) = state.store.get_task_mobile_spec(tid).await {
                            ms
                        } else {
                            return Err(RpcError::invalid(
                                "no mobileSpec on task and no spec param provided",
                            ));
                        }
                    } else {
                        return Err(RpcError::invalid("either taskId or spec is required"));
                    };
                    crate::mobile::validate_mobile_spec(&m_spec).map_err(RpcError::invalid)?;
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
                            crate::workspace::resolve_allowed_workspace_root(state, auth, eff)
                                .await?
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
                        check_remote_verify_commands(
                            auth,
                            &[bc.to_string()],
                            &cwd_str,
                            task_profile,
                        )?;
                    }
                    let policy_profile =
                        if auth.full && crate::policy::autonomy_rank(task_profile) < 3 {
                            "A3".to_string()
                        } else {
                            task_profile.to_string()
                        };
                    let run_task_id =
                        tid_opt.unwrap_or_else(|| format!("adhoc_{}", &new_id("mvr")[..10]));
                    let st_c = state.store.clone();
                    let tools = crate::mobile::MobileToolBins::from(&state.config);
                    if params
                        .get("background")
                        .and_then(Value::as_bool)
                        .unwrap_or(true)
                    {
                        let bg_tid = run_task_id.clone();
                        tokio::spawn(async move {
                            let r = crate::mobile::run_mobile_verify_with_policy(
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
                        let r = crate::mobile::run_mobile_verify_with_policy(
                            &st_c,
                            &run_task_id,
                            &cwd_p,
                            &m_spec,
                            &tools,
                            &policy_profile,
                        )
                        .await;
                        Ok(crate::mobile::to_value(&r))
                    }
                }
                "mobile.boot" => {
                    need_scope(auth, "local:control")?;
                    let dk = params
                        .get("deviceKey")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("deviceKey required"))?;
                    let tools = crate::mobile::MobileToolBins::from(&state.config);
                    Ok(json!({ "ok": crate::mobile::boot_mobile_device(dk, &tools).await? }))
                }
                "mobile.shutdown" => {
                    need_scope(auth, "local:control")?;
                    let dk = params
                        .get("deviceKey")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("deviceKey required"))?;
                    let tools = crate::mobile::MobileToolBins::from(&state.config);
                    Ok(json!({ "ok": crate::mobile::shutdown_mobile_device(dk, &tools).await? }))
                }
                _ => Err(
                    RpcError::new("METHOD_NOT_FOUND", format!("unknown method '{}'", method))
                        .with_reason("method_not_found"),
                ),
            }
        })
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
        let workspace_dir = tempfile::tempdir().unwrap();
        state
            .store
            .import_pool_slots(
                vec![workspace_dir.path().to_string_lossy().into_owned()],
                vec!["mobile-rpc-test".into()],
                None,
            )
            .await
            .unwrap();
        let (task, _) = state
            .store
            .create_task(
                &test_launch_req("mobile rpc test", workspace_dir.path()),
                "autonomy",
            )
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
}
