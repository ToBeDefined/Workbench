//! GitHub CodeHostPort 适配器（经 `crate::gitops` gh CLI，不扩张 gitops 核心调度）。

use super::dto::{
    checks_response, comment_item, diff_response, draft_response, require_cwd, review_item,
};
use crate::app_runtime::app_err_from_rpc;
use crate::types::GithubCreateDraftPrRequest;
use workstation_application::{
    BoxFuture, CodeHostCapabilities, CodeHostPort, CodeHostTarget, CreateDraftReviewRequest,
    CreateDraftReviewResponse, GetReviewResponse, GithubListReviewsResponse, ListReviewsResponse,
    ReviewChecksResponse, ReviewCommentsResponse, ReviewDiffResponse,
};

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
    ) -> BoxFuture<'_, ListReviewsResponse> {
        let target = target.clone();
        let pr_state = state.map(str::to_string);
        Box::pin(async move {
            let cwd = require_cwd(&target, "github")?;
            let resp = crate::gitops::github_list_prs(cwd, pr_state.as_deref(), limit)
                .await
                .map_err(app_err_from_rpc)?;
            Ok(ListReviewsResponse::Github(GithubListReviewsResponse {
                prs: resp.prs.into_iter().map(review_item).collect(),
                repo: resp.repo,
            }))
        })
    }

    fn get_review(&self, target: &CodeHostTarget, number: i64) -> BoxFuture<'_, GetReviewResponse> {
        let target = target.clone();
        Box::pin(async move {
            let cwd = require_cwd(&target, "github")?;
            let resp = crate::gitops::github_get_pr(cwd, number)
                .await
                .map_err(app_err_from_rpc)?;
            Ok(GetReviewResponse::Github(review_item(resp)))
        })
    }

    fn get_review_diff(
        &self,
        target: &CodeHostTarget,
        number: i64,
    ) -> BoxFuture<'_, ReviewDiffResponse> {
        let target = target.clone();
        Box::pin(async move {
            let cwd = require_cwd(&target, "github")?;
            let (files, patch, summary) = crate::gitops::github_get_pr_diff(cwd, number)
                .await
                .map_err(app_err_from_rpc)?;
            diff_response(files, patch, summary)
        })
    }

    fn create_draft_review(
        &self,
        target: &CodeHostTarget,
        req: CreateDraftReviewRequest,
    ) -> BoxFuture<'_, CreateDraftReviewResponse> {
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
            Ok(draft_response(resp))
        })
    }

    fn get_review_checks(
        &self,
        target: &CodeHostTarget,
        number: i64,
    ) -> BoxFuture<'_, ReviewChecksResponse> {
        let target = target.clone();
        Box::pin(async move {
            let cwd = require_cwd(&target, "github")?;
            let resp = crate::gitops::github_get_pr_checks(cwd, number)
                .await
                .map_err(app_err_from_rpc)?;
            Ok(checks_response(resp))
        })
    }

    fn get_review_comments(
        &self,
        target: &CodeHostTarget,
        number: i64,
    ) -> BoxFuture<'_, ReviewCommentsResponse> {
        let target = target.clone();
        Box::pin(async move {
            let cwd = require_cwd(&target, "github")?;
            let resp = crate::gitops::github_get_pr_comments(cwd, number)
                .await
                .map_err(app_err_from_rpc)?;
            Ok(ReviewCommentsResponse {
                number: resp.number,
                comments: resp.comments.into_iter().map(comment_item).collect(),
            })
        })
    }
}
