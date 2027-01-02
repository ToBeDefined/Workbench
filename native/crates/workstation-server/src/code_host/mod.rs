//! CodeHost 插件边界：内置 GitHub/GitLab 适配器经 [`CodeHostRegistry`] 装配，
//! 新增托管平台时实现 `CodeHostPort` 并 `register`，勿扩张 gitops 核心。

mod dto;
mod github;
mod gitlab;

pub use github::GithubCodeHost;
pub use gitlab::GitlabCodeHost;

use crate::gitlab::GitlabClient;
use std::sync::Arc;
use workstation_application::CodeHostRegistry;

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
    use crate::code_host::dto::{decode_dto, require_cwd, require_project_id};
    use workstation_application::{
        CodeHostTarget, CreateDraftReviewResponse, GithubCreateReviewResponse,
        GitlabCreateReviewResponse,
    };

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

    #[test]
    fn github_and_gitlab_dto_adapters_preserve_json() {
        let gh_json = serde_json::json!({
            "number": 12, "url": "https://github.com/o/r/pull/12", "draft": true,
            "sourceBranch": "feat/a", "targetBranch": "main", "title": "t",
            "policyNote": "note"
        });
        let gh: GithubCreateReviewResponse = decode_dto(gh_json.clone()).unwrap();
        let encoded = serde_json::to_value(CreateDraftReviewResponse::Github(gh)).unwrap();
        assert_eq!(encoded, gh_json);

        let gl_json = serde_json::json!({
            "iid": 3, "webUrl": null, "state": "opened", "draft": null, "sha": null,
            "policyNote": "policy"
        });
        let gl: GitlabCreateReviewResponse = decode_dto(gl_json.clone()).unwrap();
        let encoded = serde_json::to_value(CreateDraftReviewResponse::Gitlab(gl)).unwrap();
        assert_eq!(encoded, gl_json);
    }
}
