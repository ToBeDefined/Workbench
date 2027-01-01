use super::need_scope;
use super::registry::{RpcCapabilityModule, RpcContext, RpcFuture};
use crate::types::*;
use serde_json::{Value, json};

pub(super) struct GitopsCapability;

pub(super) static GITOPS_CAPABILITY: GitopsCapability = GitopsCapability;

const METHODS: &[&str] = &[
    "repo.diff",
    "repo.diffFile",
    "repo.branchInfo",
    "repo.stage",
    "repo.unstage",
    "repo.discard",
    "repo.commit",
    "repo.push",
    "repo.applyToBase",
    "repo.tree",
    "repo.file",
    "github.createDraftPr",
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

fn is_truthy_setting(val: Option<String>) -> bool {
    val.map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
}

async fn resolve_git_trust_options(state: &crate::AppState) -> crate::gitops::GitTrustOptions {
    let allow_hooks = state.config.git_allow_hooks
        || is_truthy_setting(state.store.meta_get("git.allowHooks").await);
    let allow_custom_ssh_command = state.config.git_allow_custom_ssh_command
        || is_truthy_setting(state.store.meta_get("git.allowCustomSshCommand").await);
    crate::gitops::GitTrustOptions {
        allow_hooks,
        allow_custom_ssh_command,
    }
}

async fn resolve_gitops_target(
    ctx: &RpcContext<'_>,
    params: &Value,
) -> RpcResult<(std::path::PathBuf, Option<String>)> {
    let tid = params
        .get("taskId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(ref task_id) = tid {
        let task = ctx
            .state
            .store
            .get_task(task_id)
            .await?
            .ok_or_else(|| RpcError::not_found("task not found"))?;
        let eff = task.effective_cwd.trim();
        let wt_root = ctx.state.config.home.join("worktrees");
        if let (Ok(canon_eff), Ok(canon_wt)) =
            (std::fs::canonicalize(eff), std::fs::canonicalize(&wt_root))
            && canon_eff.starts_with(&canon_wt)
            && !crate::drivers::has_sensitive_dir_component(&canon_eff)
        {
            return Ok((canon_eff, tid));
        }
        let canon =
            crate::workspace::resolve_allowed_workspace_root(ctx.state, ctx.auth, eff).await?;
        return Ok((canon, tid));
    }
    let cwd = params
        .get("cwd")
        .or_else(|| params.get("repoPath"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid("taskId or cwd required"))?;
    let canon = crate::workspace::resolve_allowed_workspace_root(ctx.state, ctx.auth, cwd).await?;
    Ok((canon, None))
}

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
            match method {
                "repo.diff" => {
                    need_scope(auth, "repo:read")?;
                    handle_repo_diff(state, auth, &params).await
                }

                "repo.diffFile" => {
                    need_scope(auth, "repo:read")?;
                    handle_repo_diff_file(ctx, &params).await
                }

                "repo.branchInfo" => {
                    need_scope(auth, "repo:read")?;
                    let (canon_cwd, tid) = resolve_gitops_target(ctx, &params).await?;
                    let info = crate::gitops::repo_branch_info(&canon_cwd, tid.as_deref()).await?;
                    serde_json::to_value(info).map_err(RpcError::internal)
                }

                "repo.commit" => {
                    need_scope(auth, "local:control")?;
                    let (canon_cwd, _) = resolve_gitops_target(ctx, &params).await?;
                    let req: RepoCommitRequest = serde_json::from_value(params).map_err(|e| {
                        RpcError::invalid(format!("invalid repo.commit params: {}", e))
                    })?;
                    let trust = resolve_git_trust_options(state).await;
                    let resp =
                        crate::gitops::repo_commit_with_options(&canon_cwd, &req, trust).await?;
                    serde_json::to_value(resp).map_err(RpcError::internal)
                }

                "repo.push" => {
                    need_scope(auth, "local:control")?;
                    let (canon_cwd, _) = resolve_gitops_target(ctx, &params).await?;
                    let req: RepoPushRequest = serde_json::from_value(params).map_err(|e| {
                        RpcError::invalid(format!("invalid repo.push params: {}", e))
                    })?;
                    let trust = resolve_git_trust_options(state).await;
                    let resp =
                        crate::gitops::repo_push_with_options(&canon_cwd, &req, trust).await?;
                    serde_json::to_value(resp).map_err(RpcError::internal)
                }

                "repo.applyToBase" => {
                    need_scope(auth, "local:control")?;
                    handle_repo_apply_to_base(ctx, &params).await
                }

                "github.createDraftPr" => {
                    need_scope(auth, "local:control")?;
                    let (canon_cwd, _) = resolve_gitops_target(ctx, &params).await?;
                    let req: GithubCreateDraftPrRequest =
                        serde_json::from_value(params).map_err(|e| {
                            RpcError::invalid(format!("invalid github.createDraftPr params: {}", e))
                        })?;
                    let resp = crate::gitops::github_create_draft_pr(&canon_cwd, &req).await?;
                    serde_json::to_value(resp).map_err(RpcError::internal)
                }

                "repo.stage" => {
                    need_scope(auth, "local:control")?;
                    let path = params
                        .get("path")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("path required"))?;
                    let (canon_cwd, _) = resolve_gitops_target(ctx, &params).await?;
                    crate::gitops::repo_stage(&canon_cwd, path).await
                }

                "repo.unstage" => {
                    need_scope(auth, "local:control")?;
                    let path = params
                        .get("path")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("path required"))?;
                    let (canon_cwd, _) = resolve_gitops_target(ctx, &params).await?;
                    crate::gitops::repo_unstage(&canon_cwd, path).await
                }

                "repo.discard" => {
                    need_scope(auth, "local:control")?;
                    let path = params
                        .get("path")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("path required"))?;
                    let (canon_cwd, tid) = resolve_gitops_target(ctx, &params).await?;
                    let protected_paths = if let Some(ref task_id) = tid {
                        state
                            .store
                            .get_task(task_id)
                            .await?
                            .map(|t| t.protected_paths)
                            .unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    crate::gitops::repo_discard(&canon_cwd, path, &protected_paths).await
                }

                "repo.tree" => {
                    need_scope(auth, "repo:read")?;
                    let cwd = params
                        .get("cwd")
                        .or_else(|| params.get("repoPath"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("cwd required"))?;
                    let sub = params.get("subdir").and_then(Value::as_str).unwrap_or("");
                    let lim = params.get("limit").and_then(Value::as_i64).unwrap_or(300);
                    let canon_cwd =
                        crate::workspace::resolve_allowed_workspace_root(state, auth, cwd).await?;
                    crate::gitops::repo_tree(&canon_cwd, sub, lim, &state.config.home).await
                }
                "repo.file" => {
                    need_scope(auth, "repo:read")?;
                    let cwd = params
                        .get("cwd")
                        .or_else(|| params.get("repoPath"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("cwd required"))?;
                    let rel = params
                        .get("path")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("path required"))?;
                    let canon_cwd =
                        crate::workspace::resolve_allowed_workspace_root(state, auth, cwd).await?;
                    crate::gitops::repo_read_file(&canon_cwd, rel, &state.config.home).await
                }
                "gitlab.listMrs" => {
                    need_scope(auth, "gitlab:read")?;
                    let pid = params
                        .get("projectId")
                        .or_else(|| params.get("project"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("projectId required"))?;
                    state
                        .gitlab
                        .list_mrs(pid, params.get("state").and_then(Value::as_str))
                        .await
                }

                "gitlab.getMrDiff" => {
                    need_scope(auth, "gitlab:read")?;
                    let pid = params
                        .get("projectId")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("projectId required"))?;
                    let iid = params
                        .get("iid")
                        .and_then(Value::as_i64)
                        .ok_or_else(|| RpcError::invalid("iid required"))?;
                    let (files, patch, summary) = state.gitlab.get_mr_diff(pid, iid).await?;
                    Ok(
                        json!({ "files": files, "count": files.len(), "patch": patch, "summary": summary }),
                    )
                }

                "gitlab.createDraftMr" => {
                    need_scope(auth, "local:control")?;
                    handle_gitlab_create_draft_mr(state, &params).await
                }

                "gitlab.getConfig" => {
                    need_scope(auth, "gitlab:read")?;
                    Ok(state.gitlab.public_config().await)
                }
                "gitlab.setConfig" => {
                    need_scope(auth, "local:control")?;
                    handle_gitlab_set_config(state, auth, &params).await
                }
                "gitlab.testConnection" => {
                    need_scope(auth, "gitlab:read")?;
                    state.gitlab.test_connection().await
                }
                "gitlab.listProjects" => {
                    need_scope(auth, "gitlab:read")?;
                    state
                        .gitlab
                        .list_projects(params.get("search").and_then(Value::as_str))
                        .await
                }
                "gitlab.getMr" => {
                    need_scope(auth, "gitlab:read")?;
                    let pid = params
                        .get("projectId")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("projectId required"))?;
                    let iid = params
                        .get("iid")
                        .and_then(Value::as_i64)
                        .ok_or_else(|| RpcError::invalid("iid required"))?;
                    state.gitlab.get_mr(pid, iid).await
                }

                "mr.list" => {
                    need_scope(auth, "gitlab:read")?;
                    if let Some(pid) = params.get("projectId").and_then(Value::as_str) {
                        return state
                            .gitlab
                            .list_mrs(pid, params.get("state").and_then(Value::as_str))
                            .await;
                    }
                    Ok(
                        json!({ "mrs": [], "note": "pass projectId to query GitLab via gitlab.listMrs" }),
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

async fn handle_repo_apply_to_base(ctx: &RpcContext<'_>, params: &Value) -> RpcResult<Value> {
    let req: RepoApplyToBaseRequest = serde_json::from_value(params.clone())
        .map_err(|e| RpcError::invalid(format!("invalid repo.applyToBase params: {}", e)))?;
    let task_id = req.task_id.trim();
    if task_id.is_empty() {
        return Err(RpcError::invalid("taskId required"));
    }
    let task = ctx
        .state
        .store
        .get_task(task_id)
        .await?
        .ok_or_else(|| RpcError::not_found("task not found"))?;
    if task.workspace_mode != "worktree" {
        return Err(RpcError::invalid(format!(
            "task '{}' is running in '{}' mode, not 'worktree' mode",
            task.id, task.workspace_mode
        ))
        .with_reason("not_worktree_task"));
    }

    let canon_base =
        crate::workspace::resolve_allowed_workspace_root(ctx.state, ctx.auth, &task.cwd).await?;
    let eff = task.effective_cwd.trim();
    let wt_root = ctx.state.config.home.join("worktrees");
    let canon_wt = if let (Ok(canon_eff), Ok(canon_wt_root)) =
        (std::fs::canonicalize(eff), std::fs::canonicalize(&wt_root))
        && canon_eff.starts_with(&canon_wt_root)
        && !crate::drivers::has_sensitive_dir_component(&canon_eff)
    {
        canon_eff
    } else {
        crate::workspace::resolve_allowed_workspace_root(ctx.state, ctx.auth, eff).await?
    };

    let trust = resolve_git_trust_options(ctx.state).await;
    let resp =
        crate::gitops::repo_apply_to_base_with_options(&canon_wt, &canon_base, &task.id, trust)
            .await?;
    serde_json::to_value(resp).map_err(RpcError::internal)
}

async fn handle_repo_diff(
    state: &crate::AppState,
    auth: &super::ConnAuth,
    params: &Value,
) -> RpcResult<Value> {
    let mode = crate::gitops::RepoDiffMode::parse(params.get("mode").and_then(Value::as_str))?;
    let cwd_str = params
        .get("cwd")
        .or_else(|| params.get("repoPath"))
        .and_then(Value::as_str)
        .map(|s| s.to_string());
    let cwd = if let Some(c) = cwd_str {
        c
    } else if let Some(tid) = params.get("taskId").and_then(Value::as_str) {
        state
            .store
            .get_task(tid)
            .await?
            .ok_or_else(|| RpcError::not_found("task not found"))?
            .effective_cwd
    } else {
        ".".into()
    };
    let canon_cwd = crate::workspace::resolve_allowed_workspace_root(state, auth, &cwd).await?;
    let selected_path = match params
        .get("selectedPath")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => {
            let norm = crate::gitops::validate_repo_rel_path(&canon_cwd, raw)?;
            if crate::drivers::has_sensitive_dir_component(std::path::Path::new(&norm)) {
                return Err(
                    RpcError::forbidden("sensitive path rejected").with_reason("sensitive_path")
                );
            }
            Some(norm)
        }
        None => None,
    };
    let (files, patch, summary) =
        crate::gitops::repo_diff_with_options(&canon_cwd, mode, selected_path.as_deref()).await?;
    Ok(json!({ "files": files, "patch": patch, "summary": summary }))
}

async fn handle_repo_diff_file(ctx: &RpcContext<'_>, params: &Value) -> RpcResult<Value> {
    let path = params
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid("path required"))?;
    let (canon_cwd, _) = resolve_gitops_target(ctx, params).await?;
    let entry = crate::gitops::repo_diff_file(&canon_cwd, path).await?;
    serde_json::to_value(entry).map_err(RpcError::internal)
}

async fn handle_gitlab_create_draft_mr(
    state: &crate::AppState,
    params: &Value,
) -> RpcResult<Value> {
    let pid = params
        .get("projectId")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid("projectId required"))?;
    let sb = params
        .get("sourceBranch")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid("sourceBranch required"))?;
    let tb = params
        .get("targetBranch")
        .and_then(Value::as_str)
        .unwrap_or("main");
    let title = params
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("Workstation 交付");
    let desc = params
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("");
    state.gitlab.create_draft_mr(pid, sb, tb, title, desc).await
}

async fn handle_gitlab_set_config(
    state: &crate::AppState,
    auth: &super::ConnAuth,
    params: &Value,
) -> RpcResult<Value> {
    if !auth.full {
        return Err(RpcError::forbidden(
            "GitLab credentials can only be configured from local UDS",
        )
        .with_reason("local_only"));
    }
    if let Some(u) = params
        .get("baseUrl")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        state.gitlab.set_base_url(u).await?;
    }
    if let Some(t) = params.get("token").and_then(Value::as_str) {
        state.gitlab.save_token(t).await?;
    }
    Ok(state.gitlab.public_config().await)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AppState;
    use crate::server::registry::{local_test_auth, remote_test_auth};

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

        // Rejects non-https non-loopback URL.
        let bad_url = GITOPS_CAPABILITY
            .dispatch(
                &local_ctx,
                "gitlab.setConfig",
                json!({ "baseUrl": "http://gitlab.example.com" }),
            )
            .await
            .unwrap_err();
        assert_eq!(bad_url.code, "INVALID_INPUT");

        // Accepts valid https URL and persists to store meta.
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

        // mr.list without projectId returns empty list note without hitting network.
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

        // Missing gitlab:read scope is rejected.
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
}
