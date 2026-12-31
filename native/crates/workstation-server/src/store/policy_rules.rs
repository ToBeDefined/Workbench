use super::Store;
use crate::types::*;
use rusqlite::{OptionalExtension, Row, params};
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

fn policy_rule_from_row(r: &Row) -> rusqlite::Result<PolicyRuleRecord> {
    let tokens_json: String = r.get(4)?;
    Ok(PolicyRuleRecord {
        id: r.get(0)?,
        scope: r.get(1)?,
        workspace_root: r.get(2)?,
        program: r.get(3)?,
        prefix_tokens: serde_json::from_str(&tokens_json).unwrap_or_default(),
        max_risk_class: r.get(5)?,
        created_at: r.get(6)?,
        created_by: r.get(7)?,
    })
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
                let mut sql = "SELECT id, scope, workspace_root, program, prefix_tokens_json, max_risk_class, created_at, created_by FROM policy_rules".to_string();
                let mut conds: Vec<&str> = Vec::new();
                let mut binds: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
                if let Some(sc) = scope_f {
                    conds.push("scope = ?");
                    binds.push(Box::new(sc));
                }
                if let Some(ws) = ws_f {
                    conds.push("(scope = 'global' OR workspace_root = ?)");
                    binds.push(Box::new(ws));
                }
                if !conds.is_empty() {
                    sql.push_str(" WHERE ");
                    sql.push_str(&conds.join(" AND "));
                }
                sql.push_str(" ORDER BY created_at DESC, id DESC LIMIT 500");
                let refs: Vec<&dyn rusqlite::ToSql> = binds.iter().map(|b| b.as_ref()).collect();
                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt.query_map(refs.as_slice(), policy_rule_from_row)?;
                let mut out = Vec::new();
                for r in rows {
                    out.push(r?);
                }
                Ok(out)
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
                let mut stmt = conn.prepare(
                    "SELECT id, scope, workspace_root, program, prefix_tokens_json, max_risk_class, created_at, created_by \
                     FROM policy_rules \
                     WHERE scope = 'global' OR (scope = 'workspace' AND workspace_root = ?1) \
                     ORDER BY created_at DESC, id DESC LIMIT 500",
                )?;
                let rows = stmt.query_map(params![ws], policy_rule_from_row)?;
                let mut out = Vec::new();
                for r in rows {
                    out.push(r?);
                }
                Ok(out)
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
        let prog_trimmed = program.trim();
        if prog_trimmed.is_empty() {
            return Err(RpcError::invalid("program must not be empty"));
        }
        let prog_norm = workstation_cmd_guard::normalize_program_name(prog_trimmed).to_string();
        if prog_norm.is_empty() {
            return Err(RpcError::invalid("program must not be empty"));
        }
        let risk_norm = max_risk_class.trim().to_ascii_lowercase();
        if !matches!(risk_norm.as_str(), "low" | "medium") {
            return Err(RpcError::invalid(
                "maxRiskClass must be 'low' or 'medium' (high/critical cannot be allowlisted)",
            ));
        }
        let tokens_clean: Vec<String> = prefix_tokens
            .into_iter()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        let tokens_json = serde_json::to_string(&tokens_clean).unwrap_or_else(|_| "[]".into());
        let creator = if created_by.trim().is_empty() {
            "user".to_string()
        } else {
            truncate_chars(created_by.trim(), 128)
        };

        self.db
            .run(move |conn| -> anyhow::Result<PolicyRuleRecord> {
                let existing: Option<PolicyRuleRecord> = conn
                    .query_row(
                        "SELECT id, scope, workspace_root, program, prefix_tokens_json, max_risk_class, created_at, created_by \
                         FROM policy_rules \
                         WHERE scope = ?1 AND workspace_root = ?2 AND program = ?3 AND prefix_tokens_json = ?4 \
                         LIMIT 1",
                        params![scope_norm, ws_norm, prog_norm, tokens_json],
                        policy_rule_from_row,
                    )
                    .optional()?;
                if let Some(mut ex) = existing {
                    if ex.max_risk_class != risk_norm && risk_norm == "medium" {
                        conn.execute(
                            "UPDATE policy_rules SET max_risk_class = ?1 WHERE id = ?2",
                            params![risk_norm, ex.id],
                        )?;
                        ex.max_risk_class = risk_norm;
                    }
                    return Ok(ex);
                }

                let id = new_id("pr");
                let now = now_ms();
                conn.execute(
                    "INSERT INTO policy_rules(id, scope, workspace_root, program, prefix_tokens_json, max_risk_class, created_at, created_by) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![
                        id,
                        scope_norm,
                        ws_norm,
                        prog_norm,
                        tokens_json,
                        risk_norm,
                        now,
                        creator
                    ],
                )?;
                Ok(PolicyRuleRecord {
                    id,
                    scope: scope_norm,
                    workspace_root: ws_norm,
                    program: prog_norm,
                    prefix_tokens: tokens_clean,
                    max_risk_class: risk_norm,
                    created_at: now,
                    created_by: creator,
                })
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
                Ok(conn.execute("DELETE FROM policy_rules WHERE id = ?1", params![rid])?)
            })
            .await
            .map_err(RpcError::internal)?;
        if changed == 0 {
            return Err(RpcError::not_found("policy rule not found"));
        }
        Ok(true)
    }
}
