use super::{SqliteLeaseRepo, dev_from_row};
use crate::outbox::now_ms;
use crate::util::map_repo_anyhow;
use rusqlite::{OptionalExtension, params};
use workstation_application::BoxFuture;
use workstation_protocol::DeviceLease;

impl SqliteLeaseRepo {
    pub(super) fn upsert_devices_impl(
        &self,
        devices: Vec<DeviceLease>,
    ) -> BoxFuture<'_, Vec<DeviceLease>> {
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

    pub(super) fn list_devices_impl(&self) -> BoxFuture<'_, Vec<DeviceLease>> {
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

    pub(super) fn acquire_device_impl(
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

    pub(super) fn release_device_impl(&self, device_id: &str, task_id: &str) -> BoxFuture<'_, ()> {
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

    pub(super) fn reconcile_leases_impl(&self) -> BoxFuture<'_, i64> {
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
