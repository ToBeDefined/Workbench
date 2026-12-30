use crate::db::Db;
use crate::hub::Hub;
use std::sync::Arc;
use crate::types::*;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde_json::{json, Value};
use std::path::PathBuf;

const TASK_COLS: &str = "id,title,objective,status,mode,driver_kind,cwd,effective_cwd,workspace_mode,isolation_mode,autonomy_profile,verify_commands_json,protected_paths_json,budget_usd,spent_usd,attempt,max_attempts,thread_id,active_run_id,pool_slot_id,parent_task_id,last_task_seq,created_at,updated_at,failure_sig,repeat_fail_count";
const GATE_COLS: &str = "id,task_id,kind,status,title,summary,risk_class,action_digest,choices_json,recommended,revision,choice,created_at,resolved_at";

fn task_from_row(r: &Row) -> rusqlite::Result<TaskRecord> {
    let vj: String = r.get(11)?;
    let pj: String = r.get(12)?;
    Ok(TaskRecord {
        id: r.get(0)?, title: r.get(1)?, objective: r.get(2)?, status: r.get(3)?, mode: r.get(4)?,
        driver_kind: r.get(5)?, cwd: r.get(6)?, effective_cwd: r.get(7)?, workspace_mode: r.get(8)?,
        isolation_mode: r.get(9)?, autonomy_profile: r.get(10)?,
        verify_commands: serde_json::from_str(&vj).unwrap_or_default(),
        protected_paths: serde_json::from_str(&pj).unwrap_or_default(),
        budget_usd: r.get(13)?, spent_usd: r.get(14)?, attempt: r.get(15)?, max_attempts: r.get(16)?,
        thread_id: r.get(17)?, active_run_id: r.get(18)?, pool_slot_id: r.get(19)?, parent_task_id: r.get(20)?,
        last_seq: r.get(21)?, created_at: r.get(22)?, updated_at: r.get(23)?,
        failure_sig: r.get(24)?, repeat_fail_count: r.get(25)?,
    })
}

fn gate_from_row(r: &Row) -> rusqlite::Result<GateRecord> {
    let cj: String = r.get(8)?;
    Ok(GateRecord {
        id: r.get(0)?, task_id: r.get(1)?, kind: r.get(2)?, status: r.get(3)?, title: r.get(4)?,
        summary: r.get(5)?, risk_class: r.get(6)?, action_digest: r.get(7)?,
        choices: serde_json::from_str(&cj).unwrap_or_default(), recommended: r.get(9)?,
        revision: r.get(10)?, choice: r.get(11)?, created_at: r.get(12)?, resolved_at: r.get(13)?,
    })
}

fn pool_from_row(r: &Row) -> rusqlite::Result<PoolSlot> {
    Ok(PoolSlot {
        id: r.get(0)?, root_path: r.get(1)?, label: r.get(2)?, state: r.get(3)?,
        holder_task_id: r.get(4)?, lease_expires_at: r.get(5)?, project_mode: r.get(6)?,
    })
}

fn dev_from_row(r: &Row) -> rusqlite::Result<DeviceLease> {
    Ok(DeviceLease {
        device_id: r.get(0)?, platform: r.get(1)?, name: r.get(2)?, state: r.get(3)?,
        holder_task_id: r.get(4)?, lease_expires_at: r.get(5)?,
    })
}

fn event_from_row(r: &Row) -> rusqlite::Result<EventEnvelope> {
    let pj: String = r.get(6)?;
    Ok(EventEnvelope {
        seq: r.get(0)?, task_id: r.get(1)?, task_seq: r.get(2)?, run_id: r.get(3)?,
        kind: r.get(4)?, ts: r.get(5)?, payload: serde_json::from_str(&pj).unwrap_or(Value::Null),
    })
}

pub fn emit_event_tx(
    conn: &Connection,
    task_id: Option<&str>,
    run_id: Option<&str>,
    kind: &str,
    payload: Value,
) -> rusqlite::Result<EventEnvelope> {
    let ts = now_ms();
    let mut task_seq = 0i64;
    if let Some(tid) = task_id {
        conn.execute("UPDATE tasks SET last_task_seq = last_task_seq + 1 WHERE id = ?", params![tid])?;
        task_seq = conn.query_row("SELECT last_task_seq FROM tasks WHERE id = ?", params![tid], |r| r.get(0))?;
    }
    let pj = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into());
    conn.execute(
        "INSERT INTO events(task_id, task_seq, run_id, kind, ts, payload_json) VALUES (?,?,?,?,?,?)",
        params![task_id, task_seq, run_id, kind, ts, pj],
    )?;
    let seq = conn.last_insert_rowid();
    if let Some(tid) = task_id {
        conn.execute("UPDATE tasks SET last_event_seq = ? WHERE id = ?", params![seq, tid])?;
    }
    Ok(EventEnvelope {
        seq, task_seq, task_id: task_id.map(|s| s.to_string()), run_id: run_id.map(|s| s.to_string()),
        kind: kind.to_string(), ts, payload,
    })
}

#[derive(Clone)]
pub struct Store {
    pub db: Db,
    pub hub: Arc<Hub>,
}

impl Store {
    pub fn new(db: Db, hub: Arc<Hub>) -> Self { Self { db, hub } }

    pub async fn tx<F, T>(&self, f: F) -> RpcResult<T>
    where
        F: FnOnce(&mut Connection, &Arc<Hub>) -> anyhow::Result<T> + Send + 'static,
        T: Send + 'static,
    {
        let hub = self.hub.clone();
        self.db.run(move |conn| f(conn, &hub)).await.map_err(map_anyhow_err)
    }

    pub async fn create_task(&self, req: &LaunchRequest, mode: &str) -> RpcResult<(TaskRecord, bool)> {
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
        self.db.run(move |conn| -> anyhow::Result<Option<TaskRecord>> {
            Ok(conn.query_row(&format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS), params![id], task_from_row).optional()?)
        }).await.map_err(RpcError::internal)
    }

    pub async fn get_task_by_thread(&self, thread_id: &str) -> RpcResult<Option<TaskRecord>> {
        let tid = thread_id.to_string();
        self.db.run(move |conn| -> anyhow::Result<Option<TaskRecord>> {
            Ok(conn.query_row(&format!("SELECT {} FROM tasks WHERE thread_id = ? ORDER BY updated_at DESC LIMIT 1", TASK_COLS), params![tid], task_from_row).optional()?)
        }).await.map_err(RpcError::internal)
    }

    pub async fn list_tasks(&self, status: Option<String>, limit: i64, cursor_updated_at: Option<i64>, cursor_id: Option<String>) -> RpcResult<Vec<TaskRecord>> {
        let lim = limit.clamp(1, 200);
        self.db.run(move |conn| -> anyhow::Result<Vec<TaskRecord>> {
            let mut sql = format!("SELECT {} FROM tasks", TASK_COLS);
            let mut binds: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
            let mut conds = Vec::new();
            if let Some(st) = status.filter(|s| !s.is_empty() && s != "all") {
                conds.push("status = ?");
                binds.push(Box::new(st));
            }
            if let (Some(ts), Some(id)) = (cursor_updated_at, cursor_id.filter(|s| !s.is_empty())) {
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
            for r in rows { out.push(r?); }
            Ok(out)
        }).await.map_err(RpcError::internal)
    }

    pub async fn update_task_status(&self, id: &str, status: &str, emit_kind: Option<&str>) -> RpcResult<TaskRecord> {
        let id = id.to_string();
        let st = status.to_string();
        let ek = emit_kind.map(|s| s.to_string());
        self.tx(move |conn, _hub| -> anyhow::Result<TaskRecord> {
            let tx = conn.transaction()?;
            tx.execute("UPDATE tasks SET status = ?, updated_at = ? WHERE id = ?", params![st, now_ms(), id])?;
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
            tx.execute(
                "UPDATE tasks SET status=?, effective_cwd=?, attempt=?, spent_usd=?, thread_id=?, active_run_id=?, pool_slot_id=?, failure_sig=?, repeat_fail_count=?, max_attempts=?, updated_at=? WHERE id=?",
                params![status, eff, attempt, spent, thread_id, active_run_id, pool_slot_id, failure_sig, repeat, max_attempts, now_ms(), id],
            )?;
            let t: TaskRecord = tx.query_row(&format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS), params![id], task_from_row)?;
            tx.commit()?;
            Ok(t)
        }).await.map_err(RpcError::internal)
    }

    pub async fn insert_run(&self, id: &str, task_id: &str, attempt: i64, kind: &str, status: &str) -> RpcResult<RunRecord> {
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

    pub async fn finish_run(&self, run_id: &str, status: &str, exit_code: Option<i64>, summary: &str, tree_hash: &str, failure_sig: &str, verify_status: Option<&str>, cost_usd: f64) -> RpcResult<()> {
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

    pub async fn append_event(&self, task_id: Option<String>, run_id: Option<String>, kind: &str, payload: Value) -> RpcResult<EventEnvelope> {
        let k = kind.to_string();
        self.tx(move |conn, _hub| -> anyhow::Result<EventEnvelope> {
            let tx = conn.transaction()?;
            let ev = emit_event_tx(&tx, task_id.as_deref(), run_id.as_deref(), &k, payload)?;
            tx.commit()?;
            _hub.publish_event(ev.clone());
            Ok(ev)
        }).await.map_err(RpcError::internal)
    }

    pub async fn events_after(&self, task_id: Option<String>, after_seq: i64, limit: i64) -> RpcResult<Vec<EventEnvelope>> {
        let lim = limit.clamp(1, 500);
        self.db.run(move |conn| -> anyhow::Result<Vec<EventEnvelope>> {
            let mut out = Vec::new();
            if let Some(tid) = task_id.filter(|s| !s.is_empty()) {
                let mut stmt = conn.prepare("SELECT seq,task_id,task_seq,run_id,kind,ts,payload_json FROM events WHERE task_id=? AND seq > ? ORDER BY seq ASC LIMIT ?")?;
                let rows = stmt.query_map(params![tid, after_seq, lim], event_from_row)?;
                for r in rows { out.push(r?); }
            } else {
                let mut stmt = conn.prepare("SELECT seq,task_id,task_seq,run_id,kind,ts,payload_json FROM events WHERE seq > ? ORDER BY seq ASC LIMIT ?")?;
                let rows = stmt.query_map(params![after_seq, lim], event_from_row)?;
                for r in rows { out.push(r?); }
            }
            Ok(out)
        }).await.map_err(RpcError::internal)
    }

    pub async fn upsert_hypothesis(&self, task_id: &str, id: &str, statement: &str, status: &str, evidence: &str) -> RpcResult<()> {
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

    pub async fn upsert_work_unit(&self, task_id: &str, id: &str, title: &str, status: &str) -> RpcResult<()> {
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

    pub async fn list_verifications(&self, task_id: &str, limit: i64) -> RpcResult<Vec<VerificationRecord>> {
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

    pub async fn create_gate(&self, task_id: Option<String>, kind: &str, title: &str, summary: &str, risk_class: &str, action: &Value, choices: Vec<GateChoice>, recommended: Option<String>, context: Value, idempotency_key: Option<String>) -> RpcResult<(GateRecord, bool)> {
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
        let r = req.clone();
        self.tx(move |conn, _hub| -> anyhow::Result<GateRecord> {
            let tx = conn.transaction()?;
            let g: Option<GateRecord> = tx.query_row(&format!("SELECT {} FROM gates WHERE id = ?", GATE_COLS), params![r.gate_id], gate_from_row).optional()?;
            let Some(g) = g else {
                return Err(anyhow::anyhow!("GATE_NOT_FOUND:gate not found"));
            };
            if g.status != "open" {
                if g.choice.as_deref() == Some(r.choice.as_str()) {
                    tx.commit()?;
                    return Ok(g);
                }
                return Err(anyhow::anyhow!("GATE_ALREADY_RESOLVED:gate {} already {}", g.id, g.status));
            }
            if let Some(exp) = r.expected_revision {
                if exp != g.revision {
                    return Err(anyhow::anyhow!("VERSION_CONFLICT:gate revision mismatch"));
                }
            }
            if let Some(d) = &r.action_digest {
                if d != &g.action_digest {
                    return Err(anyhow::anyhow!("VERSION_CONFLICT:gate actionDigest mismatch"));
                }
            }
            let now = now_ms();
            tx.execute("UPDATE gates SET status='resolved', choice=?, revision=revision+1, resolved_at=? WHERE id=? AND status='open'",
                params![r.choice, now, r.gate_id])?;
            if let Some(note) = &r.note {
                tx.execute("INSERT INTO gate_notes(gate_id,note) VALUES (?,?) ON CONFLICT(gate_id) DO UPDATE SET note=excluded.note", params![r.gate_id, note])?;
            }
            let updated: GateRecord = tx.query_row(&format!("SELECT {} FROM gates WHERE id = ?", GATE_COLS), params![r.gate_id], gate_from_row)?;
            let ev_tx = emit_event_tx(&tx, updated.task_id.as_deref(), None, "gate_resolved", json!({ "gateId": updated.id, "choice": updated.choice, "revision": updated.revision }))?;
            tx.commit()?;
            _hub.publish_event(ev_tx.clone());
            Ok(updated)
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
        self.db.run(move |conn| -> anyhow::Result<Option<String>> {
            let s: Option<String> = conn.query_row("SELECT note FROM gate_notes WHERE gate_id=?", params![gid], |r| r.get(0)).optional()?;
            Ok(s)
        }).await.ok().flatten()
    }

    pub async fn get_gate(&self, gate_id: &str) -> RpcResult<Option<GateRecord>> {
        let gid = gate_id.to_string();
        self.db.run(move |conn| -> anyhow::Result<Option<GateRecord>> {
            Ok(conn.query_row(&format!("SELECT {} FROM gates WHERE id = ?", GATE_COLS), params![gid], gate_from_row).optional()?)
        }).await.map_err(RpcError::internal)
    }

    pub async fn get_gate_context(&self, gate_id: &str) -> Value {
        let gid = gate_id.to_string();
        let s = self.db.run(move |conn| -> anyhow::Result<String> {
            Ok(conn.query_row("SELECT context_json FROM gates WHERE id=?", params![gid], |r| r.get(0)).unwrap_or_else(|_| "{}".into()))
        }).await.unwrap_or_else(|_| "{}".into());
        serde_json::from_str(&s).unwrap_or_else(|_| json!({}))
    }

    pub async fn list_gates(&self, status: Option<String>, task_id: Option<String>, limit: i64) -> RpcResult<Vec<GateRecord>> {
        let lim = limit.clamp(1, 500);
        self.db.run(move |conn| -> anyhow::Result<Vec<GateRecord>> {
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
            sql.push_str(if status.as_deref() == Some("open") { " ORDER BY created_at ASC, id ASC LIMIT ?" } else { " ORDER BY created_at DESC, id DESC LIMIT ?" });
            binds.push(Box::new(lim));
            let refs: Vec<&dyn rusqlite::ToSql> = binds.iter().map(|b| b.as_ref()).collect();
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(refs.as_slice(), gate_from_row)?;
            let mut out = Vec::new();
            for r in rows { out.push(r?); }
            Ok(out)
        }).await.map_err(RpcError::internal)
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

    pub async fn drain_queued_steer(&self, task_id: &str, limit: i64) -> RpcResult<Vec<(String, String)>> {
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

    pub async fn queued_steer_count(&self, task_id: &str) -> i64 {
        let tid = task_id.to_string();
        self.db.run(move |conn| -> anyhow::Result<i64> {
            Ok(conn.query_row("SELECT COUNT(*) FROM steer_items WHERE task_id=? AND status='queued'", params![tid], |r| r.get(0)).unwrap_or(0))
        }).await.unwrap_or(0)
    }

    pub async fn import_pool_slots(&self, paths: Vec<String>, labels: Vec<String>, reset_cmd: Option<String>) -> RpcResult<Vec<PoolSlot>> {
        self.db.run(move |conn| -> anyhow::Result<Vec<PoolSlot>> {
            let tx = conn.transaction()?;
            for (i, p) in paths.iter().enumerate() {
                if p.trim().is_empty() { continue; }
                let label = labels.get(i).cloned().unwrap_or_else(|| format!("slot-{}", i + 1));
                let id = format!("slot_{}", &sha256_hex(p.as_bytes())[..10]);
                tx.execute("INSERT INTO pool_slots(id,root_path,label,state,project_mode,reset_cmd) VALUES (?,?,?, 'idle', 'directory-pool', ?) ON CONFLICT(root_path) DO UPDATE SET label=excluded.label",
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

    pub async fn acquire_pool_slot(&self, task_id: &str, preferred_id: Option<String>, ttl_ms: i64) -> RpcResult<PoolSlot> {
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

    pub async fn release_pool_slot(&self, slot_id: &str, task_id: &str, quarantine: bool) -> RpcResult<()> {
        let sid = slot_id.to_string();
        let tid = task_id.to_string();
        let ok = self.db.run(move |conn| -> anyhow::Result<bool> {
            let tx = conn.transaction()?;
            let holder: Option<Option<String>> = tx.query_row("SELECT holder_task_id FROM pool_slots WHERE id=?", params![sid], |r| r.get(0)).optional()?;
            if let Some(h) = holder.flatten() {
                if h != tid { return Ok(false); }
            }
            let st = if quarantine { "quarantined" } else { "idle" };
            tx.execute("UPDATE pool_slots SET state=?, holder_task_id=NULL, lease_expires_at=NULL WHERE id=?", params![st, sid])?;
            tx.execute("DELETE FROM writer_leases WHERE scope=? AND holder_task_id=?", params![format!("slot:{}", sid), tid])?;
            tx.commit()?;
            Ok(true)
        }).await.map_err(RpcError::internal)?;
        if ok { Ok(()) } else { Err(RpcError::forbidden("不能释放由其他任务持有的目录槽位")) }
    }

    pub async fn acquire_writer_lease(&self, scope: &str, task_id: &str, ttl_ms: i64) -> RpcResult<()> {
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
            Some(h) if h != task_id => Err(RpcError::conflict("WORKSPACE_BUSY", format!("写者租约已被任务 {} 持有", h))),
            _ => Ok(()),
        }
    }

    pub async fn release_writer_lease(&self, scope: &str, task_id: &str) -> RpcResult<()> {
        let sc = scope.to_string();
        let tid = task_id.to_string();
        self.db.run(move |conn| -> anyhow::Result<()> {
            conn.execute("DELETE FROM writer_leases WHERE scope=? AND holder_task_id=?", params![sc, tid])?;
            Ok(())
        }).await.map_err(RpcError::internal)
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

    pub async fn acquire_device(&self, device_id: &str, task_id: &str, ttl_ms: i64) -> RpcResult<DeviceLease> {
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
        if res.1 { Ok(res.0) } else { Err(RpcError::conflict("WORKSPACE_BUSY", "设备已被其他任务占用")) }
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

    pub async fn save_capsule(&self, task_id: &str, from_driver: &str, to_driver: &str, summary_md: &str, est_tokens: i64, omitted: i64, capsule: &Value) -> RpcResult<String> {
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
                    if let Ok(v) = serde_json::from_str::<Value>(&ej) {
                        if let Some(arr) = v.get("screenshots").and_then(Value::as_array) {
                            for p in arr.iter().filter_map(Value::as_str) {
                                let _ = std::fs::remove_file(p);
                            }
                        }
                    }
                    conn.execute("DELETE FROM mobile_runs WHERE id=?", params![rid])?;
                }
            }
            conn.execute("DELETE FROM events WHERE ts < ? AND task_id IS NULL", params![now_ms() - 7 * 86_400_000])?;
            conn.execute("DELETE FROM gates WHERE status != 'open' AND COALESCE(resolved_at, created_at) < ?", params![now_ms() - 90 * 86_400_000])?;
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

    pub async fn get_task_mobile_spec(&self, task_id: &str) -> Option<crate::mobile::MobileVerifySpec> {
        let tid = task_id.to_string();
        let row: Option<String> = self.db.run(move |conn| -> anyhow::Result<Option<String>> {
            Ok(conn.query_row("SELECT mobile_spec_json FROM task_specs WHERE task_id=?1", params![tid], |r| r.get(0)).optional()?)
        }).await.ok().flatten();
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
        let row: Option<String> = self.db.run(move |conn| -> anyhow::Result<Option<String>> {
            Ok(conn.query_row("SELECT workflow_spec_json FROM task_specs WHERE task_id=?1", params![tid], |r| r.get(0)).optional()?)
        }).await.ok().flatten();
        row.and_then(|s| serde_json::from_str(&s).ok())
    }

    pub async fn insert_mobile_run(&self, id: &str, task_id: &str, platform: &str, device_id: &str, status: &str, summary: &str, evidence: &Value) -> RpcResult<()> {
        let (id_c, tid_c, p_c, d_c, st_c, sm_c, ej_c) = (id.to_string(), task_id.to_string(), platform.to_string(), device_id.to_string(), status.to_string(), truncate_chars(summary, 4000).to_string(), evidence.to_string());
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

    pub async fn upsert_workflow_node(&self, parent_id: &str, node_id: &str, title: &str, kind: &str, status: &str, child_task_id: Option<&str>, summary: &str, attempt: Option<i64>) -> RpcResult<()> {
        let (p, n, t, k, s, ct, sm, at) = (parent_id.to_string(), node_id.to_string(), truncate_chars(title, 300).to_string(), kind.to_string(), status.to_string(), child_task_id.map(|s| s.to_string()), truncate_chars(summary, 4000).to_string(), attempt);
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
        self.db.run(move |conn| -> anyhow::Result<Vec<Value>> {
            let mut stmt = conn.prepare("SELECT node_id, title, kind, status, child_task_id, attempt, summary, updated_at FROM workflow_nodes WHERE parent_task_id=?1 ORDER BY rowid ASC LIMIT 100")?;
            let rows = stmt.query_map(params![p], |r| {
                let kind: String = r.get(2)?;
                let kl = match kind.as_str() { "agent" => "智能体实现", "command" => "命令验证", "mobile" => "移动端验收", _ => "节点" };
                Ok(json!({
                    "nodeId": r.get::<_, String>(0)?, "id": r.get::<_, String>(0)?, "title": r.get::<_, String>(1)?,
                    "kind": kind, "kindLabel": kl, "status": r.get::<_, String>(3)?,
                    "childTaskId": r.get::<_, Option<String>>(4)?, "attempt": r.get::<_, i64>(5)?,
                    "summary": r.get::<_, String>(6)?, "updatedAt": r.get::<_, i64>(7)?,
                }))
            })?;
            let mut out = Vec::new();
            for r in rows.flatten() { out.push(r); }
            Ok(out)
        }).await.unwrap_or_default()
    }

    pub async fn recent_events(&self, task_id: &str, limit: i64) -> Vec<EventEnvelope> {
        let tid = task_id.to_string();
        let lim = limit.clamp(1, 500);
        self.db.run(move |conn| -> anyhow::Result<Vec<EventEnvelope>> {
            let mut stmt = conn.prepare("SELECT seq,task_id,task_seq,run_id,kind,ts,payload_json FROM events WHERE task_id=?1 ORDER BY seq DESC LIMIT ?2")?;
            let rows = stmt.query_map(params![tid, lim], event_from_row)?;
            let mut out = Vec::new();
            for r in rows { out.push(r?); }
            out.reverse(); // chronological ascending after backward keyset fetch
            Ok(out)
        }).await.unwrap_or_default()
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
        self.db.run(move |conn| -> anyhow::Result<Option<String>> {
            Ok(conn.query_row("SELECT value FROM meta WHERE key=?1", params![k], |r| r.get(0)).optional()?)
        }).await.ok().flatten()
    }

    pub async fn meta_set(&self, key: &str, value: &str) -> RpcResult<()> {
        let (k, v) = (key.to_string(), truncate_chars(value, 32 * 1024).to_string());
        self.db.run(move |conn| -> anyhow::Result<()> {
            conn.execute("INSERT INTO meta(key, value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", params![k, v])?;
            Ok(())
        }).await.map_err(RpcError::internal)
    }

    pub fn artifacts_dir(&self) -> PathBuf {
        self.db.path().parent().map(|p| p.join("artifacts")).unwrap_or_else(|| PathBuf::from("/tmp/wb-artifacts"))
    }
}


fn map_anyhow_err(e: anyhow::Error) -> RpcError {
    let s = e.to_string();
    if let Some((code, msg)) = s.split_once(':') {
        match code {
            "INVALID_INPUT" => return RpcError::invalid(msg),
            "GATE_NOT_FOUND" => return RpcError::not_found(msg).with_reason("gate_not_found"),
            "GATE_ALREADY_RESOLVED" => return RpcError::conflict("GATE_ALREADY_RESOLVED", msg),
            "VERSION_CONFLICT" => return RpcError::conflict("VERSION_CONFLICT", msg),
            "WORKSPACE_BUSY" => return RpcError::conflict("WORKSPACE_BUSY", msg),
            _ => {}
        }
    }
    RpcError::internal(s)
}
