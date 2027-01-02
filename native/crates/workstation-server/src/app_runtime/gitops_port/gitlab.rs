use super::super::app_err_from_rpc;
use super::ServerGitOpsPort;
use serde::Serialize;
use serde_json::Value;
use workstation_application::{AppError, BoxFuture, CodeHostTarget};

fn to_rpc_json<T: Serialize>(resp: T) -> Result<Value, AppError> {
    serde_json::to_value(resp).map_err(|e| AppError::internal(e.to_string()))
}

pub(super) fn gitlab_list_mrs<'a>(
    state: &'a ServerGitOpsPort,
    project_id: &str,
    state_filter: Option<String>,
) -> BoxFuture<'a, Value> {
    let pid = project_id.to_string();
    Box::pin(async move {
        let resp = state
            .hosts
            .require("gitlab")?
            .list_reviews(&CodeHostTarget::Project(pid), state_filter.as_deref(), None)
            .await?;
        to_rpc_json(resp)
    })
}

pub(super) fn gitlab_get_mr_diff<'a>(
    state: &'a ServerGitOpsPort,
    project_id: &str,
    iid: i64,
) -> BoxFuture<'a, Value> {
    let target = CodeHostTarget::Project(project_id.to_owned());
    Box::pin(async move {
        let resp = state
            .hosts
            .require("gitlab")?
            .get_review_diff(&target, iid)
            .await?;
        to_rpc_json(resp)
    })
}

pub(super) fn gitlab_create_draft_mr<'a>(
    state: &'a ServerGitOpsPort,
    project_id: &str,
    source_branch: &str,
    target_branch: &str,
    title: &str,
    description: &str,
    task_id: Option<String>,
) -> BoxFuture<'a, Value> {
    let pid = project_id.to_string();
    let sb = source_branch.to_string();
    let tb = target_branch.to_string();
    let title = title.to_string();
    let desc = description.to_string();
    Box::pin(async move {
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

pub(super) fn gitlab_get_config<'a>(state: &'a ServerGitOpsPort) -> BoxFuture<'a, Value> {
    Box::pin(async move { Ok(state.gitlab.public_config().await) })
}

pub(super) fn gitlab_set_config<'a>(
    state: &'a ServerGitOpsPort,
    base_url: Option<String>,
    token: Option<String>,
) -> BoxFuture<'a, Value> {
    Box::pin(async move {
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

pub(super) fn gitlab_test_connection<'a>(state: &'a ServerGitOpsPort) -> BoxFuture<'a, Value> {
    Box::pin(async move {
        let host = state.hosts.require("gitlab")?;
        to_rpc_json(host.test_connection().await?)
    })
}

pub(super) fn gitlab_list_projects<'a>(
    state: &'a ServerGitOpsPort,
    search: Option<String>,
) -> BoxFuture<'a, Value> {
    Box::pin(async move {
        let host = state.hosts.require("gitlab")?;
        to_rpc_json(host.list_projects(search.as_deref()).await?)
    })
}

pub(super) fn gitlab_get_mr<'a>(
    state: &'a ServerGitOpsPort,
    project_id: &str,
    iid: i64,
) -> BoxFuture<'a, Value> {
    let pid = project_id.to_string();
    Box::pin(async move {
        let host = state.hosts.require("gitlab")?;
        let target = CodeHostTarget::Project(pid);
        to_rpc_json(host.get_review(&target, iid).await?)
    })
}
