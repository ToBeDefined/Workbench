//! Policy rule 规范化 / 校验后转发底层仓储。

use super::SqliteRepositories;
use std::path::PathBuf;
use workstation_application::BoxFuture;
use workstation_domain::model::truncate_chars;
use workstation_protocol::PolicyRuleRecord;

impl SqliteRepositories {
    pub fn list_policy_rules_normalized(
        &self,
        scope: Option<String>,
        workspace_root: Option<String>,
    ) -> BoxFuture<'_, Vec<PolicyRuleRecord>> {
        let repo = self.policy_rules.clone();
        Box::pin(async move {
            let scope_f = scope
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let ws_f = match workspace_root {
                Some(s) => {
                    let norm = canonical_workspace_root_async(&s).await;
                    if norm.is_empty() { None } else { Some(norm) }
                }
                None => None,
            };
            repo.list_policy_rules(scope_f, ws_f).await
        })
    }

    pub fn list_active_policy_rules_for_workspace_normalized(
        &self,
        workspace_root: &str,
    ) -> BoxFuture<'_, Vec<PolicyRuleRecord>> {
        let repo = self.policy_rules.clone();
        let raw = workspace_root.to_string();
        Box::pin(async move {
            let ws = canonical_workspace_root_async(&raw).await;
            Ok(repo
                .list_active_policy_rules_for_workspace(&ws)
                .await
                .unwrap_or_default())
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_policy_rule_validated(
        &self,
        scope: &str,
        workspace_root: Option<&str>,
        program: &str,
        prefix_tokens: Vec<String>,
        max_risk_class: &str,
        created_by: &str,
    ) -> BoxFuture<'_, PolicyRuleRecord> {
        let repo = self.policy_rules.clone();
        let scope = scope.to_string();
        let workspace_root = workspace_root.map(str::to_string);
        let program = program.to_string();
        let max_risk_class = max_risk_class.to_string();
        let created_by = created_by.to_string();
        Box::pin(async move {
            let scope_norm = scope.trim().to_ascii_lowercase();
            if !matches!(scope_norm.as_str(), "workspace" | "global") {
                return Err(workstation_application::AppError::invalid(
                    "scope must be 'workspace' or 'global'",
                ));
            }
            let ws_norm = if scope_norm == "workspace" {
                let ws = match workspace_root.as_deref() {
                    Some(raw) => canonical_workspace_root_async(raw).await,
                    None => String::new(),
                };
                if ws.is_empty() {
                    return Err(workstation_application::AppError::invalid(
                        "workspaceRoot is required for workspace-scoped policy rules",
                    ));
                }
                ws
            } else {
                String::new()
            };
            let (prog_norm, tokens_clean) =
                workstation_application::policy::validate_policy_rule_spec(
                    &program,
                    &prefix_tokens,
                )
                .map_err(workstation_application::AppError::invalid)?;
            let risk_norm = max_risk_class.trim().to_ascii_lowercase();
            if !matches!(risk_norm.as_str(), "low" | "medium") {
                return Err(workstation_application::AppError::invalid(
                    "maxRiskClass must be 'low' or 'medium' (high/critical cannot be allowlisted)",
                ));
            }
            let creator = if created_by.trim().is_empty() {
                "user".to_string()
            } else {
                truncate_chars(created_by.trim(), 128)
            };
            repo.upsert_policy_rule(
                &scope_norm,
                &ws_norm,
                &prog_norm,
                tokens_clean,
                &risk_norm,
                &creator,
            )
            .await
        })
    }

    pub fn delete_policy_rule_checked(&self, id: &str) -> BoxFuture<'_, bool> {
        let repo = self.policy_rules.clone();
        let rid = id.trim().to_string();
        Box::pin(async move {
            if rid.is_empty() {
                return Err(workstation_application::AppError::invalid(
                    "policy rule id required",
                ));
            }
            let changed = repo.delete_policy_rule(&rid).await?;
            if changed == 0 {
                return Err(workstation_application::AppError::not_found(
                    "policy rule not found",
                ));
            }
            Ok(true)
        })
    }
}

fn format_canonical_path(canon: PathBuf) -> String {
    let s = canon.to_string_lossy().into_owned();
    if s.len() > 1 {
        s.trim_end_matches('/').to_string()
    } else {
        s
    }
}

async fn canonical_workspace_root_async(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let canon = tokio::fs::canonicalize(trimmed)
        .await
        .unwrap_or_else(|_| PathBuf::from(trimmed));
    format_canonical_path(canon)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn canonical_workspace_root_trims_and_canonicalizes() {
        assert_eq!(canonical_workspace_root_async("").await, "");
        assert_eq!(canonical_workspace_root_async("   ").await, "");
        assert_eq!(canonical_workspace_root_async("/").await, "/");
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("repo");
        std::fs::create_dir_all(&nested).unwrap();
        let expected = std::fs::canonicalize(&nested)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let raw = format!("  {}///  ", nested.display());
        assert_eq!(canonical_workspace_root_async(&raw).await, expected);
    }
}
