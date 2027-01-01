use crate::idempotency::{IDEMPOTENCY_TTL_MS, prune_expired_idempotency_conn};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::path::Path;

pub fn db_stats_conn(conn: &Connection, db_path: &Path) -> Value {
    let max_seq: i64 = conn
        .query_row("SELECT COALESCE(MAX(seq),0) FROM events", [], |r| r.get(0))
        .unwrap_or(0);
    let max_task_seq: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(last_task_seq),0) FROM tasks",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let open_gates: i64 = conn
        .query_row("SELECT COUNT(*) FROM gates WHERE status='open'", [], |r| {
            r.get(0)
        })
        .unwrap_or(0);
    let active_tasks: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM tasks WHERE status IN ('running','verifying','repairing','waiting_gate')",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let size = std::fs::metadata(db_path).map(|m| m.len()).unwrap_or(0);
    json!({
        "eventsMaxSeq": max_seq,
        "maxTaskEventSeq": max_task_seq,
        "openGates": open_gates,
        "activeTasks": active_tasks,
        "dbFileBytes": size,
    })
}

pub fn sweep_storage_conn(
    conn: &mut Connection,
    max_events_per_task: i64,
    now_ms: i64,
) -> anyhow::Result<(u64, Vec<String>)> {
    let cap = max_events_per_task.clamp(100, 50_000);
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
    // delete DB rows in a batched transaction so callers can unlink files off the DB thread.
    let mut m_tids: Vec<String> = Vec::new();
    {
        let mut stmt = conn.prepare("SELECT DISTINCT task_id FROM mobile_runs LIMIT 200")?;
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
        params![now_ms - 7 * 86_400_000],
    )?;
    conn.execute(
        "DELETE FROM gates WHERE status != 'open' AND COALESCE(resolved_at, created_at) < ?",
        params![now_ms - 90 * 86_400_000],
    )?;
    let idem_cutoff = now_ms - IDEMPOTENCY_TTL_MS;
    total_deleted += prune_expired_idempotency_conn(conn, idem_cutoff)?;
    Ok((total_deleted, screenshot_paths))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    #[tokio::test]
    async fn db_stats_and_sweep_storage_run_cleanly_on_fresh_db() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("maint.db");
        let db = Db::open(&db_path).await.unwrap();
        let p = db_path.clone();
        let stats = db
            .read(move |conn| Ok(db_stats_conn(conn, &p)))
            .await
            .unwrap();
        assert_eq!(stats["eventsMaxSeq"], 0);
        assert_eq!(stats["openGates"], 0);
        assert_eq!(stats["activeTasks"], 0);

        let (deleted, paths) = db
            .run(|conn| sweep_storage_conn(conn, 1000, 1_000_000_000))
            .await
            .unwrap();
        assert_eq!(deleted, 0);
        assert!(paths.is_empty());
    }
}
