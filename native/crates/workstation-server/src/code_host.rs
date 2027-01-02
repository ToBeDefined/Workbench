use crate::app_runtime::app_err_from_rpc;
use crate::gitlab::GitlabClient;
use crate::types::GithubCreateDraftPrRequest;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use workstation_application::{
    AppError, BoxFuture, CodeHostCapabilities, CodeHostPort, CodeHostRegistry, CodeHostTarget,
    CreateDraftReviewRequest,
};

fn require_cwd<'a>(target: &'a CodeHostTarget, provider: &str) -> Result<&'a Path, AppError> {
    match target {
        CodeHostTarget::Workspace(cwd) => Ok(cwd),
        _ => Err(AppError::invalid(format!(
            "code host '{provider}' requires workspace cwd"
        ))),
    }
}

fn require_project_id<'a>(target: &'a CodeHostTarget, provider: &str) -> Result<&'a str, AppError> {
    match target {
        CodeHostTarget::Project(id) if !id.trim().is_empty() => Ok(id),
        _ => Err(AppError::invalid(format!(
            "code host '{provider}' requires project_id"
        ))),
    }
}

/// Built-in GitHub code-host adapter backed by `gh` CLI (`crate::gitops`).
pub struct GithubCodeHost;

impl CodeHostPort for GithubCodeHost {
    fn id(&self) -> &'static str {
        "github"
    }

    fn capabilities(&self) -> CodeHostCapabilities {
        CodeHostCapabilities {
            id: "github",
            label: "GitHub (gh CLI)",
            supports_checks: true,
            supports_comments: true,
            supports_project_list: false,
        }
    }

    fn list_reviews(
        &self,
        target: &CodeHostTarget,
        state: Option<&str>,
        limit: Option<i64>,
    ) -> BoxFuture<'_, Value> {
        let target = target.clone();
        let pr_state = state.map(str::to_string);
        Box::pin(async move {
            let cwd = require_cwd(&target, "github")?;
            let resp = crate::gitops::github_list_prs(cwd, pr_state.as_deref(), limit)
                .await
                .map_err(app_err_from_rpc)?;
            serde_json::to_value(resp).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn get_review(&self, target: &CodeHostTarget, number: i64) -> BoxFuture<'_, Value> {
        let target = target.clone();
        Box::pin(async move {
            let cwd = require_cwd(&target, "github")?;
            let resp = crate::gitops::github_get_pr(cwd, number)
                .await
                .map_err(app_err_from_rpc)?;
            serde_json::to_value(resp).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn get_review_diff(&self, target: &CodeHostTarget, number: i64) -> BoxFuture<'_, Value> {
        let target = target.clone();
        Box::pin(async move {
            let cwd = require_cwd(&target, "github")?;
            let (files, patch, summary) = crate::gitops::github_get_pr_diff(cwd, number)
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

    fn create_draft_review(
        &self,
        target: &CodeHostTarget,
        req: CreateDraftReviewRequest,
    ) -> BoxFuture<'_, Value> {
        let target = target.clone();
        Box::pin(async move {
            let cwd = require_cwd(&target, "github")?;
            let gh_req = GithubCreateDraftPrRequest {
                task_id: None,
                cwd: Some(cwd.to_string_lossy().to_string()),
                repo_path: None,
                source_branch: req.head.unwrap_or_default(),
                target_branch: req.base,
                title: req.title,
                body: Some(req.body),
                draft: req.draft,
                auto_merge: req.auto_merge,
            };
            let resp = crate::gitops::github_create_draft_pr(cwd, &gh_req)
                .await
                .map_err(app_err_from_rpc)?;
            serde_json::to_value(resp).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn get_review_checks(&self, target: &CodeHostTarget, number: i64) -> BoxFuture<'_, Value> {
        let target = target.clone();
        Box::pin(async move {
            let cwd = require_cwd(&target, "github")?;
            let resp = crate::gitops::github_get_pr_checks(cwd, number)
                .await
                .map_err(app_err_from_rpc)?;
            serde_json::to_value(resp).map_err(|e| AppError::internal(e.to_string()))
        })
    }

    fn get_review_comments(&self, target: &CodeHostTarget, number: i64) -> BoxFuture<'_, Value> {
        let target = target.clone();
        Box::pin(async move {
            let cwd = require_cwd(&target, "github")?;
            let resp = crate::gitops::github_get_pr_comments(cwd, number)
                .await
                .map_err(app_err_from_rpc)?;
            serde_json::to_value(resp).map_err(|e| AppError::internal(e.to_string()))
        })
    }
}

/// Built-in GitLab code-host adapter backed by [`GitlabClient`].
pub struct GitlabCodeHost {
    client: Arc<GitlabClient>,
}

impl GitlabCodeHost {
    pub fn new(client: Arc<GitlabClient>) -> Self {
        Self { client }
    }
}

impl CodeHostPort for GitlabCodeHost {
    fn id(&self) -> &'static str {
        "gitlab"
    }

    fn capabilities(&self) -> CodeHostCapabilities {
        CodeHostCapabilities {
            id: "gitlab",
            label: "GitLab",
            supports_checks: false,
            supports_comments: false,
            supports_project_list: true,
        }
    }

    fn list_reviews(
        &self,
        target: &CodeHostTarget,
        state: Option<&str>,
        _limit: Option<i64>,
    ) -> BoxFuture<'_, Value> {
        let target = target.clone();
        let state = state.map(str::to_string);
        Box::pin(async move {
            let pid = require_project_id(&target, "gitlab")?;
            self.client
                .list_mrs(pid, state.as_deref())
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn get_review(&self, target: &CodeHostTarget, number: i64) -> BoxFuture<'_, Value> {
        let target = target.clone();
        Box::pin(async move {
            let pid = require_project_id(&target, "gitlab")?;
            self.client
                .get_mr(pid, number)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn get_review_diff(&self, target: &CodeHostTarget, number: i64) -> BoxFuture<'_, Value> {
        let target = target.clone();
        Box::pin(async move {
            let pid = require_project_id(&target, "gitlab")?;
            let (files, patch, summary) = self
                .client
                .get_mr_diff(pid, number)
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

    fn create_draft_review(
        &self,
        target: &CodeHostTarget,
        req: CreateDraftReviewRequest,
    ) -> BoxFuture<'_, Value> {
        let target = target.clone();
        Box::pin(async move {
            let pid = require_project_id(&target, "gitlab")?;
            let src = req.head.unwrap_or_default();
            let tgt = req.base.unwrap_or_default();
            self.client
                .create_draft_mr(pid, &src, &tgt, &req.title, &req.body)
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn list_projects(&self, search: Option<&str>) -> BoxFuture<'_, Value> {
        let search = search.map(str::to_string);
        Box::pin(async move {
            self.client
                .list_projects(search.as_deref())
                .await
                .map_err(app_err_from_rpc)
        })
    }

    fn test_connection(&self) -> BoxFuture<'_, Value> {
        Box::pin(async move {
            self.client
                .test_connection()
                .await
                .map_err(app_err_from_rpc)
        })
    }
}

/// Builds the default code-host registry containing built-in GitHub and GitLab adapters.
pub fn default_code_host_registry(gitlab: Arc<GitlabClient>) -> CodeHostRegistry {
    let mut registry = CodeHostRegistry::new();
    registry.register(Arc::new(GithubCodeHost));
    registry.register(Arc::new(GitlabCodeHost::new(gitlab)));
    registry
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_do_not_fall_back_to_another_provider_or_working_directory() {
        let project = CodeHostTarget::Project("team/project".into());
        let workspace = CodeHostTarget::Workspace("/repo".into());
        assert_eq!(
            require_project_id(&project, "gitlab").unwrap(),
            "team/project"
        );
        assert!(require_project_id(&workspace, "gitlab").is_err());
        assert!(require_project_id(&CodeHostTarget::Project("  ".into()), "gitlab").is_err());
        assert!(require_cwd(&project, "github").is_err());
    }

    #[test]
    fn default_registry_exposes_github_and_gitlab_capabilities() {
        let gitlab = Arc::new(GitlabClient::for_test(
            "http://127.0.0.1:1",
            None,
            None,
            None,
        ));
        let reg = default_code_host_registry(gitlab);
        let ids: Vec<&str> = reg.list_capabilities().into_iter().map(|c| c.id).collect();
        assert_eq!(ids, vec!["github", "gitlab"]);

        let gh = reg.get("github").expect("github registered");
        assert!(gh.capabilities().supports_checks);
        assert!(gh.capabilities().supports_comments);

        let gl = reg.get("gitlab").expect("gitlab registered");
        assert!(gl.capabilities().supports_project_list);
        assert!(!gl.capabilities().supports_checks);
    }
}
