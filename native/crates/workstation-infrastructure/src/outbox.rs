use crate::clock::SystemClock;
use rusqlite::{Connection, params};
use serde_json::Value;
use workstation_application::Clock;
use workstation_protocol::event::{EventEnvelope, default_event_schema_version};

pub fn now_ms() -> i64 {
    SystemClock.now_ms()
}

pub fn emit_event_tx(
    conn: &Connection,
    task_id: Option<&str>,
    run_id: Option<&str>,
    kind: &str,
    payload: Value,
) -> rusqlite::Result<EventEnvelope> {
    emit_event_tx_with_clock(conn, &SystemClock, task_id, run_id, kind, payload)
}

pub fn emit_event_tx_with_clock(
    conn: &Connection,
    clock: &dyn Clock,
    task_id: Option<&str>,
    run_id: Option<&str>,
    kind: &str,
    payload: Value,
) -> rusqlite::Result<EventEnvelope> {
    let ts = clock.now_ms();
    let mut task_seq = 0i64;
    if let Some(tid) = task_id {
        conn.execute(
            "UPDATE tasks SET last_task_seq = last_task_seq + 1 WHERE id = ?",
            params![tid],
        )?;
        task_seq = conn.query_row(
            "SELECT last_task_seq FROM tasks WHERE id = ?",
            params![tid],
            |r| r.get(0),
        )?;
    }
    let pj = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into());
    conn.execute(
        "INSERT INTO events(task_id, task_seq, run_id, kind, ts, payload_json) VALUES (?,?,?,?,?,?)",
        params![task_id, task_seq, run_id, kind, ts, pj],
    )?;
    let seq = conn.last_insert_rowid();
    crate::events::index_event_fts_tx(conn, seq, task_id, kind, &payload)?;
    if let Some(tid) = task_id {
        conn.execute(
            "UPDATE tasks SET last_event_seq = ? WHERE id = ?",
            params![seq, tid],
        )?;
    }
    Ok(EventEnvelope {
        seq,
        task_seq,
        task_id: task_id.map(|s| s.to_string()),
        run_id: run_id.map(|s| s.to_string()),
        kind: kind.to_string(),
        ts,
        schema_version: default_event_schema_version(),
        payload,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use serde_json::json;
    use std::sync::atomic::{AtomicI64, Ordering};

    struct FakeClock(AtomicI64);

    impl FakeClock {
        fn new(ts_ms: i64) -> Self {
            Self(AtomicI64::new(ts_ms))
        }

        fn set(&self, ts_ms: i64) {
            self.0.store(ts_ms, Ordering::SeqCst);
        }
    }

    impl Clock for FakeClock {
        fn now_ms(&self) -> i64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    fn insert_task(conn: &Connection, task_id: &str) {
        conn.execute(
            "INSERT INTO tasks(
                id, title, objective, status, mode, driver_kind, cwd, effective_cwd,
                workspace_mode, isolation_mode, autonomy_profile, created_at, updated_at
            ) VALUES (?1, 't', 'obj', 'running', 'workflow', 'codex', '/tmp', '/tmp', 'shared', 'none', 'balanced', 100, 100)",
            params![task_id],
        )
        .expect("insert task");
    }

    #[tokio::test]
    async fn emit_event_tx_with_clock_writes_exact_ts_and_updates_task_seqs() {
        let db = Db::open_in_memory().await.expect("open in-memory db");
        db.run(|conn| {
            insert_task(conn, "task-1");
            let clock = FakeClock::new(1_700_000_001_000);

            let ev1 = emit_event_tx_with_clock(
                conn,
                &clock,
                Some("task-1"),
                Some("run-1"),
                "task_updated",
                json!({ "step": 1 }),
            )?;
            assert_eq!(ev1.ts, 1_700_000_001_000);
            assert_eq!(ev1.task_seq, 1);
            assert_eq!(ev1.task_id.as_deref(), Some("task-1"));
            assert_eq!(ev1.run_id.as_deref(), Some("run-1"));
            assert_eq!(ev1.kind, "task_updated");

            clock.set(1_700_000_002_500);
            let ev2 = emit_event_tx_with_clock(
                conn,
                &clock,
                Some("task-1"),
                None,
                "task_updated",
                json!({ "step": 2 }),
            )?;
            assert_eq!(ev2.ts, 1_700_000_002_500);
            assert_eq!(ev2.task_seq, 2);
            assert!(ev2.seq > ev1.seq);

            let (last_task_seq, last_event_seq): (i64, i64) = conn.query_row(
                "SELECT last_task_seq, last_event_seq FROM tasks WHERE id = ?1",
                params!["task-1"],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            assert_eq!(last_task_seq, 2);
            assert_eq!(last_event_seq, ev2.seq);

            let persisted: Vec<(i64, i64, i64, String)> = {
                let mut stmt = conn.prepare(
                    "SELECT seq, task_seq, ts, payload_json FROM events WHERE task_id = ?1 ORDER BY seq ASC",
                )?;
                let rows = stmt.query_map(params!["task-1"], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            assert_eq!(
                persisted,
                vec![
                    (ev1.seq, 1, 1_700_000_001_000, r#"{"step":1}"#.to_string()),
                    (ev2.seq, 2, 1_700_000_002_500, r#"{"step":2}"#.to_string()),
                ]
            );
            Ok(())
        })
        .await
        .expect("emit events");
        db.close().await;
    }

    #[tokio::test]
    async fn emit_event_tx_with_clock_handles_global_events_without_task_id() {
        let db = Db::open_in_memory().await.expect("open in-memory db");
        db.run(|conn| {
            let clock = FakeClock::new(42_000);
            let ev = emit_event_tx_with_clock(
                conn,
                &clock,
                None,
                None,
                "system_heartbeat",
                json!({ "ok": true }),
            )?;
            assert_eq!(ev.ts, 42_000);
            assert_eq!(ev.task_seq, 0);
            assert_eq!(ev.task_id, None);
            assert_eq!(ev.run_id, None);

            let (task_id, task_seq, ts): (Option<String>, i64, i64) = conn.query_row(
                "SELECT task_id, task_seq, ts FROM events WHERE seq = ?1",
                params![ev.seq],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            assert_eq!(task_id, None);
            assert_eq!(task_seq, 0);
            assert_eq!(ts, 42_000);
            Ok(())
        })
        .await
        .expect("emit global event");
        db.close().await;
    }

    #[tokio::test]
    async fn emit_event_tx_remains_compatible_with_system_clock() {
        let db = Db::open_in_memory().await.expect("open in-memory db");
        db.run(|conn| {
            let before = now_ms();
            let ev = emit_event_tx(conn, None, None, "ping", json!({}))?;
            let after = now_ms();
            assert!(ev.ts >= before && ev.ts <= after);
            Ok(())
        })
        .await
        .expect("emit with system clock");
        db.close().await;
    }
}
