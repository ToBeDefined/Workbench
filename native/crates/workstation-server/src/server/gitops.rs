use super::need_scope;
use super::registry::{RpcCapabilityModule, RpcContext, RpcFuture};
use crate::types::*;
use serde_json::{Value, json};
use std::path::Path;

pub(super) struct GitopsCapability;

pub(super) static GITOPS_CAPABILITY: GitopsCapability = GitopsCapability;

const METHODS: &[&str] = &[
    "repo.diff",
    "repo.stage",
    "repo.unstage",
    "repo.discard",
    "repo.tree",
    "repo.file",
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
            match method {
                "repo.diff" => {
                    need_scope(auth, "repo:read")?;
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
                    let canon_cwd =
                        crate::workspace::resolve_allowed_workspace_root(state, auth, &cwd).await?;
                    let (files, patch, summary) = crate::gitops::repo_diff(&canon_cwd).await?;
                    Ok(json!({ "files": files, "patch": patch, "summary": summary }))
                }

                "repo.stage" => {
                    need_scope(auth, "local:control")?;
                    let path = params
                        .get("path")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("path required"))?;
                    let cwd = if let Some(tid) = params
                        .get("taskId")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        let t = state
                            .store
                            .get_task(tid)
                            .await?
                            .ok_or_else(|| RpcError::not_found("task not found"))?;
                        t.effective_cwd
                    } else if let Some(c) = params
                        .get("cwd")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        c.to_string()
                    } else {
                        return Err(RpcError::invalid("taskId or cwd required"));
                    };
                    crate::gitops::repo_stage(Path::new(&cwd), path).await
                }

                "repo.unstage" => {
                    need_scope(auth, "local:control")?;
                    let path = params
                        .get("path")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("path required"))?;
                    let cwd = if let Some(tid) = params
                        .get("taskId")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        let t = state
                            .store
                            .get_task(tid)
                            .await?
                            .ok_or_else(|| RpcError::not_found("task not found"))?;
                        t.effective_cwd
                    } else if let Some(c) = params
                        .get("cwd")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        c.to_string()
                    } else {
                        return Err(RpcError::invalid("taskId or cwd required"));
                    };
                    crate::gitops::repo_unstage(Path::new(&cwd), path).await
                }

                "repo.discard" => {
                    need_scope(auth, "local:control")?;
                    let path = params
                        .get("path")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("path required"))?;
                    let (cwd, protected_paths) = if let Some(tid) = params
                        .get("taskId")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        let t = state
                            .store
                            .get_task(tid)
                            .await?
                            .ok_or_else(|| RpcError::not_found("task not found"))?;
                        (t.effective_cwd, t.protected_paths)
                    } else if let Some(c) = params
                        .get("cwd")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        (c.to_string(), Vec::new())
                    } else {
                        return Err(RpcError::invalid("taskId or cwd required"));
                    };
                    crate::gitops::repo_discard(Path::new(&cwd), path, &protected_paths).await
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

                "gitlab.getConfig" => {
                    need_scope(auth, "gitlab:read")?;
                    Ok(state.gitlab.public_config().await)
                }
                "gitlab.setConfig" => {
                    need_scope(auth, "local:control")?;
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
