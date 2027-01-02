use super::super::auth_from_actor;
use super::{ServerGitOpsPort, parse_pr_number, resolve_gitops_target};
use crate::types::*;
use serde::Serialize;
use serde_json::Value;
use workstation_application::{
    ActorContext, AppError, BoxFuture, CodeHostTarget, CreateDraftReviewRequest, GetReviewResponse,
};

fn to_rpc_json<T: Serialize>(resp: T) -> Result<Value, AppError> {
    serde_json::to_value(resp).map_err(|e| AppError::internal(e.to_string()))
}

pub(super) fn github_create_draft_pr<'a>(
    state: &'a ServerGitOpsPort,
    params: Value,
    actor: &ActorContext,
) -> BoxFuture<'a, Value> {
    let auth = auth_from_actor(actor);
    Box::pin(async move {
        let (canon_cwd, tid) = resolve_gitops_target(state, &auth, &params).await?;
        let req: GithubCreateDraftPrRequest = serde_json::from_value(params).map_err(|e| {
            AppError::invalid(format!("invalid github.createDraftPr params: {}", e))
        })?;
        let resp = state
            .hosts
            .require("github")?
            .create_draft_review(
                &CodeHostTarget::Workspace(canon_cwd.clone()),
                CreateDraftReviewRequest {
                    title: req.title,
                    body: req.body.unwrap_or_default(),
                    base: req.target_branch,
                    head: Some(req.source_branch),
                    draft: req.draft,
                    auto_merge: req.auto_merge,
                },
            )
            .await?;
        if let Some(ref task_id) = tid {
            let url = resp.url().unwrap_or_default();
            let number = resp.number();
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
                    url,
                    number,
                    head_sha.as_deref(),
                    Some("pending"),
                )
                .await;
        }
        to_rpc_json(resp)
    })
}

pub(super) fn github_list_prs<'a>(
    state: &'a ServerGitOpsPort,
    params: Value,
    actor: &ActorContext,
) -> BoxFuture<'a, Value> {
    let auth = auth_from_actor(actor);
    Box::pin(async move {
        let (canon_cwd, _) = resolve_gitops_target(state, &auth, &params).await?;
        let pr_state = params.get("state").and_then(Value::as_str);
        let limit = params.get("limit").and_then(Value::as_i64);
        let host = state.hosts.require("github")?;
        let target = CodeHostTarget::Workspace(canon_cwd);
        to_rpc_json(host.list_reviews(&target, pr_state, limit).await?)
    })
}

pub(super) fn github_get_pr<'a>(
    state: &'a ServerGitOpsPort,
    params: Value,
    actor: &ActorContext,
) -> BoxFuture<'a, Value> {
    let auth = auth_from_actor(actor);
    Box::pin(async move {
        let (canon_cwd, tid) = resolve_gitops_target(state, &auth, &params).await?;
        let number = parse_pr_number(&params)?;
        let resp = state
            .hosts
            .require("github")?
            .get_review(&CodeHostTarget::Workspace(canon_cwd), number)
            .await?;
        if let GetReviewResponse::Github(pr) = &resp
            && let Some(ref task_id) = tid
            && let Ok(Some(task)) = state.store.get_task(task_id).await
            && task.pr_provider.as_deref() == Some("github")
            && task.pr_number == Some(number)
            && !pr.ci_status.is_empty()
            && pr.ci_status != "none"
        {
            let _ = state
                .store
                .set_task_ci_status(
                    task_id,
                    &pr.ci_status,
                    (!pr.head_sha.is_empty()).then_some(pr.head_sha.as_str()),
                )
                .await;
        }
        to_rpc_json(resp)
    })
}

pub(super) fn github_get_pr_diff<'a>(
    state: &'a ServerGitOpsPort,
    params: Value,
    actor: &ActorContext,
) -> BoxFuture<'a, Value> {
    let auth = auth_from_actor(actor);
    Box::pin(async move {
        let (canon_cwd, _) = resolve_gitops_target(state, &auth, &params).await?;
        let number = parse_pr_number(&params)?;
        let host = state.hosts.require("github")?;
        let target = CodeHostTarget::Workspace(canon_cwd);
        to_rpc_json(host.get_review_diff(&target, number).await?)
    })
}

pub(super) fn github_get_pr_checks<'a>(
    state: &'a ServerGitOpsPort,
    params: Value,
    actor: &ActorContext,
) -> BoxFuture<'a, Value> {
    let auth = auth_from_actor(actor);
    Box::pin(async move {
        let (canon_cwd, tid) = resolve_gitops_target(state, &auth, &params).await?;
        let number = parse_pr_number(&params)?;
        let resp = state
            .hosts
            .require("github")?
            .get_review_checks(&CodeHostTarget::Workspace(canon_cwd), number)
            .await?;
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
        to_rpc_json(resp)
    })
}

pub(super) fn github_get_pr_comments<'a>(
    state: &'a ServerGitOpsPort,
    params: Value,
    actor: &ActorContext,
) -> BoxFuture<'a, Value> {
    let auth = auth_from_actor(actor);
    Box::pin(async move {
        let (canon_cwd, _) = resolve_gitops_target(state, &auth, &params).await?;
        let number = parse_pr_number(&params)?;
        state
            .hosts
            .require("github")?
            .get_review_comments(&CodeHostTarget::Workspace(canon_cwd), number)
            .await
            .and_then(to_rpc_json)
    })
}
