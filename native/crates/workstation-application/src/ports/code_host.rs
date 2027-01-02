use super::BoxFuture;
use crate::error::AppError;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

/// Target repository or remote project coordinates passed to a `CodeHostPort` provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodeHostTarget {
    Workspace(PathBuf),
    Project(String),
}

/// Provider-agnostic payload for creating a draft PR / MR.
#[derive(Debug, Clone)]
pub struct CreateDraftReviewRequest {
    pub title: String,
    pub body: String,
    pub base: Option<String>,
    pub head: Option<String>,
    pub draft: Option<bool>,
    pub auto_merge: Option<bool>,
}

/// Static capability metadata describing a registered code-host provider (`SRV-06`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodeHostCapabilities {
    pub id: &'static str,
    pub label: &'static str,
    pub supports_checks: bool,
    pub supports_comments: bool,
    pub supports_project_list: bool,
}

/// Extension point trait unifying remote code-host providers (GitHub, GitLab, Gitea, ...).
///
/// New code hosts implement this trait and register into [`CodeHostRegistry`] without
/// modifying `ServerGitOpsPort` or core task workflows (`SRV-06`).
pub trait CodeHostPort: Send + Sync {
    fn id(&self) -> &'static str;

    fn capabilities(&self) -> CodeHostCapabilities;

    fn list_reviews(
        &self,
        target: &CodeHostTarget,
        state: Option<&str>,
        limit: Option<i64>,
    ) -> BoxFuture<'_, Value>;

    fn get_review(&self, target: &CodeHostTarget, number: i64) -> BoxFuture<'_, Value>;

    fn get_review_diff(&self, target: &CodeHostTarget, number: i64) -> BoxFuture<'_, Value>;

    fn create_draft_review(
        &self,
        target: &CodeHostTarget,
        req: CreateDraftReviewRequest,
    ) -> BoxFuture<'_, Value>;

    fn get_review_checks(&self, _target: &CodeHostTarget, _number: i64) -> BoxFuture<'_, Value> {
        let id = self.id();
        Box::pin(async move {
            Err(AppError::invalid(format!(
                "code host '{id}' does not support check runs"
            )))
        })
    }

    fn get_review_comments(&self, _target: &CodeHostTarget, _number: i64) -> BoxFuture<'_, Value> {
        let id = self.id();
        Box::pin(async move {
            Err(AppError::invalid(format!(
                "code host '{id}' does not support review comments"
            )))
        })
    }

    fn list_projects(&self, _search: Option<&str>) -> BoxFuture<'_, Value> {
        let id = self.id();
        Box::pin(async move {
            Err(AppError::invalid(format!(
                "code host '{id}' does not support project listing"
            )))
        })
    }

    fn test_connection(&self) -> BoxFuture<'_, Value> {
        let id = self.id();
        Box::pin(async move {
            Err(AppError::invalid(format!(
                "code host '{id}' does not support connection test"
            )))
        })
    }
}

/// Plugin registry storing available [`CodeHostPort`] providers keyed by provider ID.
#[derive(Default)]
pub struct CodeHostRegistry {
    providers: BTreeMap<&'static str, Arc<dyn CodeHostPort>>,
}

impl CodeHostRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, provider: Arc<dyn CodeHostPort>) {
        self.providers.insert(provider.id(), provider);
    }

    pub fn get(&self, id: &str) -> Option<Arc<dyn CodeHostPort>> {
        self.providers.get(id).cloned()
    }

    pub fn require(&self, id: &str) -> Result<Arc<dyn CodeHostPort>, AppError> {
        self.get(id)
            .ok_or_else(|| AppError::invalid(format!("unknown code host provider '{id}'")))
    }

    pub fn list_capabilities(&self) -> Vec<CodeHostCapabilities> {
        self.providers.values().map(|p| p.capabilities()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct StubHost;

    impl CodeHostPort for StubHost {
        fn id(&self) -> &'static str {
            "stub"
        }

        fn capabilities(&self) -> CodeHostCapabilities {
            CodeHostCapabilities {
                id: "stub",
                label: "Stub Host",
                supports_checks: false,
                supports_comments: false,
                supports_project_list: false,
            }
        }

        fn list_reviews(
            &self,
            _target: &CodeHostTarget,
            _state: Option<&str>,
            _limit: Option<i64>,
        ) -> BoxFuture<'_, Value> {
            Box::pin(async { Ok(json!([])) })
        }

        fn get_review(&self, _target: &CodeHostTarget, number: i64) -> BoxFuture<'_, Value> {
            Box::pin(async move { Ok(json!({ "number": number })) })
        }

        fn get_review_diff(&self, _target: &CodeHostTarget, _number: i64) -> BoxFuture<'_, Value> {
            Box::pin(async { Ok(json!({ "files": [] })) })
        }

        fn create_draft_review(
            &self,
            _target: &CodeHostTarget,
            req: CreateDraftReviewRequest,
        ) -> BoxFuture<'_, Value> {
            Box::pin(async move { Ok(json!({ "title": req.title })) })
        }
    }

    #[test]
    fn registry_registers_resolves_and_reports_capabilities() {
        let mut reg = CodeHostRegistry::new();
        reg.register(Arc::new(StubHost));

        assert!(reg.get("stub").is_some());
        assert!(reg.get("missing").is_none());
        assert!(reg.require("missing").is_err());

        let caps = reg.list_capabilities();
        assert_eq!(caps.len(), 1);
        assert_eq!(caps[0].id, "stub");
        assert!(!caps[0].supports_checks);
    }
}
