use super::actor_from_auth;
use super::need_scope;
use super::registry::{RpcCapabilityModule, RpcContext, RpcFuture};
use crate::types::*;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

fn encode_dto<T: Serialize>(value: T) -> RpcResult<Value> {
    serde_json::to_value(value).map_err(|e| RpcError::internal(e.to_string()))
}

fn parse_params<T: DeserializeOwned>(params: Value, prefix: &str) -> RpcResult<T> {
    serde_json::from_value(params).map_err(|e| {
        if prefix.is_empty() {
            RpcError::invalid(e.to_string())
        } else {
            RpcError::invalid(format!("{prefix}{e}"))
        }
    })
}

pub(super) struct GitopsCapability;

pub(super) static GITOPS_CAPABILITY: GitopsCapability = GitopsCapability;

const METHODS: &[&str] = &[
    "repo.diff",
    "repo.diffFile",
    "repo.branchInfo",
    "repo.stage",
    "repo.unstage",
    "repo.discard",
    "repo.stageHunk",
    "repo.unstageHunk",
    "repo.discardHunk",
    "repo.commit",
    "repo.push",
    "repo.applyToBase",
    "repo.tree",
    "repo.file",
    "github.createDraftPr",
    "github.listPrs",
    "github.getPr",
    "github.getPrDiff",
    "github.getPrChecks",
    "github.getPrComments",
    "gitlab.listMrs",
    "gitlab.getMrDiff",
    "gitlab.createDraftMr",
    "gitlab.getConfig",
    "gitlab.setConfig",
    "gitlab.testConnection",
    "gitlab.listProjects",
    "gitlab.getMr",
    "mr.list",
];

impl RpcCapabilityModule for GitopsCapability {
    fn id(&self) -> &'static str {
        "gitops"
    }

    fn display_name(&self) -> &'static str {
        "GitOps & Repository"
    }

    fn description(&self) -> &'static str {
        "Repository diffs, staging/discard actions, file browsing, and GitLab merge requests"
    }

    fn required_scopes(&self) -> &'static [&'static str] {
        &["repo:read", "gitlab:read", "local:control"]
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
            let gitops = &state.app_runtime.gitops;
            match method {
                "repo.diff" => {
                    need_scope(auth, "repo:read")?;
                    let p = parse_params(params, "")?;
                    encode_dto(gitops.repo_diff(p, &actor).await.map_err(RpcError::from)?)
                }
                "repo.diffFile" => {
                    need_scope(auth, "repo:read")?;
                    let p = parse_params(params, "")?;
                    encode_dto(
                        gitops
                            .repo_diff_file(p, &actor)
                            .await
                            .map_err(RpcError::from)?,
                    )
                }
                "repo.branchInfo" => {
                    need_scope(auth, "repo:read")?;
                    let p = parse_params(params, "")?;
                    encode_dto(
                        gitops
                            .repo_branch_info(p, &actor)
                            .await
                            .map_err(RpcError::from)?,
                    )
                }
                "repo.commit" => {
                    need_scope(auth, "local:control")?;
                    let p = parse_params(params, "invalid repo.commit params: ")?;
                    encode_dto(
                        gitops
                            .repo_commit(p, &actor)
                            .await
                            .map_err(RpcError::from)?,
                    )
                }
                "repo.push" => {
                    need_scope(auth, "local:control")?;
                    let p = parse_params(params, "invalid repo.push params: ")?;
                    encode_dto(gitops.repo_push(p, &actor).await.map_err(RpcError::from)?)
                }
                "repo.applyToBase" => {
                    need_scope(auth, "local:control")?;
                    let p = parse_params(params, "invalid repo.applyToBase params: ")?;
                    encode_dto(
                        gitops
                            .repo_apply_to_base(p, &actor)
                            .await
                            .map_err(RpcError::from)?,
                    )
                }
                "github.createDraftPr" => {
                    need_scope(auth, "local:control")?;
                    let p = parse_params(params, "invalid github.createDraftPr params: ")?;
                    encode_dto(
                        gitops
                            .github_create_draft_pr(p, &actor)
                            .await
                            .map_err(RpcError::from)?,
                    )
                }
                "github.listPrs" => {
                    need_scope(auth, "repo:read")?;
                    let p = parse_params(params, "")?;
                    encode_dto(
                        gitops
                            .github_list_prs(p, &actor)
                            .await
                            .map_err(RpcError::from)?,
                    )
                }
                "github.getPr" => {
                    need_scope(auth, "repo:read")?;
                    let p = parse_params(params, "")?;
                    encode_dto(
                        gitops
                            .github_get_pr(p, &actor)
                            .await
                            .map_err(RpcError::from)?,
                    )
                }
                "github.getPrDiff" => {
                    need_scope(auth, "repo:read")?;
                    let p = parse_params(params, "")?;
                    encode_dto(
                        gitops
                            .github_get_pr_diff(p, &actor)
                            .await
                            .map_err(RpcError::from)?,
                    )
                }
                "github.getPrChecks" => {
                    need_scope(auth, "repo:read")?;
                    let p = parse_params(params, "")?;
                    encode_dto(
                        gitops
                            .github_get_pr_checks(p, &actor)
                            .await
                            .map_err(RpcError::from)?,
                    )
                }
                "github.getPrComments" => {
                    need_scope(auth, "repo:read")?;
                    let p = parse_params(params, "")?;
                    encode_dto(
                        gitops
                            .github_get_pr_comments(p, &actor)
                            .await
                            .map_err(RpcError::from)?,
                    )
                }
                "repo.stage" => {
                    need_scope(auth, "local:control")?;
                    let p = parse_params(params, "")?;
                    encode_dto(gitops.repo_stage(p, &actor).await.map_err(RpcError::from)?)
                }
                "repo.unstage" => {
                    need_scope(auth, "local:control")?;
                    let p = parse_params(params, "")?;
                    encode_dto(
                        gitops
                            .repo_unstage(p, &actor)
                            .await
                            .map_err(RpcError::from)?,
                    )
                }
                "repo.discard" => {
                    need_scope(auth, "local:control")?;
                    let p = parse_params(params, "")?;
                    encode_dto(
                        gitops
                            .repo_discard(p, &actor)
                            .await
                            .map_err(RpcError::from)?,
                    )
                }
                "repo.stageHunk" => {
                    need_scope(auth, "local:control")?;
                    let p = parse_params(params, "")?;
                    encode_dto(
                        gitops
                            .repo_stage_hunk(p, &actor)
                            .await
                            .map_err(RpcError::from)?,
                    )
                }
                "repo.unstageHunk" => {
                    need_scope(auth, "local:control")?;
                    let p = parse_params(params, "")?;
                    encode_dto(
                        gitops
                            .repo_unstage_hunk(p, &actor)
                            .await
                            .map_err(RpcError::from)?,
                    )
                }
                "repo.discardHunk" => {
                    need_scope(auth, "local:control")?;
                    let p = parse_params(params, "")?;
                    encode_dto(
                        gitops
                            .repo_discard_hunk(p, &actor)
                            .await
                            .map_err(RpcError::from)?,
                    )
                }
                "repo.tree" => {
                    need_scope(auth, "repo:read")?;
                    let p = parse_params(params, "")?;
                    encode_dto(gitops.repo_tree(p, &actor).await.map_err(RpcError::from)?)
                }
                "repo.file" => {
                    need_scope(auth, "repo:read")?;
                    let p = parse_params(params, "")?;
                    encode_dto(gitops.repo_file(p, &actor).await.map_err(RpcError::from)?)
                }
                "gitlab.listMrs" => {
                    need_scope(auth, "gitlab:read")?;
                    let pid = params
                        .get("projectId")
                        .or_else(|| params.get("project"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("projectId required"))?;
                    let st = params
                        .get("state")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    encode_dto(
                        gitops
                            .gitlab_list_mrs(pid, st)
                            .await
                            .map_err(RpcError::from)?,
                    )
                }
                "gitlab.getMrDiff" => {
                    need_scope(auth, "gitlab:read")?;
                    let (pid, iid) = req_project_and_iid(&params)?;
                    encode_dto(
                        gitops
                            .gitlab_get_mr_diff(pid, iid)
                            .await
                            .map_err(RpcError::from)?,
                    )
                }
                "gitlab.createDraftMr" => {
                    need_scope(auth, "local:control")?;
                    let mr = parse_draft_mr(&params)?;
                    encode_dto(
                        gitops
                            .gitlab_create_draft_mr(
                                mr.project_id,
                                mr.source_branch,
                                mr.target_branch,
                                mr.title,
                                mr.description,
                                mr.task_id,
                            )
                            .await
                            .map_err(RpcError::from)?,
                    )
                }
                "gitlab.getConfig" => {
                    need_scope(auth, "gitlab:read")?;
                    encode_dto(gitops.gitlab_get_config().await.map_err(RpcError::from)?)
                }
                "gitlab.setConfig" => {
                    need_scope(auth, "local:control")?;
                    let base_url = params
                        .get("baseUrl")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let token = params
                        .get("token")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    encode_dto(
                        gitops
                            .gitlab_set_config(base_url, token, &actor)
                            .await
                            .map_err(RpcError::from)?,
                    )
                }
                "gitlab.testConnection" => {
                    need_scope(auth, "gitlab:read")?;
                    encode_dto(
                        gitops
                            .gitlab_test_connection()
                            .await
                            .map_err(RpcError::from)?,
                    )
                }
                "gitlab.listProjects" => {
                    need_scope(auth, "gitlab:read")?;
                    let search = params
                        .get("search")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    encode_dto(
                        gitops
                            .gitlab_list_projects(search)
                            .await
                            .map_err(RpcError::from)?,
                    )
                }
                "gitlab.getMr" => {
                    need_scope(auth, "gitlab:read")?;
                    let (pid, iid) = req_project_and_iid(&params)?;
                    encode_dto(
                        gitops
                            .gitlab_get_mr(pid, iid)
                            .await
                            .map_err(RpcError::from)?,
                    )
                }
                "mr.list" => {
                    need_scope(auth, "gitlab:read")?;
                    let pid = params
                        .get("projectId")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let st = params
                        .get("state")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    encode_dto(gitops.mr_list(pid, st).await.map_err(RpcError::from)?)
                }

                _ => Err(
                    RpcError::new("METHOD_NOT_FOUND", format!("unknown method '{}'", method))
                        .with_reason("method_not_found"),
                ),
            }
        })
    }
}

fn req_project_and_iid(params: &Value) -> RpcResult<(&str, i64)> {
    let pid = params
        .get("projectId")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid("projectId required"))?;
    let iid = params
        .get("iid")
        .and_then(Value::as_i64)
        .ok_or_else(|| RpcError::invalid("iid required"))?;
    Ok((pid, iid))
}

struct DraftMrParams<'a> {
    project_id: &'a str,
    source_branch: &'a str,
    target_branch: &'a str,
    title: &'a str,
    description: &'a str,
    task_id: Option<String>,
}

fn parse_draft_mr(params: &Value) -> RpcResult<DraftMrParams<'_>> {
    let project_id = params
        .get("projectId")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid("projectId required"))?;
    let source_branch = params
        .get("sourceBranch")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid("sourceBranch required"))?;
    let target_branch = params
        .get("targetBranch")
        .and_then(Value::as_str)
        .unwrap_or("main");
    let title = params
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("Workstation 交付");
    let description = params
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("");
    let task_id = params
        .get("taskId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Ok(DraftMrParams {
        project_id,
        source_branch,
        target_branch,
        title,
        description,
        task_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AppState;
    use crate::server::registry::{local_test_auth, remote_test_auth};
    use serde_json::json;

    #[tokio::test]
    async fn gitlab_config_and_mr_list_handlers_work_without_network() {
        let (_dir, state) = AppState::for_test().await;
        let local_auth = local_test_auth();
        let local_ctx = RpcContext {
            state: &state,
            auth: &local_auth,
        };

        let initial = GITOPS_CAPABILITY
            .dispatch(&local_ctx, "gitlab.getConfig", json!({}))
            .await
            .unwrap();
        assert_eq!(initial["hasToken"], false);

        let bad_url = GITOPS_CAPABILITY
            .dispatch(
                &local_ctx,
                "gitlab.setConfig",
                json!({ "baseUrl": "http://gitlab.example.com" }),
            )
            .await
            .unwrap_err();
        assert_eq!(bad_url.code, "INVALID_INPUT");

        GITOPS_CAPABILITY
            .dispatch(
                &local_ctx,
                "gitlab.setConfig",
                json!({ "baseUrl": "https://gitlab.internal.example/" }),
            )
            .await
            .unwrap();
        let updated = GITOPS_CAPABILITY
            .dispatch(&local_ctx, "gitlab.getConfig", json!({}))
            .await
            .unwrap();
        assert_eq!(updated["baseUrl"], "https://gitlab.internal.example");

        let remote_read = remote_test_auth(&["gitlab:read"]);
        let remote_ctx = RpcContext {
            state: &state,
            auth: &remote_read,
        };
        let mrs = GITOPS_CAPABILITY
            .dispatch(&remote_ctx, "mr.list", json!({}))
            .await
            .unwrap();
        assert_eq!(mrs["mrs"].as_array().unwrap().len(), 0);

        let no_scope = remote_test_auth(&["task:read"]);
        let denied_ctx = RpcContext {
            state: &state,
            auth: &no_scope,
        };
        let denied = GITOPS_CAPABILITY
            .dispatch(&denied_ctx, "mr.list", json!({}))
            .await
            .unwrap_err();
        assert_eq!(denied.code, "POLICY_DENIED");

        // repo.diffFile enforces repo:read scope.
        let denied_diff_file = GITOPS_CAPABILITY
            .dispatch(
                &denied_ctx,
                "repo.diffFile",
                json!({ "cwd": ".", "path": "a.rs" }),
            )
            .await
            .unwrap_err();
        assert_eq!(denied_diff_file.code, "POLICY_DENIED");

        // repo.diff rejects unrecognized mode values.
        let bad_mode = GITOPS_CAPABILITY
            .dispatch(
                &local_ctx,
                "repo.diff",
                json!({ "cwd": ".", "mode": "invalid_mode" }),
            )
            .await
            .unwrap_err();
        assert_eq!(bad_mode.code, "INVALID_INPUT");
    }

    #[tokio::test]
    async fn repo_apply_to_base_enforces_scope_and_worktree_mode() {
        let (_dir, state) = AppState::for_test().await;

        // Missing local:control scope is rejected.
        let read_only = remote_test_auth(&["repo:read"]);
        let read_ctx = RpcContext {
            state: &state,
            auth: &read_only,
        };
        let denied = GITOPS_CAPABILITY
            .dispatch(&read_ctx, "repo.applyToBase", json!({ "taskId": "t_1" }))
            .await
            .unwrap_err();
        assert_eq!(denied.code, "POLICY_DENIED");

        // Non-worktree task is rejected cleanly.
        let repo_dir = tempfile::tempdir().unwrap();
        let req: LaunchRequest = serde_json::from_value(json!({
            "goal": "in-place task",
            "cwd": repo_dir.path().to_string_lossy(),
            "isolationMode": "in-place"
        }))
        .unwrap();
        let (task, _) = state.store.create_task(&req, "autonomy").await.unwrap();

        let local_auth = local_test_auth();
        let local_ctx = RpcContext {
            state: &state,
            auth: &local_auth,
        };
        let err = GITOPS_CAPABILITY
            .dispatch(&local_ctx, "repo.applyToBase", json!({ "taskId": task.id }))
            .await
            .unwrap_err();
        assert_eq!(err.code, "INVALID_INPUT");
        assert_eq!(err.reason_code.as_deref(), Some("not_worktree_task"));
    }

    #[tokio::test]
    async fn github_read_rpcs_enforce_repo_read_scope_and_validate_inputs() {
        let (_dir, state) = AppState::for_test().await;
        let no_scope = remote_test_auth(&["task:read"]);
        let denied_ctx = RpcContext {
            state: &state,
            auth: &no_scope,
        };
        for method in [
            "github.listPrs",
            "github.getPr",
            "github.getPrDiff",
            "github.getPrChecks",
            "github.getPrComments",
        ] {
            let err = GITOPS_CAPABILITY
                .dispatch(&denied_ctx, method, json!({}))
                .await
                .unwrap_err();
            assert_eq!(
                err.code, "POLICY_DENIED",
                "expected scope denial for {method}"
            );
        }

        let local_auth = local_test_auth();
        let local_ctx = RpcContext {
            state: &state,
            auth: &local_auth,
        };
        for method in [
            "github.getPr",
            "github.getPrDiff",
            "github.getPrChecks",
            "github.getPrComments",
        ] {
            let err = GITOPS_CAPABILITY
                .dispatch(&local_ctx, method, json!({ "number": 0 }))
                .await
                .unwrap_err();
            assert_eq!(
                err.code, "INVALID_INPUT",
                "expected invalid input for {method} with number=0"
            );
        }
    }
    #[tokio::test]
    async fn gitops_methods_enforce_scopes_validation_not_found_and_fs_handlers() {
        use crate::server::registry::{
            assert_missing_scopes_rejected, assert_rpc_err, dispatch_local, dispatch_remote,
        };

        let (_dir, state) = AppState::for_test().await;
        let ws_temp = tempfile::tempdir().unwrap();
        let ws_dir = ws_temp.path().join("repo_ws");
        std::fs::create_dir_all(ws_dir.join("src")).unwrap();
        std::fs::write(ws_dir.join("src/lib.rs"), "pub fn ok() {}\n").unwrap();

        // Table-driven scope enforcement across all 20 gitops methods.
        let scope_cases: Vec<(&str, Value, &[&str])> = vec![
            ("repo.diff", json!({}), &["gitlab:read"]),
            ("repo.branchInfo", json!({}), &["gitlab:read"]),
            ("repo.stage", json!({}), &["repo:read"]),
            ("repo.unstage", json!({}), &["repo:read"]),
            ("repo.discard", json!({}), &["repo:read"]),
            ("repo.commit", json!({}), &["repo:read"]),
            ("repo.push", json!({}), &["repo:read"]),
            ("repo.applyToBase", json!({}), &["repo:read"]),
            ("repo.tree", json!({}), &["gitlab:read"]),
            ("repo.file", json!({}), &["gitlab:read"]),
            ("github.createDraftPr", json!({}), &["repo:read"]),
            ("gitlab.listMrs", json!({}), &["repo:read"]),
            ("gitlab.getMrDiff", json!({}), &["repo:read"]),
            ("gitlab.createDraftMr", json!({}), &["gitlab:read"]),
            ("gitlab.getConfig", json!({}), &["repo:read"]),
            ("gitlab.setConfig", json!({}), &["gitlab:read"]),
            ("gitlab.testConnection", json!({}), &["repo:read"]),
            ("gitlab.listProjects", json!({}), &["repo:read"]),
            ("gitlab.getMr", json!({}), &["repo:read"]),
            ("mr.list", json!({}), &["repo:read"]),
        ];
        assert_missing_scopes_rejected(&GITOPS_CAPABILITY, &state, &scope_cases).await;

        // Invalid parameters across all parameter-validating methods.
        let ws_str = ws_dir.to_string_lossy().into_owned();
        let invalid_cases = [
            ("repo.branchInfo", json!({})),
            ("repo.stage", json!({})),
            ("repo.stage", json!({ "path": "a.rs" })),
            ("repo.unstage", json!({})),
            ("repo.discard", json!({})),
            ("repo.commit", json!({})),
            ("repo.commit", json!({ "cwd": ws_str, "message": 123 })),
            ("repo.push", json!({})),
            ("repo.push", json!({ "cwd": ws_str, "force": "nope" })),
            ("repo.tree", json!({})),
            ("repo.file", json!({})),
            ("repo.file", json!({ "cwd": ws_str })),
            ("github.createDraftPr", json!({})),
            (
                "github.createDraftPr",
                json!({ "cwd": ws_str, "title": 123 }),
            ),
            ("gitlab.listMrs", json!({})),
            ("gitlab.getMrDiff", json!({})),
            ("gitlab.getMrDiff", json!({ "projectId": "p" })),
            ("gitlab.createDraftMr", json!({})),
            ("gitlab.createDraftMr", json!({ "projectId": "p" })),
            ("gitlab.getMr", json!({})),
            ("gitlab.getMr", json!({ "projectId": "p" })),
        ];
        for (method, params) in invalid_cases {
            let err = dispatch_local(&GITOPS_CAPABILITY, &state, method, params)
                .await
                .unwrap_err();
            assert_rpc_err(&err, "INVALID_INPUT", None);
        }

        // Unknown taskId maps to NOT_FOUND.
        for (method, params) in [
            ("repo.diff", json!({ "taskId": "missing_task" })),
            ("repo.branchInfo", json!({ "taskId": "missing_task" })),
            (
                "repo.stage",
                json!({ "taskId": "missing_task", "path": "a.rs" }),
            ),
            (
                "repo.unstage",
                json!({ "taskId": "missing_task", "path": "a.rs" }),
            ),
            (
                "repo.discard",
                json!({ "taskId": "missing_task", "path": "a.rs" }),
            ),
            ("repo.commit", json!({ "taskId": "missing_task" })),
            ("repo.push", json!({ "taskId": "missing_task" })),
            ("github.createDraftPr", json!({ "taskId": "missing_task" })),
        ] {
            let err = dispatch_local(&GITOPS_CAPABILITY, &state, method, params)
                .await
                .unwrap_err();
            assert_rpc_err(&err, "NOT_FOUND", None);
        }

        // Remote gitlab.setConfig is rejected as local_only even with local:control.
        let remote_err = dispatch_remote(
            &GITOPS_CAPABILITY,
            &state,
            &["local:control"],
            "gitlab.setConfig",
            json!({ "baseUrl": "https://gitlab.example.com" }),
        )
        .await
        .unwrap_err();
        assert_rpc_err(&remote_err, "POLICY_DENIED", Some("local_only"));

        // In-process filesystem handlers: repo.tree and repo.file.
        let tree = dispatch_local(
            &GITOPS_CAPABILITY,
            &state,
            "repo.tree",
            json!({ "cwd": ws_dir.to_string_lossy() }),
        )
        .await
        .unwrap();
        assert!(tree.get("entries").and_then(Value::as_array).is_some());

        let file = dispatch_local(
            &GITOPS_CAPABILITY,
            &state,
            "repo.file",
            json!({ "cwd": ws_dir.to_string_lossy(), "path": "src/lib.rs" }),
        )
        .await
        .unwrap();
        assert!(
            file["content"]
                .as_str()
                .unwrap_or("")
                .contains("pub fn ok()")
        );

        // Unconfigured GitLab client rejects testConnection / listProjects without network.
        let tc_err = dispatch_local(
            &GITOPS_CAPABILITY,
            &state,
            "gitlab.testConnection",
            json!({}),
        )
        .await
        .unwrap_err();
        assert_eq!(tc_err.code, "UPSTREAM_ERROR");
        let lp_err = dispatch_local(&GITOPS_CAPABILITY, &state, "gitlab.listProjects", json!({}))
            .await
            .unwrap_err();
        assert_eq!(lp_err.code, "UPSTREAM_ERROR");

        let unknown = dispatch_local(&GITOPS_CAPABILITY, &state, "gitops.unknown", json!({}))
            .await
            .unwrap_err();
        assert_rpc_err(&unknown, "METHOD_NOT_FOUND", Some("method_not_found"));
    }
}
