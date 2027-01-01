use crate::outbox::emit_event_tx;
use crate::tasks::{TASK_COLS, task_from_row};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use serde_json::{Value, json};
use workstation_protocol::{CheckpointRecord, EventEnvelope, TaskRecord};

pub fn checkpoint_from_row(r: &Row) -> rusqlite::Result<CheckpointRecord> {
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
}

pub fn list_checkpoints_conn(
    conn: &Connection,
    task_id: &str,
    limit: i64,
) -> rusqlite::Result<Vec<CheckpointRecord>> {
    let lim = limit.clamp(1, 200);
    let mut stmt = conn.prepare(
        "SELECT id,task_id,run_id,attempt,tree_oid,tree_hash,ref_name,created_at \
         FROM checkpoints WHERE task_id=? ORDER BY created_at DESC, id DESC LIMIT ?",
    )?;
    let rows = stmt.query_map(params![task_id, lim], checkpoint_from_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn get_checkpoint_conn(
    conn: &Connection,
    checkpoint_id: &str,
) -> rusqlite::Result<Option<CheckpointRecord>> {
    conn.query_row(
        "SELECT id,task_id,run_id,attempt,tree_oid,tree_hash,ref_name,created_at \
         FROM checkpoints WHERE id=?",
        params![checkpoint_id],
        checkpoint_from_row,
    )
    .optional()
}

pub fn insert_checkpoint_tx(
    tx: &Transaction<'_>,
    cp: &CheckpointRecord,
) -> rusqlite::Result<EventEnvelope> {
    tx.execute(
        "INSERT INTO checkpoints(id,task_id,run_id,attempt,tree_oid,tree_hash,ref_name,created_at) \
         VALUES (?,?,?,?,?,?,?,?)",
        params![
            cp.id,
            cp.task_id,
            cp.run_id,
            cp.attempt,
            cp.tree_oid,
            cp.tree_hash,
            cp.ref_name,
            cp.created_at
        ],
    )?;
    emit_event_tx(
        tx,
        Some(&cp.task_id),
        Some(&cp.run_id),
        "checkpoint_created",
        serde_json::to_value(cp).unwrap_or(Value::Null),
    )
}

pub fn prune_old_checkpoints_tx(
    tx: &Transaction<'_>,
    task_id: &str,
    keep: usize,
) -> rusqlite::Result<Vec<CheckpointRecord>> {
    let keep_i64 = keep as i64;
    let to_delete: Vec<CheckpointRecord> = {
        let mut stmt = tx.prepare(
            "SELECT id,task_id,run_id,attempt,tree_oid,tree_hash,ref_name,created_at \
             FROM checkpoints \
             WHERE task_id=?1 AND id NOT IN (\
               SELECT id FROM checkpoints WHERE task_id=?1 ORDER BY created_at DESC, id DESC LIMIT ?2\
             )",
        )?;
        let rows = stmt.query_map(params![task_id, keep_i64], checkpoint_from_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        out
    };
    for cp in &to_delete {
        tx.execute("DELETE FROM checkpoints WHERE id=?", params![cp.id])?;
    }
    Ok(to_delete)
}

pub fn delete_task_checkpoints_tx(
    tx: &Transaction<'_>,
    task_id: &str,
) -> rusqlite::Result<Vec<CheckpointRecord>> {
    let existing: Vec<CheckpointRecord> = {
        let mut stmt = tx.prepare(
            "SELECT id,task_id,run_id,attempt,tree_oid,tree_hash,ref_name,created_at \
             FROM checkpoints WHERE task_id=?",
        )?;
        let rows = stmt.query_map(params![task_id], checkpoint_from_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        out
    };
    tx.execute("DELETE FROM checkpoints WHERE task_id=?", params![task_id])?;
    Ok(existing)
}

pub fn record_workspace_rewound_tx(
    tx: &Transaction<'_>,
    task_id: &str,
    cp: &CheckpointRecord,
    restored_tree_hash: &str,
    removed_files: &[String],
    now_ms: i64,
) -> rusqlite::Result<(TaskRecord, EventEnvelope)> {
    tx.execute(
        "UPDATE tasks SET repeat_fail_count=0, failure_sig='', active_run_id=NULL, \
         status=CASE WHEN status IN ('running','repairing','verifying','stagnated','failed','budget_exhausted','paused') THEN 'ready' ELSE status END, \
         updated_at=?1 WHERE id=?2",
        params![now_ms, task_id],
    )?;
    let task: TaskRecord = tx.query_row(
        &format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS),
        params![task_id],
        task_from_row,
    )?;
    let ev = emit_event_tx(
        tx,
        Some(task_id),
        Some(&cp.run_id),
        "workspace_rewound",
        json!({
            "checkpointId": cp.id,
            "runId": cp.run_id,
            "attempt": cp.attempt,
            "treeOid": cp.tree_oid,
            "treeHash": cp.tree_hash,
            "restoredTreeHash": restored_tree_hash,
            "removedFiles": removed_files,
        }),
    )?;
    Ok((task, ev))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    fn sample_cp(id: &str, created_at: i64) -> CheckpointRecord {
        CheckpointRecord {
            id: id.into(),
            task_id: "t1".into(),
            run_id: "r1".into(),
            attempt: 1,
            tree_oid: format!("oid-{id}"),
            tree_hash: format!("hash-{id}"),
            ref_name: format!("refs/workstation/{id}"),
            created_at,
        }
    }

    #[tokio::test]
    async fn checkpoint_crud_prune_and_delete_work() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("cp.db")).await.unwrap();
        db.run(|conn| {
            conn.execute(
                "INSERT INTO tasks(id, title, objective, status, mode, driver_kind, cwd, effective_cwd, workspace_mode, isolation_mode, autonomy_profile, created_at, updated_at) \
                 VALUES ('t1', 't', 'obj', 'running', 'autonomy', 'omp-rpc', '/tmp', '/tmp', 'shared', 'none', 'A2', 100, 100)",
                [],
            )?;
            let tx = conn.transaction()?;
            insert_checkpoint_tx(&tx, &sample_cp("c1", 100))?;
            insert_checkpoint_tx(&tx, &sample_cp("c2", 200))?;
            insert_checkpoint_tx(&tx, &sample_cp("c3", 300))?;
            let pruned = prune_old_checkpoints_tx(&tx, "t1", 2)?;
            assert_eq!(pruned.len(), 1);
            assert_eq!(pruned[0].id, "c1");
            tx.commit()?;
            Ok(())
        })
        .await
        .unwrap();

        let listed = db
            .read(|conn| Ok(list_checkpoints_conn(conn, "t1", 10)?))
            .await
            .unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, "c3");

        let deleted = db
            .run(|conn| {
                let tx = conn.transaction()?;
                let d = delete_task_checkpoints_tx(&tx, "t1")?;
                tx.commit()?;
                Ok(d)
            })
            .await
            .unwrap();
        assert_eq!(deleted.len(), 2);
    }
}
