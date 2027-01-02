//! CodeHost 适配层共享 DTO 映射与目标校验。

use crate::types::{
    DiffFileEntry, GithubCreateDraftPrResponse, GithubPrCheckItem, GithubPrChecksResponse,
    GithubPrCommentItem, GithubPrItem,
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::path::Path;
use workstation_application::{
    AppError, CodeHostTarget, CreateDraftReviewResponse, GithubCreateReviewResponse,
    ReviewCheckItem, ReviewChecksResponse, ReviewChecksSummary, ReviewCommentItem,
    ReviewDiffResponse, ReviewDiffSummary,
};

pub(super) fn require_cwd<'a>(
    target: &'a CodeHostTarget,
    provider: &str,
) -> Result<&'a Path, AppError> {
    match target {
        CodeHostTarget::Workspace(cwd) => Ok(cwd),
        _ => Err(AppError::invalid(format!(
            "code host '{provider}' requires workspace cwd"
        ))),
    }
}

pub(super) fn require_project_id<'a>(
    target: &'a CodeHostTarget,
    provider: &str,
) -> Result<&'a str, AppError> {
    match target {
        CodeHostTarget::Project(id) if !id.trim().is_empty() => Ok(id),
        _ => Err(AppError::invalid(format!(
            "code host '{provider}' requires project_id"
        ))),
    }
}

pub(super) fn decode_dto<T: DeserializeOwned>(v: Value) -> Result<T, AppError> {
    serde_json::from_value(v).map_err(|e| AppError::internal(e.to_string()))
}

pub(super) fn diff_response(
    files: Vec<DiffFileEntry>,
    patch: String,
    summary: Value,
) -> Result<ReviewDiffResponse, AppError> {
    let summary: ReviewDiffSummary = decode_dto(summary)?;
    Ok(ReviewDiffResponse {
        count: files.len(),
        files,
        patch,
        summary,
    })
}

pub(super) fn review_item(p: GithubPrItem) -> workstation_application::GithubReviewItem {
    workstation_application::GithubReviewItem {
        iid: p.iid,
        number: p.number,
        title: p.title,
        state: p.state,
        source_branch: p.source_branch,
        target_branch: p.target_branch,
        web_url: p.web_url,
        author: p.author,
        draft: p.draft,
        description: p.description,
        head_sha: p.head_sha,
        updated_at: p.updated_at,
        ci_status: p.ci_status,
        checks_passed: p.checks_passed,
        checks_failed: p.checks_failed,
        checks_pending: p.checks_pending,
        checks_total: p.checks_total,
    }
}

fn check_item(c: GithubPrCheckItem) -> ReviewCheckItem {
    ReviewCheckItem {
        name: c.name,
        status: c.status,
        raw_state: c.raw_state,
        workflow: c.workflow,
        description: c.description,
        link: c.link,
        started_at: c.started_at,
        completed_at: c.completed_at,
    }
}

pub(super) fn checks_response(r: GithubPrChecksResponse) -> ReviewChecksResponse {
    ReviewChecksResponse {
        number: r.number,
        checks: r.checks.into_iter().map(check_item).collect(),
        summary: ReviewChecksSummary {
            total: r.summary.total,
            passed: r.summary.passed,
            failed: r.summary.failed,
            pending: r.summary.pending,
            ci_status: r.summary.ci_status,
        },
    }
}

pub(super) fn comment_item(c: GithubPrCommentItem) -> ReviewCommentItem {
    ReviewCommentItem {
        id: c.id,
        kind: c.kind,
        author: c.author,
        body: c.body,
        path: c.path,
        line: c.line,
        created_at: c.created_at,
        url: c.url,
    }
}

pub(super) fn draft_response(r: GithubCreateDraftPrResponse) -> CreateDraftReviewResponse {
    CreateDraftReviewResponse::Github(GithubCreateReviewResponse {
        number: r.number,
        url: r.url,
        draft: r.draft,
        source_branch: r.source_branch,
        target_branch: r.target_branch,
        title: r.title,
        policy_note: r.policy_note,
    })
}
