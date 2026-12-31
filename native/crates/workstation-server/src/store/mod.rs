mod checkpoints;
mod events;
mod gates;
mod leases;
mod policy_rules;
mod tasks;
mod workflows;

pub use policy_rules::canonical_workspace_root;

use crate::db::Db;
use crate::hub::Hub;
use crate::types::*;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

pub(super) const TASK_COLS: &str = "id,title,objective,status,mode,driver_kind,cwd,effective_cwd,workspace_mode,isolation_mode,autonomy_profile,verify_commands_json,protected_paths_json,budget_usd,spent_usd,attempt,max_attempts,thread_id,active_run_id,pool_slot_id,parent_task_id,last_task_seq,created_at,updated_at,failure_sig,repeat_fail_count";
pub(super) const GATE_COLS: &str = "id,task_id,kind,status,title,summary,risk_class,action_digest,choices_json,recommended,revision,choice,created_at,resolved_at,context_json";

pub(super) fn task_from_row(r: &Row) -> rusqlite::Result<TaskRecord> {
    let vj: String = r.get(11)?;
    let pj: String = r.get(12)?;
    Ok(TaskRecord {
        id: r.get(0)?,
        title: r.get(1)?,
        objective: r.get(2)?,
        status: r.get(3)?,
        mode: r.get(4)?,
        driver_kind: r.get(5)?,
        cwd: r.get(6)?,
        effective_cwd: r.get(7)?,
        workspace_mode: r.get(8)?,
        isolation_mode: r.get(9)?,
        autonomy_profile: r.get(10)?,
        verify_commands: serde_json::from_str(&vj).unwrap_or_default(),
        protected_paths: serde_json::from_str(&pj).unwrap_or_default(),
        budget_usd: r.get(13)?,
        spent_usd: r.get(14)?,
        attempt: r.get(15)?,
        max_attempts: r.get(16)?,
        thread_id: r.get(17)?,
        active_run_id: r.get(18)?,
        pool_slot_id: r.get(19)?,
        parent_task_id: r.get(20)?,
        last_seq: r.get(21)?,
        created_at: r.get(22)?,
        updated_at: r.get(23)?,
        failure_sig: r.get(24)?,
        repeat_fail_count: r.get(25)?,
    })
}

pub(super) fn extract_input_gate_metadata(
    kind: &str,
    context_json: &str,
) -> (Option<bool>, Option<String>, Option<bool>) {
    if kind != "input_request" {
        return (None, None, None);
    }
    let ctx: Value = serde_json::from_str(context_json).unwrap_or_else(|_| json!({}));
    let is_secret = ctx
        .get("isSecret")
        .or_else(|| ctx.get("secret"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let multiline = ctx
        .get("multiline")
        .and_then(Value::as_bool)
        .or_else(|| {
            ctx.get("method")
                .and_then(Value::as_str)
                .map(|m| m == "editor")
        })
        .unwrap_or(false);
    let prefill = if is_secret {
        None
    } else {
        ctx.get("prefill")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
    };
    (Some(is_secret), prefill, Some(multiline))
}

pub(super) fn gate_from_row(r: &Row) -> rusqlite::Result<GateRecord> {
    let kind: String = r.get(2)?;
    let cj: String = r.get(8)?;
    let cx: String = r.get(14)?;
    let (is_secret, prefill, multiline) = extract_input_gate_metadata(&kind, &cx);
    Ok(GateRecord {
        id: r.get(0)?,
        task_id: r.get(1)?,
        kind,
        status: r.get(3)?,
        title: r.get(4)?,
        summary: r.get(5)?,
        risk_class: r.get(6)?,
        action_digest: r.get(7)?,
        choices: serde_json::from_str(&cj).unwrap_or_default(),
        recommended: r.get(9)?,
        revision: r.get(10)?,
        choice: r.get(11)?,
        created_at: r.get(12)?,
        resolved_at: r.get(13)?,
        is_secret,
        prefill,
        multiline,
    })
}

pub(super) fn pool_from_row(r: &Row) -> rusqlite::Result<PoolSlot> {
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

pub(super) fn dev_from_row(r: &Row) -> rusqlite::Result<DeviceLease> {
    Ok(DeviceLease {
        device_id: r.get(0)?,
        platform: r.get(1)?,
        name: r.get(2)?,
        state: r.get(3)?,
        holder_task_id: r.get(4)?,
        lease_expires_at: r.get(5)?,
    })
}

pub(super) fn event_from_row(r: &Row) -> rusqlite::Result<EventEnvelope> {
    let pj: String = r.get(6)?;
    Ok(EventEnvelope {
        seq: r.get(0)?,
        task_id: r.get(1)?,
        task_seq: r.get(2)?,
        run_id: r.get(3)?,
        kind: r.get(4)?,
        ts: r.get(5)?,
        schema_version: workstation_protocol::event::default_event_schema_version(),
        payload: serde_json::from_str(&pj).unwrap_or(Value::Null),
    })
}

pub use workstation_infrastructure::outbox::emit_event_tx;

#[derive(Clone)]
pub struct Store {
    pub db: Db,
    pub hub: Arc<Hub>,
}

impl Store {
    pub fn new(db: Db, hub: Arc<Hub>) -> Self {
        Self { db, hub }
    }

    pub async fn tx<F, T>(&self, f: F) -> RpcResult<T>
    where
        F: FnOnce(&mut Connection, &Arc<Hub>) -> anyhow::Result<T> + Send + 'static,
        T: Send + 'static,
    {
        let hub = self.hub.clone();
        self.db
            .run(move |conn| f(conn, &hub))
            .await
            .map_err(map_anyhow_err)
    }

    pub async fn sweep_storage(&self, max_events_per_task: i64) -> RpcResult<u64> {
        let cap = max_events_per_task.clamp(100, 50_000);
        self.db.run(move |conn| -> anyhow::Result<u64> {
            let mut tids: Vec<String> = Vec::new();
            {
                let mut stmt = conn.prepare("SELECT id FROM tasks ORDER BY updated_at DESC LIMIT 500")?;
                let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
                for r in rows { tids.push(r?); }
            }
            let mut total_deleted = 0u64;
            'tasks_loop: for tid in tids {
                for _ in 0..40 {
                    let cutoff: Option<i64> = conn.query_row(
                        "SELECT task_seq FROM events WHERE task_id=?1 ORDER BY task_seq DESC LIMIT 1 OFFSET ?2",
                        params![tid, cap], |r| r.get(0),
                    ).optional()?;
                    let Some(cut) = cutoff else { break; };
                    let n = conn.execute(
                        "DELETE FROM events WHERE rowid IN (SELECT rowid FROM events WHERE task_id=?1 AND task_seq < ?2 LIMIT 500)",
                        params![tid, cut],
                    )?;
                    if n == 0 { break; }
                    total_deleted += n as u64;
                    if total_deleted >= 20_000 { break 'tasks_loop; }
                }
            }
            // Bound mobile_runs to newest 50 per task and remove their screenshot files from disk
            let mut m_tids: Vec<String> = Vec::new();
            {
                let mut stmt = conn.prepare("SELECT DISTINCT task_id FROM mobile_runs LIMIT 200")?;
                let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
                for r in rows.flatten() { m_tids.push(r); }
            }
            for tid in m_tids {
                let mut old_stmt = conn.prepare("SELECT id, evidence_json FROM mobile_runs WHERE task_id=?1 ORDER BY created_at DESC, id DESC LIMIT 200 OFFSET 50")?;
                let olds: Vec<(String, String)> = {
                    let rs = old_stmt.query_map(params![tid], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
                    rs.flatten().collect()
                };
                for (rid, ej) in olds {
                    if let Ok(v) = serde_json::from_str::<Value>(&ej)
                        && let Some(arr) = v.get("screenshots").and_then(Value::as_array) {
                            for p in arr.iter().filter_map(Value::as_str) {
                                let _ = std::fs::remove_file(p);
                            }
                        }
                    conn.execute("DELETE FROM mobile_runs WHERE id=?", params![rid])?;
                }
            }
            conn.execute("DELETE FROM events WHERE ts < ? AND task_id IS NULL", params![now_ms() - 7 * 86_400_000])?;
            conn.execute("DELETE FROM gates WHERE status != 'open' AND COALESCE(resolved_at, created_at) < ?", params![now_ms() - 90 * 86_400_000])?;
            let idem_cutoff = now_ms() - workstation_infrastructure::IDEMPOTENCY_TTL_MS;
            total_deleted += workstation_infrastructure::prune_expired_idempotency_conn(conn, idem_cutoff)?;
            Ok(total_deleted)
        }).await.map_err(RpcError::internal)
    }

    pub async fn db_stats(&self) -> Value {
        let path = self.db.path().to_path_buf();
        self.db.run(move |conn| -> anyhow::Result<Value> {
            let max_seq: i64 = conn.query_row("SELECT COALESCE(MAX(seq),0) FROM events", [], |r| r.get(0)).unwrap_or(0);
            let max_task_seq: i64 = conn.query_row("SELECT COALESCE(MAX(last_task_seq),0) FROM tasks", [], |r| r.get(0)).unwrap_or(0);
            let open_gates: i64 = conn.query_row("SELECT COUNT(*) FROM gates WHERE status='open'", [], |r| r.get(0)).unwrap_or(0);
            let active_tasks: i64 = conn.query_row("SELECT COUNT(*) FROM tasks WHERE status IN ('running','verifying','repairing','waiting_gate')", [], |r| r.get(0)).unwrap_or(0);
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            Ok(json!({ "eventsMaxSeq": max_seq, "maxTaskEventSeq": max_task_seq, "openGates": open_gates, "activeTasks": active_tasks, "dbFileBytes": size }))
        }).await.unwrap_or_else(|_| json!({}))
    }

    pub async fn recover_after_restart(&self) -> RpcResult<Value> {
        let now = now_ms();
        let interrupted: Vec<(String, String, bool)> = self.tx(move |conn, _hub| -> anyhow::Result<Vec<(String, String, bool)>> {
            let tx = conn.transaction()?;
            tx.execute("UPDATE pool_slots SET state='idle', holder_task_id=NULL, lease_expires_at=NULL WHERE state IN ('leased','releasing')", [])?;
            tx.execute("DELETE FROM writer_leases", [])?;
            tx.execute("UPDATE device_leases SET state='idle', holder_task_id=NULL, lease_expires_at=NULL WHERE state='leased'", [])?;

            let mut evs = Vec::new();
            let orphan_driver_gates: Vec<String> = {
                let mut stmt = tx.prepare("SELECT id FROM gates WHERE status='open' AND kind IN ('permission','input_request','select_request')")?;
                let rs = stmt.query_map([], |r| r.get::<_, String>(0))?;
                rs.flatten().collect()
            };
            for gid in orphan_driver_gates {
                let changed = tx.execute("UPDATE gates SET status='cancelled', revision=revision+1, resolved_at=? WHERE id=? AND status='open'", params![now, gid])?;
                if changed > 0
                    && let Ok(ev) = emit_event_tx(&tx, None, None, "gate_cancelled", json!({ "gateId": gid, "reason": "server_restart_orphan_dialog" })) { evs.push(ev); }
            }

            let wf_reset = tx.execute("UPDATE workflow_nodes SET status='pending', summary='服务重启：中断节点已重置为待执行（已完成节点保留）', updated_at=? WHERE status='running'", params![now])?;
            let _ = wf_reset;

            let candidates: Vec<(String, String, String)> = {
                let mut stmt = tx.prepare(
                    "SELECT id, mode, status FROM tasks WHERE status IN ('running','verifying','repairing','queued_lease') \
                     OR (status='waiting_gate' AND id NOT IN (SELECT task_id FROM gates WHERE status='open' AND task_id IS NOT NULL))"
                )?;
                let rs = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?;
                rs.flatten().collect()
            };
            let mut interrupted = Vec::new();
            for (tid, mode, old_st) in candidates {
                tx.execute("UPDATE tasks SET status='paused', active_run_id=NULL, updated_at=? WHERE id=?", params![now, tid])?;
                if let Ok(ev) = emit_event_tx(&tx, Some(&tid), None, "task_interrupted", json!({ "reason": "server_restart", "previousStatus": old_st, "mode": mode })) { evs.push(ev); }
                let open_cnt: i64 = tx.query_row("SELECT COUNT(*) FROM gates WHERE task_id=? AND status='open'", params![tid], |r| r.get(0)).unwrap_or(0);
                interrupted.push((tid, mode, open_cnt == 0));
            }
            tx.commit()?;
            for ev in evs { _hub.publish_event(ev); }
            Ok(interrupted)
        }).await?;

        let mut gates_created = 0usize;
        for (tid, _mode, needs_gate) in &interrupted {
            if *needs_gate
                && let Ok((g, created)) = self.create_gate(
                    Some(tid.clone()), "interrupted", "服务重启导致任务中断",
                    "后台服务进程重启，正在执行的轮次已安全停止；已完成的工作流节点与代码改动均已保留。",
                    "medium", &json!({ "kind": "interrupted", "reason": "server_restart" }),
                    vec![
                        GateChoice { id: "resume_interrupted".into(), label: "恢复继续执行".into() },
                        GateChoice { id: "abort".into(), label: "终止任务".into() },
                    ], Some("resume_interrupted".into()), json!({ "reason": "server_restart" }),
                    None,
                ).await
                    && created {
                        gates_created += 1;
                        self.patch_task(tid, json!({ "status": "waiting_gate" })).await.ok();
                        self.hub.publish_push("overview", json!({ "reason": "recovery_gate_opened", "taskId": tid, "gateId": g.id }));
                    }
        }
        Ok(json!({ "interruptedTasks": interrupted.len(), "recoveryGatesCreated": gates_created }))
    }

    pub async fn meta_get(&self, key: &str) -> Option<String> {
        let k = key.to_string();
        self.db
            .run(move |conn| -> anyhow::Result<Option<String>> {
                Ok(conn
                    .query_row("SELECT value FROM meta WHERE key=?1", params![k], |r| {
                        r.get(0)
                    })
                    .optional()?)
            })
            .await
            .ok()
            .flatten()
    }

    pub async fn meta_set(&self, key: &str, value: &str) -> RpcResult<()> {
        let (k, v) = (
            key.to_string(),
            truncate_chars(value, 32 * 1024).to_string(),
        );
        self.db.run(move |conn| -> anyhow::Result<()> {
            conn.execute("INSERT INTO meta(key, value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", params![k, v])?;
            Ok(())
        }).await.map_err(RpcError::internal)
    }

    pub async fn list_local_trusted_task_ids(&self) -> Vec<String> {
        self.db.run(|conn| -> anyhow::Result<Vec<String>> {
            let mut st = conn.prepare("SELECT substr(key, 13) FROM meta WHERE key LIKE 'task_origin:%' AND value = 'local'")?;
            let rows = st.query_map([], |r| r.get::<_, String>(0))?;
            Ok(rows.filter_map(|r| r.ok()).collect())
        }).await.unwrap_or_default()
    }

    pub fn artifacts_dir(&self) -> PathBuf {
        self.db
            .path()
            .parent()
            .map(|p| p.join("artifacts"))
            .unwrap_or_else(|| PathBuf::from("/tmp/workstation-artifacts"))
    }
}

pub(crate) fn map_anyhow_err(e: anyhow::Error) -> RpcError {
    if let Some(d) = e.downcast_ref::<workstation_domain::DomainError>() {
        return RpcError::from_domain(d);
    }
    if let Some(a) = e.downcast_ref::<workstation_application::AppError>() {
        return RpcError::from(a.clone());
    }
    let s = e.to_string();
    if let Some((code, msg)) = s.split_once(':') {
        match code {
            "INVALID_INPUT" => return RpcError::invalid(msg),
            "NOT_FOUND" => return RpcError::not_found(msg),
            "GATE_NOT_FOUND" => return RpcError::not_found(msg).with_reason("gate_not_found"),
            "GATE_ALREADY_RESOLVED" => return RpcError::conflict("GATE_ALREADY_RESOLVED", msg),
            "VERSION_CONFLICT" => return RpcError::conflict("VERSION_CONFLICT", msg),
            "WORKSPACE_BUSY" => return RpcError::conflict("WORKSPACE_BUSY", msg),
            _ => {}
        }
    }
    RpcError::internal(s)
}
