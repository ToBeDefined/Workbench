use super::{Store, infra_policy_rules};
use crate::types::*;
use std::path::PathBuf;

pub fn canonical_workspace_root(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let canon = std::fs::canonicalize(trimmed).unwrap_or_else(|_| PathBuf::from(trimmed));
    let s = canon.to_string_lossy().into_owned();
    if s.len() > 1 {
        s.trim_end_matches('/').to_string()
    } else {
        s
    }
}

impl Store {
    pub async fn list_policy_rules(
        &self,
        scope: Option<String>,
        workspace_root: Option<String>,
    ) -> RpcResult<Vec<PolicyRuleRecord>> {
        let scope_f = scope
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let ws_f = workspace_root
            .map(|s| canonical_workspace_root(&s))
            .filter(|s| !s.is_empty());
        self.db
            .run(move |conn| -> anyhow::Result<Vec<PolicyRuleRecord>> {
                Ok(infra_policy_rules::list_policy_rules_conn(
                    conn,
                    scope_f.as_deref(),
                    ws_f.as_deref(),
                )?)
            })
            .await
            .map_err(RpcError::internal)
    }

    pub async fn list_active_policy_rules_for_workspace(
        &self,
        workspace_root: &str,
    ) -> Vec<PolicyRuleRecord> {
        let ws = canonical_workspace_root(workspace_root);
        self.db
            .run(move |conn| -> anyhow::Result<Vec<PolicyRuleRecord>> {
                Ok(infra_policy_rules::list_active_policy_rules_for_workspace_conn(conn, &ws)?)
            })
            .await
            .unwrap_or_default()
    }

    pub async fn add_policy_rule(
        &self,
        scope: &str,
        workspace_root: Option<&str>,
        program: &str,
        prefix_tokens: Vec<String>,
        max_risk_class: &str,
        created_by: &str,
    ) -> RpcResult<PolicyRuleRecord> {
        let scope_norm = scope.trim().to_ascii_lowercase();
        if !matches!(scope_norm.as_str(), "workspace" | "global") {
            return Err(RpcError::invalid("scope must be 'workspace' or 'global'"));
        }
        let ws_norm = if scope_norm == "workspace" {
            let ws = workspace_root
                .map(canonical_workspace_root)
                .unwrap_or_default();
            if ws.is_empty() {
                return Err(RpcError::invalid(
                    "workspaceRoot is required for workspace-scoped policy rules",
                ));
            }
            ws
        } else {
            String::new()
        };
        let (prog_norm, tokens_clean) =
            crate::policy::validate_policy_rule_spec(program, &prefix_tokens)
                .map_err(RpcError::invalid)?;
        let risk_norm = max_risk_class.trim().to_ascii_lowercase();
        if !matches!(risk_norm.as_str(), "low" | "medium") {
            return Err(RpcError::invalid(
                "maxRiskClass must be 'low' or 'medium' (high/critical cannot be allowlisted)",
            ));
        }
        let creator = if created_by.trim().is_empty() {
            "user".to_string()
        } else {
            truncate_chars(created_by.trim(), 128)
        };

        self.db
            .run(move |conn| -> anyhow::Result<PolicyRuleRecord> {
                let id = new_id("pr");
                let now = now_ms();
                Ok(infra_policy_rules::upsert_policy_rule_conn(
                    conn,
                    &id,
                    &scope_norm,
                    &ws_norm,
                    &prog_norm,
                    &tokens_clean,
                    &risk_norm,
                    now,
                    &creator,
                )?)
            })
            .await
            .map_err(RpcError::internal)
    }

    pub async fn delete_policy_rule(&self, id: &str) -> RpcResult<bool> {
        let rid = id.trim().to_string();
        if rid.is_empty() {
            return Err(RpcError::invalid("policy rule id required"));
        }
        let changed = self
            .db
            .run(move |conn| -> anyhow::Result<usize> {
                Ok(infra_policy_rules::delete_policy_rule_conn(conn, &rid)?)
            })
            .await
            .map_err(RpcError::internal)?;
        if changed == 0 {
            return Err(RpcError::not_found("policy rule not found"));
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::test_store;

    #[test]
    fn canonical_workspace_root_trims_slashes_and_canonicalizes_existing_dir() {
        assert_eq!(canonical_workspace_root(""), "");
        assert_eq!(canonical_workspace_root("   \t\n  "), "");
        assert_eq!(canonical_workspace_root("/"), "/");
        assert_eq!(
            canonical_workspace_root("  /nonexistent/workstation-dir///  "),
            "/nonexistent/workstation-dir"
        );

        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("repo");
        std::fs::create_dir_all(&nested).unwrap();
        let expected = std::fs::canonicalize(&nested)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let raw_with_slashes = format!("  {}///  ", nested.display());
        assert_eq!(canonical_workspace_root(&raw_with_slashes), expected);
    }

    #[tokio::test]
    async fn add_policy_rule_validates_scope_workspace_program_risk_and_dedup_upgrade() {
        let (dir, store) = test_store().await;
        let ws_path = dir.path().join("ws-a");
        std::fs::create_dir_all(&ws_path).unwrap();
        let ws_raw = format!(" {}/// ", ws_path.display());
        let ws_canon = canonical_workspace_root(&ws_raw);

        // Invalid scope
        let err = store
            .add_policy_rule(
                "project",
                Some(&ws_raw),
                "cargo",
                vec!["test".into()],
                "low",
                "alice",
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, "INVALID_INPUT");

        // Workspace scope requires non-empty workspaceRoot
        let err = store
            .add_policy_rule(
                "workspace",
                None,
                "cargo",
                vec!["test".into()],
                "low",
                "alice",
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, "INVALID_INPUT");

        let err = store
            .add_policy_rule(
                "workspace",
                Some("   "),
                "cargo",
                vec!["test".into()],
                "low",
                "alice",
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, "INVALID_INPUT");

        // Empty or whitespace-containing program rejected
        let err = store
            .add_policy_rule("workspace", Some(&ws_raw), "   ", vec![], "low", "alice")
            .await
            .unwrap_err();
        assert_eq!(err.code, "INVALID_INPUT");

        let err = store
            .add_policy_rule(
                "workspace",
                Some(&ws_raw),
                "cargo test",
                vec![],
                "low",
                "alice",
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, "INVALID_INPUT");

        // High and critical risk classes cannot be allowlisted
        for bad_risk in ["high", "HIGH", "critical", "CRITICAL", "unknown"] {
            let err = store
                .add_policy_rule(
                    "workspace",
                    Some(&ws_raw),
                    "cargo",
                    vec!["test".into()],
                    bad_risk,
                    "alice",
                )
                .await
                .unwrap_err();
            assert_eq!(err.code, "INVALID_INPUT");
        }

        // Program normalization via workstation_cmd_guard::normalize_program_name & default creator
        let rule_low = store
            .add_policy_rule(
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

        // Deduplication one-way upgrade: low -> medium keeps same rule id
        let rule_upgraded = store
            .add_policy_rule(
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

        // Non-downgrade: medium -> low keeps medium and same rule id
        let rule_kept_medium = store
            .add_policy_rule(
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

        // Global scope clears workspace_root
        let global_rule = store
            .add_policy_rule(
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
        let (dir, store) = test_store().await;
        let ws_a = dir.path().join("ws-a");
        let ws_b = dir.path().join("ws-b");
        std::fs::create_dir_all(&ws_a).unwrap();
        std::fs::create_dir_all(&ws_b).unwrap();
        let ws_a_str = ws_a.to_string_lossy().into_owned();
        let ws_b_str = ws_b.to_string_lossy().into_owned();

        let r_global = store
            .add_policy_rule("global", None, "git", vec!["status".into()], "low", "ops")
            .await
            .unwrap();
        let r_ws_a = store
            .add_policy_rule(
                "workspace",
                Some(&ws_a_str),
                "cargo",
                vec!["check".into()],
                "low",
                "ops",
            )
            .await
            .unwrap();
        let r_ws_b = store
            .add_policy_rule(
                "workspace",
                Some(&ws_b_str),
                "cargo",
                vec!["fmt".into()],
                "medium",
                "ops",
            )
            .await
            .unwrap();

        // List all rules
        let all = store.list_policy_rules(None, None).await.unwrap();
        assert_eq!(all.len(), 3);

        // Scope filter: global only
        let globals = store
            .list_policy_rules(Some("global".into()), None)
            .await
            .unwrap();
        assert_eq!(globals.len(), 1);
        assert_eq!(globals[0].id, r_global.id);

        // Scope + workspace filter: workspace A only
        let ws_a_only = store
            .list_policy_rules(Some("workspace".into()), Some(ws_a_str.clone()))
            .await
            .unwrap();
        assert_eq!(ws_a_only.len(), 1);
        assert_eq!(ws_a_only[0].id, r_ws_a.id);

        // Active rules for workspace A include global + ws_a, never ws_b
        let active_a = store
            .list_active_policy_rules_for_workspace(&ws_a_str)
            .await;
        let ids_a: Vec<&str> = active_a.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids_a.len(), 2);
        assert!(ids_a.contains(&r_global.id.as_str()));
        assert!(ids_a.contains(&r_ws_a.id.as_str()));
        assert!(!ids_a.contains(&r_ws_b.id.as_str()));

        // Active rules for workspace B include global + ws_b, never ws_a
        let active_b = store
            .list_active_policy_rules_for_workspace(&ws_b_str)
            .await;
        let ids_b: Vec<&str> = active_b.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids_b.len(), 2);
        assert!(ids_b.contains(&r_global.id.as_str()));
        assert!(ids_b.contains(&r_ws_b.id.as_str()));
        assert!(!ids_b.contains(&r_ws_a.id.as_str()));

        // delete_policy_rule: empty ID -> INVALID_INPUT
        let err = store.delete_policy_rule("   ").await.unwrap_err();
        assert_eq!(err.code, "INVALID_INPUT");

        // delete_policy_rule: nonexistent ID -> NOT_FOUND
        let err = store.delete_policy_rule("pr_missing").await.unwrap_err();
        assert_eq!(err.code, "NOT_FOUND");

        // delete_policy_rule: deletes existing row
        assert!(store.delete_policy_rule(&r_ws_a.id).await.unwrap());
        let active_a_after = store
            .list_active_policy_rules_for_workspace(&ws_a_str)
            .await;
        assert_eq!(active_a_after.len(), 1);
        assert_eq!(active_a_after[0].id, r_global.id);

        // Deleting again -> NOT_FOUND
        let err = store.delete_policy_rule(&r_ws_a.id).await.unwrap_err();
        assert_eq!(err.code, "NOT_FOUND");
    }
}
