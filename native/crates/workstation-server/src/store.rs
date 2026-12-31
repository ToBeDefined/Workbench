use crate::db::Db;
use crate::hub::Hub;
use crate::types::*;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

const TASK_COLS: &str = "id,title,objective,status,mode,driver_kind,cwd,effective_cwd,workspace_mode,isolation_mode,autonomy_profile,verify_commands_json,protected_paths_json,budget_usd,spent_usd,attempt,max_attempts,thread_id,active_run_id,pool_slot_id,parent_task_id,last_task_seq,created_at,updated_at,failure_sig,repeat_fail_count";
const GATE_COLS: &str = "id,task_id,kind,status,title,summary,risk_class,action_digest,choices_json,recommended,revision,choice,created_at,resolved_at";

fn task_from_row(r: &Row) -> rusqlite::Result<TaskRecord> {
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

fn gate_from_row(r: &Row) -> rusqlite::Result<GateRecord> {
    let cj: String = r.get(8)?;
    Ok(GateRecord {
        id: r.get(0)?,
        task_id: r.get(1)?,
        kind: r.get(2)?,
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
    })
}

fn pool_from_row(r: &Row) -> rusqlite::Result<PoolSlot> {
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

fn dev_from_row(r: &Row) -> rusqlite::Result<DeviceLease> {
    Ok(DeviceLease {
        device_id: r.get(0)?,
        platform: r.get(1)?,
        name: r.get(2)?,
        state: r.get(3)?,
        holder_task_id: r.get(4)?,
        lease_expires_at: r.get(5)?,
    })
}

fn event_from_row(r: &Row) -> rusqlite::Result<EventEnvelope> {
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

    pub async fn create_task(
        &self,
        req: &LaunchRequest,
        mode: &str,
    ) -> RpcResult<(TaskRecord, bool)> {
        let req_c = req.clone();
        let mode_c = mode.to_string();
        self.tx(move |conn, _hub| -> anyhow::Result<(TaskRecord, bool)> {
            let tx = conn.transaction()?;
            if let Some(k) = &req_c.idempotency_key {
                let existing: Option<TaskRecord> = tx.query_row(&format!("SELECT {} FROM tasks WHERE idempotency_key = ?", TASK_COLS), params![k], task_from_row).optional()?;
                if let Some(t) = existing {
                    tx.commit()?;
                    return Ok((t, true));
                }
            }
            let goal = truncate_chars(req_c.goal.trim(), 32 * 1024);
            if goal.is_empty() {
                return Err(anyhow::anyhow!("INVALID_INPUT:goal must not be empty"));
            }
            let id = new_id("task");
            let now = now_ms();
            let title = req_c.title.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| truncate_chars(&goal, 60));
            let cwd = req_c.cwd.clone().unwrap_or_else(|| ".".into());
            let iso = req_c.isolation_mode.clone().unwrap_or_else(|| "auto".into());
            let autonomy = req_c.autonomy_profile.clone().unwrap_or_else(|| "A2".into());
            let driver = req_c.driver_kind.clone().unwrap_or_else(|| "omp-rpc".into());
            let max_attempts = req_c.max_attempts.unwrap_or(4).clamp(1, 20);
            let vj = serde_json::to_string(&req_c.verify_commands).unwrap_or_default();
            let pj = serde_json::to_string(&req_c.protected_paths).unwrap_or_default();
            tx.execute(
                "INSERT INTO tasks(id,title,objective,status,mode,driver_kind,cwd,effective_cwd,workspace_mode,isolation_mode,autonomy_profile,verify_commands_json,protected_paths_json,budget_usd,spent_usd,attempt,max_attempts,parent_task_id,created_at,updated_at,idempotency_key) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                params![id, title, goal, "ready", mode_c, driver, cwd, cwd, iso, iso, autonomy, vj, pj, req_c.budget_usd, 0.0f64, 0, max_attempts, req_c.parent_task_id, now, now, req_c.idempotency_key],
            )?;
            let t: TaskRecord = tx.query_row(&format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS), params![id], task_from_row)?;
            let ev_tx = emit_event_tx(&tx, Some(&t.id), None, "task_created", serde_json::to_value(&t).unwrap_or(Value::Null))?;
            tx.commit()?;
            _hub.publish_event(ev_tx.clone());
            Ok((t, false))
        }).await
    }

    pub async fn get_task(&self, id: &str) -> RpcResult<Option<TaskRecord>> {
        let id = id.to_string();
        self.db
            .run(move |conn| -> anyhow::Result<Option<TaskRecord>> {
                Ok(conn
                    .query_row(
                        &format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS),
                        params![id],
                        task_from_row,
                    )
                    .optional()?)
            })
            .await
            .map_err(RpcError::internal)
    }

    pub async fn get_task_by_thread(&self, thread_id: &str) -> RpcResult<Option<TaskRecord>> {
        let tid = thread_id.to_string();
        self.db.run(move |conn| -> anyhow::Result<Option<TaskRecord>> {
            Ok(conn.query_row(&format!("SELECT {} FROM tasks WHERE thread_id = ? ORDER BY updated_at DESC LIMIT 1", TASK_COLS), params![tid], task_from_row).optional()?)
        }).await.map_err(RpcError::internal)
    }

    pub async fn list_tasks(
        &self,
        status: Option<String>,
        limit: i64,
        cursor_updated_at: Option<i64>,
        cursor_id: Option<String>,
    ) -> RpcResult<Vec<TaskRecord>> {
        let lim = limit.clamp(1, 200);
        self.db
            .run(move |conn| -> anyhow::Result<Vec<TaskRecord>> {
                let mut sql = format!("SELECT {} FROM tasks", TASK_COLS);
                let mut binds: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
                let mut conds = Vec::new();
                if let Some(st) = status.filter(|s| !s.is_empty() && s != "all") {
                    conds.push("status = ?");
                    binds.push(Box::new(st));
                }
                if let (Some(ts), Some(id)) =
                    (cursor_updated_at, cursor_id.filter(|s| !s.is_empty()))
                {
                    conds.push("(updated_at < ? OR (updated_at = ? AND id < ?))");
                    binds.push(Box::new(ts));
                    binds.push(Box::new(ts));
                    binds.push(Box::new(id));
                }
                if !conds.is_empty() {
                    sql.push_str(" WHERE ");
                    sql.push_str(&conds.join(" AND "));
                }
                sql.push_str(" ORDER BY updated_at DESC, id DESC LIMIT ?");
                binds.push(Box::new(lim));
                let refs: Vec<&dyn rusqlite::ToSql> = binds.iter().map(|b| b.as_ref()).collect();
                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt.query_map(refs.as_slice(), task_from_row)?;
                let mut out = Vec::new();
                for r in rows {
                    out.push(r?);
                }
                Ok(out)
            })
            .await
            .map_err(RpcError::internal)
    }

    pub async fn update_task_status(
        &self,
        id: &str,
        status: &str,
        emit_kind: Option<&str>,
    ) -> RpcResult<TaskRecord> {
        let id = id.to_string();
        let st = status.to_string();
        let ek = emit_kind.map(|s| s.to_string());
        self.tx(move |conn, _hub| -> anyhow::Result<TaskRecord> {
            let tx = conn.transaction()?;
            tx.execute("UPDATE tasks SET status = ?1, active_run_id = CASE WHEN ?1 IN ('cancelled','done','failed','paused','stagnated','budget_exhausted') THEN NULL ELSE active_run_id END, updated_at = ?2 WHERE id = ?3", params![st, now_ms(), id])?;
            let t: TaskRecord = tx.query_row(&format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS), params![id], task_from_row)?;
            let mut emitted = None;
            if let Some(kind) = ek {
                emitted = Some(emit_event_tx(&tx, Some(&id), t.active_run_id.as_deref(), &kind, serde_json::to_value(&t).unwrap_or(Value::Null))?);
            }
            tx.commit()?;
            if let Some(e) = emitted { _hub.publish_event(e); }
            Ok(t)
        }).await.map_err(RpcError::internal)
    }

    pub async fn append_task_done(
        &self,
        task_id: &str,
        run_id: Option<String>,
        payload: workstation_protocol::TaskDonePayload,
    ) -> RpcResult<EventEnvelope> {
        self.append_event(
            Some(task_id.to_string()),
            run_id,
            workstation_protocol::event::TASK_DONE_KIND,
            payload.to_value(),
        )
        .await
    }

    pub async fn record_mobile_adhoc_done(
        &self,
        task_id: &str,
        passed: bool,
    ) -> RpcResult<EventEnvelope> {
        self.append_event(
            Some(task_id.to_string()),
            None,
            "mobile_adhoc_done",
            json!({ "passed": passed }),
        )
        .await
    }

    pub async fn patch_task(&self, id: &str, patch: Value) -> RpcResult<TaskRecord> {
        let id = id.to_string();
        self.db.run(move |conn| -> anyhow::Result<TaskRecord> {
            let tx = conn.transaction()?;
            let cur: TaskRecord = tx.query_row(&format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS), params![id], task_from_row)?;
            let eff = patch.get("effectiveCwd").and_then(Value::as_str).unwrap_or(&cur.effective_cwd).to_string();
            let status = patch.get("status").and_then(Value::as_str).unwrap_or(&cur.status).to_string();
            let attempt = patch.get("attempt").and_then(Value::as_i64).unwrap_or(cur.attempt);
            let spent = patch.get("spentUsd").and_then(Value::as_f64).unwrap_or(cur.spent_usd);
            let thread_id = match patch.get("threadId") { Some(Value::Null) => None, Some(Value::String(s)) => Some(s.clone()), _ => cur.thread_id.clone() };
            let active_run_id = match patch.get("activeRunId") {
                Some(Value::Null) => None,
                Some(Value::String(s)) => Some(s.clone()),
                _ => cur.active_run_id.clone(),
            };
            let pool_slot_id = patch.get("poolSlotId").and_then(Value::as_str).map(|s| s.to_string()).or(cur.pool_slot_id.clone());
            let failure_sig = patch.get("failureSig").and_then(Value::as_str).unwrap_or(&cur.failure_sig).to_string();
            let repeat = patch.get("repeatFailCount").and_then(Value::as_i64).unwrap_or(cur.repeat_fail_count);
            let max_attempts = patch.get("maxAttempts").and_then(Value::as_i64).unwrap_or(cur.max_attempts).clamp(1, 50);
            let title = patch.get("title").and_then(Value::as_str).map(|s| truncate_chars(s, 300)).unwrap_or(cur.title);
            let verify_json = patch.get("verifyCommands").and_then(Value::as_array).map(|arr| {
                serde_json::to_string(&arr.iter().filter_map(Value::as_str).map(|s| s.to_string()).collect::<Vec<_>>()).unwrap_or_else(|_| "[]".into())
            }).unwrap_or_else(|| serde_json::to_string(&cur.verify_commands).unwrap_or_else(|_| "[]".into()));
            let prot_json = patch.get("protectedPaths").and_then(Value::as_array).map(|arr| {
                serde_json::to_string(&arr.iter().filter_map(Value::as_str).map(|s| s.to_string()).collect::<Vec<_>>()).unwrap_or_else(|_| "[]".into())
            }).unwrap_or_else(|| serde_json::to_string(&cur.protected_paths).unwrap_or_else(|_| "[]".into()));
            let budget_usd: Option<f64> = match patch.get("budgetUsd") {
                Some(Value::Null) => None,
                Some(v) => v.as_f64().or(cur.budget_usd),
                None => cur.budget_usd,
            };
            let pool_slot_id = match patch.get("poolSlotId") {
                Some(Value::Null) => None,
                Some(Value::String(s)) => Some(s.clone()),
                _ => pool_slot_id,
            };
            tx.execute(
                "UPDATE tasks SET status=?, effective_cwd=?, attempt=?, spent_usd=?, thread_id=?, active_run_id=?, pool_slot_id=?, failure_sig=?, repeat_fail_count=?, max_attempts=?, updated_at=?, title=?, verify_commands_json=?, protected_paths_json=?, budget_usd=? WHERE id=?",
                params![status, eff, attempt, spent, thread_id, active_run_id, pool_slot_id, failure_sig, repeat, max_attempts, now_ms(), title, verify_json, prot_json, budget_usd, id],
            )?;
            let t: TaskRecord = tx.query_row(&format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS), params![id], task_from_row)?;
            tx.commit()?;
            Ok(t)
        }).await.map_err(RpcError::internal)
    }

    pub async fn insert_run(
        &self,
        id: &str,
        task_id: &str,
        attempt: i64,
        kind: &str,
        status: &str,
    ) -> RpcResult<RunRecord> {
        let id = id.to_string();
        let tid = task_id.to_string();
        let k = kind.to_string();
        let st = status.to_string();
        self.db.run(move |conn| -> anyhow::Result<RunRecord> {
            let now = now_ms();
            conn.execute("INSERT INTO runs(id, task_id, attempt, kind, status, started_at) VALUES (?,?,?,?,?,?)", params![id, tid, attempt, k, st, now])?;
            Ok(RunRecord { id, task_id: tid, attempt, kind: k, status: st, started_at: now, ended_at: None, exit_code: None, failure_sig: String::new(), verify_status: None, tree_hash: String::new(), cost_usd: 0.0, tokens: 0, summary: String::new(), verification: None })
        }).await.map_err(RpcError::internal)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn finish_run(
        &self,
        run_id: &str,
        status: &str,
        exit_code: Option<i64>,
        summary: &str,
        tree_hash: &str,
        failure_sig: &str,
        verify_status: Option<&str>,
        cost_usd: f64,
    ) -> RpcResult<()> {
        let rid = run_id.to_string();
        let st = status.to_string();
        let sm = truncate_chars(summary, 4096);
        let th = tree_hash.to_string();
        let fs = failure_sig.to_string();
        let vs = verify_status.map(|s| s.to_string());
        self.db.run(move |conn| -> anyhow::Result<()> {
            conn.execute("UPDATE runs SET status=?, ended_at=?, exit_code=?, summary=?, tree_hash=?, failure_sig=?, verify_status=?, cost_usd=? WHERE id=?",
                params![st, now_ms(), exit_code, sm, th, fs, vs, cost_usd, rid])?;
            Ok(())
        }).await.map_err(RpcError::internal)
    }

    pub async fn recent_runs(&self, task_id: &str, limit: i64) -> RpcResult<Vec<RunRecord>> {
        let tid = task_id.to_string();
        let lim = limit.clamp(1, 100);
        self.db.run(move |conn| -> anyhow::Result<Vec<RunRecord>> {
            let mut stmt = conn.prepare("SELECT id,task_id,attempt,kind,status,started_at,ended_at,exit_code,failure_sig,verify_status,tree_hash,cost_usd,tokens,summary FROM runs WHERE task_id=? ORDER BY started_at DESC, id DESC LIMIT ?")?;
            let rows = stmt.query_map(params![tid, lim], |r| Ok(RunRecord {
                id: r.get(0)?, task_id: r.get(1)?, attempt: r.get(2)?, kind: r.get(3)?, status: r.get(4)?,
                started_at: r.get(5)?, ended_at: r.get(6)?, exit_code: r.get(7)?, failure_sig: r.get(8)?,
                verify_status: r.get(9)?, tree_hash: r.get(10)?, cost_usd: r.get(11)?, tokens: r.get(12)?, summary: r.get(13)?,
                verification: None,
            }))?;
            let mut out = Vec::new();
            for r in rows { out.push(r?); }
            Ok(out)
        }).await.map_err(RpcError::internal)
    }

    pub async fn append_event(
        &self,
        task_id: Option<String>,
        run_id: Option<String>,
        kind: &str,
        payload: Value,
    ) -> RpcResult<EventEnvelope> {
        let k = kind.to_string();
        self.tx(move |conn, _hub| -> anyhow::Result<EventEnvelope> {
            let tx = conn.transaction()?;
            let ev = emit_event_tx(&tx, task_id.as_deref(), run_id.as_deref(), &k, payload)?;
            tx.commit()?;
            _hub.publish_event(ev.clone());
            Ok(ev)
        })
        .await
        .map_err(RpcError::internal)
    }

    pub async fn events_after(
        &self,
        task_id: Option<String>,
        after_seq: i64,
        limit: i64,
    ) -> RpcResult<Vec<EventEnvelope>> {
        Ok(self.events_after_page(task_id, after_seq, limit).await?.0)
    }

    pub async fn events_after_page(
        &self,
        task_id: Option<String>,
        after_seq: i64,
        limit: i64,
    ) -> RpcResult<(Vec<EventEnvelope>, bool)> {
        let lim = limit.clamp(1, 500);
        let fetch = lim + 1;
        self.db.run(move |conn| -> anyhow::Result<(Vec<EventEnvelope>, bool)> {
            let mut out = Vec::new();
            if let Some(tid) = task_id.filter(|s| !s.is_empty()) {
                let mut stmt = conn.prepare("SELECT seq,task_id,task_seq,run_id,kind,ts,payload_json FROM events WHERE task_id=? AND seq > ? ORDER BY seq ASC LIMIT ?")?;
                let rows = stmt.query_map(params![tid, after_seq, fetch], event_from_row)?;
                for r in rows { out.push(r?); }
            } else {
                let mut stmt = conn.prepare("SELECT seq,task_id,task_seq,run_id,kind,ts,payload_json FROM events WHERE seq > ? ORDER BY seq ASC LIMIT ?")?;
                let rows = stmt.query_map(params![after_seq, fetch], event_from_row)?;
                for r in rows { out.push(r?); }
            }
            let has_more = out.len() as i64 > lim;
            if has_more {
                out.truncate(lim as usize);
            }
            Ok((out, has_more))
        }).await.map_err(RpcError::internal)
    }

    pub async fn upsert_hypothesis(
        &self,
        task_id: &str,
        id: &str,
        statement: &str,
        status: &str,
        evidence: &str,
    ) -> RpcResult<()> {
        let tid = task_id.to_string();
        let hid = id.to_string();
        let st = truncate_chars(statement, 2048);
        let sta = status.to_string();
        let ev = truncate_chars(evidence, 8192);
        self.tx(move |conn, _hub| -> anyhow::Result<()> {
            let tx = conn.transaction()?;
            let now = now_ms();
            tx.execute("INSERT INTO hypotheses(id,task_id,statement,status,evidence,created_at,updated_at) VALUES (?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET status=excluded.status, evidence=excluded.evidence, updated_at=excluded.updated_at",
                params![hid, tid, st, sta, ev, now, now])?;
            tx.execute("DELETE FROM hypotheses WHERE task_id=? AND id NOT IN (SELECT id FROM hypotheses WHERE task_id=? ORDER BY updated_at DESC LIMIT 200)", params![tid, tid])?;
            let ev_tx = emit_event_tx(&tx, Some(&tid), None, "hypothesis_recorded", json!({ "id": hid, "statement": st, "status": sta, "evidence": ev }))?;
            tx.commit()?;
            _hub.publish_event(ev_tx.clone());
            Ok(())
        }).await.map_err(RpcError::internal)
    }

    pub async fn add_decision(&self, task_id: &str, title: &str, rationale: &str) -> RpcResult<()> {
        let tid = task_id.to_string();
        let t = truncate_chars(title, 512);
        let r = truncate_chars(rationale, 4096);
        self.db.run(move |conn| -> anyhow::Result<()> {
            let id = new_id("dec");
            conn.execute("INSERT INTO decisions(id,task_id,title,rationale,created_at) VALUES (?,?,?,?,?)", params![id, tid, t, r, now_ms()])?;
            Ok(())
        }).await.map_err(RpcError::internal)
    }

    pub async fn upsert_work_unit(
        &self,
        task_id: &str,
        id: &str,
        title: &str,
        status: &str,
    ) -> RpcResult<()> {
        let tid = task_id.to_string();
        let wid = id.to_string();
        let t = truncate_chars(title, 512);
        let st = status.to_string();
        self.db.run(move |conn| -> anyhow::Result<()> {
            conn.execute("INSERT INTO work_units(id,task_id,title,status,updated_at) VALUES (?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET title=excluded.title, status=excluded.status, updated_at=excluded.updated_at",
                params![wid, tid, t, st, now_ms()])?;
            Ok(())
        }).await.map_err(RpcError::internal)
    }

    pub async fn save_verification(&self, v: &VerificationRecord) -> RpcResult<()> {
        let v = v.clone();
        self.tx(move |conn, _hub| -> anyhow::Result<()> {
            let tx = conn.transaction()?;
            tx.execute("INSERT INTO verifications(id,task_id,run_id,attempt,status,commands_json,tree_hash,baseline_tree_hash,protected_violations_json,log_digest_json,log_artifact_id,created_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?)",
                params![v.id, v.task_id, v.run_id, v.attempt, v.status, serde_json::to_string(&v.commands)?, v.tree_hash, v.baseline_tree_hash, serde_json::to_string(&v.protected_violations)?, serde_json::to_string(&v.log_digest)?, v.log_artifact_id, v.created_at])?;
            let ev_tx = emit_event_tx(&tx, Some(&v.task_id), v.run_id.as_deref(), "verification_completed", serde_json::to_value(&v).unwrap_or(Value::Null))?;
            tx.commit()?;
            _hub.publish_event(ev_tx.clone());
            Ok(())
        }).await.map_err(RpcError::internal)
    }

    pub async fn list_verifications(
        &self,
        task_id: &str,
        limit: i64,
    ) -> RpcResult<Vec<VerificationRecord>> {
        let tid = task_id.to_string();
        let lim = limit.clamp(1, 100);
        self.db.run(move |conn| -> anyhow::Result<Vec<VerificationRecord>> {
            let mut stmt = conn.prepare("SELECT id,task_id,run_id,attempt,status,commands_json,tree_hash,baseline_tree_hash,protected_violations_json,log_digest_json,log_artifact_id,created_at FROM verifications WHERE task_id=? ORDER BY created_at DESC, id DESC LIMIT ?")?;
            let rows = stmt.query_map(params![tid, lim], |r| {
                let cj: String = r.get(5)?;
                let pvj: String = r.get(8)?;
                let ldj: String = r.get(9)?;
                Ok(VerificationRecord {
                    id: r.get(0)?, task_id: r.get(1)?, run_id: r.get(2)?, attempt: r.get(3)?, status: r.get(4)?,
                    commands: serde_json::from_str(&cj).unwrap_or_default(), tree_hash: r.get(6)?, baseline_tree_hash: r.get(7)?,
                    protected_violations: serde_json::from_str(&pvj).unwrap_or_default(),
                    log_digest: serde_json::from_str(&ldj).unwrap_or(Value::Null), log_artifact_id: r.get(10)?, created_at: r.get(11)?,
                })
            })?;
            let mut out = Vec::new();
            for r in rows { out.push(r?); }
            Ok(out)
        }).await.map_err(RpcError::internal)
    }

    pub async fn insert_checkpoint(&self, cp: &CheckpointRecord) -> RpcResult<CheckpointRecord> {
        let cp = cp.clone();
        self.tx(move |conn, _hub| -> anyhow::Result<CheckpointRecord> {
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO checkpoints(id,task_id,run_id,attempt,tree_oid,tree_hash,ref_name,created_at) VALUES (?,?,?,?,?,?,?,?)",
                params![cp.id, cp.task_id, cp.run_id, cp.attempt, cp.tree_oid, cp.tree_hash, cp.ref_name, cp.created_at],
            )?;
            let ev_tx = emit_event_tx(
                &tx,
                Some(&cp.task_id),
                Some(&cp.run_id),
                "checkpoint_created",
                serde_json::to_value(&cp).unwrap_or(Value::Null),
            )?;
            tx.commit()?;
            _hub.publish_event(ev_tx);
            Ok(cp)
        }).await.map_err(RpcError::internal)
    }

    pub async fn list_checkpoints(
        &self,
        task_id: &str,
        limit: i64,
    ) -> RpcResult<Vec<CheckpointRecord>> {
        let tid = task_id.to_string();
        let lim = limit.clamp(1, 200);
        self.db.run(move |conn| -> anyhow::Result<Vec<CheckpointRecord>> {
            let mut stmt = conn.prepare(
                "SELECT id,task_id,run_id,attempt,tree_oid,tree_hash,ref_name,created_at FROM checkpoints WHERE task_id=? ORDER BY created_at DESC, id DESC LIMIT ?",
            )?;
            let rows = stmt.query_map(params![tid, lim], |r| {
                Ok(CheckpointRecord {
                    id: r.get(0)?,
                    task_id: r.get(1)?,
                    run_id: r.get(2)?,
                    attempt: r.get(3)?,
                    tree_oid: r.get(4)?,
                    tree_hash: r.get(5)?,
                    ref_name: r.get(6)?,
                    created_at: r.get(7)?,
                })
            })?;
            let mut out = Vec::new();
            for r in rows { out.push(r?); }
            Ok(out)
        }).await.map_err(RpcError::internal)
    }

    pub async fn get_checkpoint(&self, checkpoint_id: &str) -> RpcResult<Option<CheckpointRecord>> {
        let cid = checkpoint_id.to_string();
        self.db.run(move |conn| -> anyhow::Result<Option<CheckpointRecord>> {
            Ok(conn.query_row(
                "SELECT id,task_id,run_id,attempt,tree_oid,tree_hash,ref_name,created_at FROM checkpoints WHERE id=?",
                params![cid],
                |r| {
                    Ok(CheckpointRecord {
                        id: r.get(0)?,
                        task_id: r.get(1)?,
                        run_id: r.get(2)?,
                        attempt: r.get(3)?,
                        tree_oid: r.get(4)?,
                        tree_hash: r.get(5)?,
                        ref_name: r.get(6)?,
                        created_at: r.get(7)?,
                    })
                },
            ).optional()?)
        }).await.map_err(RpcError::internal)
    }

    pub async fn prune_old_checkpoints(
        &self,
        task_id: &str,
        keep: usize,
    ) -> RpcResult<Vec<CheckpointRecord>> {
        let tid = task_id.to_string();
        let keep_i64 = keep as i64;
        self.db.run(move |conn| -> anyhow::Result<Vec<CheckpointRecord>> {
            let tx = conn.transaction()?;
            let to_delete: Vec<CheckpointRecord> = {
                let mut stmt = tx.prepare(
                    "SELECT id,task_id,run_id,attempt,tree_oid,tree_hash,ref_name,created_at FROM checkpoints \
                     WHERE task_id=?1 AND id NOT IN (SELECT id FROM checkpoints WHERE task_id=?1 ORDER BY created_at DESC, id DESC LIMIT ?2)",
                )?;
                let rows = stmt.query_map(params![tid, keep_i64], |r| {
                    Ok(CheckpointRecord {
                        id: r.get(0)?,
                        task_id: r.get(1)?,
                        run_id: r.get(2)?,
                        attempt: r.get(3)?,
                        tree_oid: r.get(4)?,
                        tree_hash: r.get(5)?,
                        ref_name: r.get(6)?,
                        created_at: r.get(7)?,
                    })
                })?;
                let mut out = Vec::new();
                for r in rows { out.push(r?); }
                out
            };
            for cp in &to_delete {
                tx.execute("DELETE FROM checkpoints WHERE id=?", params![cp.id])?;
            }
            tx.commit()?;
            Ok(to_delete)
        }).await.map_err(RpcError::internal)
    }

    pub async fn delete_task_checkpoints(&self, task_id: &str) -> RpcResult<Vec<CheckpointRecord>> {
        let tid = task_id.to_string();
        self.db.run(move |conn| -> anyhow::Result<Vec<CheckpointRecord>> {
            let tx = conn.transaction()?;
            let existing: Vec<CheckpointRecord> = {
                let mut stmt = tx.prepare(
                    "SELECT id,task_id,run_id,attempt,tree_oid,tree_hash,ref_name,created_at FROM checkpoints WHERE task_id=?",
                )?;
                let rows = stmt.query_map(params![tid], |r| {
                    Ok(CheckpointRecord {
                        id: r.get(0)?,
                        task_id: r.get(1)?,
                        run_id: r.get(2)?,
                        attempt: r.get(3)?,
                        tree_oid: r.get(4)?,
                        tree_hash: r.get(5)?,
                        ref_name: r.get(6)?,
                        created_at: r.get(7)?,
                    })
                })?;
                let mut out = Vec::new();
                for r in rows { out.push(r?); }
                out
            };
            tx.execute("DELETE FROM checkpoints WHERE task_id=?", params![tid])?;
            tx.commit()?;
            Ok(existing)
        }).await.map_err(RpcError::internal)
    }

    pub async fn record_workspace_rewound(
        &self,
        task_id: &str,
        cp: &CheckpointRecord,
        restored_tree_hash: &str,
        removed_files: &[String],
    ) -> RpcResult<TaskRecord> {
        let tid = task_id.to_string();
        let cp = cp.clone();
        let rth = restored_tree_hash.to_string();
        let removed = removed_files.to_vec();
        self.tx(move |conn, _hub| -> anyhow::Result<TaskRecord> {
            let tx = conn.transaction()?;
            let now = now_ms();
            tx.execute(
                "UPDATE tasks SET repeat_fail_count=0, failure_sig='', active_run_id=NULL, \
                 status=CASE WHEN status IN ('running','repairing','verifying','stagnated','failed','budget_exhausted','paused') THEN 'ready' ELSE status END, \
                 updated_at=?1 WHERE id=?2",
                params![now, tid],
            )?;
            let task: TaskRecord = tx.query_row(&format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS), params![tid], task_from_row)?;
            let ev_tx = emit_event_tx(
                &tx,
                Some(&tid),
                Some(&cp.run_id),
                "workspace_rewound",
                json!({
                    "checkpointId": cp.id,
                    "runId": cp.run_id,
                    "attempt": cp.attempt,
                    "treeOid": cp.tree_oid,
                    "treeHash": cp.tree_hash,
                    "restoredTreeHash": rth,
                    "removedFiles": removed,
                }),
            )?;
            tx.commit()?;
            _hub.publish_event(ev_tx);
            Ok(task)
        }).await
    }

    pub async fn archive_or_delete_task(&self, task_id: &str, delete: bool) -> RpcResult<()> {
        let tid = task_id.to_string();
        self.tx(move |conn, _hub| -> anyhow::Result<()> {
            let tx = conn.transaction()?;
            let now = now_ms();
            if delete {
                tx.execute("DELETE FROM checkpoints WHERE task_id=?", params![tid])?;
                tx.execute("DELETE FROM runs WHERE task_id=?", params![tid])?;
                tx.execute("DELETE FROM verifications WHERE task_id=?", params![tid])?;
                tx.execute("DELETE FROM hypotheses WHERE task_id=?", params![tid])?;
                tx.execute("DELETE FROM decisions WHERE task_id=?", params![tid])?;
                tx.execute("DELETE FROM work_units WHERE task_id=?", params![tid])?;
                tx.execute("DELETE FROM steer_items WHERE task_id=?", params![tid])?;
                tx.execute("DELETE FROM gates WHERE task_id=?", params![tid])?;
                tx.execute("DELETE FROM events WHERE task_id=?", params![tid])?;
                tx.execute("DELETE FROM tasks WHERE id=?", params![tid])?;
                tx.commit()?;
            } else {
                tx.execute("UPDATE tasks SET status='archived', active_run_id=NULL, updated_at=?1 WHERE id=?2", params![now, tid])?;
                let ev_tx = emit_event_tx(&tx, Some(&tid), None, "task_archived", json!({ "taskId": tid }))?;
                tx.commit()?;
                _hub.publish_event(ev_tx);
            }
            Ok(())
        }).await
    }

    pub async fn list_hypotheses(&self, task_id: &str) -> RpcResult<Vec<HypothesisRecord>> {
        let tid = task_id.to_string();
        self.db.run(move |conn| -> anyhow::Result<Vec<HypothesisRecord>> {
            let mut stmt = conn.prepare("SELECT id,task_id,statement,status,evidence,created_at,updated_at FROM hypotheses WHERE task_id=? ORDER BY updated_at DESC LIMIT 200")?;
            let rows = stmt.query_map(params![tid], |r| Ok(HypothesisRecord {
                id: r.get(0)?, task_id: r.get(1)?, statement: r.get(2)?, status: r.get(3)?, evidence: r.get(4)?, created_at: r.get(5)?, updated_at: r.get(6)?,
            }))?;
            let mut out = Vec::new();
            for r in rows { out.push(r?); }
            Ok(out)
        }).await.map_err(RpcError::internal)
    }

    pub async fn list_decisions(&self, task_id: &str) -> RpcResult<Vec<DecisionRecord>> {
        let tid = task_id.to_string();
        self.db.run(move |conn| -> anyhow::Result<Vec<DecisionRecord>> {
            let mut stmt = conn.prepare("SELECT id,task_id,title,rationale,created_at FROM decisions WHERE task_id=? ORDER BY created_at DESC LIMIT 100")?;
            let rows = stmt.query_map(params![tid], |r| Ok(DecisionRecord { id: r.get(0)?, task_id: r.get(1)?, title: r.get(2)?, rationale: r.get(3)?, created_at: r.get(4)? }))?;
            let mut out = Vec::new();
            for r in rows { out.push(r?); }
            Ok(out)
        }).await.map_err(RpcError::internal)
    }

    pub async fn list_work_units(&self, task_id: &str) -> RpcResult<Vec<WorkUnitRecord>> {
        let tid = task_id.to_string();
        self.db.run(move |conn| -> anyhow::Result<Vec<WorkUnitRecord>> {
            let mut stmt = conn.prepare("SELECT id,task_id,title,status,updated_at FROM work_units WHERE task_id=? ORDER BY updated_at DESC LIMIT 100")?;
            let rows = stmt.query_map(params![tid], |r| Ok(WorkUnitRecord { id: r.get(0)?, task_id: r.get(1)?, title: r.get(2)?, status: r.get(3)?, updated_at: r.get(4)? }))?;
            let mut out = Vec::new();
            for r in rows { out.push(r?); }
            Ok(out)
        }).await.map_err(RpcError::internal)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_gate(
        &self,
        task_id: Option<String>,
        kind: &str,
        title: &str,
        summary: &str,
        risk_class: &str,
        action: &Value,
        choices: Vec<GateChoice>,
        recommended: Option<String>,
        context: Value,
        idempotency_key: Option<String>,
    ) -> RpcResult<(GateRecord, bool)> {
        let kd = kind.to_string();
        let tt = truncate_chars(title, 512);
        let sm = truncate_chars(summary, 4096);
        let rc = risk_class.to_string();
        let cj = serde_json::to_string(&choices).unwrap_or_else(|_| "[]".into());
        let cx = serde_json::to_string(&context).unwrap_or_else(|_| "{}".into());
        let ad = action_digest(action);
        let act = action.clone();
        self.tx(move |conn, _hub| -> anyhow::Result<(GateRecord, bool)> {
            let tx = conn.transaction()?;
            if let Some(k) = &idempotency_key {
                let ex: Option<GateRecord> = tx.query_row(&format!("SELECT {} FROM gates WHERE idempotency_key = ?", GATE_COLS), params![k], gate_from_row).optional()?;
                if let Some(g) = ex {
                    tx.commit()?;
                    return Ok((g, true));
                }
            }
            let id = new_id("gate");
            let now = now_ms();
            tx.execute("INSERT INTO gates(id,task_id,kind,status,title,summary,risk_class,action_digest,choices_json,recommended,context_json,created_at,idempotency_key) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)",
                params![id, task_id, kd, "open", tt, sm, rc, ad, cj, recommended, cx, now, idempotency_key])?;
            if let Some(tid_str) = &task_id {
                tx.execute("UPDATE tasks SET status='waiting_gate', updated_at=? WHERE id=? AND status IN ('running','verifying','repairing')", params![now, tid_str])?;
            }
            let g: GateRecord = tx.query_row(&format!("SELECT {} FROM gates WHERE id = ?", GATE_COLS), params![id], gate_from_row)?;
            let ev_tx = emit_event_tx(&tx, g.task_id.as_deref(), None, "gate_opened", json!({ "gate": g, "action": act }))?;
            tx.commit()?;
            _hub.publish_event(ev_tx.clone());
            Ok((g, false))
        }).await.map_err(RpcError::internal)
    }

    pub async fn resolve_gate(&self, req: &GateResolveRequest) -> RpcResult<GateRecord> {
        self.resolve_gate_with_transition(req).await.map(|(g, _)| g)
    }

    pub async fn resolve_gate_with_transition(
        &self,
        req: &GateResolveRequest,
    ) -> RpcResult<(GateRecord, bool)> {
        let r = req.clone();
        self.tx(move |conn, _hub| -> anyhow::Result<(GateRecord, bool)> {
            let tx = conn.transaction()?;
            let g: Option<GateRecord> = tx.query_row(&format!("SELECT {} FROM gates WHERE id = ?", GATE_COLS), params![r.gate_id], gate_from_row).optional()?;
            let Some(g) = g else {
                return Err(anyhow::anyhow!("GATE_NOT_FOUND:gate not found"));
            };
            if g.status != "open" {
                if g.choice.as_deref() == Some(r.choice.as_str()) {
                    tx.commit()?;
                    return Ok((g, false));
                }
                return Err(anyhow::anyhow!("GATE_ALREADY_RESOLVED:gate {} already {}", g.id, g.status));
            }
            if let Some(exp) = r.expected_revision
                && exp != g.revision {
                    return Err(anyhow::anyhow!("VERSION_CONFLICT:gate revision mismatch"));
                }
            if let Some(d) = &r.action_digest
                && d != &g.action_digest {
                    return Err(anyhow::anyhow!("VERSION_CONFLICT:gate actionDigest mismatch"));
                }
            if !g.choices.is_empty() && !g.choices.iter().any(|c| c.id == r.choice) {
                let allowed: Vec<&str> = g.choices.iter().map(|c| c.id.as_str()).collect();
                return Err(anyhow::anyhow!("INVALID_INPUT:choice '{}' 不在该门禁允许的选项内（可选: {}）", r.choice, allowed.join(", ")));
            }
            let now = now_ms();
            let changed = tx.execute("UPDATE gates SET status='resolved', choice=?, revision=revision+1, resolved_at=? WHERE id=? AND status='open'",
                params![r.choice, now, r.gate_id])?;
            if changed == 0 {
                return Err(anyhow::anyhow!("GATE_ALREADY_RESOLVED:gate {} already resolved", g.id));
            }
            if let Some(note) = &r.note {
                tx.execute("INSERT INTO gate_notes(gate_id,note) VALUES (?,?) ON CONFLICT(gate_id) DO UPDATE SET note=excluded.note", params![r.gate_id, note])?;
            }
            let updated: GateRecord = tx.query_row(&format!("SELECT {} FROM gates WHERE id = ?", GATE_COLS), params![r.gate_id], gate_from_row)?;
            let choice_label = g
                .choices
                .iter()
                .find(|c| c.id == r.choice)
                .map(|c| c.label.trim())
                .filter(|lbl| !lbl.is_empty());
            let mut ev_payload = json!({
                "gateId": updated.id,
                "choice": updated.choice,
                "revision": updated.revision
            });
            if let Some(lbl) = choice_label {
                ev_payload["choiceLabel"] = json!(lbl);
            }
            let ev_tx = emit_event_tx(&tx, updated.task_id.as_deref(), None, "gate_resolved", ev_payload)?;
            tx.commit()?;
            _hub.publish_event(ev_tx.clone());
            Ok((updated, true))
        }).await
    }

    pub async fn cancel_gate_from_driver(&self, gate_id: &str) -> RpcResult<Option<GateRecord>> {
        let gid = gate_id.to_string();
        self.tx(move |conn, hub| -> anyhow::Result<Option<GateRecord>> {
            let tx = conn.transaction()?;
            let changed = tx.execute("UPDATE gates SET status='cancelled', revision=revision+1, resolved_at=? WHERE id=? AND status='open'", params![now_ms(), gid])?;
            if changed == 0 {
                tx.commit()?;
                return Ok(None);
            }
            let g: GateRecord = tx.query_row(&format!("SELECT {} FROM gates WHERE id = ?", GATE_COLS), params![gid], gate_from_row)?;
            let ev = emit_event_tx(&tx, g.task_id.as_deref(), None, "gate_cancelled", json!({ "gateId": g.id, "revision": g.revision }))?;
            tx.commit()?;
            hub.publish_event(ev);
            Ok(Some(g))
        }).await
    }

    pub async fn get_gate_note(&self, gate_id: &str) -> Option<String> {
        let gid = gate_id.to_string();
        self.db
            .run(move |conn| -> anyhow::Result<Option<String>> {
                let s: Option<String> = conn
                    .query_row(
                        "SELECT note FROM gate_notes WHERE gate_id=?",
                        params![gid],
                        |r| r.get(0),
                    )
                    .optional()?;
                Ok(s)
            })
            .await
            .ok()
            .flatten()
    }

    pub async fn get_gate(&self, gate_id: &str) -> RpcResult<Option<GateRecord>> {
        let gid = gate_id.to_string();
        self.db
            .run(move |conn| -> anyhow::Result<Option<GateRecord>> {
                Ok(conn
                    .query_row(
                        &format!("SELECT {} FROM gates WHERE id = ?", GATE_COLS),
                        params![gid],
                        gate_from_row,
                    )
                    .optional()?)
            })
            .await
            .map_err(RpcError::internal)
    }

    pub async fn get_gate_context(&self, gate_id: &str) -> Value {
        let gid = gate_id.to_string();
        let s = self
            .db
            .run(move |conn| -> anyhow::Result<String> {
                Ok(conn
                    .query_row(
                        "SELECT context_json FROM gates WHERE id=?",
                        params![gid],
                        |r| r.get(0),
                    )
                    .unwrap_or_else(|_| "{}".into()))
            })
            .await
            .unwrap_or_else(|_| "{}".into());
        serde_json::from_str(&s).unwrap_or_else(|_| json!({}))
    }

    pub async fn list_gates(
        &self,
        status: Option<String>,
        task_id: Option<String>,
        limit: i64,
    ) -> RpcResult<Vec<GateRecord>> {
        let lim = limit.clamp(1, 500);
        self.db
            .run(move |conn| -> anyhow::Result<Vec<GateRecord>> {
                let mut sql = format!("SELECT {} FROM gates", GATE_COLS);
                let mut binds: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
                let mut conds = Vec::new();
                if let Some(st) = status.clone().filter(|s| !s.is_empty() && s != "all") {
                    conds.push("status = ?");
                    binds.push(Box::new(st));
                }
                if let Some(tid) = task_id.filter(|s| !s.is_empty()) {
                    conds.push("task_id = ?");
                    binds.push(Box::new(tid));
                }
                if !conds.is_empty() {
                    sql.push_str(" WHERE ");
                    sql.push_str(&conds.join(" AND "));
                }
                sql.push_str(if status.as_deref() == Some("open") {
                    " ORDER BY created_at ASC, id ASC LIMIT ?"
                } else {
                    " ORDER BY created_at DESC, id DESC LIMIT ?"
                });
                binds.push(Box::new(lim));
                let refs: Vec<&dyn rusqlite::ToSql> = binds.iter().map(|b| b.as_ref()).collect();
                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt.query_map(refs.as_slice(), gate_from_row)?;
                let mut out = Vec::new();
                for r in rows {
                    out.push(r?);
                }
                Ok(out)
            })
            .await
            .map_err(RpcError::internal)
    }

    pub async fn enqueue_steer(&self, task_id: &str, text: &str, mode: &str) -> RpcResult<String> {
        let tid = task_id.to_string();
        let tx_text = truncate_chars(text, 32768);
        let m = mode.to_string();
        self.db.run(move |conn| -> anyhow::Result<String> {
            let id = new_id("st");
            conn.execute("INSERT INTO steer_items(id,task_id,text,mode,status,created_at) VALUES (?,?,?,?, 'queued', ?)", params![id, tid, tx_text, m, now_ms()])?;
            Ok(id)
        }).await.map_err(RpcError::internal)
    }

    pub async fn drain_queued_steer(
        &self,
        task_id: &str,
        limit: i64,
    ) -> RpcResult<Vec<(String, String)>> {
        let tid = task_id.to_string();
        self.db.run(move |conn| -> anyhow::Result<Vec<(String, String)>> {
            let tx = conn.transaction()?;
            let mut items = Vec::new();
            {
                let mut stmt = tx.prepare("SELECT id,text FROM steer_items WHERE task_id=? AND status='queued' ORDER BY created_at ASC LIMIT ?")?;
                let rows = stmt.query_map(params![tid, limit], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
                for r in rows { items.push(r?); }
            }
            for (id, _) in &items {
                tx.execute("UPDATE steer_items SET status='consumed', consumed_at=? WHERE id=?", params![now_ms(), id])?;
            }
            tx.commit()?;
            Ok(items)
        }).await.map_err(RpcError::internal)
    }

    /// Read-only view of queued steer items. Items stay 'queued' until explicitly acknowledged via
    /// consume_steer_ids, so a workflow tick that does not start any agent node never drops user directives.
    pub async fn peek_queued_steer(&self, task_id: &str, limit: i64) -> Vec<(String, String)> {
        let tid = task_id.to_string();
        self.db.run(move |conn| -> anyhow::Result<Vec<(String, String)>> {
            let mut stmt = conn.prepare("SELECT id,text FROM steer_items WHERE task_id=?1 AND status='queued' ORDER BY created_at ASC, rowid ASC LIMIT ?2")?;
            let rows = stmt.query_map(params![tid, limit.clamp(1, 200)], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            let mut out = Vec::new();
            for r in rows { out.push(r?); }
            Ok(out)
        }).await.unwrap_or_default()
    }

    pub async fn consume_steer_ids(&self, ids: &[String]) -> RpcResult<usize> {
        if ids.is_empty() {
            return Ok(0);
        }
        let ids_c = ids.to_vec();
        self.db.run(move |conn| -> anyhow::Result<usize> {
            let now = now_ms();
            let mut n = 0usize;
            for id in &ids_c {
                n += conn.execute("UPDATE steer_items SET status='consumed', consumed_at=?1 WHERE id=?2 AND status='queued'", params![now, id])?;
            }
            Ok(n)
        }).await.map_err(RpcError::internal)
    }

    pub async fn mark_gates_consumed(&self, ids: &[String]) -> RpcResult<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let ids_c = ids.to_vec();
        self.db
            .run(move |conn| -> anyhow::Result<()> {
                let now = now_ms();
                for id in &ids_c {
                    conn.execute(
                        "UPDATE gates SET consumed_at=?1 WHERE id=?2 AND consumed_at IS NULL",
                        params![now, id],
                    )?;
                }
                Ok(())
            })
            .await
            .map_err(RpcError::internal)
    }

    pub async fn list_unconsumed_resolved_gates(
        &self,
        task_id: &str,
        kinds: &[&str],
    ) -> Vec<(GateRecord, Value)> {
        if kinds.is_empty() {
            return Vec::new();
        }
        let tid = task_id.to_string();
        let ks: Vec<String> = kinds.iter().map(|s| s.to_string()).collect();
        self.db.run(move |conn| -> anyhow::Result<Vec<(GateRecord, Value)>> {
            let placeholders: Vec<String> = (1..=ks.len()).map(|i| format!("?{}", i + 1)).collect();
            let sql = format!(
                "SELECT id, task_id, kind, status, title, summary, risk_class, action_digest, choices_json, recommended, revision, choice, created_at, resolved_at, context_json \
                 FROM gates WHERE task_id=?1 AND status='resolved' AND consumed_at IS NULL AND kind IN ({}) ORDER BY resolved_at ASC, created_at ASC LIMIT 100",
                placeholders.join(",")
            );
            let mut binds: Vec<Box<dyn rusqlite::ToSql>> = Vec::with_capacity(ks.len() + 1);
            binds.push(Box::new(tid));
            for k in &ks { binds.push(Box::new(k.clone())); }
            let refs: Vec<&dyn rusqlite::ToSql> = binds.iter().map(|b| b.as_ref()).collect();
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(refs.as_slice(), |r| {
                let cj: String = r.get(8)?;
                let cx: String = r.get(14)?;
                Ok((GateRecord {
                    id: r.get(0)?, task_id: r.get(1)?, kind: r.get(2)?, status: r.get(3)?, title: r.get(4)?,
                    summary: r.get(5)?, risk_class: r.get(6)?, action_digest: r.get(7)?,
                    choices: serde_json::from_str(&cj).unwrap_or_default(), recommended: r.get(9)?,
                    revision: r.get(10)?, choice: r.get(11)?, created_at: r.get(12)?, resolved_at: r.get(13)?,
                }, serde_json::from_str::<Value>(&cx).unwrap_or_else(|_| json!({}))))
            })?;
            let mut out = Vec::new();
            for r in rows { out.push(r?); }
            Ok(out)
        }).await.unwrap_or_default()
    }

    pub async fn open_workflow_gate_node_ids(
        &self,
        task_id: &str,
    ) -> std::collections::HashSet<String> {
        let tid = task_id.to_string();
        self.db.run(move |conn| -> anyhow::Result<std::collections::HashSet<String>> {
            let mut stmt = conn.prepare(
                "SELECT DISTINCT json_extract(context_json, '$.nodeId') FROM gates WHERE task_id=?1 AND status='open' AND kind IN ('workflow_node_failed','workflow_approval')"
            )?;
            let rows = stmt.query_map(params![tid], |r| r.get::<_, Option<String>>(0))?;
            let mut out = std::collections::HashSet::new();
            for r in rows.flatten().flatten() { out.insert(r); }
            Ok(out)
        }).await.unwrap_or_default()
    }

    pub async fn has_open_gates(&self, task_id: &str) -> bool {
        let tid = task_id.to_string();
        self.db
            .run(move |conn| -> anyhow::Result<bool> {
                Ok(conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM gates WHERE task_id=?1 AND status='open')",
                    params![tid],
                    |r| r.get::<_, i64>(0),
                )? != 0)
            })
            .await
            .unwrap_or(false)
    }

    pub async fn last_workflow_budget_gate_base(&self, task_id: &str) -> Option<f64> {
        let tid = task_id.to_string();
        self.db.run(move |conn| -> anyhow::Result<Option<f64>> {
            let cx: Option<String> = conn.query_row(
                "SELECT context_json FROM gates WHERE task_id=?1 AND kind='budget' AND json_extract(context_json, '$.workflowBudget')=1 ORDER BY created_at DESC, rowid DESC LIMIT 1",
                params![tid], |r| r.get(0),
            ).optional()?;
            Ok(cx.and_then(|s| serde_json::from_str::<Value>(&s).ok()).and_then(|v| v.get("budgetBase").and_then(Value::as_f64)))
        }).await.ok().flatten()
    }

    pub async fn child_runtime_map(
        &self,
        parent_id: &str,
    ) -> std::collections::HashMap<String, (String, i64)> {
        let p = parent_id.to_string();
        self.db.run(move |conn| -> anyhow::Result<std::collections::HashMap<String, (String, i64)>> {
            let mut stmt = conn.prepare(
                "SELECT t.id, t.status, (SELECT COUNT(*) FROM gates g WHERE g.task_id=t.id AND g.status='open') FROM tasks t WHERE t.parent_task_id=?1 LIMIT 500"
            )?;
            let rows = stmt.query_map(params![p], |r| Ok((r.get::<_, String>(0)?, (r.get::<_, String>(1)?, r.get::<_, i64>(2)?))))?;
            let mut out = std::collections::HashMap::new();
            for r in rows.flatten() { out.insert(r.0, r.1); }
            Ok(out)
        }).await.unwrap_or_default()
    }

    pub async fn cancel_open_workflow_gates(
        &self,
        task_id: &str,
        reason: &str,
    ) -> RpcResult<usize> {
        let tid = task_id.to_string();
        let rsn = truncate_chars(reason, 300).to_string();
        self.tx(move |conn, hub| -> anyhow::Result<usize> {
            let tx = conn.transaction()?;
            let ids: Vec<String> = {
                let mut stmt = tx.prepare("SELECT id FROM gates WHERE task_id=?1 AND status='open' AND kind IN ('workflow_node_failed','workflow_approval','budget')")?;
                let rs = stmt.query_map(params![tid], |r| r.get::<_, String>(0))?;
                rs.collect::<rusqlite::Result<Vec<_>>>()?
            };
            let now = now_ms();
            for gid in &ids {
                let changed = tx.execute("UPDATE gates SET status='cancelled', revision=revision+1, resolved_at=?1 WHERE id=?2 AND status='open'", params![now, gid])?;
                if changed > 0 {
                    let ev = emit_event_tx(&tx, Some(&tid), None, "gate_cancelled", json!({ "gateId": gid, "reason": rsn }))?;
                    hub.publish_event(ev);
                }
            }
            tx.commit()?;
            Ok(ids.len())
        }).await
    }

    pub async fn queued_steer_count(&self, task_id: &str) -> i64 {
        let tid = task_id.to_string();
        self.db
            .run(move |conn| -> anyhow::Result<i64> {
                Ok(conn
                    .query_row(
                        "SELECT COUNT(*) FROM steer_items WHERE task_id=? AND status='queued'",
                        params![tid],
                        |r| r.get(0),
                    )
                    .unwrap_or(0))
            })
            .await
            .unwrap_or(0)
    }

    pub async fn import_pool_slots(
        &self,
        paths: Vec<String>,
        labels: Vec<String>,
        reset_cmd: Option<String>,
    ) -> RpcResult<Vec<PoolSlot>> {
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
        self.db.run(move |conn| -> anyhow::Result<Vec<PoolSlot>> {
            let mut stmt = conn.prepare("SELECT id,root_path,label,state,holder_task_id,lease_expires_at,project_mode FROM pool_slots ORDER BY root_path ASC LIMIT 500")?;
            let rows = stmt.query_map([], pool_from_row)?;
            let mut out = Vec::new();
            for r in rows { out.push(r?); }
            Ok(out)
        }).await.unwrap_or_default()
    }

    pub async fn list_registered_workspace_roots(&self) -> Vec<String> {
        self.db.run(move |conn| -> anyhow::Result<Vec<String>> {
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
        let sid = slot_id.to_string();
        let sid_inner = sid.clone();
        let tid = task_id.to_string();
        let ok = self.db.run(move |conn| -> anyhow::Result<bool> {
            let tx = conn.transaction()?;
            let holder: Option<Option<String>> = tx.query_row("SELECT holder_task_id FROM pool_slots WHERE id=?", params![sid_inner], |r| r.get(0)).optional()?;
            if let Some(h) = holder.flatten()
                && h != tid { return Ok(false); }
            let _ = quarantine;
            tx.execute("UPDATE pool_slots SET state='releasing', holder_task_id=NULL, lease_expires_at=NULL WHERE id=?", params![sid_inner])?;
            tx.execute("DELETE FROM writer_leases WHERE scope=? AND holder_task_id=?", params![format!("slot:{}", sid_inner), tid])?;
            tx.commit()?;
            Ok(true)
        }).await.map_err(RpcError::internal)?;
        if !ok {
            return Err(RpcError::forbidden("不能释放由其他任务持有的目录槽位"));
        }

        let (root_path, reset_cmd): (String, Option<String>) = self
            .db
            .run({
                let sid = sid.clone();
                move |conn| -> anyhow::Result<(String, Option<String>)> {
                    Ok(conn.query_row(
                        "SELECT root_path, reset_cmd FROM pool_slots WHERE id=?",
                        params![sid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )?)
                }
            })
            .await
            .map_err(RpcError::internal)?;

        let mut final_state = if quarantine { "quarantined" } else { "idle" };
        if !quarantine && let Some(cmd) = reset_cmd.filter(|s| !s.trim().is_empty()) {
            let r = crate::verify::run_shell_capture(
                &cmd,
                &std::path::PathBuf::from(&root_path),
                60_000,
            )
            .await;
            if r.exit_code != 0 || r.timed_out {
                final_state = "quarantined";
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
        self.db.run(move |conn| -> anyhow::Result<Vec<DeviceLease>> {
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

    #[allow(clippy::too_many_arguments)]
    pub async fn save_capsule(
        &self,
        task_id: &str,
        from_driver: &str,
        to_driver: &str,
        summary_md: &str,
        est_tokens: i64,
        omitted: i64,
        capsule: &Value,
    ) -> RpcResult<String> {
        let tid = task_id.to_string();
        let fd = from_driver.to_string();
        let td = to_driver.to_string();
        let sm = summary_md.to_string();
        let cj = serde_json::to_string(capsule).unwrap_or_else(|_| "{}".into());
        self.db.run(move |conn| -> anyhow::Result<String> {
            let id = new_id("cap");
            conn.execute("INSERT INTO capsules(id,task_id,from_driver,to_driver,summary_md,estimated_tokens,omitted_count,capsule_json,created_at) VALUES (?,?,?,?,?,?,?,?,?)",
                params![id, tid, fd, td, sm, est_tokens, omitted, cj, now_ms()])?;
            Ok(id)
        }).await.map_err(RpcError::internal)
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

    pub async fn set_task_mobile_spec(&self, task_id: &str, spec_json: &str) -> RpcResult<()> {
        let tid = task_id.to_string();
        let js = truncate_chars(spec_json, 128 * 1024).to_string();
        self.db.run(move |conn| -> anyhow::Result<()> {
            conn.execute("INSERT INTO task_specs(task_id, mobile_spec_json, updated_at) VALUES(?1,?2,?3) ON CONFLICT(task_id) DO UPDATE SET mobile_spec_json=excluded.mobile_spec_json, updated_at=excluded.updated_at", params![tid, js, now_ms()])?;
            Ok(())
        }).await.map_err(RpcError::internal)
    }

    pub async fn get_task_mobile_spec(
        &self,
        task_id: &str,
    ) -> Option<crate::mobile::MobileVerifySpec> {
        let tid = task_id.to_string();
        let row: Option<String> = self
            .db
            .run(move |conn| -> anyhow::Result<Option<String>> {
                Ok(conn
                    .query_row(
                        "SELECT mobile_spec_json FROM task_specs WHERE task_id=?1",
                        params![tid],
                        |r| r.get(0),
                    )
                    .optional()?)
            })
            .await
            .ok()
            .flatten();
        row.and_then(|s| serde_json::from_str(&s).ok())
    }

    pub async fn set_task_workflow_spec(&self, task_id: &str, spec_json: &str) -> RpcResult<()> {
        let tid = task_id.to_string();
        let js = truncate_chars(spec_json, 256 * 1024).to_string();
        self.db.run(move |conn| -> anyhow::Result<()> {
            conn.execute("INSERT INTO task_specs(task_id, workflow_spec_json, updated_at) VALUES(?1,?2,?3) ON CONFLICT(task_id) DO UPDATE SET workflow_spec_json=excluded.workflow_spec_json, updated_at=excluded.updated_at", params![tid, js, now_ms()])?;
            Ok(())
        }).await.map_err(RpcError::internal)
    }

    pub async fn get_workflow_spec(&self, task_id: &str) -> Option<Value> {
        let tid = task_id.to_string();
        let row: Option<String> = self
            .db
            .run(move |conn| -> anyhow::Result<Option<String>> {
                Ok(conn
                    .query_row(
                        "SELECT workflow_spec_json FROM task_specs WHERE task_id=?1",
                        params![tid],
                        |r| r.get(0),
                    )
                    .optional()?)
            })
            .await
            .ok()
            .flatten();
        row.and_then(|s| serde_json::from_str(&s).ok())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn insert_mobile_run(
        &self,
        id: &str,
        task_id: &str,
        platform: &str,
        device_id: &str,
        status: &str,
        summary: &str,
        evidence: &Value,
    ) -> RpcResult<()> {
        let (id_c, tid_c, p_c, d_c, st_c, sm_c, ej_c) = (
            id.to_string(),
            task_id.to_string(),
            platform.to_string(),
            device_id.to_string(),
            status.to_string(),
            truncate_chars(summary, 4000).to_string(),
            evidence.to_string(),
        );
        self.db.run(move |conn| -> anyhow::Result<()> {
            conn.execute("INSERT INTO mobile_runs(id, task_id, platform, device_id, status, summary, evidence_json, created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                params![id_c, tid_c, p_c, d_c, st_c, sm_c, ej_c, now_ms()])?;
            Ok(())
        }).await.map_err(RpcError::internal)
    }

    pub async fn list_mobile_runs(&self, task_id: Option<String>, limit: i64) -> Vec<Value> {
        let lim = limit.clamp(1, 100);
        self.db.run(move |conn| -> anyhow::Result<Vec<Value>> {
            let mut out = Vec::new();
            if let Some(tid) = task_id.filter(|s| !s.is_empty()) {
                let mut stmt = conn.prepare("SELECT evidence_json FROM mobile_runs WHERE task_id=?1 ORDER BY created_at DESC, id DESC LIMIT ?2")?;
                let rows = stmt.query_map(params![tid, lim], |r| r.get::<_, String>(0))?;
                for r in rows.flatten() { if let Ok(v) = serde_json::from_str::<Value>(&r) { out.push(v); } }
            } else {
                let mut stmt = conn.prepare("SELECT evidence_json FROM mobile_runs ORDER BY created_at DESC, id DESC LIMIT ?1")?;
                let rows = stmt.query_map(params![lim], |r| r.get::<_, String>(0))?;
                for r in rows.flatten() { if let Ok(v) = serde_json::from_str::<Value>(&r) { out.push(v); } }
            }
            Ok(out)
        }).await.unwrap_or_default()
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_workflow_node(
        &self,
        parent_id: &str,
        node_id: &str,
        title: &str,
        kind: &str,
        status: &str,
        child_task_id: Option<&str>,
        summary: &str,
        attempt: Option<i64>,
    ) -> RpcResult<()> {
        let (p, n, t, k, s, ct, sm, at) = (
            parent_id.to_string(),
            node_id.to_string(),
            truncate_chars(title, 300).to_string(),
            kind.to_string(),
            status.to_string(),
            child_task_id.map(|s| s.to_string()),
            truncate_chars(summary, 4000).to_string(),
            attempt,
        );
        self.db.run(move |conn| -> anyhow::Result<()> {
            conn.execute(
                "INSERT INTO workflow_nodes(parent_task_id, node_id, title, kind, status, child_task_id, attempt, summary, updated_at) VALUES(?1,?2,?3,?4,?5,?6,COALESCE(?7,0),?8,?9) \
                 ON CONFLICT(parent_task_id, node_id) DO UPDATE SET title=excluded.title, kind=excluded.kind, status=excluded.status, child_task_id=COALESCE(excluded.child_task_id, child_task_id), attempt=COALESCE(?7, attempt), summary=excluded.summary, updated_at=excluded.updated_at",
                params![p, n, t, k, s, ct, at, sm, now_ms()],
            )?;
            Ok(())
        }).await.map_err(RpcError::internal)
    }

    pub async fn list_workflow_nodes(&self, parent_id: &str) -> Vec<Value> {
        let p = parent_id.to_string();
        self.db
            .run(move |conn| -> anyhow::Result<Vec<Value>> { Ok(list_wfn_conn(conn, &p)) })
            .await
            .unwrap_or_default()
    }

    pub async fn list_child_open_gates(&self, parent_id: &str) -> Vec<GateRecord> {
        let p = parent_id.to_string();
        self.db.run(move |conn| -> anyhow::Result<Vec<GateRecord>> {
            let mut stmt = conn.prepare(&format!(
                "SELECT {} FROM gates WHERE status='open' AND task_id IN (SELECT id FROM tasks WHERE parent_task_id=?1) ORDER BY created_at ASC, id ASC LIMIT 200",
                GATE_COLS
            ))?;
            let rows = stmt.query_map(params![p], gate_from_row)?;
            let mut out = Vec::new();
            for r in rows.flatten() { out.push(r); }
            Ok(out)
        }).await.unwrap_or_default()
    }

    pub async fn sum_child_spent(&self, parent_id: &str) -> f64 {
        let p = parent_id.to_string();
        self.db
            .run(move |conn| -> anyhow::Result<f64> {
                Ok(conn
                    .query_row(
                        "SELECT COALESCE(SUM(spent_usd), 0) FROM tasks WHERE parent_task_id=?1",
                        params![p],
                        |r| r.get(0),
                    )
                    .unwrap_or(0.0))
            })
            .await
            .unwrap_or(0.0)
    }

    pub async fn list_child_paused_tasks(&self, parent_id: &str) -> Vec<String> {
        let p = parent_id.to_string();
        self.db.run(move |conn| -> anyhow::Result<Vec<String>> {
            let mut stmt = conn.prepare("SELECT id FROM tasks WHERE parent_task_id=?1 AND status IN ('paused','waiting_gate') LIMIT 100")?;
            let rs = stmt.query_map(params![p], |r| r.get::<_, String>(0))?;
            Ok(rs.flatten().collect())
        }).await.unwrap_or_default()
    }

    pub async fn get_workflow_graph_version(&self, task_id: &str) -> i64 {
        let tid = task_id.to_string();
        self.db
            .run(move |conn| -> anyhow::Result<i64> {
                Ok(conn
                    .query_row(
                        "SELECT workflow_graph_version FROM tasks WHERE id=?",
                        params![tid],
                        |r| r.get(0),
                    )
                    .unwrap_or(1))
            })
            .await
            .unwrap_or(1)
    }

    pub async fn save_workflow_layout(&self, task_id: &str, layout: &Value) -> RpcResult<i64> {
        let tid = task_id.to_string();
        let js = truncate_chars(&layout.to_string(), 256 * 1024).to_string();
        self.db.run(move |conn| -> anyhow::Result<i64> {
            let now = now_ms();
            conn.execute(
                "INSERT INTO task_specs(task_id, layout_json, updated_at) VALUES(?1,?2,?3) ON CONFLICT(task_id) DO UPDATE SET layout_json=excluded.layout_json, updated_at=excluded.updated_at",
                params![tid, js, now],
            )?;
            Ok(now)
        }).await.map_err(RpcError::internal)
    }

    pub async fn get_workflow_layout_and_origin(
        &self,
        task_id: &str,
    ) -> (Value, Option<String>, Option<i64>) {
        let tid = task_id.to_string();
        self.db.run(move |conn| -> anyhow::Result<(Value, Option<String>, Option<i64>)> {
            let row: Option<(Option<String>, Option<String>, Option<i64>)> = conn.query_row(
                "SELECT layout_json, source_template_id, source_template_version FROM task_specs WHERE task_id=?1",
                params![tid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            ).optional()?;
            Ok(match row {
                Some((lj, sid, sver)) => (lj.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_else(|| json!({})), sid, sver),
                None => (json!({}), None, None),
            })
        }).await.unwrap_or_else(|_| (json!({}), None, None))
    }

    pub async fn set_task_workflow_origin_and_layout(
        &self,
        task_id: &str,
        template_id: Option<&str>,
        template_version: Option<i64>,
        layout: Option<&Value>,
    ) -> RpcResult<()> {
        let tid = task_id.to_string();
        let sid = template_id.map(|s| truncate_chars(s, 80).to_string());
        let lj = layout.map(|l| truncate_chars(&l.to_string(), 256 * 1024).to_string());
        self.db.run(move |conn| -> anyhow::Result<()> {
            let now = now_ms();
            conn.execute(
                "INSERT INTO task_specs(task_id, source_template_id, source_template_version, layout_json, updated_at) VALUES(?1,?2,?3,COALESCE(?4,'{}'),?5) \
                 ON CONFLICT(task_id) DO UPDATE SET source_template_id=excluded.source_template_id, source_template_version=excluded.source_template_version, layout_json=CASE WHEN ?4 IS NOT NULL THEN excluded.layout_json ELSE task_specs.layout_json END, updated_at=excluded.updated_at",
                params![tid, sid, template_version, lj, now],
            )?;
            Ok(())
        }).await.map_err(RpcError::internal)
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

    pub async fn recent_events(&self, task_id: &str, limit: i64) -> Vec<EventEnvelope> {
        self.recent_events_page(Some(task_id.to_string()), None, limit)
            .await
            .0
    }

    pub async fn recent_events_page(
        &self,
        task_id: Option<String>,
        before_seq: Option<i64>,
        limit: i64,
    ) -> (Vec<EventEnvelope>, bool) {
        let lim = limit.clamp(1, 500);
        let fetch = lim + 1;
        let before = before_seq.filter(|&s| s > 0);
        self.db.run(move |conn| -> anyhow::Result<(Vec<EventEnvelope>, bool)> {
            let mut out = Vec::new();
            if let Some(tid) = task_id.filter(|s| !s.is_empty()) {
                if let Some(bseq) = before {
                    let mut stmt = conn.prepare("SELECT seq,task_id,task_seq,run_id,kind,ts,payload_json FROM events WHERE task_id=?1 AND seq < ?2 ORDER BY seq DESC LIMIT ?3")?;
                    let rows = stmt.query_map(params![tid, bseq, fetch], event_from_row)?;
                    for r in rows { out.push(r?); }
                } else {
                    let mut stmt = conn.prepare("SELECT seq,task_id,task_seq,run_id,kind,ts,payload_json FROM events WHERE task_id=?1 ORDER BY seq DESC LIMIT ?2")?;
                    let rows = stmt.query_map(params![tid, fetch], event_from_row)?;
                    for r in rows { out.push(r?); }
                }
            } else if let Some(bseq) = before {
                let mut stmt = conn.prepare("SELECT seq,task_id,task_seq,run_id,kind,ts,payload_json FROM events WHERE seq < ?1 ORDER BY seq DESC LIMIT ?2")?;
                let rows = stmt.query_map(params![bseq, fetch], event_from_row)?;
                for r in rows { out.push(r?); }
            } else {
                let mut stmt = conn.prepare("SELECT seq,task_id,task_seq,run_id,kind,ts,payload_json FROM events ORDER BY seq DESC LIMIT ?1")?;
                let rows = stmt.query_map(params![fetch], event_from_row)?;
                for r in rows { out.push(r?); }
            }
            let has_more = out.len() as i64 > lim;
            if has_more {
                out.truncate(lim as usize);
            }
            out.reverse(); // chronological ascending after backward keyset fetch
            Ok((out, has_more))
        }).await.unwrap_or_else(|_| (Vec::new(), false))
    }

    pub async fn last_agent_message(&self, task_id: &str) -> Option<String> {
        let tid = task_id.to_string();
        self.db.run(move |conn| -> anyhow::Result<Option<String>> {
            let pj: Option<String> = conn.query_row("SELECT payload_json FROM events WHERE task_id=?1 AND kind='agent_message' ORDER BY seq DESC LIMIT 1", params![tid], |r| r.get(0)).optional()?;
            Ok(pj)
        }).await.ok().flatten().and_then(|s| {
            let v: Value = serde_json::from_str(&s).ok()?;
            v.get("text").and_then(Value::as_str).map(|t| t.to_string())
        })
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

fn list_wfn_conn(conn: &Connection, parent_id: &str) -> Vec<Value> {
    let mut stmt = match conn.prepare("SELECT node_id, title, kind, status, child_task_id, attempt, summary, updated_at FROM workflow_nodes WHERE parent_task_id=?1 AND status != 'removed' ORDER BY rowid ASC LIMIT 200") {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    let rows = stmt.query_map(params![parent_id], |r| {
        let kind: String = r.get(2)?;
        let kl = crate::workflow::node_kind_label(&kind);
        Ok(json!({
            "nodeId": r.get::<_, String>(0)?, "id": r.get::<_, String>(0)?, "title": r.get::<_, String>(1)?,
            "kind": kind, "kindLabel": kl, "status": r.get::<_, String>(3)?,
            "childTaskId": r.get::<_, Option<String>>(4)?, "attempt": r.get::<_, i64>(5)?,
            "summary": r.get::<_, String>(6)?, "updatedAt": r.get::<_, i64>(7)?,
        }))
    });
    match rows {
        Ok(rs) => rs.flatten().collect(),
        Err(_) => Vec::new(),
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

#[cfg(test)]
mod pagination_tests {
    use super::*;

    #[tokio::test]
    async fn recent_events_page_supports_before_seq_cursor_and_has_more() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("test.db")).await.unwrap();
        let hub = Arc::new(Hub::new());
        let store = Store::new(db, hub);

        let req1: LaunchRequest = serde_json::from_value(json!({
            "goal": "pagination test task 1",
            "cwd": dir.path().to_string_lossy().to_string(),
        }))
        .unwrap();
        let (t1, _) = store.create_task(&req1, "autonomy").await.unwrap();

        let req2: LaunchRequest = serde_json::from_value(json!({
            "goal": "pagination test task 2",
            "cwd": dir.path().to_string_lossy().to_string(),
        }))
        .unwrap();
        let (t2, _) = store.create_task(&req2, "autonomy").await.unwrap();

        for i in 1..=10 {
            store
                .append_event(
                    Some(t1.id.clone()),
                    None,
                    "agent_message",
                    json!({ "text": format!("msg-{i}") }),
                )
                .await
                .unwrap();
        }
        // Interleave another task's events to verify task_id scoping.
        store
            .append_event(
                Some(t2.id.clone()),
                None,
                "agent_message",
                json!({ "text": "other" }),
            )
            .await
            .unwrap();

        // Tail page (no beforeSeq): last 4 events of t1 -> msgs 7..=10, has_more = true
        let (page1, has_more1) = store.recent_events_page(Some(t1.id.clone()), None, 4).await;
        assert_eq!(page1.len(), 4);
        assert!(has_more1);
        let texts1: Vec<&str> = page1
            .iter()
            .map(|e| e.payload["text"].as_str().unwrap())
            .collect();
        assert_eq!(texts1, vec!["msg-7", "msg-8", "msg-9", "msg-10"]);
        assert!(page1.windows(2).all(|w| w[0].seq < w[1].seq));

        // Second page with beforeSeq = oldest seq of page1 -> msgs 3..=6, has_more = true
        let cursor1 = page1[0].seq;
        let (page2, has_more2) = store
            .recent_events_page(Some(t1.id.clone()), Some(cursor1), 4)
            .await;
        assert_eq!(page2.len(), 4);
        assert!(has_more2);
        let texts2: Vec<&str> = page2
            .iter()
            .map(|e| e.payload["text"].as_str().unwrap())
            .collect();
        assert_eq!(texts2, vec!["msg-3", "msg-4", "msg-5", "msg-6"]);

        // Final page with beforeSeq = oldest seq of page2 -> includes task_created + msgs 1..=2, has_more = false
        let cursor2 = page2[0].seq;
        let (page3, has_more3) = store
            .recent_events_page(Some(t1.id.clone()), Some(cursor2), 4)
            .await;
        assert_eq!(page3.len(), 3);
        assert!(!has_more3);
        assert_eq!(page3[0].kind, "task_created");
        assert_eq!(page3[1].payload["text"], "msg-1");
        assert_eq!(page3[2].payload["text"], "msg-2");

        // Forward events_after_page backward compatibility
        let (fwd, fwd_more) = store
            .events_after_page(Some(t1.id.clone()), 0, 6)
            .await
            .unwrap();
        assert_eq!(fwd.len(), 6);
        assert!(fwd_more);
        assert_eq!(fwd[0].kind, "task_created");
        assert_eq!(fwd[1].payload["text"], "msg-1");
        assert_eq!(fwd[5].payload["text"], "msg-5");
    }
}
