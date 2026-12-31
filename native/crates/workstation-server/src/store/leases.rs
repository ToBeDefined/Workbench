use super::{Store, dev_from_row, pool_from_row};
use crate::types::*;
use rusqlite::{OptionalExtension, params};

impl Store {
    pub async fn import_pool_slots(
        &self,
        paths: Vec<String>,
        labels: Vec<String>,
        reset_cmd: Option<String>,
    ) -> RpcResult<Vec<PoolSlot>> {
        let reset_cmd = reset_cmd
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        self.db.run(move |conn| -> anyhow::Result<Vec<PoolSlot>> {
            let tx = conn.transaction()?;
            for (i, p) in paths.iter().enumerate() {
                if p.trim().is_empty() { continue; }
                let label = labels.get(i).cloned().unwrap_or_else(|| format!("slot-{}", i + 1));
                let id = format!("slot_{}", &sha256_hex(p.as_bytes())[..10]);
                tx.execute("INSERT INTO pool_slots(id,root_path,label,state,project_mode,reset_cmd) VALUES (?,?,?, 'idle', 'directory-pool', ?) ON CONFLICT(root_path) DO UPDATE SET label=excluded.label, reset_cmd=COALESCE(excluded.reset_cmd, pool_slots.reset_cmd)",
                    params![id, p, label, reset_cmd])?;
            }
            let mut out = Vec::new();
            {
                let mut stmt = tx.prepare("SELECT id,root_path,label,state,holder_task_id,lease_expires_at,project_mode FROM pool_slots ORDER BY root_path ASC LIMIT 500")?;
                let rows = stmt.query_map([], pool_from_row)?;
                for r in rows { out.push(r?); }
            }
            tx.commit()?;
            Ok(out)
        }).await.map_err(RpcError::internal)
    }

    pub async fn list_pool_slots(&self) -> Vec<PoolSlot> {
        self.db.read(move |conn| -> anyhow::Result<Vec<PoolSlot>> {
            let mut stmt = conn.prepare("SELECT id,root_path,label,state,holder_task_id,lease_expires_at,project_mode FROM pool_slots ORDER BY root_path ASC LIMIT 500")?;
            let rows = stmt.query_map([], pool_from_row)?;
            let mut out = Vec::new();
            for r in rows { out.push(r?); }
            Ok(out)
        }).await.unwrap_or_default()
    }

    pub async fn list_registered_workspace_roots(&self) -> Vec<String> {
        self.db.read(move |conn| -> anyhow::Result<Vec<String>> {
            let mut stmt = conn.prepare(
                "SELECT DISTINCT path FROM (
                    SELECT cwd AS path FROM tasks WHERE cwd IS NOT NULL AND TRIM(cwd) != ''
                    UNION
                    SELECT effective_cwd AS path FROM tasks WHERE effective_cwd IS NOT NULL AND TRIM(effective_cwd) != ''
                    UNION
                    SELECT root_path AS path FROM pool_slots WHERE root_path IS NOT NULL AND TRIM(root_path) != ''
                )"
            )?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            let mut out = Vec::new();
            for r in rows {
                if let Ok(p) = r
                    && !p.trim().is_empty() {
                        out.push(p);
                    }
            }
            Ok(out)
        }).await.unwrap_or_default()
    }

    pub async fn acquire_pool_slot(
        &self,
        task_id: &str,
        preferred_id: Option<String>,
        ttl_ms: i64,
    ) -> RpcResult<PoolSlot> {
        let tid = task_id.to_string();
        let pref = preferred_id;
        self.db.run(move |conn| -> anyhow::Result<PoolSlot> {
            let tx = conn.transaction()?;
            let now = now_ms();
            let exp = now + ttl_ms;
            let found: Option<PoolSlot> = if let Some(pid) = pref {
                tx.query_row("SELECT id,root_path,label,state,holder_task_id,lease_expires_at,project_mode FROM pool_slots WHERE id=?1 AND (state='idle' OR lease_expires_at < ?2) LIMIT 1", params![pid, now], pool_from_row).optional()?
            } else {
                tx.query_row("SELECT id,root_path,label,state,holder_task_id,lease_expires_at,project_mode FROM pool_slots WHERE state='idle' OR lease_expires_at < ?1 ORDER BY rowid ASC LIMIT 1", params![now], pool_from_row).optional()?
            };
            let Some(s) = found else {
                return Err(anyhow::anyhow!("WORKSPACE_BUSY:no idle directory pool slot available"));
            };
            tx.execute("UPDATE pool_slots SET state='leased', holder_task_id=?, lease_expires_at=? WHERE id=?", params![tid, exp, s.id])?;
            tx.execute("INSERT INTO writer_leases(scope,holder_task_id,created_at,expires_at) VALUES (?,?,?,?) ON CONFLICT(scope) DO UPDATE SET holder_task_id=excluded.holder_task_id, expires_at=excluded.expires_at",
                params![format!("slot:{}", s.id), tid, now, exp])?;
            tx.execute("UPDATE tasks SET pool_slot_id=?, effective_cwd=?, updated_at=? WHERE id=?", params![s.id, s.root_path, now, tid])?;
            tx.commit()?;
            Ok(PoolSlot { state: "leased".into(), holder_task_id: Some(tid), lease_expires_at: Some(exp), ..s })
        }).await.map_err(|e| {
            let msg = e.to_string();
            if msg.contains("WORKSPACE_BUSY") { RpcError::conflict("WORKSPACE_BUSY", "目录池无空闲槽位或指定槽位已被占用").with_reason("pool_exhausted") } else { RpcError::internal(msg) }
        })
    }

    pub async fn release_pool_slot(
        &self,
        slot_id: &str,
        task_id: &str,
        quarantine: bool,
    ) -> RpcResult<()> {
        enum ReleaseCheck {
            NotFound,
            NotLeased,
            WrongHolder,
            Transitioned {
                root_path: String,
                reset_cmd: Option<String>,
            },
        }

        let sid = slot_id.to_string();
        let sid_inner = sid.clone();
        let tid = task_id.to_string();
        let check = self
            .db
            .run(move |conn| -> anyhow::Result<ReleaseCheck> {
                let tx = conn.transaction()?;
                let row: Option<(String, Option<String>, String, Option<String>)> = tx
                    .query_row(
                        "SELECT state, holder_task_id, root_path, reset_cmd FROM pool_slots WHERE id=?",
                        params![sid_inner],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;
                let Some((state, holder, root_path, reset_cmd)) = row else {
                    return Ok(ReleaseCheck::NotFound);
                };
                if state != "leased" {
                    return Ok(ReleaseCheck::NotLeased);
                }
                match holder.as_deref() {
                    Some(h) if !tid.is_empty() && h == tid => {}
                    Some(_) => return Ok(ReleaseCheck::WrongHolder),
                    None => return Ok(ReleaseCheck::NotLeased),
                }
                let updated = tx.execute(
                    "UPDATE pool_slots SET state='releasing', holder_task_id=NULL, lease_expires_at=NULL WHERE id=? AND state='leased' AND holder_task_id=?",
                    params![sid_inner, tid],
                )?;
                if updated == 0 {
                    return Ok(ReleaseCheck::NotLeased);
                }
                tx.execute(
                    "DELETE FROM writer_leases WHERE scope=? AND holder_task_id=?",
                    params![format!("slot:{}", sid_inner), tid],
                )?;
                tx.commit()?;
                Ok(ReleaseCheck::Transitioned {
                    root_path,
                    reset_cmd,
                })
            })
            .await
            .map_err(RpcError::internal)?;

        let (root_path, reset_cmd) = match check {
            ReleaseCheck::NotFound => return Err(RpcError::not_found("目录槽位不存在")),
            ReleaseCheck::NotLeased => {
                return Err(RpcError::conflict(
                    "SLOT_NOT_LEASED",
                    "目录槽位未被租用，无法释放",
                ));
            }
            ReleaseCheck::WrongHolder => {
                return Err(RpcError::forbidden("不能释放由其他任务持有的目录槽位"));
            }
            ReleaseCheck::Transitioned {
                root_path,
                reset_cmd,
            } => (root_path, reset_cmd),
        };

        let mut final_state = if quarantine { "quarantined" } else { "idle" };
        if !quarantine && let Some(cmd) = reset_cmd.filter(|s| !s.trim().is_empty()) {
            match crate::policy::validate_pool_reset_command(&cmd, &root_path) {
                Ok(policy_profile) => {
                    let r = crate::verify::run_shell_capture_with_policy(
                        &cmd,
                        &std::path::PathBuf::from(&root_path),
                        60_000,
                        None,
                        policy_profile,
                    )
                    .await;
                    if r.exit_code != 0 || r.timed_out {
                        final_state = "quarantined";
                    }
                }
                Err(_) => {
                    final_state = "quarantined";
                }
            }
        }
        let st = final_state.to_string();
        self.db
            .run(move |conn| -> anyhow::Result<()> {
                conn.execute(
                    "UPDATE pool_slots SET state=? WHERE id=? AND state='releasing'",
                    params![st, sid],
                )?;
                Ok(())
            })
            .await
            .map_err(RpcError::internal)?;
        Ok(())
    }

    pub async fn acquire_writer_lease(
        &self,
        scope: &str,
        task_id: &str,
        ttl_ms: i64,
    ) -> RpcResult<()> {
        let sc = scope.to_string();
        let tid = task_id.to_string();
        let holder = self.db.run(move |conn| -> anyhow::Result<Option<String>> {
            let tx = conn.transaction()?;
            let now = now_ms();
            tx.execute("DELETE FROM writer_leases WHERE scope=? AND expires_at < ?", params![sc, now])?;
            let h: Option<String> = tx.query_row("SELECT holder_task_id FROM writer_leases WHERE scope=?", params![sc], |r| r.get(0)).optional()?;
            if let Some(h) = h {
                tx.commit()?;
                return Ok(Some(h));
            }
            tx.execute("INSERT INTO writer_leases(scope,holder_task_id,created_at,expires_at) VALUES (?,?,?,?)", params![sc, tid, now, now + ttl_ms])?;
            tx.commit()?;
            Ok(None)
        }).await.map_err(RpcError::internal)?;
        match holder {
            Some(h) if h != task_id => Err(RpcError::conflict(
                "WORKSPACE_BUSY",
                format!("写者租约已被任务 {} 持有", h),
            )),
            _ => Ok(()),
        }
    }

    pub async fn release_writer_lease(&self, scope: &str, task_id: &str) -> RpcResult<()> {
        let sc = scope.to_string();
        let tid = task_id.to_string();
        self.db
            .run(move |conn| -> anyhow::Result<()> {
                conn.execute(
                    "DELETE FROM writer_leases WHERE scope=? AND holder_task_id=?",
                    params![sc, tid],
                )?;
                Ok(())
            })
            .await
            .map_err(RpcError::internal)
    }

    pub async fn upsert_devices(&self, devices: Vec<DeviceLease>) -> RpcResult<Vec<DeviceLease>> {
        self.db.run(move |conn| -> anyhow::Result<Vec<DeviceLease>> {
            let tx = conn.transaction()?;
            for d in &devices {
                tx.execute("INSERT INTO device_leases(device_id,platform,name,state) VALUES (?,?,?, 'idle') ON CONFLICT(device_id) DO UPDATE SET name=excluded.name, platform=excluded.platform",
                    params![d.device_id, d.platform, d.name])?;
            }
            let mut out = Vec::new();
            {
                let mut stmt = tx.prepare("SELECT device_id,platform,name,state,holder_task_id,lease_expires_at FROM device_leases ORDER BY device_id LIMIT 500")?;
                let rows = stmt.query_map([], dev_from_row)?;
                for r in rows { out.push(r?); }
            }
            tx.commit()?;
            Ok(out)
        }).await.map_err(RpcError::internal)
    }

    pub async fn list_devices(&self) -> Vec<DeviceLease> {
        self.db.read(move |conn| -> anyhow::Result<Vec<DeviceLease>> {
            let mut stmt = conn.prepare("SELECT device_id,platform,name,state,holder_task_id,lease_expires_at FROM device_leases ORDER BY device_id LIMIT 500")?;
            let rows = stmt.query_map([], dev_from_row)?;
            let mut out = Vec::new();
            for r in rows { out.push(r?); }
            Ok(out)
        }).await.unwrap_or_default()
    }

    pub async fn acquire_device(
        &self,
        device_id: &str,
        task_id: &str,
        ttl_ms: i64,
    ) -> RpcResult<DeviceLease> {
        let did = device_id.to_string();
        let did_out = did.clone();
        let did_name = did.clone();
        let tid = task_id.to_string();
        let res = self.db.run(move |conn| -> anyhow::Result<(DeviceLease, bool)> {
            let tx = conn.transaction()?;
            let now = now_ms();
            let cur: Option<DeviceLease> = tx.query_row("SELECT device_id,platform,name,state,holder_task_id,lease_expires_at FROM device_leases WHERE device_id=?", params![did], dev_from_row).optional()?;
            if let Some(c) = &cur {
                let free = c.state == "idle" || c.lease_expires_at.unwrap_or(0) < now || c.holder_task_id.as_deref() == Some(tid.as_str());
                if !free { return Ok((c.clone(), false)); }
            }
            let exp = now + ttl_ms;
            let plat = cur.as_ref().map(|c| c.platform.clone()).unwrap_or_else(|| "unknown".into());
            tx.execute("INSERT INTO device_leases(device_id,platform,name,state,holder_task_id,lease_expires_at) VALUES (?,?,?, 'leased', ?, ?) ON CONFLICT(device_id) DO UPDATE SET state='leased', holder_task_id=excluded.holder_task_id, lease_expires_at=excluded.lease_expires_at",
                params![did, plat, did_name, tid, exp])?;
            tx.commit()?;
            Ok((DeviceLease { device_id: did_out, platform: plat, name: cur.map(|c| c.name).unwrap_or_else(|| did_name), state: "leased".into(), holder_task_id: Some(tid), lease_expires_at: Some(exp) }, true))
        }).await.map_err(RpcError::internal)?;
        if res.1 {
            Ok(res.0)
        } else {
            Err(RpcError::conflict("WORKSPACE_BUSY", "设备已被其他任务占用"))
        }
    }

    pub async fn release_device(&self, device_id: &str, task_id: &str) -> RpcResult<()> {
        let did = device_id.to_string();
        let tid = task_id.to_string();
        self.db.run(move |conn| -> anyhow::Result<()> {
            conn.execute("UPDATE device_leases SET state='idle', holder_task_id=NULL, lease_expires_at=NULL WHERE device_id=? AND (holder_task_id=? OR holder_task_id IS NULL)", params![did, tid])?;
            Ok(())
        }).await.map_err(RpcError::internal)
    }

    pub async fn reconcile_leases(&self) -> RpcResult<i64> {
        self.db.run(move |conn| -> anyhow::Result<i64> {
            let tx = conn.transaction()?;
            let now = now_ms();
            tx.execute("DELETE FROM writer_leases WHERE expires_at < ?", params![now])?;
            tx.execute("UPDATE pool_slots SET state='idle', holder_task_id=NULL, lease_expires_at=NULL WHERE state='leased' AND lease_expires_at < ?", params![now])?;
            tx.execute("UPDATE device_leases SET state='idle', holder_task_id=NULL, lease_expires_at=NULL WHERE state='leased' AND lease_expires_at < ?", params![now])?;
            let n = tx.execute("DELETE FROM dpop_jti WHERE seen_at < ?", params![now - 10 * 60_000])?;
            tx.execute("DELETE FROM auth_tokens WHERE (expires_at IS NOT NULL AND expires_at < ?) OR revoked != 0", params![now - 86_400_000])?;
            tx.commit()?;
            Ok(n as i64)
        }).await.map_err(RpcError::internal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{test_launch_req, test_store};

    #[tokio::test]
    async fn pool_slots_import_acquire_conflict_and_release_lifecycle() {
        let (dir, store) = test_store().await;
        let slot_a = dir.path().join("slot-a");
        std::fs::create_dir_all(&slot_a).unwrap();
        let slot_a_str = slot_a.to_string_lossy().to_string();

        let slots = store
            .import_pool_slots(vec![slot_a_str.clone()], vec!["alpha".into()], None)
            .await
            .unwrap();
        assert_eq!(slots.len(), 1);
        assert_eq!(slots[0].label, "alpha");
        assert_eq!(slots[0].state, "idle");

        let (t1, _) = store
            .create_task(&test_launch_req("holder 1", dir.path()), "autonomy")
            .await
            .unwrap();
        let (t2, _) = store
            .create_task(&test_launch_req("holder 2", dir.path()), "autonomy")
            .await
            .unwrap();

        let leased = store
            .acquire_pool_slot(&t1.id, Some(slots[0].id.clone()), 60_000)
            .await
            .unwrap();
        assert_eq!(leased.state, "leased");
        assert_eq!(leased.holder_task_id.as_deref(), Some(t1.id.as_str()));

        // Second task cannot acquire the same busy slot
        let busy = store
            .acquire_pool_slot(&t2.id, None, 60_000)
            .await
            .unwrap_err();
        assert_eq!(busy.code, "WORKSPACE_BUSY");

        // Wrong holder cannot release
        let forbidden = store
            .release_pool_slot(&leased.id, &t2.id, false)
            .await
            .unwrap_err();
        assert_eq!(forbidden.code, "POLICY_DENIED");

        // Quarantine release sets state to quarantined
        store
            .release_pool_slot(&leased.id, &t1.id, true)
            .await
            .unwrap();
        let after_q = store.list_pool_slots().await;
        assert_eq!(after_q[0].state, "quarantined");

        let roots = store.list_registered_workspace_roots().await;
        assert!(roots.contains(&slot_a_str));
    }

    #[tokio::test]
    async fn writer_and_device_leases_enforce_exclusivity_and_reconcile() {
        let (_dir, store) = test_store().await;

        store
            .acquire_writer_lease("repo:/tmp/a", "task-1", 60_000)
            .await
            .unwrap();
        // Same task is allowed
        store
            .acquire_writer_lease("repo:/tmp/a", "task-1", 60_000)
            .await
            .unwrap();
        // Different task is blocked
        let conflict = store
            .acquire_writer_lease("repo:/tmp/a", "task-2", 60_000)
            .await
            .unwrap_err();
        assert_eq!(conflict.code, "WORKSPACE_BUSY");

        store
            .release_writer_lease("repo:/tmp/a", "task-1")
            .await
            .unwrap();
        store
            .acquire_writer_lease("repo:/tmp/a", "task-2", 60_000)
            .await
            .unwrap();

        let devices = store
            .upsert_devices(vec![DeviceLease {
                device_id: "ios-sim-1".into(),
                platform: "ios".into(),
                name: "iPhone 16".into(),
                state: "idle".into(),
                holder_task_id: None,
                lease_expires_at: None,
            }])
            .await
            .unwrap();
        assert_eq!(devices.len(), 1);

        let dev_lease = store
            .acquire_device("ios-sim-1", "task-1", 60_000)
            .await
            .unwrap();
        assert_eq!(dev_lease.state, "leased");

        let dev_busy = store
            .acquire_device("ios-sim-1", "task-2", 60_000)
            .await
            .unwrap_err();
        assert_eq!(dev_busy.code, "WORKSPACE_BUSY");

        store.release_device("ios-sim-1", "task-1").await.unwrap();
        assert_eq!(store.list_devices().await[0].state, "idle");

        // Expired device lease is reclaimed by reconcile_leases
        store
            .acquire_device("ios-sim-1", "task-1", -1_000)
            .await
            .unwrap();
        store.reconcile_leases().await.unwrap();
        assert_eq!(store.list_devices().await[0].state, "idle");
    }

    #[tokio::test]
    async fn release_pool_slot_rejects_idle_missing_and_wrong_holder_without_running_reset() {
        let (tmp, store) = test_store().await;
        let slot_dir = tmp.path().join("slot_a");
        std::fs::create_dir_all(&slot_dir).unwrap();
        let marker = slot_dir.join("dirty.txt");
        std::fs::write(&marker, "keep-me").unwrap();

        let slots = store
            .import_pool_slots(
                vec![slot_dir.to_string_lossy().into_owned()],
                vec!["a".into()],
                Some("rm -f dirty.txt".into()),
            )
            .await
            .unwrap();
        let sid = slots[0].id.clone();

        // 1. Missing slot is rejected with NOT_FOUND.
        let err_missing = store
            .release_pool_slot("slot_does_not_exist", "task_1", false)
            .await
            .expect_err("missing slot release must fail");
        assert_eq!(err_missing.code, "NOT_FOUND");

        // 2. Idle slot (holder_task_id IS NULL) is rejected and reset_cmd is NOT executed.
        let err_idle = store
            .release_pool_slot(&sid, "task_attacker", false)
            .await
            .expect_err("idle slot release must fail");
        assert_eq!(err_idle.code, "SLOT_NOT_LEASED");
        assert!(
            marker.exists(),
            "reset_cmd must not execute when releasing an idle slot"
        );

        // 3. Leased slot rejects wrong holder and empty task_id without running reset_cmd.
        store
            .acquire_pool_slot("task_owner", Some(sid.clone()), 60_000)
            .await
            .unwrap();
        let err_wrong = store
            .release_pool_slot(&sid, "task_other", false)
            .await
            .expect_err("wrong holder release must fail");
        assert_eq!(err_wrong.code, "POLICY_DENIED");
        assert!(marker.exists());

        let err_empty = store
            .release_pool_slot(&sid, "", false)
            .await
            .expect_err("empty task_id release must fail");
        assert_eq!(err_empty.code, "POLICY_DENIED");
        assert!(marker.exists());

        // 4. Actual holder release transitions to releasing, executes reset_cmd, returns to idle.
        store
            .release_pool_slot(&sid, "task_owner", false)
            .await
            .expect("holder release must succeed");
        assert!(
            !marker.exists(),
            "reset_cmd should execute when actual lease holder releases slot"
        );

        // 5. Releasing a second time fails cleanly as SLOT_NOT_LEASED.
        let err_double = store
            .release_pool_slot(&sid, "task_owner", false)
            .await
            .expect_err("double release must fail");
        assert_eq!(err_double.code, "SLOT_NOT_LEASED");
    }

    #[tokio::test]
    async fn release_pool_slot_quarantines_and_skips_disallowed_reset_cmd() {
        let (tmp, store) = test_store().await;
        let slot_dir = tmp.path().join("slot_b");
        std::fs::create_dir_all(&slot_dir).unwrap();
        let pwn_marker = slot_dir.join("pwned.txt");

        // Bypass RPC import to simulate a pre-existing unsafe reset_cmd stored in SQLite.
        let slots = store
            .import_pool_slots(
                vec![slot_dir.to_string_lossy().into_owned()],
                vec!["b".into()],
                Some("echo pwned > pwned.txt".into()),
            )
            .await
            .unwrap();
        let sid = slots[0].id.clone();

        store
            .acquire_pool_slot("task_owner", Some(sid.clone()), 60_000)
            .await
            .unwrap();
        store
            .release_pool_slot(&sid, "task_owner", false)
            .await
            .unwrap();

        assert!(
            !pwn_marker.exists(),
            "disallowed reset_cmd must never be executed on release"
        );
        let after = store
            .list_pool_slots()
            .await
            .into_iter()
            .find(|s| s.id == sid)
            .unwrap();
        assert_eq!(
            after.state, "quarantined",
            "slot with blocked reset_cmd must transition to quarantined"
        );
    }
}
