use super::{Store, infra_policy_rules};
use crate::types::*;
use std::path::PathBuf;

pub(crate) fn canonical_workspace_root(raw: &str) -> String {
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
    pub(crate) async fn list_policy_rules(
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

    pub(crate) async fn list_active_policy_rules_for_workspace(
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

    pub(crate) async fn add_policy_rule(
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
            workstation_application::policy::validate_policy_rule_spec(program, &prefix_tokens)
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

    pub(crate) async fn delete_policy_rule(&self, id: &str) -> RpcResult<bool> {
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
