use crate::db::Db;
use crate::outbox::emit_event_tx;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use workstation_application::{
    AppError, EventBroadcaster, OutboxEvent, TaskHeader, UnitOfWork, UnitOfWorkTx,
};
use workstation_domain::model::truncate_chars;
use workstation_domain::planner::{NodeRowWrite, NodeRuntimeInfo};
use workstation_domain::{DomainError, WorkflowSpec};
use workstation_protocol::EventEnvelope;

pub struct SqliteUnitOfWork {
    pub db: Db,
    pub bus: Arc<dyn EventBroadcaster>,
}

impl SqliteUnitOfWork {
    pub fn new(db: Db, bus: Arc<dyn EventBroadcaster>) -> Arc<Self> {
        Arc::new(Self { db, bus })
    }
}

pub fn map_sql_err(e: rusqlite::Error) -> AppError {
    map_sql_err_ref(&e)
}

pub fn map_sql_err_ref(e: &rusqlite::Error) -> AppError {
    if let rusqlite::Error::SqliteFailure(code, _) = e {
        if code.code == rusqlite::ErrorCode::DatabaseBusy
            || code.code == rusqlite::ErrorCode::DatabaseLocked
        {
            return AppError::Domain(DomainError::StorageBusy { backoff_ms: 200 });
        }
    }
    AppError::infra("INTERNAL_ERROR", "数据库读写失败", false)
}

pub fn map_uow_anyhow(ae: anyhow::Error) -> AppError {
    if let Some(app) = ae.downcast_ref::<AppError>() {
        return app.clone();
    }
    if let Some(dom) = ae.downcast_ref::<DomainError>() {
        return AppError::Domain(dom.clone());
    }
    if let Some(re) = ae.downcast_ref::<rusqlite::Error>() {
        return map_sql_err_ref(re);
    }
    AppError::infra("INTERNAL_ERROR", "事务执行失败", false)
}

impl UnitOfWork for SqliteUnitOfWork {
    fn run<T: Send + 'static>(
        &self,
        work: Box<
            dyn FnOnce(&mut dyn UnitOfWorkTx, &mut Vec<OutboxEvent>) -> Result<T, AppError>
                + Send
                + 'static,
        >,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<T, AppError>> + Send>> {
        let db = self.db.clone();
        let bus = self.bus.clone();
        Box::pin(async move {
            let (out, envelopes): (T, Vec<EventEnvelope>) = db
                .run(move |conn| {
                    let tx = conn.transaction()?;
                    let mut outbox: Vec<OutboxEvent> = Vec::new();
                    let out = {
                        let mut ctx = SqliteTx { tx: &tx };
                        work(&mut ctx, &mut outbox).map_err(anyhow::Error::new)?
                    };
                    let mut envelopes = Vec::with_capacity(outbox.len());
                    for ev in &outbox {
                        envelopes.push(emit_event_tx(
                            &tx,
                            ev.task_id.as_deref(),
                            ev.run_id.as_deref(),
                            &ev.kind,
                            ev.payload.clone(),
                        )?);
                    }
                    tx.commit()?;
                    Ok((out, envelopes))
                })
                .await
                .map_err(map_uow_anyhow)?;

            for ev in &envelopes {
                bus.broadcast(ev);
            }
            Ok(out)
        })
    }
}

struct SqliteTx<'t> {
    tx: &'t rusqlite::Transaction<'t>,
}

impl<'t> SqliteTx<'t> {
    fn header_inner(&self, task_id: &str) -> Result<Option<TaskHeader>, AppError> {
        self.tx
            .query_row(
                "SELECT id, mode, status, objective, workflow_graph_version FROM tasks WHERE id=?1",
                params![task_id],
                |r| {
                    Ok(TaskHeader {
                        id: r.get(0)?,
                        mode: r.get(1)?,
                        status: r.get(2)?,
                        objective: r.get(3)?,
                        graph_version: r.get(4)?,
                    })
                },
            )
            .optional()
            .map_err(map_sql_err)
    }
}

impl<'t> UnitOfWorkTx for SqliteTx<'t> {
    fn idempotency_lookup(
        &mut self,
        scope: &str,
        task_id: &str,
        key: &str,
    ) -> Result<Option<String>, AppError> {
        let stored: Option<String> = self.tx.query_row(
            "SELECT first_response_json FROM workflow_idempotency WHERE scope=?1 AND task_id=?2 AND idem_key=?3 LIMIT 1",
            params![scope, task_id, key], |r| r.get(0),
        ).optional().map_err(map_sql_err)?;
        if let Some(s) = stored {
            return Ok(Some(s));
        }
        // Backward-compatible fallback for idempotency keys written before the dedicated table existed.
        let legacy: Option<(i64, i64)> = self.tx.query_row(
            "SELECT graph_version, previous_version FROM workflow_graph_versions WHERE task_id=?1 AND idempotency_key=?2 LIMIT 1",
            params![task_id, key], |r| Ok((r.get(0)?, r.get(1)?)),
        ).optional().map_err(map_sql_err)?;
        Ok(legacy.map(|(gv, prev_gv)| {
            let (spec_js, lay_js): (Option<String>, Option<String>) = self
                .tx
                .query_row(
                    "SELECT workflow_spec_json, layout_json FROM task_specs WHERE task_id=?1",
                    params![task_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .ok()
                .flatten()
                .unwrap_or((None, None));
            let spec_v: Value = spec_js
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or(Value::Null);
            let layout_v: Value = lay_js
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_else(|| json!({}));
            json!({
                "taskId": task_id, "graphVersion": gv, "previousVersion": prev_gv,
                "spec": spec_v, "layout": layout_v, "rewiredEdges": [], "warnings": [],
            })
            .to_string()
        }))
    }

    fn idempotency_record(
        &mut self,
        scope: &str,
        task_id: &str,
        key: &str,
        response_json: &str,
        now_ms: i64,
    ) -> Result<(), AppError> {
        self.tx.execute(
            "INSERT OR IGNORE INTO workflow_idempotency(scope, task_id, idem_key, first_response_json, created_at) VALUES(?1,?2,?3,?4,?5)",
            params![scope, task_id, key, response_json, now_ms],
        ).map_err(map_sql_err)?;
        Ok(())
    }

    fn task_header(&mut self, task_id: &str) -> Result<Option<TaskHeader>, AppError> {
        self.header_inner(task_id)
    }

    fn load_spec_and_layout(
        &mut self,
        task_id: &str,
    ) -> Result<(Option<String>, Option<String>), AppError> {
        Ok(self
            .tx
            .query_row(
                "SELECT workflow_spec_json, layout_json FROM task_specs WHERE task_id=?1",
                params![task_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(map_sql_err)?
            .unwrap_or((None, None)))
    }

    fn graph_version_spec(
        &mut self,
        task_id: &str,
        graph_version: i64,
        current_version: i64,
    ) -> Result<Option<Value>, AppError> {
        if graph_version == current_version {
            let (spec_js, _): (Option<String>, Option<String>) =
                self.load_spec_and_layout(task_id)?;
            if let Some(s) = spec_js {
                if let Ok(v) = serde_json::from_str::<Value>(&s) {
                    return Ok(Some(v));
                }
            }
        }
        let js: Option<String> = self.tx.query_row(
            "SELECT spec_json FROM workflow_graph_versions WHERE task_id=?1 AND graph_version=?2",
            params![task_id, graph_version], |r| r.get(0),
        ).optional().map_err(map_sql_err)?;
        Ok(js.and_then(|s| serde_json::from_str::<Value>(&s).ok()))
    }

    fn runtime_states(
        &mut self,
        task_id: &str,
    ) -> Result<HashMap<String, NodeRuntimeInfo>, AppError> {
        let mut stmt = self.tx.prepare("SELECT node_id, status, attempt, summary, child_task_id FROM workflow_nodes WHERE parent_task_id=?1 LIMIT 500").map_err(map_sql_err)?;
        let rows = stmt
            .query_map(params![task_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    NodeRuntimeInfo {
                        status: r.get(1)?,
                        attempt: r.get(2)?,
                        summary: r.get(3)?,
                        child_task_id: r.get(4)?,
                    },
                ))
            })
            .map_err(map_sql_err)?;
        let mut out = HashMap::new();
        for r in rows {
            let (k, v) = r.map_err(map_sql_err)?;
            out.insert(k, v);
        }
        Ok(out)
    }

    fn save_graph_spec(
        &mut self,
        task_id: &str,
        spec_json: &str,
        layout_json: Option<&str>,
        next_version: i64,
        now_ms: i64,
    ) -> Result<(), AppError> {
        self.tx.execute(
            "INSERT INTO task_specs(task_id, workflow_spec_json, layout_json, updated_at) VALUES(?1,?2,COALESCE(?3,'{}'),?4) \
             ON CONFLICT(task_id) DO UPDATE SET workflow_spec_json=excluded.workflow_spec_json, \
             layout_json=CASE WHEN ?3 IS NOT NULL THEN excluded.layout_json ELSE COALESCE(task_specs.layout_json, '{}') END, updated_at=excluded.updated_at",
            params![task_id, spec_json, layout_json, now_ms],
        ).map_err(map_sql_err)?;
        self.tx
            .execute(
                "UPDATE tasks SET workflow_graph_version=?1, updated_at=?2 WHERE id=?3",
                params![next_version, now_ms, task_id],
            )
            .map_err(map_sql_err)?;
        Ok(())
    }

    fn write_node_rows(
        &mut self,
        task_id: &str,
        writes: &[NodeRowWrite],
        now_ms: i64,
    ) -> Result<(), AppError> {
        for w in writes {
            self.tx.execute(
                "INSERT INTO workflow_nodes(parent_task_id,node_id,title,kind,status,child_task_id,attempt,summary,updated_at) VALUES(?1,?2,?3,?4,?5,NULL,COALESCE(?6,0),?7,?8) \
                 ON CONFLICT(parent_task_id,node_id) DO UPDATE SET title=excluded.title, kind=excluded.kind, status=excluded.status, attempt=COALESCE(?6, attempt), summary=excluded.summary, updated_at=excluded.updated_at",
                params![task_id, w.node_id, truncate_chars(&w.title, 300), w.kind, w.status, w.attempt, truncate_chars(&w.summary, 4000), now_ms],
            ).map_err(map_sql_err)?;
        }
        Ok(())
    }

    fn cancel_open_gates_for_nodes(
        &mut self,
        task_id: &str,
        node_ids: &[String],
        now_ms: i64,
    ) -> Result<Vec<String>, AppError> {
        let mut cancelled = Vec::new();
        if node_ids.is_empty() {
            return Ok(cancelled);
        }
        let open_g: Vec<(String, String)> = {
            let mut stmt = self.tx.prepare("SELECT id, context_json FROM gates WHERE task_id=?1 AND kind IN ('workflow_node_failed','workflow_approval') AND status='open'").map_err(map_sql_err)?;
            let rs = stmt
                .query_map(params![task_id], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })
                .map_err(map_sql_err)?;
            rs.filter_map(|r| r.ok()).collect()
        };
        for (gid, cx) in open_g {
            let cv: Value = serde_json::from_str(&cx).unwrap_or(Value::Null);
            let nid = cv.get("nodeId").and_then(Value::as_str).unwrap_or("");
            if node_ids.iter().any(|x| x == nid) {
                let changed = self.tx.execute("UPDATE gates SET status='cancelled', revision=revision+1, resolved_at=? WHERE id=? AND status='open'", params![now_ms, gid]).map_err(map_sql_err)?;
                if changed > 0 {
                    cancelled.push(gid);
                }
            }
        }
        Ok(cancelled)
    }

    fn prune_graph_history(
        &mut self,
        task_id: &str,
        keep_from_version: i64,
        now_ms: i64,
    ) -> Result<(), AppError> {
        self.tx
            .execute(
                "DELETE FROM workflow_graph_versions WHERE task_id=?1 AND graph_version <= ?2",
                params![task_id, keep_from_version],
            )
            .map_err(map_sql_err)?;
        self.tx.execute(
            "DELETE FROM workflow_nodes WHERE parent_task_id=?1 AND status='removed' AND (updated_at < ?2 OR rowid NOT IN (SELECT rowid FROM workflow_nodes WHERE parent_task_id=?1 AND status='removed' ORDER BY updated_at DESC, rowid DESC LIMIT 100))",
            params![task_id, now_ms - 30 * 24 * 60 * 60 * 1000],
        ).map_err(map_sql_err)?;
        Ok(())
    }

    fn insert_graph_version(
        &mut self,
        record: workstation_application::GraphVersionInsert<'_>,
    ) -> Result<(), AppError> {
        self.tx.execute(
            "INSERT INTO workflow_graph_versions(task_id, graph_version, previous_version, spec_json, ops_json, actor, reason, idempotency_key, created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![
                record.task_id,
                record.graph_version,
                record.previous_version,
                record.spec_json,
                record.ops_json,
                record.actor,
                record.reason,
                record.idem_key,
                record.now_ms,
            ],
        ).map_err(map_sql_err)?;
        Ok(())
    }

    fn revive_task_to_ready(&mut self, task_id: &str) -> Result<(), AppError> {
        self.tx.execute("UPDATE tasks SET status='ready' WHERE id=?1 AND status NOT IN ('running','verifying','repairing')", params![task_id]).map_err(map_sql_err)?;
        Ok(())
    }

    fn clear_waiting_gate_if_no_open_gates(&mut self, task_id: &str) -> Result<(), AppError> {
        let open_cnt: i64 = self
            .tx
            .query_row(
                "SELECT COUNT(*) FROM gates WHERE task_id=?1 AND status='open'",
                params![task_id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        if open_cnt == 0 {
            self.tx
                .execute(
                    "UPDATE tasks SET status='running' WHERE id=?1 AND status='waiting_gate'",
                    params![task_id],
                )
                .map_err(map_sql_err)?;
        }
        Ok(())
    }
}

#[allow(dead_code)]
fn _assert_spec_type(_: &WorkflowSpec) {}
