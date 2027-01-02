use super::{app_err_from_rpc, auth_from_actor, upgrade_state};
use crate::AppState;
use crate::server::ConnAuth;
use crate::types::*;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Weak;
use workstation_application::{ActorContext, AppError, BoxFuture, GitOpsPort};

fn is_truthy_setting(val: Option<String>) -> bool {
    val.map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
}

async fn resolve_git_trust_options(state: &AppState) -> crate::gitops::GitTrustOptions {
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
    state: &AppState,
    auth: &ConnAuth,
    params: &Value,
) -> Result<(PathBuf, Option<String>), AppError> {
    let tid = params
        .get("taskId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(ref task_id) = tid {
        let task = state
            .store
            .get_task(task_id)
            .await
            .map_err(app_err_from_rpc)?
            .ok_or_else(|| AppError::not_found("task not found"))?;
        let eff = task.effective_cwd.trim();
        let wt_root = state.config.home.join("worktrees");
        if let (Ok(canon_eff), Ok(canon_wt)) =
            (std::fs::canonicalize(eff), std::fs::canonicalize(&wt_root))
            && canon_eff.starts_with(&canon_wt)
            && !crate::drivers::has_sensitive_dir_component(&canon_eff)
        {
            return Ok((canon_eff, tid));
        }
        let canon = crate::workspace::resolve_allowed_workspace_root(state, auth, eff)
            .await
            .map_err(app_err_from_rpc)?;
        return Ok((canon, tid));
    }
    let cwd = params
        .get("cwd")
        .or_else(|| params.get("repoPath"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::invalid("taskId or cwd required"))?;
    let canon = crate::workspace::resolve_allowed_workspace_root(state, auth, cwd)
        .await
        .map_err(app_err_from_rpc)?;
    Ok((canon, None))
}

fn parse_pr_number(params: &Value) -> Result<i64, AppError> {
    params
        .get("number")
        .or_else(|| params.get("prNumber"))
        .or_else(|| params.get("iid"))
        .and_then(Value::as_i64)
        .filter(|n| *n > 0)
        .ok_or_else(|| AppError::invalid("positive PR number required"))
}

pub(super) struct ServerGitOpsPort {
    pub(super) state: Weak<AppState>,
}

impl GitOpsPort for ServerGitOpsPort {
    fn repo_diff(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let mode =
                crate::gitops::RepoDiffMode::parse(params.get("mode").and_then(Value::as_str))
                    .map_err(app_err_from_rpc)?;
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
                    .await
                    .map_err(app_err_from_rpc)?
                    .ok_or_else(|| AppError::not_found("task not found"))?
                    .effective_cwd
            } else {
                ".".into()
            };
            let canon_cwd = crate::workspace::resolve_allowed_workspace_root(&state, &auth, &cwd)
                .await
                .map_err(app_err_from_rpc)?;
            let selected_path = match params
                .get("selectedPath")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(raw) => {
                    let norm = crate::gitops::validate_repo_rel_path(&canon_cwd, raw)
                        .map_err(app_err_from_rpc)?;
                    if crate::drivers::has_sensitive_dir_component(std::path::Path::new(&norm)) {
                        return Err(app_err_from_rpc(
                            RpcError::forbidden("sensitive path rejected")
                                .with_reason("sensitive_path"),
                        ));
                    }
                    Some(norm)
                }
                None => None,
            };
            let (files, patch, summary) =
                crate::gitops::repo_diff_with_options(&canon_cwd, mode, selected_path.as_deref())
                    .await
                    .map_err(app_err_from_rpc)?;
            Ok(json!({ "files": files, "patch": patch, "summary": summary }))
        })
    }

    fn repo_diff_file(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let path = params
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::invalid("path required"))?;
            let (canon_cwd, _) = resolve_gitops_target(&state, &auth, &params).await?;
            let entry = crate::gitops::repo_diff_file(&canon_cwd, path)
                .await
                .map_err(app_err_from_rpc)?;
            serde_json::to_value(entry).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn repo_branch_info(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let (canon_cwd, tid) = resolve_gitops_target(&state, &auth, &params).await?;
            let info = crate::gitops::repo_branch_info(&canon_cwd, tid.as_deref())
                .await
                .map_err(app_err_from_rpc)?;
            serde_json::to_value(info).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn repo_commit(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let (canon_cwd, _) = resolve_gitops_target(&state, &auth, &params).await?;
            let req: RepoCommitRequest = serde_json::from_value(params)
                .map_err(|e| AppError::invalid(format!("invalid repo.commit params: {}", e)))?;
            let trust = resolve_git_trust_options(&state).await;
            let resp = crate::gitops::repo_commit_with_options(&canon_cwd, &req, trust)
                .await
                .map_err(app_err_from_rpc)?;
            serde_json::to_value(resp).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn repo_push(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let (canon_cwd, _) = resolve_gitops_target(&state, &auth, &params).await?;
            let req: RepoPushRequest = serde_json::from_value(params)
                .map_err(|e| AppError::invalid(format!("invalid repo.push params: {}", e)))?;
            let trust = resolve_git_trust_options(&state).await;
            let resp = crate::gitops::repo_push_with_options(&canon_cwd, &req, trust)
                .await
                .map_err(app_err_from_rpc)?;
            serde_json::to_value(resp).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn repo_apply_to_base(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let req: RepoApplyToBaseRequest = serde_json::from_value(params).map_err(|e| {
                AppError::invalid(format!("invalid repo.applyToBase params: {}", e))
            })?;
            let task_id = req.task_id.trim();
            if task_id.is_empty() {
                return Err(AppError::invalid("taskId required"));
            }
            let task = state
                .store
                .get_task(task_id)
                .await
                .map_err(app_err_from_rpc)?
                .ok_or_else(|| AppError::not_found("task not found"))?;
            if task.workspace_mode != "worktree" {
                return Err(AppError::invalid_with_reason(
                    format!(
                        "task '{}' is running in '{}' mode, not 'worktree' mode",
                        task.id, task.workspace_mode
                    ),
                    "not_worktree_task",
                ));
            }

            let canon_base =
                crate::workspace::resolve_allowed_workspace_root(&state, &auth, &task.cwd)
                    .await
                    .map_err(app_err_from_rpc)?;
            let eff = task.effective_cwd.trim();
            let wt_root = state.config.home.join("worktrees");
            let canon_wt = if let (Ok(canon_eff), Ok(canon_wt_root)) =
                (std::fs::canonicalize(eff), std::fs::canonicalize(&wt_root))
                && canon_eff.starts_with(&canon_wt_root)
                && !crate::drivers::has_sensitive_dir_component(&canon_eff)
            {
                canon_eff
            } else {
                crate::workspace::resolve_allowed_workspace_root(&state, &auth, eff)
                    .await
                    .map_err(app_err_from_rpc)?
            };

            let trust = resolve_git_trust_options(&state).await;
            let resp = crate::gitops::repo_apply_to_base_with_options(
                &canon_wt,
                &canon_base,
                &task.id,
                trust,
            )
            .await
            .map_err(app_err_from_rpc)?;
            serde_json::to_value(resp).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn github_create_draft_pr(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let (canon_cwd, tid) = resolve_gitops_target(&state, &auth, &params).await?;
            let req: GithubCreateDraftPrRequest = serde_json::from_value(params).map_err(|e| {
                AppError::invalid(format!("invalid github.createDraftPr params: {}", e))
            })?;
            let resp = crate::gitops::github_create_draft_pr(&canon_cwd, &req)
                .await
                .map_err(app_err_from_rpc)?;
            if let Some(ref task_id) = tid {
                let (code, head_out, _) =
                    crate::gitops::run_git(&canon_cwd, &["rev-parse", "HEAD"], 5_000).await;
                let head_sha = (code == 0)
                    .then(|| head_out.trim().to_string())
                    .filter(|s| !s.is_empty());
                let _ = state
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
            serde_json::to_value(resp).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn github_list_prs(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let (canon_cwd, _) = resolve_gitops_target(&state, &auth, &params).await?;
            let pr_state = params.get("state").and_then(Value::as_str);
            let limit = params.get("limit").and_then(Value::as_i64);
            let host = crate::code_host::default_code_host_registry(std::sync::Arc::new(
                state.gitlab.clone(),
            ))
            .require("github")?;
            let target = workstation_application::CodeHostTarget {
                cwd: Some(canon_cwd),
                project_id: None,
            };
            host.list_reviews(&target, pr_state, limit).await
        })
    }

    fn github_get_pr(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let (canon_cwd, tid) = resolve_gitops_target(&state, &auth, &params).await?;
            let number = parse_pr_number(&params)?;
            let resp = crate::gitops::github_get_pr(&canon_cwd, number)
                .await
                .map_err(app_err_from_rpc)?;
            if let Some(ref task_id) = tid
                && let Ok(Some(task)) = state.store.get_task(task_id).await
                && task.pr_provider.as_deref() == Some("github")
                && task.pr_number == Some(number)
                && !resp.ci_status.is_empty()
                && resp.ci_status != "none"
            {
                let _ = state
                    .store
                    .set_task_ci_status(
                        task_id,
                        &resp.ci_status,
                        (!resp.head_sha.is_empty()).then_some(resp.head_sha.as_str()),
                    )
                    .await;
            }
            serde_json::to_value(resp).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn github_get_pr_diff(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let (canon_cwd, _) = resolve_gitops_target(&state, &auth, &params).await?;
            let number = parse_pr_number(&params)?;
            let host = crate::code_host::default_code_host_registry(std::sync::Arc::new(
                state.gitlab.clone(),
            ))
            .require("github")?;
            let target = workstation_application::CodeHostTarget {
                cwd: Some(canon_cwd),
                project_id: None,
            };
            host.get_review_diff(&target, number).await
        })
    }

    fn github_get_pr_checks(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let (canon_cwd, tid) = resolve_gitops_target(&state, &auth, &params).await?;
            let number = parse_pr_number(&params)?;
            let resp = crate::gitops::github_get_pr_checks(&canon_cwd, number)
                .await
                .map_err(app_err_from_rpc)?;
            if let Some(ref task_id) = tid
                && let Ok(Some(task)) = state.store.get_task(task_id).await
                && task.pr_provider.as_deref() == Some("github")
                && task.pr_number == Some(number)
            {
                let _ = state
                    .store
                    .set_task_ci_status(task_id, &resp.summary.ci_status, None)
                    .await;
            }
            serde_json::to_value(resp).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn github_get_pr_comments(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let (canon_cwd, _) = resolve_gitops_target(&state, &auth, &params).await?;
            let number = parse_pr_number(&params)?;
            let resp = crate::gitops::github_get_pr_comments(&canon_cwd, number)
                .await
                .map_err(app_err_from_rpc)?;
            serde_json::to_value(resp).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn repo_stage(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let path = params
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::invalid("path required"))?
                .to_string();
            let (canon_cwd, _) = resolve_gitops_target(&state, &auth, &params).await?;
            crate::gitops::repo_stage(&canon_cwd, &path)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn repo_unstage(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let path = params
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::invalid("path required"))?
                .to_string();
            let (canon_cwd, _) = resolve_gitops_target(&state, &auth, &params).await?;
            crate::gitops::repo_unstage(&canon_cwd, &path)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn repo_discard(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let path = params
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::invalid("path required"))?
                .to_string();
            let (canon_cwd, tid) = resolve_gitops_target(&state, &auth, &params).await?;
            let protected_paths = if let Some(ref task_id) = tid {
                state
                    .store
                    .get_task(task_id)
                    .await
                    .map_err(app_err_from_rpc)?
                    .map(|t| t.protected_paths)
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            crate::gitops::repo_discard(&canon_cwd, &path, &protected_paths)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn repo_stage_hunk(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let path = params
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::invalid("path required"))?
                .to_string();
            let patch = params
                .get("patch")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::invalid("patch required"))?
                .to_string();
            let (canon_cwd, _) = resolve_gitops_target(&state, &auth, &params).await?;
            crate::gitops::repo_stage_hunk(&canon_cwd, &path, &patch)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn repo_unstage_hunk(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let path = params
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::invalid("path required"))?
                .to_string();
            let patch = params
                .get("patch")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::invalid("patch required"))?
                .to_string();
            let (canon_cwd, _) = resolve_gitops_target(&state, &auth, &params).await?;
            crate::gitops::repo_unstage_hunk(&canon_cwd, &path, &patch)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn repo_discard_hunk(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let path = params
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::invalid("path required"))?
                .to_string();
            let patch = params
                .get("patch")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::invalid("patch required"))?
                .to_string();
            let (canon_cwd, tid) = resolve_gitops_target(&state, &auth, &params).await?;
            let protected_paths = if let Some(ref task_id) = tid {
                state
                    .store
                    .get_task(task_id)
                    .await
                    .map_err(app_err_from_rpc)?
                    .map(|t| t.protected_paths)
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            crate::gitops::repo_discard_hunk(&canon_cwd, &path, &patch, &protected_paths)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn repo_tree(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let cwd = params
                .get("cwd")
                .or_else(|| params.get("repoPath"))
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::invalid("cwd required"))?;
            let sub = params.get("subdir").and_then(Value::as_str).unwrap_or("");
            let lim = params.get("limit").and_then(Value::as_i64).unwrap_or(300);
            let canon_cwd = crate::workspace::resolve_allowed_workspace_root(&state, &auth, cwd)
                .await
                .map_err(app_err_from_rpc)?;
            crate::gitops::repo_tree(&canon_cwd, sub, lim, &state.config.home)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn repo_file(&self, params: Value, actor: &ActorContext) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let auth = auth_from_actor(actor);
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let cwd = params
                .get("cwd")
                .or_else(|| params.get("repoPath"))
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::invalid("cwd required"))?;
            let rel = params
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::invalid("path required"))?;
            let canon_cwd = crate::workspace::resolve_allowed_workspace_root(&state, &auth, cwd)
                .await
                .map_err(app_err_from_rpc)?;
            crate::gitops::repo_read_file(&canon_cwd, rel, &state.config.home)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn gitlab_list_mrs(
        &self,
        project_id: &str,
        state_filter: Option<String>,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let pid = project_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            state
                .gitlab
                .list_mrs(&pid, state_filter.as_deref())
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn gitlab_get_mr_diff(&self, project_id: &str, iid: i64) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let pid = project_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let (files, patch, summary) = state
                .gitlab
                .get_mr_diff(&pid, iid)
                .await
                .map_err(app_err_from_rpc)?;
            Ok(json!({
                "files": files,
                "count": files.len(),
                "patch": patch,
                "summary": summary,
            }))
        })
    }

    fn gitlab_create_draft_mr(
        &self,
        project_id: &str,
        source_branch: &str,
        target_branch: &str,
        title: &str,
        description: &str,
        task_id: Option<String>,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let pid = project_id.to_string();
        let sb = source_branch.to_string();
        let tb = target_branch.to_string();
        let title = title.to_string();
        let desc = description.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let created = state
                .gitlab
                .create_draft_mr(&pid, &sb, &tb, &title, &desc)
                .await
                .map_err(app_err_from_rpc)?;
            if let Some(tid) = task_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let url = created.get("webUrl").and_then(Value::as_str).unwrap_or("");
                let number = created.get("iid").and_then(Value::as_i64);
                let head_sha = created.get("sha").and_then(Value::as_str);
                let _ = state
                    .store
                    .set_task_pr_link(tid, "gitlab", url, number, head_sha, None)
                    .await;
            }
            Ok(created)
        })
    }

    fn gitlab_get_config(&self) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            Ok(state.gitlab.public_config().await)
        })
    }

    fn gitlab_set_config(
        &self,
        base_url: Option<String>,
        token: Option<String>,
    ) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            if let Some(u) = base_url.as_deref().filter(|s| !s.trim().is_empty()) {
                state
                    .gitlab
                    .set_base_url(u)
                    .await
                    .map_err(app_err_from_rpc)?;
            }
            if let Some(t) = token.as_deref() {
                state.gitlab.save_token(t).await.map_err(app_err_from_rpc)?;
            }
            Ok(state.gitlab.public_config().await)
        })
    }

    fn gitlab_test_connection(&self) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let host = crate::code_host::default_code_host_registry(std::sync::Arc::new(
                state.gitlab.clone(),
            ))
            .require("gitlab")?;
            host.test_connection().await
        })
    }

    fn gitlab_list_projects(&self, search: Option<String>) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let host = crate::code_host::default_code_host_registry(std::sync::Arc::new(
                state.gitlab.clone(),
            ))
            .require("gitlab")?;
            host.list_projects(search.as_deref()).await
        })
    }

    fn gitlab_get_mr(&self, project_id: &str, iid: i64) -> BoxFuture<'_, Value> {
        let weak = self.state.clone();
        let pid = project_id.to_string();
        Box::pin(async move {
            let state = upgrade_state(&weak)?;
            let host = crate::code_host::default_code_host_registry(std::sync::Arc::new(
                state.gitlab.clone(),
            ))
            .require("gitlab")?;
            let target = workstation_application::CodeHostTarget {
                cwd: None,
                project_id: Some(pid),
            };
            host.get_review(&target, iid).await
        })
    }
}
