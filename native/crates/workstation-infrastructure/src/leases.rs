use crate::db::Db;
use crate::outbox::now_ms;
use crate::util::{map_repo_anyhow, sha256_hex};
use rusqlite::{OptionalExtension, Row, params};
use std::sync::Arc;
use workstation_application::{BoxFuture, LeaseRepository};
use workstation_protocol::{DeviceLease, PoolSlot, PoolSlotReleaseCheck};

pub fn pool_from_row(r: &Row) -> rusqlite::Result<PoolSlot> {
    Ok(PoolSlot {
        id: r.get(0)?,
        root_path: r.get(1)?,
        label: r.get(2)?,
        state: r.get(3)?,
        holder_task_id: r.get(4)?,
        lease_expires_at: r.get(5)?,
        project_mode: r.get(6)?,
    })
}

pub fn dev_from_row(r: &Row) -> rusqlite::Result<DeviceLease> {
    Ok(DeviceLease {
        device_id: r.get(0)?,
        platform: r.get(1)?,
        name: r.get(2)?,
        state: r.get(3)?,
        holder_task_id: r.get(4)?,
        lease_expires_at: r.get(5)?,
    })
}

pub struct SqliteLeaseRepo {
    pub db: Db,
}

impl SqliteLeaseRepo {
    pub fn new(db: Db) -> Arc<Self> {
        Arc::new(Self { db })
    }
}

impl LeaseRepository for SqliteLeaseRepo {
    fn import_pool_slots(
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

    fn list_pool_slots(&self) -> BoxFuture<'_, Vec<PoolSlot>> {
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

    fn list_registered_workspace_roots(&self) -> BoxFuture<'_, Vec<String>> {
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

    fn acquire_pool_slot(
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

    fn begin_release_pool_slot(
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

    fn finish_release_pool_slot(&self, slot_id: &str, final_state: &str) -> BoxFuture<'_, ()> {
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

    fn acquire_writer_lease(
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

    fn release_writer_lease(&self, scope: &str, task_id: &str) -> BoxFuture<'_, ()> {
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

    fn renew_workspace_lease(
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

    fn upsert_devices(&self, devices: Vec<DeviceLease>) -> BoxFuture<'_, Vec<DeviceLease>> {
        let db = self.db.clone();
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<Vec<DeviceLease>> {
                let tx = conn.transaction()?;
                for d in &devices {
                    tx.execute(
                        "INSERT INTO device_leases(device_id,platform,name,state) VALUES (?,?,?, 'idle') ON CONFLICT(device_id) DO UPDATE SET name=excluded.name, platform=excluded.platform",
                        params![d.device_id, d.platform, d.name],
                    )?;
                }
                let mut out = Vec::new();
                {
                    let mut stmt = tx.prepare(
                        "SELECT device_id,platform,name,state,holder_task_id,lease_expires_at FROM device_leases ORDER BY device_id LIMIT 500",
                    )?;
                    let rows = stmt.query_map([], dev_from_row)?;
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

    fn list_devices(&self) -> BoxFuture<'_, Vec<DeviceLease>> {
        let db = self.db.clone();
        Box::pin(async move {
            db.read(move |conn| -> anyhow::Result<Vec<DeviceLease>> {
                let mut stmt = conn.prepare(
                    "SELECT device_id,platform,name,state,holder_task_id,lease_expires_at FROM device_leases ORDER BY device_id LIMIT 500",
                )?;
                let rows = stmt.query_map([], dev_from_row)?;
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

    fn acquire_device(
        &self,
        device_id: &str,
        task_id: &str,
        ttl_ms: i64,
    ) -> BoxFuture<'_, (DeviceLease, bool)> {
        let db = self.db.clone();
        let did = device_id.to_string();
        let did_out = did.clone();
        let did_name = did.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<(DeviceLease, bool)> {
                let tx = conn.transaction()?;
                let now = now_ms();
                let cur: Option<DeviceLease> = tx
                    .query_row(
                        "SELECT device_id,platform,name,state,holder_task_id,lease_expires_at FROM device_leases WHERE device_id=?",
                        params![did],
                        dev_from_row,
                    )
                    .optional()?;
                if let Some(c) = &cur {
                    let free = c.state == "idle"
                        || c.lease_expires_at.unwrap_or(0) < now
                        || c.holder_task_id.as_deref() == Some(tid.as_str());
                    if !free {
                        return Ok((c.clone(), false));
                    }
                }
                let exp = now + ttl_ms;
                let plat = cur
                    .as_ref()
                    .map(|c| c.platform.clone())
                    .unwrap_or_else(|| "unknown".into());
                tx.execute(
                    "INSERT INTO device_leases(device_id,platform,name,state,holder_task_id,lease_expires_at) VALUES (?,?,?, 'leased', ?, ?) ON CONFLICT(device_id) DO UPDATE SET state='leased', holder_task_id=excluded.holder_task_id, lease_expires_at=excluded.lease_expires_at",
                    params![did, plat, did_name, tid, exp],
                )?;
                tx.commit()?;
                Ok((
                    DeviceLease {
                        device_id: did_out,
                        platform: plat,
                        name: cur.map(|c| c.name).unwrap_or(did_name),
                        state: "leased".into(),
                        holder_task_id: Some(tid),
                        lease_expires_at: Some(exp),
                    },
                    true,
                ))
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn release_device(&self, device_id: &str, task_id: &str) -> BoxFuture<'_, ()> {
        let db = self.db.clone();
        let did = device_id.to_string();
        let tid = task_id.to_string();
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<()> {
                conn.execute(
                    "UPDATE device_leases SET state='idle', holder_task_id=NULL, lease_expires_at=NULL WHERE device_id=? AND (holder_task_id=? OR holder_task_id IS NULL)",
                    params![did, tid],
                )?;
                Ok(())
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn reconcile_leases(&self) -> BoxFuture<'_, i64> {
        let db = self.db.clone();
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<i64> {
                let tx = conn.transaction()?;
                let now = now_ms();
                tx.execute("DELETE FROM writer_leases WHERE expires_at < ?", params![now])?;
                tx.execute(
                    "UPDATE pool_slots SET state='idle', holder_task_id=NULL, lease_expires_at=NULL WHERE state='leased' AND lease_expires_at < ?",
                    params![now],
                )?;
                tx.execute(
                    "UPDATE device_leases SET state='idle', holder_task_id=NULL, lease_expires_at=NULL WHERE state='leased' AND lease_expires_at < ?",
                    params![now],
                )?;
                let n = tx.execute(
                    "DELETE FROM dpop_jti WHERE seen_at < ?",
                    params![now - 10 * 60_000],
                )?;
                tx.execute(
                    "DELETE FROM auth_tokens WHERE (expires_at IS NOT NULL AND expires_at < ?) OR revoked != 0",
                    params![now - 86_400_000],
                )?;
                tx.commit()?;
                Ok(n as i64)
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }
}
