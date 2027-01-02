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
    use crate::db::Db;
    use std::sync::Arc;
    use workstation_application::EventBroadcaster;
    use workstation_protocol::EventEnvelope;

    /// 测试用空广播器。
    struct NoopBus;
    impl EventBroadcaster for NoopBus {
        fn broadcast(&self, _ev: &EventEnvelope) {}
    }

    async fn test_repos() -> (tempfile::TempDir, SqliteRepositories) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("policy-repos.db")).await.unwrap();
        let repos = SqliteRepositories::new(db, Arc::new(NoopBus));
        (dir, repos)
    }

    #[tokio::test]
    async fn canonical_workspace_root_trims_and_canonicalizes() {
        assert_eq!(canonical_workspace_root_async("").await, "");
        assert_eq!(canonical_workspace_root_async("   \t\n  ").await, "");
        assert_eq!(canonical_workspace_root_async("/").await, "/");
        assert_eq!(
            canonical_workspace_root_async("  /nonexistent/workstation-dir///  ").await,
            "/nonexistent/workstation-dir"
        );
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

    #[tokio::test]
    async fn add_policy_rule_validates_scope_workspace_program_risk_and_dedup_upgrade() {
        // 覆盖原 server store/policy_rules 门面校验与去重升级路径。
        let (dir, repos) = test_repos().await;
        let ws_path = dir.path().join("ws-a");
        std::fs::create_dir_all(&ws_path).unwrap();
        let ws_raw = format!(" {}/// ", ws_path.display());
        let ws_canon = canonical_workspace_root_async(&ws_raw).await;

        let err = repos
            .add_policy_rule_validated(
                "project",
                Some(&ws_raw),
                "cargo",
                vec!["test".into()],
                "low",
                "alice",
            )
            .await
            .unwrap_err();
        assert_eq!(err.rpc_code(), "INVALID_INPUT");

        let err = repos
            .add_policy_rule_validated(
                "workspace",
                None,
                "cargo",
                vec!["test".into()],
                "low",
                "alice",
            )
            .await
            .unwrap_err();
        assert_eq!(err.rpc_code(), "INVALID_INPUT");

        let err = repos
            .add_policy_rule_validated(
                "workspace",
                Some("   "),
                "cargo",
                vec!["test".into()],
                "low",
                "alice",
            )
            .await
            .unwrap_err();
        assert_eq!(err.rpc_code(), "INVALID_INPUT");

        let err = repos
            .add_policy_rule_validated("workspace", Some(&ws_raw), "   ", vec![], "low", "alice")
            .await
            .unwrap_err();
        assert_eq!(err.rpc_code(), "INVALID_INPUT");

        let err = repos
            .add_policy_rule_validated(
                "workspace",
                Some(&ws_raw),
                "cargo test",
                vec![],
                "low",
                "alice",
            )
            .await
            .unwrap_err();
        assert_eq!(err.rpc_code(), "INVALID_INPUT");

        for bad_risk in ["high", "HIGH", "critical", "CRITICAL", "unknown"] {
            let err = repos
                .add_policy_rule_validated(
                    "workspace",
                    Some(&ws_raw),
                    "cargo",
                    vec!["test".into()],
                    bad_risk,
                    "alice",
                )
                .await
                .unwrap_err();
            assert_eq!(err.rpc_code(), "INVALID_INPUT");
        }

        let rule_low = repos
            .add_policy_rule_validated(
                " WORKSPACE ",
                Some(&ws_raw),
                "/usr/local/bin/cargo",
                vec!["  test  ".into(), "".into(), " --lib ".into()],
                "LOW",
                "   ",
            )
            .await
            .unwrap();
        assert_eq!(rule_low.scope, "workspace");
        assert_eq!(rule_low.workspace_root, ws_canon);
        assert_eq!(rule_low.program, "cargo");
        assert_eq!(
            rule_low.prefix_tokens,
            vec!["test".to_string(), "--lib".to_string()]
        );
        assert_eq!(rule_low.max_risk_class, "low");
        assert_eq!(rule_low.created_by, "user");

        let rule_upgraded = repos
            .add_policy_rule_validated(
                "workspace",
                Some(&ws_raw),
                "cargo",
                vec!["test".into(), "--lib".into()],
                "medium",
                "bob",
            )
            .await
            .unwrap();
        assert_eq!(rule_upgraded.id, rule_low.id);
        assert_eq!(rule_upgraded.max_risk_class, "medium");

        let rule_kept_medium = repos
            .add_policy_rule_validated(
                "workspace",
                Some(&ws_raw),
                "cargo",
                vec!["test".into(), "--lib".into()],
                "low",
                "carol",
            )
            .await
            .unwrap();
        assert_eq!(rule_kept_medium.id, rule_low.id);
        assert_eq!(rule_kept_medium.max_risk_class, "medium");

        let global_rule = repos
            .add_policy_rule_validated(
                "GLOBAL",
                Some(&ws_raw),
                "git",
                vec!["status".into()],
                "low",
                "  admin  ",
            )
            .await
            .unwrap();
        assert_eq!(global_rule.scope, "global");
        assert_eq!(global_rule.workspace_root, "");
        assert_eq!(global_rule.created_by, "admin");
    }

    #[tokio::test]
    async fn list_active_and_delete_policy_rules_enforce_scope_isolation_and_errors() {
        let (dir, repos) = test_repos().await;
        let ws_a = dir.path().join("ws-a");
        let ws_b = dir.path().join("ws-b");
        std::fs::create_dir_all(&ws_a).unwrap();
        std::fs::create_dir_all(&ws_b).unwrap();
        let ws_a_str = ws_a.to_string_lossy().into_owned();
        let ws_b_str = ws_b.to_string_lossy().into_owned();

        let r_global = repos
            .add_policy_rule_validated("global", None, "git", vec!["status".into()], "low", "ops")
            .await
            .unwrap();
        let r_ws_a = repos
            .add_policy_rule_validated(
                "workspace",
                Some(&ws_a_str),
                "cargo",
                vec!["check".into()],
                "low",
                "ops",
            )
            .await
            .unwrap();
        let r_ws_b = repos
            .add_policy_rule_validated(
                "workspace",
                Some(&ws_b_str),
                "cargo",
                vec!["fmt".into()],
                "medium",
                "ops",
            )
            .await
            .unwrap();

        let all = repos
            .list_policy_rules_normalized(None, None)
            .await
            .unwrap();
        assert_eq!(all.len(), 3);

        let globals = repos
            .list_policy_rules_normalized(Some("global".into()), None)
            .await
            .unwrap();
        assert_eq!(globals.len(), 1);
        assert_eq!(globals[0].id, r_global.id);

        let ws_a_only = repos
            .list_policy_rules_normalized(Some("workspace".into()), Some(ws_a_str.clone()))
            .await
            .unwrap();
        assert_eq!(ws_a_only.len(), 1);
        assert_eq!(ws_a_only[0].id, r_ws_a.id);

        let active_a = repos
            .list_active_policy_rules_for_workspace_normalized(&ws_a_str)
            .await
            .unwrap();
        let ids_a: Vec<&str> = active_a.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids_a.len(), 2);
        assert!(ids_a.contains(&r_global.id.as_str()));
        assert!(ids_a.contains(&r_ws_a.id.as_str()));
        assert!(!ids_a.contains(&r_ws_b.id.as_str()));

        let active_b = repos
            .list_active_policy_rules_for_workspace_normalized(&ws_b_str)
            .await
            .unwrap();
        let ids_b: Vec<&str> = active_b.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids_b.len(), 2);
        assert!(ids_b.contains(&r_global.id.as_str()));
        assert!(ids_b.contains(&r_ws_b.id.as_str()));
        assert!(!ids_b.contains(&r_ws_a.id.as_str()));

        let err = repos.delete_policy_rule_checked("   ").await.unwrap_err();
        assert_eq!(err.rpc_code(), "INVALID_INPUT");

        let err = repos
            .delete_policy_rule_checked("pr_missing")
            .await
            .unwrap_err();
        assert_eq!(err.rpc_code(), "NOT_FOUND");

        assert!(repos.delete_policy_rule_checked(&r_ws_a.id).await.unwrap());
        let active_a_after = repos
            .list_active_policy_rules_for_workspace_normalized(&ws_a_str)
            .await
            .unwrap();
        assert_eq!(active_a_after.len(), 1);
        assert_eq!(active_a_after[0].id, r_global.id);

        let err = repos
            .delete_policy_rule_checked(&r_ws_a.id)
            .await
            .unwrap_err();
        assert_eq!(err.rpc_code(), "NOT_FOUND");
    }

    #[tokio::test]
    async fn policy_rule_reads_use_wal_read_pool_without_writer_jobs() {
        let dir = tempfile::tempdir().expect("create tempdir");
        let db = Db::open(&dir.path().join("policy.db"))
            .await
            .expect("open file db");
        let repos = SqliteRepositories::new(db.clone(), Arc::new(NoopBus));
        let ws = dir.path().join("repo");
        std::fs::create_dir_all(&ws).unwrap();
        let ws_str = ws.to_string_lossy().to_string();

        repos
            .add_policy_rule_validated(
                "workspace",
                Some(&ws_str),
                "cargo",
                vec!["test".into()],
                "low",
                "tester",
            )
            .await
            .unwrap();
        repos
            .add_policy_rule_validated(
                "global",
                None,
                "git",
                vec!["status".into()],
                "low",
                "tester",
            )
            .await
            .unwrap();

        db.reset_read_count();
        db.reset_run_count();

        let listed = repos
            .list_policy_rules_normalized(Some("workspace".into()), Some(ws_str.clone()))
            .await
            .unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(db.read_count(), 1);
        assert_eq!(db.run_count(), 0);

        let active = repos
            .list_active_policy_rules_for_workspace_normalized(&ws_str)
            .await
            .unwrap();
        assert_eq!(active.len(), 2);
        assert_eq!(db.read_count(), 2);
        assert_eq!(db.run_count(), 0);
    }

    #[tokio::test]
    async fn policy_rule_reads_work_on_in_memory_db() {
        let db = Db::open_in_memory().await.unwrap();
        let repos = SqliteRepositories::new(db, Arc::new(NoopBus));
        repos
            .add_policy_rule_validated("global", None, "git", vec!["diff".into()], "low", "tester")
            .await
            .unwrap();
        let rules = repos
            .list_policy_rules_normalized(None, None)
            .await
            .unwrap();
        assert_eq!(rules.len(), 1);
        let active = repos
            .list_active_policy_rules_for_workspace_normalized("/tmp")
            .await
            .unwrap();
        assert_eq!(active.len(), 1);
    }
}
