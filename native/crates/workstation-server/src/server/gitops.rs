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

fn is_truthy_setting(val: Option<String>) -> bool {
    val.map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
}

fn require_str_param<'a>(
    params: &'a Value,
    primary: &str,
    alias: Option<&str>,
    msg: &str,
) -> RpcResult<&'a str> {
    params
        .get(primary)
        .or_else(|| alias.and_then(|a| params.get(a)))
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid(msg))
}

fn require_i64_param(params: &Value, key: &str, msg: &str) -> RpcResult<i64> {
    params
        .get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| RpcError::invalid(msg))
}

fn parse_repo_tree_params(params: &Value) -> RpcResult<(&str, &str, i64)> {
    let cwd = require_str_param(params, "cwd", Some("repoPath"), "cwd required")?;
    let sub = params.get("subdir").and_then(Value::as_str).unwrap_or("");
    let lim = params.get("limit").and_then(Value::as_i64).unwrap_or(300);
    Ok((cwd, sub, lim))
}

fn parse_repo_file_params(params: &Value) -> RpcResult<(&str, &str)> {
    let cwd = require_str_param(params, "cwd", Some("repoPath"), "cwd required")?;
    let rel = require_str_param(params, "path", None, "path required")?;
    Ok((cwd, rel))
}

#[derive(Debug)]
struct GitlabDraftMrParams<'a> {
    project_id: &'a str,
    source_branch: &'a str,
    target_branch: &'a str,
    title: &'a str,
    description: &'a str,
}

fn parse_gitlab_create_draft_mr_params(params: &Value) -> RpcResult<GitlabDraftMrParams<'_>> {
    let project_id = require_str_param(params, "projectId", None, "projectId required")?;
    let source_branch = require_str_param(params, "sourceBranch", None, "sourceBranch required")?;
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
    Ok(GitlabDraftMrParams {
        project_id,
        source_branch,
        target_branch,
        title,
        description,
    })
}

fn check_gitlab_set_config_auth(auth: &super::ConnAuth) -> RpcResult<()> {
    if !auth.full {
        return Err(RpcError::forbidden(
            "GitLab credentials can only be configured from local UDS",
        )
        .with_reason("local_only"));
    }
    Ok(())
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

async fn load_task_protected_paths(
    state: &crate::AppState,
    task_id: Option<&str>,
) -> RpcResult<Vec<String>> {
    if let Some(tid) = task_id {
        Ok(state
            .store
            .get_task(tid)
            .await?
            .map(|t| t.protected_paths)
            .unwrap_or_default())
    } else {
        Ok(Vec::new())
    }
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
                    handle_github_create_draft_pr(ctx, params).await
                }

                "github.listPrs" => {
                    need_scope(auth, "repo:read")?;
                    handle_github_list_prs(ctx, &params).await
                }

                "github.getPr" => {
                    need_scope(auth, "repo:read")?;
                    handle_github_get_pr(ctx, &params).await
                }

                "github.getPrDiff" => {
                    need_scope(auth, "repo:read")?;
                    handle_github_get_pr_diff(ctx, &params).await
                }

                "github.getPrChecks" => {
                    need_scope(auth, "repo:read")?;
                    handle_github_get_pr_checks(ctx, &params).await
                }

                "github.getPrComments" => {
                    need_scope(auth, "repo:read")?;
                    handle_github_get_pr_comments(ctx, &params).await
                }

                "repo.stage" => {
                    need_scope(auth, "local:control")?;
                    let path = require_str_param(&params, "path", None, "path required")?;
                    let (canon_cwd, _) = resolve_gitops_target(ctx, &params).await?;
                    crate::gitops::repo_stage(&canon_cwd, path).await
                }

                "repo.unstage" => {
                    need_scope(auth, "local:control")?;
                    let path = require_str_param(&params, "path", None, "path required")?;
                    let (canon_cwd, _) = resolve_gitops_target(ctx, &params).await?;
                    crate::gitops::repo_unstage(&canon_cwd, path).await
                }

                "repo.discard" => {
                    need_scope(auth, "local:control")?;
                    let path = require_str_param(&params, "path", None, "path required")?;
                    let (canon_cwd, tid) = resolve_gitops_target(ctx, &params).await?;
                    let protected_paths = load_task_protected_paths(state, tid.as_deref()).await?;
                    crate::gitops::repo_discard(&canon_cwd, path, &protected_paths).await
                }

                "repo.stageHunk" => {
                    need_scope(auth, "local:control")?;
                    let path = params
                        .get("path")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("path required"))?;
                    let patch = params
                        .get("patch")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("patch required"))?;
                    let (canon_cwd, _) = resolve_gitops_target(ctx, &params).await?;
                    crate::gitops::repo_stage_hunk(&canon_cwd, path, patch).await
                }

                "repo.unstageHunk" => {
                    need_scope(auth, "local:control")?;
                    let path = params
                        .get("path")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("path required"))?;
                    let patch = params
                        .get("patch")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("patch required"))?;
                    let (canon_cwd, _) = resolve_gitops_target(ctx, &params).await?;
                    crate::gitops::repo_unstage_hunk(&canon_cwd, path, patch).await
                }

                "repo.discardHunk" => {
                    need_scope(auth, "local:control")?;
                    let path = params
                        .get("path")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("path required"))?;
                    let patch = params
                        .get("patch")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("patch required"))?;
                    let (canon_cwd, tid) = resolve_gitops_target(ctx, &params).await?;
                    let protected_paths = load_task_protected_paths(state, tid.as_deref()).await?;
                    crate::gitops::repo_discard_hunk(&canon_cwd, path, patch, &protected_paths)
                        .await
                }

                "repo.tree" => {
                    need_scope(auth, "repo:read")?;
                    let (cwd, sub, lim) = parse_repo_tree_params(&params)?;
                    let canon_cwd =
                        crate::workspace::resolve_allowed_workspace_root(state, auth, cwd).await?;
                    crate::gitops::repo_tree(&canon_cwd, sub, lim, &state.config.home).await
                }
                "repo.file" => {
                    need_scope(auth, "repo:read")?;
                    let (cwd, rel) = parse_repo_file_params(&params)?;
                    let canon_cwd =
                        crate::workspace::resolve_allowed_workspace_root(state, auth, cwd).await?;
                    crate::gitops::repo_read_file(&canon_cwd, rel, &state.config.home).await
                }
                "gitlab.listMrs" => {
                    need_scope(auth, "gitlab:read")?;
                    let pid = require_str_param(
                        &params,
                        "projectId",
                        Some("project"),
                        "projectId required",
                    )?;
                    state
                        .gitlab
                        .list_mrs(pid, params.get("state").and_then(Value::as_str))
                        .await
                }

                "gitlab.getMrDiff" => {
                    need_scope(auth, "gitlab:read")?;
                    let pid = require_str_param(&params, "projectId", None, "projectId required")?;
                    let iid = require_i64_param(&params, "iid", "iid required")?;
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
                    let pid = require_str_param(&params, "projectId", None, "projectId required")?;
                    let iid = require_i64_param(&params, "iid", "iid required")?;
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

fn parse_pr_number(params: &Value) -> RpcResult<i64> {
    params
        .get("number")
        .or_else(|| params.get("prNumber"))
        .or_else(|| params.get("iid"))
        .and_then(Value::as_i64)
        .filter(|n| *n > 0)
        .ok_or_else(|| RpcError::invalid("positive PR number required"))
}

async fn handle_github_create_draft_pr(ctx: &RpcContext<'_>, params: Value) -> RpcResult<Value> {
    let (canon_cwd, tid) = resolve_gitops_target(ctx, &params).await?;
    let req: GithubCreateDraftPrRequest = serde_json::from_value(params)
        .map_err(|e| RpcError::invalid(format!("invalid github.createDraftPr params: {}", e)))?;
    let resp = crate::gitops::github_create_draft_pr(&canon_cwd, &req).await?;
    if let Some(ref task_id) = tid {
        let (code, head_out, _) =
            crate::gitops::run_git(&canon_cwd, &["rev-parse", "HEAD"], 5_000).await;
        let head_sha = (code == 0)
            .then(|| head_out.trim().to_string())
            .filter(|s| !s.is_empty());
        let _ = ctx
            .state
            .store
            .set_task_pr_link(
                task_id,
                "github",
                &resp.url,
                resp.number,
                head_sha.as_deref(),
                Some("pending"),
            )
            .await;
    }
    serde_json::to_value(resp).map_err(RpcError::internal)
}

async fn handle_github_list_prs(ctx: &RpcContext<'_>, params: &Value) -> RpcResult<Value> {
    let (canon_cwd, _) = resolve_gitops_target(ctx, params).await?;
    let state = params.get("state").and_then(Value::as_str);
    let limit = params.get("limit").and_then(Value::as_i64);
    let resp = crate::gitops::github_list_prs(&canon_cwd, state, limit).await?;
    serde_json::to_value(resp).map_err(RpcError::internal)
}

async fn handle_github_get_pr(ctx: &RpcContext<'_>, params: &Value) -> RpcResult<Value> {
    let (canon_cwd, tid) = resolve_gitops_target(ctx, params).await?;
    let number = parse_pr_number(params)?;
    let resp = crate::gitops::github_get_pr(&canon_cwd, number).await?;
    if let Some(ref task_id) = tid
        && let Ok(Some(task)) = ctx.state.store.get_task(task_id).await
        && task.pr_provider.as_deref() == Some("github")
        && task.pr_number == Some(number)
        && !resp.ci_status.is_empty()
        && resp.ci_status != "none"
    {
        let _ = ctx
            .state
            .store
            .set_task_ci_status(
                task_id,
                &resp.ci_status,
                (!resp.head_sha.is_empty()).then_some(resp.head_sha.as_str()),
            )
            .await;
    }
    serde_json::to_value(resp).map_err(RpcError::internal)
}

async fn handle_github_get_pr_diff(ctx: &RpcContext<'_>, params: &Value) -> RpcResult<Value> {
    let (canon_cwd, _) = resolve_gitops_target(ctx, params).await?;
    let number = parse_pr_number(params)?;
    let (files, patch, summary) = crate::gitops::github_get_pr_diff(&canon_cwd, number).await?;
    Ok(json!({ "files": files, "count": files.len(), "patch": patch, "summary": summary }))
}

async fn handle_github_get_pr_checks(ctx: &RpcContext<'_>, params: &Value) -> RpcResult<Value> {
    let (canon_cwd, tid) = resolve_gitops_target(ctx, params).await?;
    let number = parse_pr_number(params)?;
    let resp = crate::gitops::github_get_pr_checks(&canon_cwd, number).await?;
    if let Some(ref task_id) = tid
        && let Ok(Some(task)) = ctx.state.store.get_task(task_id).await
        && task.pr_provider.as_deref() == Some("github")
        && task.pr_number == Some(number)
    {
        let _ = ctx
            .state
            .store
            .set_task_ci_status(task_id, &resp.summary.ci_status, None)
            .await;
    }
    serde_json::to_value(resp).map_err(RpcError::internal)
}

async fn handle_github_get_pr_comments(ctx: &RpcContext<'_>, params: &Value) -> RpcResult<Value> {
    let (canon_cwd, _) = resolve_gitops_target(ctx, params).await?;
    let number = parse_pr_number(params)?;
    let resp = crate::gitops::github_get_pr_comments(&canon_cwd, number).await?;
    serde_json::to_value(resp).map_err(RpcError::internal)
}

async fn handle_gitlab_create_draft_mr(
    state: &crate::AppState,
    params: &Value,
) -> RpcResult<Value> {
    let p = parse_gitlab_create_draft_mr_params(params)?;
    let created = state
        .gitlab
        .create_draft_mr(
            p.project_id,
            p.source_branch,
            p.target_branch,
            p.title,
            p.description,
        )
        .await?;
    if let Some(task_id) = params
        .get("taskId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let url = created.get("webUrl").and_then(Value::as_str).unwrap_or("");
        let number = created.get("iid").and_then(Value::as_i64);
        let head_sha = created.get("sha").and_then(Value::as_str);
        let _ = state
            .store
            .set_task_pr_link(task_id, "gitlab", url, number, head_sha, None)
            .await;
    }
    Ok(created)
}

async fn handle_gitlab_set_config(
    state: &crate::AppState,
    auth: &super::ConnAuth,
    params: &Value,
) -> RpcResult<Value> {
    check_gitlab_set_config_auth(auth)?;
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

    #[test]
    fn gitops_pure_helpers_parse_params_and_truthy_settings() {
        for truthy in ["1", "true", "TRUE", " yes ", "Yes"] {
            assert!(
                is_truthy_setting(Some(truthy.into())),
                "{truthy} should be truthy"
            );
        }
        for falsy in ["", "0", "false", "no", "maybe"] {
            assert!(
                !is_truthy_setting(Some(falsy.into())),
                "{falsy} should be falsy"
            );
        }
        assert!(!is_truthy_setting(None));

        let p1 = json!({ "repoPath": "/tmp/r", "subdir": "src", "limit": 50 });
        let (cwd, sub, lim) = parse_repo_tree_params(&p1).unwrap();
        assert_eq!((cwd, sub, lim), ("/tmp/r", "src", 50));
        let p2 = json!({ "cwd": "/tmp/r2" });
        let (cwd2, sub2, lim2) = parse_repo_tree_params(&p2).unwrap();
        assert_eq!((cwd2, sub2, lim2), ("/tmp/r2", "", 300));
        assert_eq!(
            parse_repo_tree_params(&json!({})).unwrap_err().code,
            "INVALID_INPUT"
        );

        assert_eq!(
            parse_repo_file_params(&json!({ "repoPath": "/tmp/r", "path": "a.rs" })).unwrap(),
            ("/tmp/r", "a.rs")
        );
        assert_eq!(
            parse_repo_file_params(&json!({ "cwd": "/tmp/r" }))
                .unwrap_err()
                .code,
            "INVALID_INPUT"
        );

        let mr_params = json!({
            "projectId": "grp/proj",
            "sourceBranch": "feat/x"
        });
        let mr = parse_gitlab_create_draft_mr_params(&mr_params).unwrap();
        assert_eq!(mr.project_id, "grp/proj");
        assert_eq!(mr.source_branch, "feat/x");
        assert_eq!(mr.target_branch, "main");
        assert_eq!(mr.title, "Workstation 交付");
        assert_eq!(mr.description, "");
        assert_eq!(
            parse_gitlab_create_draft_mr_params(&json!({ "projectId": "grp/proj" }))
                .unwrap_err()
                .code,
            "INVALID_INPUT"
        );

        let local = local_test_auth();
        let remote = remote_test_auth(&["local:control"]);
        assert!(check_gitlab_set_config_auth(&local).is_ok());
        let err = check_gitlab_set_config_auth(&remote).unwrap_err();
        assert_eq!(err.code, "POLICY_DENIED");
        assert_eq!(err.reason_code.as_deref(), Some("local_only"));
    }

    #[tokio::test]
    async fn resolve_git_trust_options_reads_store_meta() {
        let (_dir, state) = AppState::for_test().await;
        let initial = resolve_git_trust_options(&state).await;
        assert!(!initial.allow_hooks);
        assert!(!initial.allow_custom_ssh_command);

        state
            .store
            .meta_set("git.allowHooks", "true")
            .await
            .unwrap();
        state
            .store
            .meta_set("git.allowCustomSshCommand", "yes")
            .await
            .unwrap();
        let updated = resolve_git_trust_options(&state).await;
        assert!(updated.allow_hooks);
        assert!(updated.allow_custom_ssh_command);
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
