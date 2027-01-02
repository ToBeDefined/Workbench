use super::SqliteLeaseRepo;
use crate::outbox::now_ms;
use crate::util::map_repo_anyhow;
use rusqlite::{OptionalExtension, params};
use workstation_application::BoxFuture;

impl SqliteLeaseRepo {
    pub(super) fn acquire_writer_lease_impl(
        &self,
        scope: &str,
        task_id: &str,
        ttl_ms: i64,
    ) -> BoxFuture<'_, Option<String>> {
        let db = self.db.clone();
        let sc = scope.to_string();
        let tid = task_id.to_string();
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<Option<String>> {
            let tx = conn.transaction()?;
            let now = now_ms();
            tx.execute(
                "DELETE FROM writer_leases WHERE scope=? AND expires_at < ?",
                params![sc, now],
            )?;
            let h: Option<String> = tx
                .query_row(
                    "SELECT holder_task_id FROM writer_leases WHERE scope=?",
                    params![sc],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(h) = h {
                tx.commit()?;
                return Ok(Some(h));
            }
            tx.execute(
                "INSERT INTO writer_leases(scope,holder_task_id,created_at,expires_at) VALUES (?,?,?,?)",
                params![sc, tid, now, now + ttl_ms],
            )?;
            tx.commit()?;
            Ok(None)
        })
        .await
        .map_err(map_repo_anyhow)
        })
    }

    pub(super) fn release_writer_lease_impl(
        &self,
        scope: &str,
        task_id: &str,
    ) -> BoxFuture<'_, ()> {
        let db = self.db.clone();
        let sc = scope.to_string();
        let tid = task_id.to_string();
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<()> {
                conn.execute(
                    "DELETE FROM writer_leases WHERE scope=? AND holder_task_id=?",
                    params![sc, tid],
                )?;
                Ok(())
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    pub(super) fn renew_workspace_lease_impl(
        &self,
        scope: &str,
        holder: &str,
        task_id: &str,
        pool_slot_id: Option<String>,
        expires_at: i64,
    ) -> BoxFuture<'_, ()> {
        let db = self.db.clone();
        let sc = scope.to_string();
        let h = holder.to_string();
        let tid = task_id.to_string();
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<()> {
                conn.execute(
                    "UPDATE writer_leases SET expires_at=?1 WHERE scope=?2 AND holder_task_id=?3",
                    params![expires_at, sc, h],
                )?;
                conn.execute(
                    "UPDATE writer_leases SET expires_at=?1 WHERE scope=?2 AND holder_task_id=?3",
                    params![expires_at, sc, tid],
                )?;
                if let Some(s) = pool_slot_id {
                    conn.execute(
                        "UPDATE pool_slots SET lease_expires_at=? WHERE id=? AND holder_task_id=?",
                        params![expires_at, s, h],
                    )?;
                }
                Ok(())
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }
}
