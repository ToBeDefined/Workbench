//! GitLab CodeHostPort 适配器（经 GitlabClient，不扩张 gitops 核心调度）。

use super::dto::{decode_dto, diff_response, require_project_id};
use crate::app_runtime::app_err_from_rpc;
use crate::gitlab::GitlabClient;
use std::sync::Arc;
use workstation_application::{
    BoxFuture, CodeHostCapabilities, CodeHostPort, CodeHostTarget, CreateDraftReviewRequest,
    CreateDraftReviewResponse, GetReviewResponse, GitlabCreateReviewResponse,
    GitlabListReviewsResponse, GitlabReviewDetail, ListProjectsResponse, ListReviewsResponse,
    ReviewDiffResponse, TestConnectionResponse,
};

/// Built-in GitLab code-host adapter.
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
    ) -> BoxFuture<'_, ListReviewsResponse> {
        let target = target.clone();
        let state = state.map(str::to_string);
        Box::pin(async move {
            let pid = require_project_id(&target, "gitlab")?;
            let raw = self
                .client
                .list_mrs(pid, state.as_deref())
                .await
                .map_err(app_err_from_rpc)?;
            let list: GitlabListReviewsResponse = decode_dto(raw)?;
            Ok(ListReviewsResponse::Gitlab(list))
        })
    }

    fn get_review(&self, target: &CodeHostTarget, number: i64) -> BoxFuture<'_, GetReviewResponse> {
        let target = target.clone();
        Box::pin(async move {
            let pid = require_project_id(&target, "gitlab")?;
            let raw = self
                .client
                .get_mr(pid, number)
                .await
                .map_err(app_err_from_rpc)?;
            let detail: GitlabReviewDetail = decode_dto(raw)?;
            Ok(GetReviewResponse::Gitlab(detail))
        })
    }

    fn get_review_diff(
        &self,
        target: &CodeHostTarget,
        number: i64,
    ) -> BoxFuture<'_, ReviewDiffResponse> {
        let target = target.clone();
        Box::pin(async move {
            let pid = require_project_id(&target, "gitlab")?;
            let (files, patch, summary) = self
                .client
                .get_mr_diff(pid, number)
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
            let pid = require_project_id(&target, "gitlab")?;
            let src = req.head.unwrap_or_default();
            let tgt = req.base.unwrap_or_default();
            let raw = self
                .client
                .create_draft_mr(pid, &src, &tgt, &req.title, &req.body)
                .await
                .map_err(app_err_from_rpc)?;
            let created: GitlabCreateReviewResponse = decode_dto(raw)?;
            Ok(CreateDraftReviewResponse::Gitlab(created))
        })
    }

    fn list_projects(&self, search: Option<&str>) -> BoxFuture<'_, ListProjectsResponse> {
        let search = search.map(str::to_string);
        Box::pin(async move {
            let raw = self
                .client
                .list_projects(search.as_deref())
                .await
                .map_err(app_err_from_rpc)?;
            decode_dto(raw)
        })
    }

    fn test_connection(&self) -> BoxFuture<'_, TestConnectionResponse> {
        Box::pin(async move {
            let raw = self
                .client
                .test_connection()
                .await
                .map_err(app_err_from_rpc)?;
            decode_dto(raw)
        })
    }
}
