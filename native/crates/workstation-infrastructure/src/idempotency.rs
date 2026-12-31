use crate::db::Db;
use rusqlite::{Connection, params};
use std::sync::Arc;
use workstation_application::{BoxFuture, IdempotencyRepository};

pub const IDEMPOTENCY_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1000;

pub fn prune_expired_idempotency_conn(conn: &Connection, cutoff_ms: i64) -> rusqlite::Result<u64> {
    let n = conn.execute(
        "DELETE FROM workflow_idempotency WHERE created_at < ?1",
        params![cutoff_ms],
    )?;
    Ok(n as u64)
}

pub struct SqliteIdempotencyRepo {
    pub db: Db,
}

impl SqliteIdempotencyRepo {
    pub fn new(db: Db) -> Arc<Self> {
        Arc::new(Self { db })
    }
}

impl IdempotencyRepository for SqliteIdempotencyRepo {
    fn prune_expired(&self, cutoff_ms: i64) -> BoxFuture<'_, u64> {
        let db = self.db.clone();
        Box::pin(async move {
            db.run(move |conn| {
                prune_expired_idempotency_conn(conn, cutoff_ms).map_err(anyhow::Error::from)
            })
            .await
            .map_err(crate::uow::map_uow_anyhow)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed_idempotency_rows(conn: &Connection, cutoff_ms: i64) {
        let rows = [
            (
                "scope",
                "task-1",
                "expired",
                r#"{"k":"expired"}"#,
                cutoff_ms - 1,
            ),
            (
                "scope",
                "task-1",
                "boundary",
                r#"{"k":"boundary"}"#,
                cutoff_ms,
            ),
            (
                "scope",
                "task-1",
                "fresh",
                r#"{"k":"fresh"}"#,
                cutoff_ms + 1,
            ),
        ];
        for (scope, task_id, key, resp, created_at) in rows {
            conn.execute(
                "INSERT INTO workflow_idempotency(scope, task_id, idem_key, first_response_json, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![scope, task_id, key, resp, created_at],
            )
            .expect("insert idempotency row");
        }
    }

    fn remaining_keys(conn: &Connection) -> Vec<String> {
        let mut stmt = conn
            .prepare("SELECT idem_key FROM workflow_idempotency ORDER BY created_at ASC")
            .expect("prepare");
        stmt.query_map([], |r| r.get::<_, String>(0))
            .expect("query")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect")
    }

    #[tokio::test]
    async fn prune_expired_idempotency_conn_respects_boundary_timestamp() {
        let db = Db::open_in_memory().await.expect("open in-memory db");
        let cutoff = 1_700_000_000_000_i64;
        db.run(move |conn| {
            seed_idempotency_rows(conn, cutoff);
            let deleted = prune_expired_idempotency_conn(conn, cutoff)?;
            assert_eq!(deleted, 1);
            assert_eq!(
                remaining_keys(conn),
                vec!["boundary".to_string(), "fresh".to_string()]
            );

            // Second prune with same cutoff deletes nothing.
            assert_eq!(prune_expired_idempotency_conn(conn, cutoff)?, 0);
            // Advancing cutoff by 1 removes the exact-boundary row.
            assert_eq!(prune_expired_idempotency_conn(conn, cutoff + 1)?, 1);
            assert_eq!(remaining_keys(conn), vec!["fresh".to_string()]);
            Ok(())
        })
        .await
        .expect("prune conn test");
        db.close().await;
    }

    #[tokio::test]
    async fn sqlite_idempotency_repo_prune_expired_prunes_via_db_worker() {
        let db = Db::open_in_memory().await.expect("open in-memory db");
        let cutoff = 50_000_i64;
        db.run(move |conn| {
            seed_idempotency_rows(conn, cutoff);
            Ok(())
        })
        .await
        .expect("seed rows");

        let repo = SqliteIdempotencyRepo::new(db.clone());
        let deleted = repo.prune_expired(cutoff).await.expect("prune_expired");
        assert_eq!(deleted, 1);

        let keys = db
            .read(|conn| Ok(remaining_keys(conn)))
            .await
            .expect("read remaining keys");
        assert_eq!(keys, vec!["boundary".to_string(), "fresh".to_string()]);
        db.close().await;
    }
}
