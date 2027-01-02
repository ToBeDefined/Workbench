use super::{SqliteLeaseRepo, pool_from_row};
use crate::outbox::now_ms;
use crate::util::{map_repo_anyhow, sha256_hex};
use rusqlite::{OptionalExtension, params};
use workstation_application::BoxFuture;
use workstation_protocol::{PoolSlot, PoolSlotReleaseCheck};

impl SqliteLeaseRepo {
    pub(super) fn import_pool_slots_impl(
        &self,
        paths: Vec<String>,
        labels: Vec<String>,
        reset_cmd: Option<String>,
    ) -> BoxFuture<'_, Vec<PoolSlot>> {
        let db = self.db.clone();
        let reset_cmd = reset_cmd
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<Vec<PoolSlot>> {
            let tx = conn.transaction()?;
            for (i, p) in paths.iter().enumerate() {
                if p.trim().is_empty() {
                    continue;
                }
                let label = labels
                    .get(i)
                    .cloned()
                    .unwrap_or_else(|| format!("slot-{}", i + 1));
                let id = format!("slot_{}", &sha256_hex(p.as_bytes())[..10]);
                tx.execute(
                    "INSERT INTO pool_slots(id,root_path,label,state,project_mode,reset_cmd) VALUES (?,?,?, 'idle', 'directory-pool', ?) ON CONFLICT(root_path) DO UPDATE SET label=excluded.label, reset_cmd=COALESCE(excluded.reset_cmd, pool_slots.reset_cmd)",
                    params![id, p, label, reset_cmd],
                )?;
            }
            let mut out = Vec::new();
            {
                let mut stmt = tx.prepare(
                    "SELECT id,root_path,label,state,holder_task_id,lease_expires_at,project_mode FROM pool_slots ORDER BY root_path ASC LIMIT 500",
                )?;
                let rows = stmt.query_map([], pool_from_row)?;
                for r in rows {
                    out.push(r?);
                }
            }
            tx.commit()?;
            Ok(out)
        })
        .await
        .map_err(map_repo_anyhow)
        })
    }

    pub(super) fn list_pool_slots_impl(&self) -> BoxFuture<'_, Vec<PoolSlot>> {
        let db = self.db.clone();
        Box::pin(async move {
            db.read(move |conn| -> anyhow::Result<Vec<PoolSlot>> {
            let mut stmt = conn.prepare(
                "SELECT id,root_path,label,state,holder_task_id,lease_expires_at,project_mode FROM pool_slots ORDER BY root_path ASC LIMIT 500",
            )?;
            let rows = stmt.query_map([], pool_from_row)?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        })
        .await
        .map_err(map_repo_anyhow)
        })
    }

    pub(super) fn list_registered_workspace_roots_impl(&self) -> BoxFuture<'_, Vec<String>> {
        let db = self.db.clone();
        Box::pin(async move {
            db.read(move |conn| -> anyhow::Result<Vec<String>> {
            let mut stmt = conn.prepare(
                "SELECT DISTINCT root_path FROM pool_slots WHERE root_path IS NOT NULL AND TRIM(root_path) != ''",
            )?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            let mut out = Vec::new();
            for r in rows {
                if let Ok(p) = r
                    && !p.trim().is_empty()
                {
                    out.push(p);
                }
            }
            Ok(out)
        })
        .await
        .map_err(map_repo_anyhow)
        })
    }

    pub(super) fn acquire_pool_slot_impl(
        &self,
        task_id: &str,
        preferred_id: Option<String>,
        ttl_ms: i64,
    ) -> BoxFuture<'_, PoolSlot> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<PoolSlot> {
            let tx = conn.transaction()?;
            let now = now_ms();
            let exp = now + ttl_ms;
            let found: Option<PoolSlot> = if let Some(pid) = preferred_id {
                tx.query_row(
                    "SELECT id,root_path,label,state,holder_task_id,lease_expires_at,project_mode FROM pool_slots WHERE id=?1 AND (state='idle' OR lease_expires_at < ?2) LIMIT 1",
                    params![pid, now],
                    pool_from_row,
                )
                .optional()?
            } else {
                tx.query_row(
                    "SELECT id,root_path,label,state,holder_task_id,lease_expires_at,project_mode FROM pool_slots WHERE state='idle' OR lease_expires_at < ?1 ORDER BY rowid ASC LIMIT 1",
                    params![now],
                    pool_from_row,
                )
                .optional()?
            };
            let Some(s) = found else {
                return Err(anyhow::anyhow!(
                    "POOL_EXHAUSTED:目录池无空闲槽位或指定槽位已被占用"
                ));
            };
            tx.execute(
                "UPDATE pool_slots SET state='leased', holder_task_id=?, lease_expires_at=? WHERE id=?",
                params![tid, exp, s.id],
            )?;
            tx.execute(
                "INSERT INTO writer_leases(scope,holder_task_id,created_at,expires_at) VALUES (?,?,?,?) ON CONFLICT(scope) DO UPDATE SET holder_task_id=excluded.holder_task_id, expires_at=excluded.expires_at",
                params![format!("slot:{}", s.id), tid, now, exp],
            )?;
            tx.execute(
                "UPDATE tasks SET pool_slot_id=?, effective_cwd=?, updated_at=? WHERE id=?",
                params![s.id, s.root_path, now, tid],
            )?;
            tx.commit()?;
            Ok(PoolSlot {
                state: "leased".into(),
                holder_task_id: Some(tid),
                lease_expires_at: Some(exp),
                ..s
            })
        })
        .await
        .map_err(map_repo_anyhow)
        })
    }

    pub(super) fn begin_release_pool_slot_impl(
        &self,
        slot_id: &str,
        task_id: &str,
    ) -> BoxFuture<'_, PoolSlotReleaseCheck> {
        let db = self.db.clone();
        let sid_inner = slot_id.to_string();
        let tid = task_id.to_string();
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<PoolSlotReleaseCheck> {
            let tx = conn.transaction()?;
            let row: Option<(String, Option<String>, String, Option<String>)> = tx
                .query_row(
                    "SELECT state, holder_task_id, root_path, reset_cmd FROM pool_slots WHERE id=?",
                    params![sid_inner],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let Some((state, holder, root_path, reset_cmd)) = row else {
                return Ok(PoolSlotReleaseCheck::NotFound);
            };
            if state != "leased" {
                return Ok(PoolSlotReleaseCheck::NotLeased);
            }
            match holder.as_deref() {
                Some(h) if !tid.is_empty() && h == tid => {}
                Some(_) => return Ok(PoolSlotReleaseCheck::WrongHolder),
                None => return Ok(PoolSlotReleaseCheck::NotLeased),
            }
            let updated = tx.execute(
                "UPDATE pool_slots SET state='releasing', holder_task_id=NULL, lease_expires_at=NULL WHERE id=? AND state='leased' AND holder_task_id=?",
                params![sid_inner, tid],
            )?;
            if updated == 0 {
                return Ok(PoolSlotReleaseCheck::NotLeased);
            }
            tx.execute(
                "DELETE FROM writer_leases WHERE scope=? AND holder_task_id=?",
                params![format!("slot:{}", sid_inner), tid],
            )?;
            tx.commit()?;
            Ok(PoolSlotReleaseCheck::Transitioned {
                root_path,
                reset_cmd,
            })
        })
        .await
        .map_err(map_repo_anyhow)
        })
    }

    pub(super) fn finish_release_pool_slot_impl(
        &self,
        slot_id: &str,
        final_state: &str,
    ) -> BoxFuture<'_, ()> {
        let db = self.db.clone();
        let sid = slot_id.to_string();
        let st = final_state.to_string();
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<()> {
                conn.execute(
                    "UPDATE pool_slots SET state=? WHERE id=? AND state='releasing'",
                    params![st, sid],
                )?;
                Ok(())
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }
}
