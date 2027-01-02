use crate::error::AppError;
use crate::policy::ActorContext;
use crate::ports::GitOpsPort;
use std::sync::Arc;
use workstation_protocol::{
    CreateDraftPrParams, CreateDraftReviewResponse, DiffFileEntry, GetReviewResponse,
    GitHubPrListParams, GitHubPrQueryParams, GitlabConfigResponse, GitlabCreateReviewResponse,
    GitlabListReviewsResponse, ListProjectsResponse, ListReviewsResponse, RepoApplyToBaseParams,
    RepoApplyToBaseResponse, RepoBranchInfo, RepoCommitParams, RepoCommitResponse,
    RepoDiffFileParams, RepoDiffParams, RepoDiffResponse, RepoDiscardResponse, RepoFileParams,
    RepoFileResponse, RepoHunkParams, RepoPathActionResponse, RepoPushParams, RepoPushResponse,
    RepoStageParams, RepoTreeParams, RepoTreeResponse, ReviewChecksResponse,
    ReviewCommentsResponse, ReviewDiffResponse, TestConnectionResponse,
};

pub struct GitOpsAppService {
    port: Arc<dyn GitOpsPort>,
}

impl Clone for GitOpsAppService {
    fn clone(&self) -> Self {
        // 仅递增 Arc；请求期 AppHandles 可廉价克隆。
        Self {
            port: Arc::clone(&self.port),
        }
    }
}

impl GitOpsAppService {
    pub fn new(port: Arc<dyn GitOpsPort>) -> Self {
        Self { port }
    }

    pub async fn repo_diff(
        &self,
        params: RepoDiffParams,
        actor: &ActorContext,
    ) -> Result<RepoDiffResponse, AppError> {
        self.port.repo_diff(params, actor).await
    }

    pub async fn repo_diff_file(
        &self,
        params: RepoDiffFileParams,
        actor: &ActorContext,
    ) -> Result<DiffFileEntry, AppError> {
        self.port.repo_diff_file(params, actor).await
    }

    pub async fn repo_branch_info(
        &self,
        params: RepoDiffParams,
        actor: &ActorContext,
    ) -> Result<RepoBranchInfo, AppError> {
        self.port.repo_branch_info(params, actor).await
    }

    pub async fn repo_commit(
        &self,
        params: RepoCommitParams,
        actor: &ActorContext,
    ) -> Result<RepoCommitResponse, AppError> {
        self.port.repo_commit(params, actor).await
    }

    pub async fn repo_push(
        &self,
        params: RepoPushParams,
        actor: &ActorContext,
    ) -> Result<RepoPushResponse, AppError> {
        self.port.repo_push(params, actor).await
    }

    pub async fn repo_apply_to_base(
        &self,
        params: RepoApplyToBaseParams,
        actor: &ActorContext,
    ) -> Result<RepoApplyToBaseResponse, AppError> {
        self.port.repo_apply_to_base(params, actor).await
    }

    pub async fn github_create_draft_pr(
        &self,
        params: CreateDraftPrParams,
        actor: &ActorContext,
    ) -> Result<CreateDraftReviewResponse, AppError> {
        self.port.github_create_draft_pr(params, actor).await
    }

    pub async fn github_list_prs(
        &self,
        params: GitHubPrListParams,
        actor: &ActorContext,
    ) -> Result<ListReviewsResponse, AppError> {
        self.port.github_list_prs(params, actor).await
    }

    pub async fn github_get_pr(
        &self,
        params: GitHubPrQueryParams,
        actor: &ActorContext,
    ) -> Result<GetReviewResponse, AppError> {
        self.port.github_get_pr(params, actor).await
    }

    pub async fn github_get_pr_diff(
        &self,
        params: GitHubPrQueryParams,
        actor: &ActorContext,
    ) -> Result<ReviewDiffResponse, AppError> {
        self.port.github_get_pr_diff(params, actor).await
    }

    pub async fn github_get_pr_checks(
        &self,
        params: GitHubPrQueryParams,
        actor: &ActorContext,
    ) -> Result<ReviewChecksResponse, AppError> {
        self.port.github_get_pr_checks(params, actor).await
    }

    pub async fn github_get_pr_comments(
        &self,
        params: GitHubPrQueryParams,
        actor: &ActorContext,
    ) -> Result<ReviewCommentsResponse, AppError> {
        self.port.github_get_pr_comments(params, actor).await
    }

    pub async fn repo_stage(
        &self,
        params: RepoStageParams,
        actor: &ActorContext,
    ) -> Result<RepoPathActionResponse, AppError> {
        self.port.repo_stage(params, actor).await
    }

    pub async fn repo_unstage(
        &self,
        params: RepoStageParams,
        actor: &ActorContext,
    ) -> Result<RepoPathActionResponse, AppError> {
        self.port.repo_unstage(params, actor).await
    }

    pub async fn repo_discard(
        &self,
        params: RepoStageParams,
        actor: &ActorContext,
    ) -> Result<RepoDiscardResponse, AppError> {
        self.port.repo_discard(params, actor).await
    }

    pub async fn repo_stage_hunk(
        &self,
        params: RepoHunkParams,
        actor: &ActorContext,
    ) -> Result<RepoPathActionResponse, AppError> {
        self.port.repo_stage_hunk(params, actor).await
    }

    pub async fn repo_unstage_hunk(
        &self,
        params: RepoHunkParams,
        actor: &ActorContext,
    ) -> Result<RepoPathActionResponse, AppError> {
        self.port.repo_unstage_hunk(params, actor).await
    }

    pub async fn repo_discard_hunk(
        &self,
        params: RepoHunkParams,
        actor: &ActorContext,
    ) -> Result<RepoPathActionResponse, AppError> {
        self.port.repo_discard_hunk(params, actor).await
    }

    pub async fn repo_tree(
        &self,
        params: RepoTreeParams,
        actor: &ActorContext,
    ) -> Result<RepoTreeResponse, AppError> {
        self.port.repo_tree(params, actor).await
    }

    pub async fn repo_file(
        &self,
        params: RepoFileParams,
        actor: &ActorContext,
    ) -> Result<RepoFileResponse, AppError> {
        self.port.repo_file(params, actor).await
    }

    pub async fn gitlab_list_mrs(
        &self,
        project_id: &str,
        state: Option<String>,
    ) -> Result<ListReviewsResponse, AppError> {
        self.port.gitlab_list_mrs(project_id, state).await
    }

    pub async fn gitlab_get_mr_diff(
        &self,
        project_id: &str,
        iid: i64,
    ) -> Result<ReviewDiffResponse, AppError> {
        self.port.gitlab_get_mr_diff(project_id, iid).await
    }

    pub async fn gitlab_create_draft_mr(
        &self,
        project_id: &str,
        source_branch: &str,
        target_branch: &str,
        title: &str,
        description: &str,
        task_id: Option<String>,
    ) -> Result<GitlabCreateReviewResponse, AppError> {
        self.port
            .gitlab_create_draft_mr(
                project_id,
                source_branch,
                target_branch,
                title,
                description,
                task_id,
            )
            .await
    }

    pub async fn gitlab_get_config(&self) -> Result<GitlabConfigResponse, AppError> {
        self.port.gitlab_get_config().await
    }

    pub async fn gitlab_set_config(
        &self,
        base_url: Option<String>,
        token: Option<String>,
        actor: &ActorContext,
    ) -> Result<GitlabConfigResponse, AppError> {
        if actor.is_remote() {
            return Err(AppError::forbidden_with_reason(
                "GitLab credentials can only be configured from local UDS",
                "local_only",
            ));
        }
        self.port.gitlab_set_config(base_url, token).await
    }

    pub async fn gitlab_test_connection(&self) -> Result<TestConnectionResponse, AppError> {
        self.port.gitlab_test_connection().await
    }

    pub async fn gitlab_list_projects(
        &self,
        search: Option<String>,
    ) -> Result<ListProjectsResponse, AppError> {
        self.port.gitlab_list_projects(search).await
    }

    pub async fn gitlab_get_mr(
        &self,
        project_id: &str,
        iid: i64,
    ) -> Result<GetReviewResponse, AppError> {
        self.port.gitlab_get_mr(project_id, iid).await
    }

    pub async fn mr_list(
        &self,
        project_id: Option<String>,
        state: Option<String>,
    ) -> Result<ListReviewsResponse, AppError> {
        if let Some(pid) = project_id {
            return self.port.gitlab_list_mrs(&pid, state).await;
        }
        // 无 projectId 时返回空列表（原先 wire note 已丢弃，客户端应改走 gitlab.listMrs）
        Ok(ListReviewsResponse::Gitlab(GitlabListReviewsResponse {
            mrs: vec![],
            base_url: String::new(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BoxFuture;
    use crate::ports::*;
    use crate::test_support::block_on;
    use serde_json::json;

    struct FixedPort;

    macro_rules! stub {
        ($($name:ident($($arg:ident: $ty:ty),*) -> $ret:ty;)*) => {
            $(fn $name(&self, $($arg: $ty),*) -> BoxFuture<'_, $ret> {
                $(let _ = $arg;)*
                Box::pin(async { unreachable!("port method should not be called for invalid params") })
            })*
        };
    }

    impl GitOpsPort for FixedPort {
        stub! {
            repo_diff_file(params: RepoDiffFileParams, actor: &ActorContext) -> DiffFileEntry;
            repo_branch_info(params: RepoDiffParams, actor: &ActorContext) -> RepoBranchInfo;
            repo_commit(params: RepoCommitParams, actor: &ActorContext) -> RepoCommitResponse;
            repo_push(params: RepoPushParams, actor: &ActorContext) -> RepoPushResponse;
            repo_apply_to_base(params: RepoApplyToBaseParams, actor: &ActorContext) -> RepoApplyToBaseResponse;
            github_create_draft_pr(params: CreateDraftPrParams, actor: &ActorContext) -> CreateDraftReviewResponse;
            github_list_prs(params: GitHubPrListParams, actor: &ActorContext) -> ListReviewsResponse;
            github_get_pr(params: GitHubPrQueryParams, actor: &ActorContext) -> GetReviewResponse;
            github_get_pr_diff(params: GitHubPrQueryParams, actor: &ActorContext) -> ReviewDiffResponse;
            github_get_pr_checks(params: GitHubPrQueryParams, actor: &ActorContext) -> ReviewChecksResponse;
            github_get_pr_comments(params: GitHubPrQueryParams, actor: &ActorContext) -> ReviewCommentsResponse;
            repo_stage(params: RepoStageParams, actor: &ActorContext) -> RepoPathActionResponse;
            repo_unstage(params: RepoStageParams, actor: &ActorContext) -> RepoPathActionResponse;
            repo_discard(params: RepoStageParams, actor: &ActorContext) -> RepoDiscardResponse;
            repo_stage_hunk(params: RepoHunkParams, actor: &ActorContext) -> RepoPathActionResponse;
            repo_unstage_hunk(params: RepoHunkParams, actor: &ActorContext) -> RepoPathActionResponse;
            repo_discard_hunk(params: RepoHunkParams, actor: &ActorContext) -> RepoPathActionResponse;
            repo_tree(params: RepoTreeParams, actor: &ActorContext) -> RepoTreeResponse;
            repo_file(params: RepoFileParams, actor: &ActorContext) -> RepoFileResponse;
            gitlab_list_mrs(project_id: &str, state: Option<String>) -> ListReviewsResponse;
            gitlab_get_mr_diff(project_id: &str, iid: i64) -> ReviewDiffResponse;
            gitlab_create_draft_mr(project_id: &str, source_branch: &str, target_branch: &str, title: &str, description: &str, task_id: Option<String>) -> GitlabCreateReviewResponse;
            gitlab_get_config() -> GitlabConfigResponse;
            gitlab_set_config(base_url: Option<String>, token: Option<String>) -> GitlabConfigResponse;
            gitlab_test_connection() -> TestConnectionResponse;
            gitlab_list_projects(search: Option<String>) -> ListProjectsResponse;
            gitlab_get_mr(project_id: &str, iid: i64) -> GetReviewResponse;
        }

        fn repo_diff(
            &self,
            _params: RepoDiffParams,
            _actor: &ActorContext,
        ) -> BoxFuture<'_, RepoDiffResponse> {
            Box::pin(async {
                Ok(RepoDiffResponse {
                    files: vec![],
                    patch: String::new(),
                    summary: RepoDiffSummary {
                        cwd: "/r".into(),
                        is_git_repo: true,
                        files: 0,
                        additions: Some(0),
                        deletions: Some(0),
                        truncated: Some(false),
                    },
                })
            })
        }
    }

    /// 模拟 RPC 层 from_value 错误前缀，校验 invalid 映射仍保持稳定。
    fn map_parse_err(prefix: &str, err: serde_json::Error) -> AppError {
        if prefix.is_empty() {
            AppError::invalid(err.to_string())
        } else {
            AppError::invalid(format!("{prefix}{err}"))
        }
    }

    #[test]
    fn invalid_params_preserve_custom_error_prefixes_and_codes() {
        let cases: Vec<(Result<(), AppError>, &str)> = vec![
            (
                serde_json::from_value::<RepoCommitParams>(json!({"cwd": "/r", "message": 123}))
                    .map(|_| ())
                    .map_err(|e| map_parse_err("invalid repo.commit params: ", e)),
                "invalid repo.commit params: ",
            ),
            (
                serde_json::from_value::<RepoPushParams>(json!({"cwd": "/r", "force": "x"}))
                    .map(|_| ())
                    .map_err(|e| map_parse_err("invalid repo.push params: ", e)),
                "invalid repo.push params: ",
            ),
            (
                serde_json::from_value::<RepoApplyToBaseParams>(json!({}))
                    .map(|_| ())
                    .map_err(|e| map_parse_err("invalid repo.applyToBase params: ", e)),
                "invalid repo.applyToBase params: ",
            ),
            (
                serde_json::from_value::<CreateDraftPrParams>(json!({"cwd": "/r", "title": 123}))
                    .map(|_| ())
                    .map_err(|e| map_parse_err("invalid github.createDraftPr params: ", e)),
                "invalid github.createDraftPr params: ",
            ),
            (
                serde_json::from_value::<RepoTreeParams>(json!({"limit": "bad"}))
                    .map(|_| ())
                    .map_err(|e| map_parse_err("", e)),
                "",
            ),
            (
                serde_json::from_value::<RepoStageParams>(json!({"path": 42}))
                    .map(|_| ())
                    .map_err(|e| map_parse_err("", e)),
                "",
            ),
        ];
        for (res, prefix) in cases {
            let err = res.unwrap_err();
            assert_eq!(err.rpc_code(), "INVALID_INPUT");
            if !prefix.is_empty() {
                assert!(
                    err.safe_message().starts_with(prefix),
                    "got: {}",
                    err.safe_message()
                );
            }
        }
    }

    #[test]
    fn typed_port_response_roundtrips_to_expected_wire_json() {
        let svc = GitOpsAppService::new(Arc::new(FixedPort));
        let actor = ActorContext::from_transport("u", true, vec![]);
        let out = block_on(svc.repo_diff(RepoDiffParams::default(), &actor)).unwrap();
        assert_eq!(
            serde_json::to_value(out).unwrap(),
            json!({
                "files": [],
                "patch": "",
                "summary": {
                    "cwd": "/r", "isGitRepo": true, "files": 0,
                    "additions": 0, "deletions": 0, "truncated": false
                }
            })
        );
    }

    #[test]
    fn mr_list_without_project_id_returns_empty_gitlab_list() {
        let svc = GitOpsAppService::new(Arc::new(FixedPort));
        let out = block_on(svc.mr_list(None, None)).unwrap();
        match out {
            ListReviewsResponse::Gitlab(list) => {
                assert!(list.mrs.is_empty());
                assert!(list.base_url.is_empty());
            }
            ListReviewsResponse::Github(_) => panic!("expected empty gitlab list"),
        }
    }
}
