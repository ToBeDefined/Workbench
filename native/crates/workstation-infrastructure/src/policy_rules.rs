use rusqlite::{Connection, OptionalExtension, Row, params};
use workstation_protocol::PolicyRuleRecord;

pub fn policy_rule_from_row(r: &Row) -> rusqlite::Result<PolicyRuleRecord> {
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

pub fn list_policy_rules_conn(
    conn: &Connection,
    scope: Option<&str>,
    workspace_root: Option<&str>,
) -> rusqlite::Result<Vec<PolicyRuleRecord>> {
    let mut sql = "SELECT id, scope, workspace_root, program, prefix_tokens_json, max_risk_class, created_at, created_by FROM policy_rules".to_string();
    let mut conds: Vec<&str> = Vec::new();
    let mut binds: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
    if let Some(sc) = scope {
        conds.push("scope = ?");
        binds.push(Box::new(sc.to_string()));
    }
    if let Some(ws) = workspace_root {
        conds.push("(scope = 'global' OR workspace_root = ?)");
        binds.push(Box::new(ws.to_string()));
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
}

pub fn list_active_policy_rules_for_workspace_conn(
    conn: &Connection,
    workspace_root: &str,
) -> rusqlite::Result<Vec<PolicyRuleRecord>> {
    let mut stmt = conn.prepare(
        "SELECT id, scope, workspace_root, program, prefix_tokens_json, max_risk_class, created_at, created_by \
         FROM policy_rules \
         WHERE scope = 'global' OR (scope = 'workspace' AND workspace_root = ?1) \
         ORDER BY created_at DESC, id DESC LIMIT 500",
    )?;
    let rows = stmt.query_map(params![workspace_root], policy_rule_from_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
pub fn upsert_policy_rule_conn(
    conn: &Connection,
    id: &str,
    scope: &str,
    workspace_root: &str,
    program: &str,
    prefix_tokens: &[String],
    max_risk_class: &str,
    now_ms: i64,
    created_by: &str,
) -> rusqlite::Result<PolicyRuleRecord> {
    let tokens_json = serde_json::to_string(prefix_tokens).unwrap_or_else(|_| "[]".into());
    let existing: Option<PolicyRuleRecord> = conn
        .query_row(
            "SELECT id, scope, workspace_root, program, prefix_tokens_json, max_risk_class, created_at, created_by \
             FROM policy_rules \
             WHERE scope = ?1 AND workspace_root = ?2 AND program = ?3 AND prefix_tokens_json = ?4 \
             LIMIT 1",
            params![scope, workspace_root, program, tokens_json],
            policy_rule_from_row,
        )
        .optional()?;
    if let Some(mut ex) = existing {
        if ex.max_risk_class != max_risk_class && max_risk_class == "medium" {
            conn.execute(
                "UPDATE policy_rules SET max_risk_class = ?1 WHERE id = ?2",
                params![max_risk_class, ex.id],
            )?;
            ex.max_risk_class = max_risk_class.to_string();
        }
        return Ok(ex);
    }

    conn.execute(
        "INSERT INTO policy_rules(id, scope, workspace_root, program, prefix_tokens_json, max_risk_class, created_at, created_by) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            id,
            scope,
            workspace_root,
            program,
            tokens_json,
            max_risk_class,
            now_ms,
            created_by
        ],
    )?;
    Ok(PolicyRuleRecord {
        id: id.to_string(),
        scope: scope.to_string(),
        workspace_root: workspace_root.to_string(),
        program: program.to_string(),
        prefix_tokens: prefix_tokens.to_vec(),
        max_risk_class: max_risk_class.to_string(),
        created_at: now_ms,
        created_by: created_by.to_string(),
    })
}

pub fn delete_policy_rule_conn(conn: &Connection, id: &str) -> rusqlite::Result<usize> {
    conn.execute("DELETE FROM policy_rules WHERE id = ?1", params![id])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    #[tokio::test]
    async fn policy_rules_crud_and_dedup_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("rules.db")).await.unwrap();
        db.run(|conn| {
            let r1 = upsert_policy_rule_conn(
                conn,
                "pr_1",
                "workspace",
                "/repo",
                "cargo",
                &["test".into()],
                "low",
                1000,
                "user",
            )?;
            assert_eq!(r1.max_risk_class, "low");

            // Duplicate with medium upgrades existing rule rather than inserting a second row
            let r2 = upsert_policy_rule_conn(
                conn,
                "pr_2",
                "workspace",
                "/repo",
                "cargo",
                &["test".into()],
                "medium",
                2000,
                "user",
            )?;
            assert_eq!(r2.id, "pr_1");
            assert_eq!(r2.max_risk_class, "medium");

            let active = list_active_policy_rules_for_workspace_conn(conn, "/repo")?;
            assert_eq!(active.len(), 1);

            let listed = list_policy_rules_conn(conn, Some("workspace"), Some("/repo"))?;
            assert_eq!(listed.len(), 1);

            assert_eq!(delete_policy_rule_conn(conn, "pr_1")?, 1);
            assert!(list_active_policy_rules_for_workspace_conn(conn, "/repo")?.is_empty());
            Ok(())
        })
        .await
        .unwrap();
    }
}
