use super::actor_from_auth;
use super::need_scope;
use super::registry::{RpcCapabilityModule, RpcContext, RpcFuture};
use crate::types::*;
use serde_json::Value;

pub(super) struct GitopsCapability;

pub(super) static GITOPS_CAPABILITY: GitopsCapability = GitopsCapability;

const METHODS: &[&str] = &[
    "repo.diff",
    "repo.diffFile",
    "repo.branchInfo",
    "repo.stage",
    "repo.unstage",
    "repo.discard",
    "repo.commit",
    "repo.push",
    "repo.tree",
    "repo.file",
    "github.createDraftPr",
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
            let actor = actor_from_auth(auth);
            match method {
                "repo.diff" => {
                    need_scope(auth, "repo:read")?;
                    state
                        .app_runtime
                        .gitops
                        .repo_diff(params, &actor)
                        .await
                        .map_err(RpcError::from)
                }

                "repo.diffFile" => {
                    need_scope(auth, "repo:read")?;
                    state
                        .app_runtime
                        .gitops
                        .repo_diff_file(params, &actor)
                        .await
                        .map_err(RpcError::from)
                }

                "repo.branchInfo" => {
                    need_scope(auth, "repo:read")?;
                    state
                        .app_runtime
                        .gitops
                        .repo_branch_info(params, &actor)
                        .await
                        .map_err(RpcError::from)
                }

                "repo.commit" => {
                    need_scope(auth, "local:control")?;
                    state
                        .app_runtime
                        .gitops
                        .repo_commit(params, &actor)
                        .await
                        .map_err(RpcError::from)
                }

                "repo.push" => {
                    need_scope(auth, "local:control")?;
                    state
                        .app_runtime
                        .gitops
                        .repo_push(params, &actor)
                        .await
                        .map_err(RpcError::from)
                }

                "github.createDraftPr" => {
                    need_scope(auth, "local:control")?;
                    state
                        .app_runtime
                        .gitops
                        .github_create_draft_pr(params, &actor)
                        .await
                        .map_err(RpcError::from)
                }

                "repo.stage" => {
                    need_scope(auth, "local:control")?;
                    state
                        .app_runtime
                        .gitops
                        .repo_stage(params, &actor)
                        .await
                        .map_err(RpcError::from)
                }

                "repo.unstage" => {
                    need_scope(auth, "local:control")?;
                    state
                        .app_runtime
                        .gitops
                        .repo_unstage(params, &actor)
                        .await
                        .map_err(RpcError::from)
                }

                "repo.discard" => {
                    need_scope(auth, "local:control")?;
                    state
                        .app_runtime
                        .gitops
                        .repo_discard(params, &actor)
                        .await
                        .map_err(RpcError::from)
                }

                "repo.tree" => {
                    need_scope(auth, "repo:read")?;
                    state
                        .app_runtime
                        .gitops
                        .repo_tree(params, &actor)
                        .await
                        .map_err(RpcError::from)
                }

                "repo.file" => {
                    need_scope(auth, "repo:read")?;
                    state
                        .app_runtime
                        .gitops
                        .repo_file(params, &actor)
                        .await
                        .map_err(RpcError::from)
                }

                "gitlab.listMrs" => {
                    need_scope(auth, "gitlab:read")?;
                    let pid = params
                        .get("projectId")
                        .or_else(|| params.get("project"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| RpcError::invalid("projectId required"))?;
                    let st = params
                        .get("state")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    state
                        .app_runtime
                        .gitops
                        .gitlab_list_mrs(pid, st)
                        .await
                        .map_err(RpcError::from)
                }

                "gitlab.getMrDiff" => {
                    need_scope(auth, "gitlab:read")?;
                    let (pid, iid) = req_project_and_iid(&params)?;
                    state
                        .app_runtime
                        .gitops
                        .gitlab_get_mr_diff(pid, iid)
                        .await
                        .map_err(RpcError::from)
                }

                "gitlab.createDraftMr" => {
                    need_scope(auth, "local:control")?;
                    let (pid, sb, tb, title, desc) = parse_draft_mr(&params)?;
                    state
                        .app_runtime
                        .gitops
                        .gitlab_create_draft_mr(pid, sb, tb, title, desc)
                        .await
                        .map_err(RpcError::from)
                }

                "gitlab.getConfig" => {
                    need_scope(auth, "gitlab:read")?;
                    state
                        .app_runtime
                        .gitops
                        .gitlab_get_config()
                        .await
                        .map_err(RpcError::from)
                }

                "gitlab.setConfig" => {
                    need_scope(auth, "local:control")?;
                    let base_url = params
                        .get("baseUrl")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let token = params
                        .get("token")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    state
                        .app_runtime
                        .gitops
                        .gitlab_set_config(base_url, token, &actor)
                        .await
                        .map_err(RpcError::from)
                }

                "gitlab.testConnection" => {
                    need_scope(auth, "gitlab:read")?;
                    state
                        .app_runtime
                        .gitops
                        .gitlab_test_connection()
                        .await
                        .map_err(RpcError::from)
                }

                "gitlab.listProjects" => {
                    need_scope(auth, "gitlab:read")?;
                    let search = params
                        .get("search")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    state
                        .app_runtime
                        .gitops
                        .gitlab_list_projects(search)
                        .await
                        .map_err(RpcError::from)
                }

                "gitlab.getMr" => {
                    need_scope(auth, "gitlab:read")?;
                    let (pid, iid) = req_project_and_iid(&params)?;
                    state
                        .app_runtime
                        .gitops
                        .gitlab_get_mr(pid, iid)
                        .await
                        .map_err(RpcError::from)
                }

                "mr.list" => {
                    need_scope(auth, "gitlab:read")?;
                    let pid = params
                        .get("projectId")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let st = params
                        .get("state")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    state
                        .app_runtime
                        .gitops
                        .mr_list(pid, st)
                        .await
                        .map_err(RpcError::from)
                }

                _ => Err(
                    RpcError::new("METHOD_NOT_FOUND", format!("unknown method '{}'", method))
                        .with_reason("method_not_found"),
                ),
            }
        })
    }
}

fn req_project_and_iid(params: &Value) -> RpcResult<(&str, i64)> {
    let pid = params
        .get("projectId")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid("projectId required"))?;
    let iid = params
        .get("iid")
        .and_then(Value::as_i64)
        .ok_or_else(|| RpcError::invalid("iid required"))?;
    Ok((pid, iid))
}

fn parse_draft_mr(params: &Value) -> RpcResult<(&str, &str, &str, &str, &str)> {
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
    Ok((pid, sb, tb, title, desc))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AppState;
    use crate::server::registry::{local_test_auth, remote_test_auth};
    use serde_json::json;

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

        let bad_url = GITOPS_CAPABILITY
            .dispatch(
                &local_ctx,
                "gitlab.setConfig",
                json!({ "baseUrl": "http://gitlab.example.com" }),
            )
            .await
            .unwrap_err();
        assert_eq!(bad_url.code, "INVALID_INPUT");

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
}
