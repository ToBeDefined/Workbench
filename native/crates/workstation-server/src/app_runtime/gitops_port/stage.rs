use super::super::auth_from_actor;
use super::{ServerGitOpsPort, app_err_from_rpc, resolve_gitops_target};
use serde_json::Value;
use workstation_application::{ActorContext, AppError, BoxFuture};

pub(super) fn repo_stage<'a>(
    state: &'a ServerGitOpsPort,
    params: Value,
    actor: &ActorContext,
) -> BoxFuture<'a, Value> {
    let auth = auth_from_actor(actor);
    Box::pin(async move {
        let path = params
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| AppError::invalid("path required"))?
            .to_string();
        let (canon_cwd, _) = resolve_gitops_target(state, &auth, &params).await?;
        crate::gitops::repo_stage(&canon_cwd, &path)
            .await
            .map_err(app_err_from_rpc)
    })
}

pub(super) fn repo_unstage<'a>(
    state: &'a ServerGitOpsPort,
    params: Value,
    actor: &ActorContext,
) -> BoxFuture<'a, Value> {
    let auth = auth_from_actor(actor);
    Box::pin(async move {
        let path = params
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| AppError::invalid("path required"))?
            .to_string();
        let (canon_cwd, _) = resolve_gitops_target(state, &auth, &params).await?;
        crate::gitops::repo_unstage(&canon_cwd, &path)
            .await
            .map_err(app_err_from_rpc)
    })
}

pub(super) fn repo_discard<'a>(
    state: &'a ServerGitOpsPort,
    params: Value,
    actor: &ActorContext,
) -> BoxFuture<'a, Value> {
    let auth = auth_from_actor(actor);
    Box::pin(async move {
        let path = params
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| AppError::invalid("path required"))?
            .to_string();
        let (canon_cwd, tid) = resolve_gitops_target(state, &auth, &params).await?;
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

pub(super) fn repo_stage_hunk<'a>(
    state: &'a ServerGitOpsPort,
    params: Value,
    actor: &ActorContext,
) -> BoxFuture<'a, Value> {
    let auth = auth_from_actor(actor);
    Box::pin(async move {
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
        let (canon_cwd, _) = resolve_gitops_target(state, &auth, &params).await?;
        crate::gitops::repo_stage_hunk(&canon_cwd, &path, &patch)
            .await
            .map_err(app_err_from_rpc)
    })
}

pub(super) fn repo_unstage_hunk<'a>(
    state: &'a ServerGitOpsPort,
    params: Value,
    actor: &ActorContext,
) -> BoxFuture<'a, Value> {
    let auth = auth_from_actor(actor);
    Box::pin(async move {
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
        let (canon_cwd, _) = resolve_gitops_target(state, &auth, &params).await?;
        crate::gitops::repo_unstage_hunk(&canon_cwd, &path, &patch)
            .await
            .map_err(app_err_from_rpc)
    })
}

pub(super) fn repo_discard_hunk<'a>(
    state: &'a ServerGitOpsPort,
    params: Value,
    actor: &ActorContext,
) -> BoxFuture<'a, Value> {
    let auth = auth_from_actor(actor);
    Box::pin(async move {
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
        let (canon_cwd, tid) = resolve_gitops_target(state, &auth, &params).await?;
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
