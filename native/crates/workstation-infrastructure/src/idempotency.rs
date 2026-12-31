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
