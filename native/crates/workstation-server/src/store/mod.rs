mod checkpoints;
mod events;
mod gates;
mod leases;
mod policy_rules;
mod tasks;
mod workflows;

pub use policy_rules::canonical_workspace_root;
pub use tasks::ArchiveFilter;

use crate::db::Db;
use crate::hub::Hub;
use crate::types::*;
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

pub struct OverviewSnapshot {
    pub tasks: Vec<TaskRecord>,
    pub open_gates: Vec<GateRecord>,
}

pub struct MissionSnapshot {
    pub task: TaskRecord,
    pub hypotheses: Vec<HypothesisRecord>,
    pub decisions: Vec<DecisionRecord>,
    pub work_units: Vec<WorkUnitRecord>,
    pub verifications: Vec<VerificationRecord>,
    pub runs: Vec<RunRecord>,
    pub open_gates: Vec<GateRecord>,
    pub queued_steer_count: i64,
    pub checkpoints: Vec<CheckpointRecord>,
    pub child_open_gates: Vec<GateRecord>,
    pub workflow_nodes: Vec<Value>,
    pub mobile_runs: Vec<Value>,
}

pub struct WorkflowGraphSnapshot {
    pub task: TaskRecord,
    pub graph_version: i64,
    pub workflow_spec: Option<Value>,
    pub runtime_nodes: Vec<Value>,
    pub child_runtime_map: std::collections::HashMap<String, (String, i64)>,
    pub raw_layout: Value,
    pub source_template_id: Option<String>,
    pub source_template_version: Option<i64>,
    pub has_parent_mobile: bool,
}

pub struct WorkflowNodesSnapshot {
    pub nodes: Vec<Value>,
    pub spec: Option<Value>,
    pub graph_version: i64,
}

pub struct CapsuleInputs {
    pub hypotheses: Vec<HypothesisRecord>,
    pub decisions: Vec<DecisionRecord>,
    pub work_units: Vec<WorkUnitRecord>,
    pub verifications: Vec<VerificationRecord>,
    pub runs: Vec<RunRecord>,
    pub event_count: i64,
}

pub(super) const TASK_COLS: &str = "id,title,objective,status,mode,driver_kind,cwd,effective_cwd,workspace_mode,isolation_mode,autonomy_profile,verify_commands_json,protected_paths_json,budget_usd,spent_usd,attempt,max_attempts,thread_id,active_run_id,pool_slot_id,parent_task_id,last_task_seq,created_at,updated_at,failure_sig,repeat_fail_count,archived_at";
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
        archived_at: r.get(26)?,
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

pub type StatusChangeHook = Arc<dyn Fn(&str, &str) + Send + Sync>;

#[derive(Clone)]
pub struct Store {
    pub db: Db,
    pub hub: Arc<Hub>,
    status_hook: Arc<parking_lot::Mutex<Option<StatusChangeHook>>>,
}

impl Store {
    pub fn new(db: Db, hub: Arc<Hub>) -> Self {
        Self {
            db,
            hub,
            status_hook: Arc::new(parking_lot::Mutex::new(None)),
        }
    }

    pub fn set_status_hook(&self, hook: StatusChangeHook) {
        *self.status_hook.lock() = Some(hook);
    }

    pub(super) fn notify_status_change(&self, task_id: &str, status: &str) {
        let hook = self.status_hook.lock().clone();
        if let Some(cb) = hook {
            cb(task_id, status);
        }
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

    pub async fn get_overview_snapshot(&self, limit: i64) -> RpcResult<OverviewSnapshot> {
        self.get_overview_snapshot_with_filter(limit, ArchiveFilter::ActiveOnly)
            .await
    }

    pub async fn get_overview_snapshot_with_filter(
        &self,
        limit: i64,
        archive_filter: ArchiveFilter,
    ) -> RpcResult<OverviewSnapshot> {
        let lim = limit.clamp(1, 200);
        self.db
            .read(move |conn| -> anyhow::Result<OverviewSnapshot> {
                let tx = conn.transaction_with_behavior(TransactionBehavior::Deferred)?;
                let tasks = tasks::list_tasks_conn(&tx, None, archive_filter, lim, None, None)?;
                let open_gates = gates::list_gates_conn(&tx, Some("open"), None, 500)?;
                tx.commit()?;
                Ok(OverviewSnapshot { tasks, open_gates })
            })
            .await
            .map_err(RpcError::internal)
    }

    pub async fn get_mission_snapshot(&self, task_id: &str) -> RpcResult<Option<MissionSnapshot>> {
        let tid = task_id.to_string();
        self.db
            .read(move |conn| -> anyhow::Result<Option<MissionSnapshot>> {
                let tx = conn.transaction_with_behavior(TransactionBehavior::Deferred)?;
                let Some(task) = tasks::get_task_conn(&tx, &tid)? else {
                    tx.commit()?;
                    return Ok(None);
                };
                let hypotheses = tasks::list_hypotheses_conn(&tx, &tid)?;
                let decisions = tasks::list_decisions_conn(&tx, &tid)?;
                let work_units = tasks::list_work_units_conn(&tx, &tid)?;
                let verifications = tasks::list_verifications_conn(&tx, &tid, 20)?;
                let runs = tasks::recent_runs_conn(&tx, &tid, 30)?;
                let open_gates = gates::list_task_open_gates_conn(&tx, &tid, 100)?;
                let queued_steer_count = gates::queued_steer_count_conn(&tx, &tid);
                let checkpoints = checkpoints::list_checkpoints_conn(&tx, &tid, 50)?;
                let child_open_gates = workflows::list_child_open_gates_conn(&tx, &tid)?;
                let workflow_nodes = workflows::list_wfn_conn(&tx, &tid);
                let mobile_runs = workflows::list_mobile_runs_conn(&tx, Some(&tid), 20)?;
                tx.commit()?;
                Ok(Some(MissionSnapshot {
                    task,
                    hypotheses,
                    decisions,
                    work_units,
                    verifications,
                    runs,
                    open_gates,
                    queued_steer_count,
                    checkpoints,
                    child_open_gates,
                    workflow_nodes,
                    mobile_runs,
                }))
            })
            .await
            .map_err(RpcError::internal)
    }

    pub async fn get_workflow_graph_snapshot(
        &self,
        task_id: &str,
    ) -> RpcResult<Option<WorkflowGraphSnapshot>> {
        let tid = task_id.to_string();
        self.db
            .read(
                move |conn| -> anyhow::Result<Option<WorkflowGraphSnapshot>> {
                    let tx = conn.transaction_with_behavior(TransactionBehavior::Deferred)?;
                    let Some((task, graph_version)) =
                        tasks::get_task_with_graph_version_conn(&tx, &tid)?
                    else {
                        tx.commit()?;
                        return Ok(None);
                    };
                    if task.mode != "workflow" {
                        tx.commit()?;
                        return Ok(Some(WorkflowGraphSnapshot {
                            task,
                            graph_version,
                            workflow_spec: None,
                            runtime_nodes: Vec::new(),
                            child_runtime_map: std::collections::HashMap::new(),
                            raw_layout: json!({}),
                            source_template_id: None,
                            source_template_version: None,
                            has_parent_mobile: false,
                        }));
                    }
                    let specs = workflows::get_workflow_task_specs_conn(&tx, &tid)?;
                    let runtime_nodes = workflows::list_wfn_conn(&tx, &tid);
                    let child_runtime_map = workflows::child_runtime_map_conn(&tx, &tid)?;
                    tx.commit()?;
                    Ok(Some(WorkflowGraphSnapshot {
                        task,
                        graph_version,
                        workflow_spec: specs.workflow_spec,
                        runtime_nodes,
                        child_runtime_map,
                        raw_layout: specs.raw_layout,
                        source_template_id: specs.source_template_id,
                        source_template_version: specs.source_template_version,
                        has_parent_mobile: specs.has_parent_mobile,
                    }))
                },
            )
            .await
            .map_err(RpcError::internal)
    }

    pub async fn get_workflow_nodes_snapshot(
        &self,
        task_id: &str,
    ) -> RpcResult<WorkflowNodesSnapshot> {
        let tid = task_id.to_string();
        self.db
            .read(move |conn| -> anyhow::Result<WorkflowNodesSnapshot> {
                let tx = conn.transaction_with_behavior(TransactionBehavior::Deferred)?;
                let graph_version = workflows::get_workflow_graph_version_conn(&tx, &tid)?;
                let nodes = workflows::list_wfn_conn(&tx, &tid);
                let spec = workflows::get_workflow_spec_conn(&tx, &tid)?;
                tx.commit()?;
                Ok(WorkflowNodesSnapshot {
                    nodes,
                    spec,
                    graph_version,
                })
            })
            .await
            .map_err(RpcError::internal)
    }

    pub async fn get_capsule_inputs(&self, task_id: &str) -> RpcResult<CapsuleInputs> {
        let tid = task_id.to_string();
        self.db
            .read(move |conn| -> anyhow::Result<CapsuleInputs> {
                let tx = conn.transaction_with_behavior(TransactionBehavior::Deferred)?;
                let hypotheses = tasks::list_hypotheses_conn(&tx, &tid)?;
                let decisions = tasks::list_decisions_conn(&tx, &tid)?;
                let work_units = tasks::list_work_units_conn(&tx, &tid)?;
                let verifications = tasks::list_verifications_conn(&tx, &tid, 10)?;
                let runs = tasks::recent_runs_conn(&tx, &tid, 12)?;
                let event_count: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM (SELECT 1 FROM events WHERE task_id=?1 AND seq > 0 ORDER BY seq ASC LIMIT 500)",
                    params![tid],
                    |r| r.get(0),
                )?;
                tx.commit()?;
                Ok(CapsuleInputs {
                    hypotheses,
                    decisions,
                    work_units,
                    verifications,
                    runs,
                    event_count,
                })
            })
            .await
            .map_err(RpcError::internal)
    }

    pub async fn sweep_storage(&self, max_events_per_task: i64) -> RpcResult<u64> {
        let cap = max_events_per_task.clamp(100, 50_000);
        let (total_deleted, screenshot_paths) = self
            .db
            .run(move |conn| -> anyhow::Result<(u64, Vec<String>)> {
                let mut candidates: Vec<(String, i64)> = Vec::new();
                {
                    let mut stmt = conn.prepare(
                        "SELECT id, last_task_seq FROM tasks WHERE last_task_seq > ?1 ORDER BY updated_at DESC LIMIT 500",
                    )?;
                    let rows = stmt.query_map(params![cap], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                    })?;
                    for r in rows {
                        candidates.push(r?);
                    }
                }
                let mut total_deleted = 0u64;
                'tasks_loop: for (tid, last_task_seq) in candidates {
                    let min_seq: Option<i64> = conn.query_row(
                        "SELECT MIN(task_seq) FROM events WHERE task_id=?1",
                        params![tid],
                        |r| r.get(0),
                    )?;
                    let Some(min_seq) = min_seq else {
                        continue;
                    };
                    if last_task_seq - min_seq <= cap {
                        continue;
                    }
                    let cutoff: Option<i64> = conn
                        .query_row(
                            "SELECT task_seq FROM events WHERE task_id=?1 ORDER BY task_seq DESC LIMIT 1 OFFSET ?2",
                            params![tid, cap],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let Some(cut) = cutoff else {
                        continue;
                    };
                    for _ in 0..40 {
                        let n = conn.execute(
                            "DELETE FROM events WHERE rowid IN (SELECT rowid FROM events WHERE task_id=?1 AND task_seq < ?2 LIMIT 500)",
                            params![tid, cut],
                        )?;
                        if n == 0 {
                            break;
                        }
                        total_deleted += n as u64;
                        if total_deleted >= 20_000 {
                            break 'tasks_loop;
                        }
                    }
                }
                // Bound mobile_runs to newest 50 per task; collect expired screenshot paths and
                // delete DB rows in a batched transaction, then unlink files off the DB thread.
                let mut m_tids: Vec<String> = Vec::new();
                {
                    let mut stmt =
                        conn.prepare("SELECT DISTINCT task_id FROM mobile_runs LIMIT 200")?;
                    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
                    for r in rows.flatten() {
                        m_tids.push(r);
                    }
                }
                let mut expired_run_ids: Vec<String> = Vec::new();
                let mut screenshot_paths: Vec<String> = Vec::new();
                for tid in m_tids {
                    let mut old_stmt = conn.prepare(
                        "SELECT id, evidence_json FROM mobile_runs WHERE task_id=?1 ORDER BY created_at DESC, id DESC LIMIT 200 OFFSET 50",
                    )?;
                    let rs = old_stmt.query_map(params![tid], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                    })?;
                    for (rid, ej) in rs.flatten() {
                        if let Ok(v) = serde_json::from_str::<Value>(&ej)
                            && let Some(arr) = v.get("screenshots").and_then(Value::as_array)
                        {
                            for p in arr.iter().filter_map(Value::as_str) {
                                screenshot_paths.push(p.to_string());
                            }
                        }
                        expired_run_ids.push(rid);
                    }
                }
                if !expired_run_ids.is_empty() {
                    let tx = conn.transaction()?;
                    {
                        let mut del_stmt = tx.prepare("DELETE FROM mobile_runs WHERE id=?1")?;
                        for rid in &expired_run_ids {
                            del_stmt.execute(params![rid])?;
                        }
                    }
                    tx.commit()?;
                }
                conn.execute(
                    "DELETE FROM events WHERE ts < ? AND task_id IS NULL",
                    params![now_ms() - 7 * 86_400_000],
                )?;
                conn.execute(
                    "DELETE FROM gates WHERE status != 'open' AND COALESCE(resolved_at, created_at) < ?",
                    params![now_ms() - 90 * 86_400_000],
                )?;
                let idem_cutoff = now_ms() - workstation_infrastructure::IDEMPOTENCY_TTL_MS;
                total_deleted +=
                    workstation_infrastructure::prune_expired_idempotency_conn(conn, idem_cutoff)?;
                Ok((total_deleted, screenshot_paths))
            })
            .await
            .map_err(RpcError::internal)?;

        if !screenshot_paths.is_empty() {
            let _ = tokio::task::spawn_blocking(move || {
                for p in screenshot_paths {
                    let _ = std::fs::remove_file(p);
                }
            })
            .await;
        }
        Ok(total_deleted)
    }

    pub async fn db_stats(&self) -> Value {
        let path = self.db.path().to_path_buf();
        self.db.read(move |conn| -> anyhow::Result<Value> {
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
            .read(move |conn| -> anyhow::Result<Option<String>> {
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
        self.db.read(|conn| -> anyhow::Result<Vec<String>> {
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

#[cfg(test)]
pub(crate) async fn test_store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().expect("create tempdir");
    let db = Db::open(&dir.path().join("test.db"))
        .await
        .expect("open test db");
    let hub = Arc::new(Hub::new());
    (dir, Store::new(db, hub))
}

#[cfg(test)]
pub(crate) fn test_launch_req(goal: &str, cwd: &std::path::Path) -> LaunchRequest {
    serde_json::from_value(json!({
        "goal": goal,
        "cwd": cwd.to_string_lossy().to_string(),
    }))
    .expect("valid test LaunchRequest")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_input_gate_metadata_handles_secret_editor_and_non_input_kinds() {
        assert_eq!(
            extract_input_gate_metadata("permission", r#"{"prefill":"abc"}"#),
            (None, None, None)
        );
        assert_eq!(
            extract_input_gate_metadata(
                "input_request",
                r#"{"isSecret":true,"prefill":"top-secret","multiline":false}"#,
            ),
            (Some(true), None, Some(false))
        );
        assert_eq!(
            extract_input_gate_metadata(
                "input_request",
                r#"{"method":"editor","prefill":"initial text"}"#,
            ),
            (Some(false), Some("initial text".to_string()), Some(true))
        );
        assert_eq!(
            extract_input_gate_metadata("input_request", "not-json"),
            (Some(false), None, Some(false))
        );
    }

    #[test]
    fn map_anyhow_err_maps_known_prefixes_and_domain_errors() {
        assert_eq!(
            map_anyhow_err(anyhow::anyhow!("INVALID_INPUT:bad field")).code,
            "INVALID_INPUT"
        );
        assert_eq!(
            map_anyhow_err(anyhow::anyhow!("NOT_FOUND:missing")).code,
            "NOT_FOUND"
        );
        let gate_nf = map_anyhow_err(anyhow::anyhow!("GATE_NOT_FOUND:gone"));
        assert_eq!(gate_nf.code, "NOT_FOUND");
        assert_eq!(gate_nf.reason_code.as_deref(), Some("gate_not_found"));
        assert_eq!(
            map_anyhow_err(anyhow::anyhow!("GATE_ALREADY_RESOLVED:done")).code,
            "GATE_ALREADY_RESOLVED"
        );
        assert_eq!(
            map_anyhow_err(anyhow::anyhow!("VERSION_CONFLICT:stale")).code,
            "VERSION_CONFLICT"
        );
        assert_eq!(
            map_anyhow_err(anyhow::anyhow!("WORKSPACE_BUSY:locked")).code,
            "WORKSPACE_BUSY"
        );
        assert_eq!(
            map_anyhow_err(anyhow::anyhow!("unexpected failure")).code,
            "INTERNAL_ERROR"
        );
    }

    #[tokio::test]
    async fn meta_and_trusted_task_ids_round_trip() {
        let (_dir, store) = test_store().await;
        assert_eq!(store.meta_get("missing.key").await, None);
        store.meta_set("ui.defaultTab", "missions").await.unwrap();
        assert_eq!(
            store.meta_get("ui.defaultTab").await.as_deref(),
            Some("missions")
        );
        store.meta_set("ui.defaultTab", "overview").await.unwrap();
        assert_eq!(
            store.meta_get("ui.defaultTab").await.as_deref(),
            Some("overview")
        );

        store
            .meta_set("task_origin:t-local", "local")
            .await
            .unwrap();
        store
            .meta_set("task_origin:t-remote", "remote")
            .await
            .unwrap();
        let trusted = store.list_local_trusted_task_ids().await;
        assert_eq!(trusted, vec!["t-local".to_string()]);
    }

    #[tokio::test]
    async fn snapshots_and_db_stats_aggregate_task_data() {
        let (dir, store) = test_store().await;
        let (task, _) = store
            .create_task(&test_launch_req("snapshot goal", dir.path()), "autonomy")
            .await
            .unwrap();
        store
            .upsert_hypothesis(&task.id, "h1", "use wal", "supported", "fast")
            .await
            .unwrap();
        store
            .add_decision(&task.id, "keep sqlite", "zero external deps")
            .await
            .unwrap();
        store
            .upsert_work_unit(&task.id, "wu1", "write tests", "done")
            .await
            .unwrap();
        let (gate, _) = store
            .create_gate(
                Some(task.id.clone()),
                "permission",
                "Approve command",
                "Run cargo test",
                "low",
                &json!({ "cmd": "cargo test" }),
                vec![GateChoice {
                    id: "allow".into(),
                    label: "Allow".into(),
                }],
                Some("allow".into()),
                json!({}),
                None,
            )
            .await
            .unwrap();

        let overview = store.get_overview_snapshot(20).await.unwrap();
        assert_eq!(overview.tasks.len(), 1);
        assert_eq!(overview.open_gates.len(), 1);
        assert_eq!(overview.open_gates[0].id, gate.id);

        let mission = store.get_mission_snapshot(&task.id).await.unwrap().unwrap();
        assert_eq!(mission.task.id, task.id);
        assert_eq!(mission.hypotheses.len(), 1);
        assert_eq!(mission.decisions.len(), 1);
        assert_eq!(mission.work_units.len(), 1);
        assert_eq!(mission.open_gates.len(), 1);
        assert!(
            store
                .get_mission_snapshot("missing-id")
                .await
                .unwrap()
                .is_none()
        );

        let capsule = store.get_capsule_inputs(&task.id).await.unwrap();
        assert_eq!(capsule.hypotheses.len(), 1);
        assert_eq!(capsule.decisions.len(), 1);
        assert_eq!(capsule.work_units.len(), 1);
        assert!(capsule.event_count >= 2);

        let stats = store.db_stats().await;
        assert_eq!(stats["openGates"].as_i64(), Some(1));
        assert!(stats["eventsMaxSeq"].as_i64().unwrap_or(0) >= 2);
        assert!(store.artifacts_dir().ends_with("artifacts"));
    }

    #[tokio::test]
    async fn recover_after_restart_cancels_orphan_gates_and_pauses_running_tasks() {
        let (dir, store) = test_store().await;
        let (task, _) = store
            .create_task(&test_launch_req("running task", dir.path()), "autonomy")
            .await
            .unwrap();
        store
            .update_task_status(&task.id, "running", None)
            .await
            .unwrap();
        let (perm_gate, _) = store
            .create_gate(
                Some(task.id.clone()),
                "permission",
                "Orphan dialog",
                "Waiting on driver",
                "medium",
                &json!({ "op": "exec" }),
                vec![GateChoice {
                    id: "allow".into(),
                    label: "Allow".into(),
                }],
                None,
                json!({}),
                None,
            )
            .await
            .unwrap();

        let summary = store.recover_after_restart().await.unwrap();
        assert_eq!(summary["interruptedTasks"].as_u64(), Some(1));

        let cancelled = store.get_gate(&perm_gate.id).await.unwrap().unwrap();
        assert_eq!(cancelled.status, "cancelled");

        let recovered_task = store.get_task(&task.id).await.unwrap().unwrap();
        assert_eq!(recovered_task.status, "paused");

        let open_gates = store
            .list_gates(Some("open".into()), Some(task.id.clone()), 10)
            .await
            .unwrap();
        assert_eq!(open_gates.len(), 1);
        assert_eq!(open_gates[0].kind, "interrupted");
    }
}
