use crate::db::Db;
use crate::gates::{GATE_COLS, gate_from_row};
use crate::outbox::{emit_event_tx, now_ms};
use crate::tasks::{TASK_COLS, task_from_row};
use crate::util::{map_repo_anyhow, new_id};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use workstation_application::workflow_policy::node_kind_label;
use workstation_application::{BoxFuture, EventBroadcaster, WorkflowRepository};
use workstation_domain::MobileVerifySpec;
use workstation_domain::model::truncate_chars;
use workstation_protocol::{EventEnvelope, GateRecord, LaunchRequest, TaskRecord};

pub struct WorkflowTaskSpecsRow {
    pub workflow_spec: Option<Value>,
    pub raw_layout: Value,
    pub source_template_id: Option<String>,
    pub source_template_version: Option<i64>,
    pub has_parent_mobile: bool,
}

pub fn list_mobile_runs_conn(
    conn: &Connection,
    task_id: Option<&str>,
    limit: i64,
) -> rusqlite::Result<Vec<Value>> {
    let lim = limit.clamp(1, 100);
    let mut out = Vec::new();
    if let Some(tid) = task_id.filter(|s| !s.is_empty()) {
        let mut stmt = conn.prepare(
            "SELECT evidence_json FROM mobile_runs WHERE task_id=?1 ORDER BY created_at DESC, id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![tid, lim], |r| r.get::<_, String>(0))?;
        for r in rows.flatten() {
            if let Ok(v) = serde_json::from_str::<Value>(&r) {
                out.push(v);
            }
        }
    } else {
        let mut stmt = conn.prepare(
            "SELECT evidence_json FROM mobile_runs ORDER BY created_at DESC, id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![lim], |r| r.get::<_, String>(0))?;
        for r in rows.flatten() {
            if let Ok(v) = serde_json::from_str::<Value>(&r) {
                out.push(v);
            }
        }
    }
    Ok(out)
}

pub fn list_child_open_gates_conn(
    conn: &Connection,
    parent_id: &str,
) -> rusqlite::Result<Vec<GateRecord>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {} FROM gates WHERE status='open' AND task_id IN (SELECT id FROM tasks WHERE parent_task_id=?1) ORDER BY created_at ASC, id ASC LIMIT 200",
        GATE_COLS
    ))?;
    let rows = stmt.query_map(params![parent_id], gate_from_row)?;
    let mut out = Vec::new();
    for r in rows.flatten() {
        out.push(r);
    }
    Ok(out)
}

pub fn get_workflow_task_specs_conn(
    conn: &Connection,
    task_id: &str,
) -> rusqlite::Result<WorkflowTaskSpecsRow> {
    let row = conn
        .query_row(
            "SELECT workflow_spec_json, layout_json, source_template_id, source_template_version, mobile_spec_json FROM task_specs WHERE task_id=?1",
            params![task_id],
            |r| {
                let wj: Option<String> = r.get(0)?;
                let lj: Option<String> = r.get(1)?;
                let source_template_id: Option<String> = r.get(2)?;
                let source_template_version: Option<i64> = r.get(3)?;
                let mj: Option<String> = r.get(4)?;
                Ok(WorkflowTaskSpecsRow {
                    workflow_spec: wj.and_then(|s| serde_json::from_str(&s).ok()),
                    raw_layout: lj
                        .and_then(|s| serde_json::from_str(&s).ok())
                        .unwrap_or_else(|| json!({})),
                    source_template_id,
                    source_template_version,
                    has_parent_mobile: mj
                        .and_then(|s| serde_json::from_str::<MobileVerifySpec>(&s).ok())
                        .is_some(),
                })
            },
        )
        .optional()?;
    Ok(row.unwrap_or_else(|| WorkflowTaskSpecsRow {
        workflow_spec: None,
        raw_layout: json!({}),
        source_template_id: None,
        source_template_version: None,
        has_parent_mobile: false,
    }))
}

pub fn get_workflow_spec_conn(conn: &Connection, task_id: &str) -> rusqlite::Result<Option<Value>> {
    let row: Option<Option<String>> = conn
        .query_row(
            "SELECT workflow_spec_json FROM task_specs WHERE task_id=?1",
            params![task_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(row.flatten().and_then(|s| serde_json::from_str(&s).ok()))
}

pub fn get_workflow_graph_version_conn(conn: &Connection, task_id: &str) -> rusqlite::Result<i64> {
    let row: Option<Option<i64>> = conn
        .query_row(
            "SELECT workflow_graph_version FROM tasks WHERE id=?1",
            params![task_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(row.flatten().unwrap_or(1))
}

pub fn child_runtime_map_conn(
    conn: &Connection,
    parent_id: &str,
) -> rusqlite::Result<HashMap<String, (String, i64)>> {
    let mut stmt = conn.prepare(
        "SELECT t.id, t.status, (SELECT COUNT(*) FROM gates g WHERE g.task_id=t.id AND g.status='open') FROM tasks t WHERE t.parent_task_id=?1 LIMIT 500",
    )?;
    let rows = stmt.query_map(params![parent_id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            (r.get::<_, String>(1)?, r.get::<_, i64>(2)?),
        ))
    })?;
    let mut out = HashMap::new();
    for r in rows.flatten() {
        out.insert(r.0, r.1);
    }
    Ok(out)
}

pub fn list_wfn_conn(conn: &Connection, parent_id: &str) -> Vec<Value> {
    let mut stmt = match conn.prepare(
        "SELECT node_id, title, kind, status, child_task_id, attempt, summary, updated_at FROM workflow_nodes WHERE parent_task_id=?1 AND status != 'removed' ORDER BY rowid ASC LIMIT 200",
    ) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    let rows = stmt.query_map(params![parent_id], |r| {
        let kind: String = r.get(2)?;
        let kl = node_kind_label(&kind);
        Ok(json!({
            "nodeId": r.get::<_, String>(0)?,
            "id": r.get::<_, String>(0)?,
            "title": r.get::<_, String>(1)?,
            "kind": kind,
            "kindLabel": kl,
            "status": r.get::<_, String>(3)?,
            "childTaskId": r.get::<_, Option<String>>(4)?,
            "childStatus": Value::Null,
            "childOpenGates": 0,
            "blockedByChildGate": false,
            "attempt": r.get::<_, i64>(5)?,
            "summary": r.get::<_, String>(6)?,
            "updatedAt": r.get::<_, i64>(7)?,
            "dependsOn": [],
            "verifyCommands": [],
            "optional": false,
            "locked": false,
            "protectedPaths": [],
        }))
    });
    match rows {
        Ok(rs) => rs.flatten().collect(),
        Err(_) => Vec::new(),
    }
}

pub struct SqliteWorkflowRepo {
    pub db: Db,
    pub bus: Arc<dyn EventBroadcaster>,
}

impl SqliteWorkflowRepo {
    pub fn new(db: Db, bus: Arc<dyn EventBroadcaster>) -> Arc<Self> {
        Arc::new(Self { db, bus })
    }
}

impl WorkflowRepository for SqliteWorkflowRepo {
    fn child_runtime_map(&self, parent_id: &str) -> BoxFuture<'_, HashMap<String, (String, i64)>> {
        let db = self.db.clone();
        let p = parent_id.to_string();
        Box::pin(async move {
            db.read(move |conn| Ok(child_runtime_map_conn(conn, &p)?))
                .await
                .map_err(map_repo_anyhow)
        })
    }

    fn set_task_mobile_spec(&self, task_id: &str, spec_json: &str) -> BoxFuture<'_, ()> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        let js = truncate_chars(spec_json, 128 * 1024);
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<()> {
                conn.execute(
                    "INSERT INTO task_specs(task_id, mobile_spec_json, updated_at) VALUES(?1,?2,?3) ON CONFLICT(task_id) DO UPDATE SET mobile_spec_json=excluded.mobile_spec_json, updated_at=excluded.updated_at",
                    params![tid, js, now_ms()],
                )?;
                Ok(())
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn get_task_mobile_spec(&self, task_id: &str) -> BoxFuture<'_, Option<MobileVerifySpec>> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let row: Option<String> = db
                .read(move |conn| -> anyhow::Result<Option<String>> {
                    Ok(conn
                        .query_row(
                            "SELECT mobile_spec_json FROM task_specs WHERE task_id=?1",
                            params![tid],
                            |r| r.get(0),
                        )
                        .optional()?)
                })
                .await
                .map_err(map_repo_anyhow)?;
            Ok(row.and_then(|s| serde_json::from_str(&s).ok()))
        })
    }

    fn set_task_workflow_spec(&self, task_id: &str, spec_json: &str) -> BoxFuture<'_, ()> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        let js = truncate_chars(spec_json, 256 * 1024);
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<()> {
                conn.execute(
                    "INSERT INTO task_specs(task_id, workflow_spec_json, updated_at) VALUES(?1,?2,?3) ON CONFLICT(task_id) DO UPDATE SET workflow_spec_json=excluded.workflow_spec_json, updated_at=excluded.updated_at",
                    params![tid, js, now_ms()],
                )?;
                Ok(())
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn get_workflow_spec(&self, task_id: &str) -> BoxFuture<'_, Option<Value>> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            let row: Option<String> = db
                .read(move |conn| -> anyhow::Result<Option<String>> {
                    Ok(conn
                        .query_row(
                            "SELECT workflow_spec_json FROM task_specs WHERE task_id=?1",
                            params![tid],
                            |r| r.get(0),
                        )
                        .optional()?)
                })
                .await
                .map_err(map_repo_anyhow)?;
            Ok(row.and_then(|s| serde_json::from_str(&s).ok()))
        })
    }

    fn insert_mobile_run(
        &self,
        id: &str,
        task_id: &str,
        platform: &str,
        device_id: &str,
        status: &str,
        summary: &str,
        evidence: Value,
    ) -> BoxFuture<'_, ()> {
        let db = self.db.clone();
        let (id_c, tid_c, p_c, d_c, st_c, sm_c, ej_c) = (
            id.to_string(),
            task_id.to_string(),
            platform.to_string(),
            device_id.to_string(),
            status.to_string(),
            truncate_chars(summary, 4000),
            evidence.to_string(),
        );
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<()> {
                conn.execute(
                    "INSERT INTO mobile_runs(id, task_id, platform, device_id, status, summary, evidence_json, created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                    params![id_c, tid_c, p_c, d_c, st_c, sm_c, ej_c, now_ms()],
                )?;
                Ok(())
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn list_mobile_runs(&self, task_id: Option<String>, limit: i64) -> BoxFuture<'_, Vec<Value>> {
        let db = self.db.clone();
        let lim = limit.clamp(1, 100);
        Box::pin(async move {
            db.read(move |conn| Ok(list_mobile_runs_conn(conn, task_id.as_deref(), lim)?))
                .await
                .map_err(map_repo_anyhow)
        })
    }

    fn upsert_workflow_node(
        &self,
        parent_id: &str,
        node_id: &str,
        title: &str,
        kind: &str,
        status: &str,
        child_task_id: Option<String>,
        summary: &str,
        attempt: Option<i64>,
    ) -> BoxFuture<'_, ()> {
        let db = self.db.clone();
        let (p, n, t, k, s, ct, sm, at) = (
            parent_id.to_string(),
            node_id.to_string(),
            truncate_chars(title, 300),
            kind.to_string(),
            status.to_string(),
            child_task_id,
            truncate_chars(summary, 4000),
            attempt,
        );
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<()> {
                conn.execute(
                    "INSERT INTO workflow_nodes(parent_task_id, node_id, title, kind, status, child_task_id, attempt, summary, updated_at) VALUES(?1,?2,?3,?4,?5,?6,COALESCE(?7,0),?8,?9) \
                     ON CONFLICT(parent_task_id, node_id) DO UPDATE SET title=excluded.title, kind=excluded.kind, status=excluded.status, child_task_id=COALESCE(excluded.child_task_id, child_task_id), attempt=COALESCE(?7, attempt), summary=excluded.summary, updated_at=excluded.updated_at",
                    params![p, n, t, k, s, ct, at, sm, now_ms()],
                )?;
                Ok(())
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn complete_workflow_node_ok(
        &self,
        parent_id: &str,
        node_id: &str,
        title: &str,
        kind: &str,
        child_task_id: Option<String>,
        summary: &str,
        attempt: i64,
    ) -> BoxFuture<'_, Vec<Value>> {
        let db = self.db.clone();
        let bus = self.bus.clone();
        let p = parent_id.to_string();
        let n = node_id.to_string();
        let t = truncate_chars(title, 300);
        let k = kind.to_string();
        let sm_node = truncate_chars(summary, 4000);
        let hid = format!("wf_{}", node_id);
        let h_stmt = truncate_chars(&format!("工作流节点「{}」达成目标", title), 2048);
        let h_ev = truncate_chars(summary, 8192);
        let ev_payload = json!({
            "nodeId": node_id,
            "kind": kind,
            "attempt": attempt,
            "summary": summary,
        });
        Box::pin(async move {
            let (rows, ev_hyp, ev_done) = db
                .run(
                    move |conn| -> anyhow::Result<(Vec<Value>, EventEnvelope, EventEnvelope)> {
                        let tx = conn.transaction()?;
                        let now = now_ms();
                        tx.execute(
                            "INSERT INTO workflow_nodes(parent_task_id, node_id, title, kind, status, child_task_id, attempt, summary, updated_at) VALUES(?1,?2,?3,?4,'done',?5,0,?6,?7) \
                             ON CONFLICT(parent_task_id, node_id) DO UPDATE SET title=excluded.title, kind=excluded.kind, status='done', child_task_id=COALESCE(excluded.child_task_id, child_task_id), summary=excluded.summary, updated_at=excluded.updated_at",
                            params![p, n, t, k, child_task_id, sm_node, now],
                        )?;
                        tx.execute(
                            "INSERT INTO hypotheses(id,task_id,statement,status,evidence,created_at,updated_at) VALUES (?,?,?,?,?,?,?) \
                             ON CONFLICT(id) DO UPDATE SET status=excluded.status, evidence=excluded.evidence, updated_at=excluded.updated_at",
                            params![hid, p, h_stmt, "supported", h_ev, now, now],
                        )?;
                        tx.execute(
                            "DELETE FROM hypotheses WHERE task_id=? AND id NOT IN (SELECT id FROM hypotheses WHERE task_id=? ORDER BY updated_at DESC LIMIT 200)",
                            params![p, p],
                        )?;
                        let ev_hyp = emit_event_tx(
                            &tx,
                            Some(&p),
                            None,
                            "hypothesis_recorded",
                            json!({ "id": hid, "statement": h_stmt, "status": "supported", "evidence": h_ev }),
                        )?;
                        let ev_done =
                            emit_event_tx(&tx, Some(&p), None, "workflow_node_done", ev_payload)?;
                        let rows = list_wfn_conn(&tx, &p);
                        tx.commit()?;
                        Ok((rows, ev_hyp, ev_done))
                    },
                )
                .await
                .map_err(map_repo_anyhow)?;
            bus.broadcast(&ev_hyp);
            bus.broadcast(&ev_done);
            Ok(rows)
        })
    }

    fn create_workflow_child_task(
        &self,
        req: LaunchRequest,
        parent_id: &str,
        node_id: &str,
        node_title: &str,
        node_kind: &str,
        attempt: i64,
        mark_local_trusted: bool,
    ) -> BoxFuture<'_, (TaskRecord, bool)> {
        let db = self.db.clone();
        let bus = self.bus.clone();
        let p = parent_id.to_string();
        let n = node_id.to_string();
        let nt = truncate_chars(node_title, 300);
        let nk = node_kind.to_string();
        Box::pin(async move {
            let (t, idempotent_hit, created_ev) = db
                .run(
                    move |conn| -> anyhow::Result<(TaskRecord, bool, Option<EventEnvelope>)> {
                        let tx = conn.transaction()?;
                        let now = now_ms();
                        let existing = if let Some(k) = &req.idempotency_key {
                            tx.query_row(
                                &format!(
                                    "SELECT {} FROM tasks WHERE idempotency_key = ?",
                                    TASK_COLS
                                ),
                                params![k],
                                task_from_row,
                            )
                            .optional()?
                        } else {
                            None
                        };
                        let (t, idempotent_hit, created_ev) = if let Some(t) = existing {
                            (t, true, None)
                        } else {
                            let goal = truncate_chars(req.goal.trim(), 32 * 1024);
                            if goal.is_empty() {
                                return Err(anyhow::anyhow!(
                                    "INVALID_INPUT:goal must not be empty"
                                ));
                            }
                            let id = new_id("task");
                            let title = req
                                .title
                                .clone()
                                .filter(|s| !s.trim().is_empty())
                                .unwrap_or_else(|| truncate_chars(&goal, 60));
                            let cwd = req.cwd.clone().unwrap_or_else(|| ".".into());
                            let iso = req.isolation_mode.clone().unwrap_or_else(|| "auto".into());
                            let autonomy =
                                req.autonomy_profile.clone().unwrap_or_else(|| "A2".into());
                            let driver =
                                req.driver_kind.clone().unwrap_or_else(|| "omp-rpc".into());
                            let max_attempts = req.max_attempts.unwrap_or(4).clamp(1, 20);
                            let vj =
                                serde_json::to_string(&req.verify_commands).unwrap_or_default();
                            let pj =
                                serde_json::to_string(&req.protected_paths).unwrap_or_default();
                            let model =
                                crate::tasks::normalize_optional_launch_setting(req.model.as_deref());
                            let reasoning_effort = crate::tasks::normalize_optional_launch_setting(
                                req.reasoning_effort.as_deref(),
                            );
                            tx.execute(
                                "INSERT INTO tasks(id,title,objective,status,mode,driver_kind,cwd,effective_cwd,workspace_mode,isolation_mode,autonomy_profile,verify_commands_json,protected_paths_json,budget_usd,spent_usd,attempt,max_attempts,parent_task_id,created_at,updated_at,idempotency_key,model,reasoning_effort) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                                params![
                                    id,
                                    title,
                                    goal,
                                    "ready",
                                    "autonomy",
                                    driver,
                                    cwd,
                                    cwd,
                                    iso,
                                    iso,
                                    autonomy,
                                    vj,
                                    pj,
                                    req.budget_usd,
                                    0.0f64,
                                    0,
                                    max_attempts,
                                    req.parent_task_id,
                                    now,
                                    now,
                                    req.idempotency_key,
                                    model,
                                    reasoning_effort
                                ],
                            )?;
                            let t: TaskRecord = tx.query_row(
                                &format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS),
                                params![id],
                                task_from_row,
                            )?;
                            let ev = emit_event_tx(
                                &tx,
                                Some(&t.id),
                                None,
                                "task_created",
                                serde_json::to_value(&t).unwrap_or(Value::Null),
                            )?;
                            (t, false, Some(ev))
                        };
                        if mark_local_trusted {
                            tx.execute(
                                "INSERT INTO meta(key, value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                                params![format!("task_origin:{}", t.id), "local"],
                            )?;
                        }
                        tx.execute(
                            "INSERT INTO workflow_nodes(parent_task_id, node_id, title, kind, status, child_task_id, attempt, summary, updated_at) VALUES(?1,?2,?3,?4,'running',?5,?6,?7,?8) \
                             ON CONFLICT(parent_task_id, node_id) DO UPDATE SET title=excluded.title, kind=excluded.kind, status='running', child_task_id=COALESCE(excluded.child_task_id, child_task_id), attempt=?6, summary=excluded.summary, updated_at=excluded.updated_at",
                            params![p, n, nt, nk, t.id, attempt, "子任务已启动", now],
                        )?;
                        tx.commit()?;
                        Ok((t, idempotent_hit, created_ev))
                    },
                )
                .await
                .map_err(map_repo_anyhow)?;
            if let Some(ev) = created_ev {
                bus.broadcast(&ev);
            }
            Ok((t, idempotent_hit))
        })
    }

    fn list_workflow_nodes(&self, parent_id: &str) -> BoxFuture<'_, Vec<Value>> {
        let db = self.db.clone();
        let p = parent_id.to_string();
        Box::pin(async move {
            db.read(move |conn| Ok(list_wfn_conn(conn, &p)))
                .await
                .map_err(map_repo_anyhow)
        })
    }

    fn list_child_open_gates(&self, parent_id: &str) -> BoxFuture<'_, Vec<GateRecord>> {
        let db = self.db.clone();
        let p = parent_id.to_string();
        Box::pin(async move {
            db.read(move |conn| Ok(list_child_open_gates_conn(conn, &p)?))
                .await
                .map_err(map_repo_anyhow)
        })
    }

    fn sum_child_spent(&self, parent_id: &str) -> BoxFuture<'_, f64> {
        let db = self.db.clone();
        let p = parent_id.to_string();
        Box::pin(async move {
            db.read(move |conn| -> anyhow::Result<f64> {
                Ok(conn
                    .query_row(
                        "SELECT COALESCE(SUM(spent_usd), 0) FROM tasks WHERE parent_task_id=?1",
                        params![p],
                        |r| r.get(0),
                    )
                    .unwrap_or(0.0))
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn list_child_paused_tasks(&self, parent_id: &str) -> BoxFuture<'_, Vec<String>> {
        let db = self.db.clone();
        let p = parent_id.to_string();
        Box::pin(async move {
            db.read(move |conn| -> anyhow::Result<Vec<String>> {
                let mut stmt = conn.prepare(
                    "SELECT id FROM tasks WHERE parent_task_id=?1 AND status IN ('paused','waiting_gate') LIMIT 100",
                )?;
                let rs = stmt.query_map(params![p], |r| r.get::<_, String>(0))?;
                Ok(rs.flatten().collect())
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn get_workflow_graph_version(&self, task_id: &str) -> BoxFuture<'_, i64> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            db.read(move |conn| -> anyhow::Result<i64> {
                Ok(conn
                    .query_row(
                        "SELECT workflow_graph_version FROM tasks WHERE id=?",
                        params![tid],
                        |r| r.get(0),
                    )
                    .unwrap_or(1))
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn save_workflow_layout(&self, task_id: &str, layout: Value) -> BoxFuture<'_, i64> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        let js = truncate_chars(&layout.to_string(), 256 * 1024);
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<i64> {
                let now = now_ms();
                conn.execute(
                    "INSERT INTO task_specs(task_id, layout_json, updated_at) VALUES(?1,?2,?3) ON CONFLICT(task_id) DO UPDATE SET layout_json=excluded.layout_json, updated_at=excluded.updated_at",
                    params![tid, js, now],
                )?;
                Ok(now)
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn get_workflow_layout_and_origin(
        &self,
        task_id: &str,
    ) -> BoxFuture<'_, (Value, Option<String>, Option<i64>)> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        Box::pin(async move {
            db.read(
                move |conn| -> anyhow::Result<(Value, Option<String>, Option<i64>)> {
                    let row: Option<(Option<String>, Option<String>, Option<i64>)> = conn
                        .query_row(
                            "SELECT layout_json, source_template_id, source_template_version FROM task_specs WHERE task_id=?1",
                            params![tid],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?;
                    Ok(match row {
                        Some((lj, sid, sver)) => (
                            lj.and_then(|s| serde_json::from_str(&s).ok())
                                .unwrap_or_else(|| json!({})),
                            sid,
                            sver,
                        ),
                        None => (json!({}), None, None),
                    })
                },
            )
            .await
            .map_err(map_repo_anyhow)
        })
    }

    fn set_task_workflow_origin_and_layout(
        &self,
        task_id: &str,
        template_id: Option<String>,
        template_version: Option<i64>,
        layout: Option<Value>,
    ) -> BoxFuture<'_, ()> {
        let db = self.db.clone();
        let tid = task_id.to_string();
        let sid = template_id.map(|s| truncate_chars(&s, 80));
        let lj = layout.map(|l| truncate_chars(&l.to_string(), 256 * 1024));
        Box::pin(async move {
            db.run(move |conn| -> anyhow::Result<()> {
                let now = now_ms();
                conn.execute(
                    "INSERT INTO task_specs(task_id, source_template_id, source_template_version, layout_json, updated_at) VALUES(?1,?2,?3,COALESCE(?4,'{}'),?5) \
                     ON CONFLICT(task_id) DO UPDATE SET source_template_id=excluded.source_template_id, source_template_version=excluded.source_template_version, layout_json=CASE WHEN ?4 IS NOT NULL THEN excluded.layout_json ELSE task_specs.layout_json END, updated_at=excluded.updated_at",
                    params![tid, sid, template_version, lj, now],
                )?;
                Ok(())
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::SqliteTaskRepo;
    use std::sync::Mutex;
    use workstation_application::TaskRepository;

    #[derive(Default)]
    struct CaptureBus(Mutex<Vec<EventEnvelope>>);

    impl EventBroadcaster for CaptureBus {
        fn broadcast(&self, event: &EventEnvelope) {
            self.0.lock().unwrap().push(event.clone());
        }
    }

    #[tokio::test]
    async fn complete_workflow_node_ok_prunes_hypotheses_to_200_and_emits_two_events() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("wf.db")).await.unwrap();
        let bus = Arc::new(CaptureBus::default());
        let tasks = SqliteTaskRepo::new(db.clone(), bus.clone());
        let workflows = SqliteWorkflowRepo::new(db.clone(), bus.clone());

        let req: LaunchRequest = serde_json::from_value(json!({
            "goal": "wf complete",
            "cwd": dir.path().to_string_lossy().to_string(),
        }))
        .unwrap();
        let (parent, _) = tasks.create_task(req, "workflow".into()).await.unwrap();

        workflows
            .upsert_workflow_node(
                &parent.id,
                "node_build",
                "Build",
                "agent",
                "running",
                Some("child_123".into()),
                "in progress",
                Some(2),
            )
            .await
            .unwrap();

        // Seed 205 hypotheses so completing the node triggers the 200-row pruning query.
        let pid_seed = parent.id.clone();
        db.run(move |conn| -> anyhow::Result<()> {
            for i in 0..205i64 {
                conn.execute(
                    "INSERT INTO hypotheses(id,task_id,statement,status,evidence,created_at,updated_at) VALUES (?,?,?,?,?,?,?)",
                    params![
                        format!("h_old_{:03}", i),
                        pid_seed,
                        format!("stmt {}", i),
                        "supported",
                        "ev",
                        1_000 + i,
                        1_000 + i
                    ],
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();

        bus.0.lock().unwrap().clear();
        let rows = workflows
            .complete_workflow_node_ok(
                &parent.id,
                "node_build",
                "Build",
                "agent",
                None,
                "all checks passed",
                2,
            )
            .await
            .unwrap();

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["nodeId"], "node_build");
        assert_eq!(rows[0]["status"], "done");
        assert_eq!(rows[0]["summary"], "all checks passed");
        assert_eq!(rows[0]["childTaskId"], "child_123");

        let pid_check = parent.id.clone();
        let (hyp_count, wf_hyp_status): (i64, Option<String>) = db
            .read(move |conn| -> anyhow::Result<(i64, Option<String>)> {
                let cnt: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM hypotheses WHERE task_id = ?1",
                    params![pid_check],
                    |r| r.get(0),
                )?;
                let st: Option<String> = conn
                    .query_row(
                        "SELECT status FROM hypotheses WHERE task_id = ?1 AND id = 'wf_node_build'",
                        params![pid_check],
                        |r| r.get(0),
                    )
                    .optional()?;
                Ok((cnt, st))
            })
            .await
            .unwrap();
        assert_eq!(hyp_count, 200);
        assert_eq!(wf_hyp_status.as_deref(), Some("supported"));

        let events = bus.0.lock().unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].kind, "hypothesis_recorded");
        assert_eq!(events[0].payload["id"], "wf_node_build");
        assert_eq!(events[1].kind, "workflow_node_done");
        assert_eq!(events[1].payload["nodeId"], "node_build");
    }
}
