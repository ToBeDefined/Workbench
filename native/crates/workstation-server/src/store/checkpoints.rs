use super::{Store, TASK_COLS, emit_event_tx, task_from_row};
use crate::types::*;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

pub(super) fn list_checkpoints_conn(
    conn: &Connection,
    task_id: &str,
    limit: i64,
) -> rusqlite::Result<Vec<CheckpointRecord>> {
    let lim = limit.clamp(1, 200);
    let mut stmt = conn.prepare(
        "SELECT id,task_id,run_id,attempt,tree_oid,tree_hash,ref_name,created_at FROM checkpoints WHERE task_id=? ORDER BY created_at DESC, id DESC LIMIT ?",
    )?;
    let rows = stmt.query_map(params![task_id, lim], |r| {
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
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

impl Store {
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
        self.db
            .read(move |conn| -> anyhow::Result<Vec<CheckpointRecord>> {
                Ok(list_checkpoints_conn(conn, &tid, lim)?)
            })
            .await
            .map_err(RpcError::internal)
    }

    pub async fn get_checkpoint(&self, checkpoint_id: &str) -> RpcResult<Option<CheckpointRecord>> {
        let cid = checkpoint_id.to_string();
        self.db.read(move |conn| -> anyhow::Result<Option<CheckpointRecord>> {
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
}
