use crate::error::AppError;
use crate::policy::ActorContext;
use crate::ports::GitOpsPort;
use serde_json::{Value, json};
use std::sync::Arc;

pub struct GitOpsAppService {
    port: Arc<dyn GitOpsPort>,
}

impl GitOpsAppService {
    pub fn new(port: Arc<dyn GitOpsPort>) -> Self {
        Self { port }
    }

    pub async fn repo_diff(&self, params: Value, actor: &ActorContext) -> Result<Value, AppError> {
        self.port.repo_diff(params, actor).await
    }

    pub async fn repo_diff_file(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.repo_diff_file(params, actor).await
    }

    pub async fn repo_branch_info(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.repo_branch_info(params, actor).await
    }

    pub async fn repo_commit(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.repo_commit(params, actor).await
    }

    pub async fn repo_push(&self, params: Value, actor: &ActorContext) -> Result<Value, AppError> {
        self.port.repo_push(params, actor).await
    }

    pub async fn repo_apply_to_base(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.repo_apply_to_base(params, actor).await
    }

    pub async fn github_create_draft_pr(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.github_create_draft_pr(params, actor).await
    }

    pub async fn github_list_prs(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.github_list_prs(params, actor).await
    }

    pub async fn github_get_pr(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.github_get_pr(params, actor).await
    }

    pub async fn github_get_pr_diff(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.github_get_pr_diff(params, actor).await
    }

    pub async fn github_get_pr_checks(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.github_get_pr_checks(params, actor).await
    }

    pub async fn github_get_pr_comments(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.github_get_pr_comments(params, actor).await
    }

    pub async fn repo_stage(&self, params: Value, actor: &ActorContext) -> Result<Value, AppError> {
        self.port.repo_stage(params, actor).await
    }

    pub async fn repo_unstage(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.repo_unstage(params, actor).await
    }

    pub async fn repo_discard(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.repo_discard(params, actor).await
    }

    pub async fn repo_stage_hunk(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.repo_stage_hunk(params, actor).await
    }

    pub async fn repo_unstage_hunk(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.repo_unstage_hunk(params, actor).await
    }

    pub async fn repo_discard_hunk(
        &self,
        params: Value,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        self.port.repo_discard_hunk(params, actor).await
    }

    pub async fn repo_tree(&self, params: Value, actor: &ActorContext) -> Result<Value, AppError> {
        self.port.repo_tree(params, actor).await
    }

    pub async fn repo_file(&self, params: Value, actor: &ActorContext) -> Result<Value, AppError> {
        self.port.repo_file(params, actor).await
    }

    pub async fn gitlab_list_mrs(
        &self,
        project_id: &str,
        state: Option<String>,
    ) -> Result<Value, AppError> {
        self.port.gitlab_list_mrs(project_id, state).await
    }

    pub async fn gitlab_get_mr_diff(&self, project_id: &str, iid: i64) -> Result<Value, AppError> {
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
    ) -> Result<Value, AppError> {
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

    pub async fn gitlab_get_config(&self) -> Result<Value, AppError> {
        self.port.gitlab_get_config().await
    }

    pub async fn gitlab_set_config(
        &self,
        base_url: Option<String>,
        token: Option<String>,
        actor: &ActorContext,
    ) -> Result<Value, AppError> {
        if actor.is_remote() {
            return Err(AppError::forbidden_with_reason(
                "GitLab credentials can only be configured from local UDS",
                "local_only",
            ));
        }
        self.port.gitlab_set_config(base_url, token).await
    }

    pub async fn gitlab_test_connection(&self) -> Result<Value, AppError> {
        self.port.gitlab_test_connection().await
    }

    pub async fn gitlab_list_projects(&self, search: Option<String>) -> Result<Value, AppError> {
        self.port.gitlab_list_projects(search).await
    }

    pub async fn gitlab_get_mr(&self, project_id: &str, iid: i64) -> Result<Value, AppError> {
        self.port.gitlab_get_mr(project_id, iid).await
    }

    pub async fn mr_list(
        &self,
        project_id: Option<String>,
        state: Option<String>,
    ) -> Result<Value, AppError> {
        if let Some(pid) = project_id {
            return self.port.gitlab_list_mrs(&pid, state).await;
        }
        Ok(json!({ "mrs": [], "note": "pass projectId to query GitLab via gitlab.listMrs" }))
    }
}
