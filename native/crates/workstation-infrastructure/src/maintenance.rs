use crate::db::Db;
use crate::idempotency::{IDEMPOTENCY_TTL_MS, prune_expired_idempotency_conn};
use crate::outbox::now_ms;
use crate::util::map_repo_anyhow;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use workstation_application::{BoxFuture, MaintenanceRepository};
use workstation_protocol::DbStats;

pub struct SqliteMaintenanceRepo {
    pub db: Db,
}

impl SqliteMaintenanceRepo {
    pub fn new(db: Db) -> Arc<Self> {
        Arc::new(Self { db })
    }
}

impl MaintenanceRepository for SqliteMaintenanceRepo {
    fn sweep_storage(&self, max_events_per_task: i64) -> BoxFuture<'_, (u64, Vec<PathBuf>)> {
        let db = self.db.clone();
        Box::pin(async move {
            let now = now_ms();
            let (total_deleted, paths) = db
                .run(move |conn| sweep_storage_conn(conn, max_events_per_task, now))
                .await
                .map_err(map_repo_anyhow)?;
            Ok((
                total_deleted,
                paths.into_iter().map(PathBuf::from).collect(),
            ))
        })
    }

    fn db_stats(&self) -> BoxFuture<'_, DbStats> {
        let db = self.db.clone();
        Box::pin(async move {
            let path = db.path().to_path_buf();
            db.read(move |conn| Ok(db_stats_conn(conn, &path)))
                .await
                .map_err(map_repo_anyhow)
        })
    }
}

pub fn db_stats_conn(conn: &Connection, db_path: &Path) -> DbStats {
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
    DbStats {
        events_max_seq: max_seq,
        max_task_event_seq: max_task_seq,
        open_gates,
        active_tasks,
        db_file_bytes: size,
    }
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
    use serde_json::json;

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
        assert_eq!(stats.events_max_seq, 0);
        assert_eq!(stats.open_gates, 0);
        assert_eq!(stats.active_tasks, 0);
        assert_eq!(
            serde_json::to_value(stats).unwrap(),
            serde_json::json!({
                "eventsMaxSeq": 0,
                "maxTaskEventSeq": 0,
                "openGates": 0,
                "activeTasks": 0,
                "dbFileBytes": stats.db_file_bytes,
            })
        );

        let (deleted, paths) = db
            .run(|conn| sweep_storage_conn(conn, 1000, 1_000_000_000))
            .await
            .unwrap();
        assert_eq!(deleted, 0);
        assert!(paths.is_empty());
    }

    fn explain_plan(conn: &rusqlite::Connection, sql: &str) -> String {
        let mut stmt = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {}", sql))
            .unwrap();
        let rows: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(3))
            .unwrap()
            .flatten()
            .collect();
        rows.join("\n")
    }

    #[tokio::test]
    async fn wal_read_pool_completes_while_writer_thread_is_blocked_and_enforces_query_only() {
        use std::time::{Duration, Instant};

        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("wal_concurrency.db"))
            .await
            .unwrap();

        db.run(|conn| {
            conn.execute(
                "INSERT INTO meta(key, value) VALUES('probe', 'ok')",
                params![],
            )?;
            Ok(())
        })
        .await
        .unwrap();

        let write_attempt = db
            .read(|conn| {
                conn.execute(
                    "INSERT INTO meta(key, value) VALUES('should_fail', '1')",
                    params![],
                )?;
                Ok(())
            })
            .await;
        assert!(
            write_attempt.is_err(),
            "Db::read must reject writes via query_only=ON"
        );

        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let writer_db = db.clone();
        let writer_task = tokio::spawn(async move {
            writer_db
                .run(move |conn| {
                    let tx = conn.transaction()?;
                    tx.execute(
                        "INSERT INTO meta(key, value) VALUES('in_flight', '1')",
                        params![],
                    )?;
                    let _ = entered_tx.send(());
                    let _ = release_rx.recv_timeout(Duration::from_secs(5));
                    tx.commit()?;
                    Ok(())
                })
                .await
                .unwrap();
        });

        entered_rx.await.unwrap();

        let read_start = Instant::now();
        let mut read_handles = Vec::new();
        for _ in 0..8 {
            let rdb = db.clone();
            read_handles.push(tokio::spawn(async move {
                rdb.read(|conn| {
                    let val: String = conn.query_row(
                        "SELECT value FROM meta WHERE key='probe'",
                        params![],
                        |r| r.get(0),
                    )?;
                    Ok(val)
                })
                .await
            }));
        }
        for h in read_handles {
            let val = tokio::time::timeout(Duration::from_secs(2), h)
                .await
                .expect("Db::read must not block on writer thread")
                .unwrap()
                .unwrap();
            assert_eq!(val, "ok");
        }
        assert!(read_start.elapsed() < Duration::from_secs(2));

        let _ = release_tx.send(());
        writer_task.await.unwrap();

        let after_val: String = db
            .read(|conn| {
                Ok(conn.query_row(
                    "SELECT value FROM meta WHERE key='in_flight'",
                    params![],
                    |r| r.get(0),
                )?)
            })
            .await
            .unwrap();
        assert_eq!(after_val, "1");

        let (r_entered_tx, r_entered_rx) = tokio::sync::oneshot::channel::<()>();
        let (r_release_tx, r_release_rx) = std::sync::mpsc::channel::<()>();
        let rdb = db.clone();
        let inflight_read = tokio::spawn(async move {
            rdb.read(move |conn| {
                let _ = r_entered_tx.send(());
                let _ = r_release_rx.recv_timeout(Duration::from_secs(5));
                let val: String =
                    conn.query_row("SELECT value FROM meta WHERE key='probe'", params![], |r| {
                        r.get(0)
                    })?;
                Ok(val)
            })
            .await
        });
        r_entered_rx.await.unwrap();

        let close_db = db.clone();
        let close_task = tokio::spawn(async move {
            close_db.close().await;
        });
        tokio::time::sleep(Duration::from_millis(30)).await;
        let _ = r_release_tx.send(());
        assert_eq!(inflight_read.await.unwrap().unwrap(), "ok");
        close_task.await.unwrap();

        let post_close = db.read(|_| Ok(())).await;
        assert!(post_close.is_err(), "Db::read after Db::close should fail");
    }

    #[tokio::test]
    async fn verify_token_reads_concurrently_while_writer_is_busy() {
        use std::time::Duration;
        use workstation_application::AuthRepository;

        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("auth_concurrent.db"))
            .await
            .unwrap();
        let repo = crate::SqliteAuthRepo::new(db.clone());
        repo.insert_token(
            "hash_user_1",
            "user-1",
            vec!["task:read".into()],
            "access",
            Some(now_ms() + 60_000),
            None,
        )
        .await
        .unwrap();

        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let writer_db = db.clone();
        let writer = tokio::spawn(async move {
            writer_db
                .run(move |_| {
                    let _ = entered_tx.send(());
                    let _ = release_rx.recv_timeout(Duration::from_secs(5));
                    Ok(())
                })
                .await
                .unwrap();
        });
        entered_rx.await.unwrap();

        let verified =
            tokio::time::timeout(Duration::from_secs(2), repo.verify_token("hash_user_1"))
                .await
                .expect("verify_token must run on read pool without waiting for writer")
                .unwrap();
        assert!(verified.is_some());
        assert_eq!(verified.unwrap().principal_id, "user-1");

        let _ = release_tx.send(());
        writer.await.unwrap();
        db.close().await;
    }

    #[tokio::test]
    async fn partial_indexes_used_by_sweep_storage_delete_queries() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("indexes.db")).await.unwrap();

        let (events_plan, gates_plan) = db
            .read(|conn| {
                let ep = explain_plan(
                    conn,
                    "DELETE FROM events WHERE ts < 1000 AND task_id IS NULL",
                );
                let gp = explain_plan(
                    conn,
                    "DELETE FROM gates WHERE status != 'open' AND COALESCE(resolved_at, created_at) < 1000",
                );
                Ok((ep, gp))
            })
            .await
            .unwrap();

        assert!(
            events_plan.contains("idx_events_null_task_ts"),
            "expected idx_events_null_task_ts in events delete plan, got:\n{}",
            events_plan
        );
        assert!(
            !events_plan.contains("idx_events_ts "),
            "events delete plan should not use non-partial idx_events_ts:\n{}",
            events_plan
        );
        assert!(
            gates_plan.contains("idx_gates_closed_resolved"),
            "expected idx_gates_closed_resolved in gates delete plan, got:\n{}",
            gates_plan
        );
        assert!(
            !gates_plan.contains("SCAN gates"),
            "gates delete plan must never full-scan gates:\n{}",
            gates_plan
        );

        db.close().await;
    }

    #[tokio::test]
    async fn sweep_storage_prunes_overflowing_events_mobile_screenshots_and_old_records() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("sweep.db")).await.unwrap();
        let maint = SqliteMaintenanceRepo::new(db.clone());
        let now = now_ms();

        db.run(move |conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO tasks(id,title,objective,status,mode,driver_kind,cwd,effective_cwd,workspace_mode,isolation_mode,autonomy_profile,last_task_seq,created_at,updated_at) \
                 VALUES('t_ov','ov','obj','running','autonomy','omp-rpc','.','.','auto','auto','A2',250,?1,?1)",
                params![now],
            )?;
            tx.execute(
                "INSERT INTO tasks(id,title,objective,status,mode,driver_kind,cwd,effective_cwd,workspace_mode,isolation_mode,autonomy_profile,last_task_seq,created_at,updated_at) \
                 VALUES('t_small','sm','obj','running','autonomy','omp-rpc','.','.','auto','auto','A2',1,?1,?1)",
                params![now],
            )?;
            tx.execute(
                "INSERT INTO events(task_id, task_seq, kind, ts, payload_json) VALUES('t_small', 1, 'task_created', ?1, '{}')",
                params![now],
            )?;
            {
                let mut stmt = tx.prepare(
                    "INSERT INTO events(task_id, task_seq, kind, ts, payload_json) VALUES('t_ov', ?1, 'agent_message', ?2, '{}')",
                )?;
                for seq in 1..=250i64 {
                    stmt.execute(params![seq, now])?;
                }
            }
            tx.execute(
                "INSERT INTO events(task_id, task_seq, kind, ts, payload_json) VALUES(NULL, 0, 'sys_old', ?1, '{}')",
                params![now - 8 * 86_400_000],
            )?;
            tx.execute(
                "INSERT INTO events(task_id, task_seq, kind, ts, payload_json) VALUES(NULL, 0, 'sys_new', ?1, '{}')",
                params![now - 1_000],
            )?;
            tx.execute(
                "INSERT INTO gates(id, task_id, kind, status, title, action_digest, choices_json, created_at, resolved_at) VALUES('g_old_res', 't_ov', 'permission', 'resolved', 'old', 'd1', '[]', ?1, ?1)",
                params![now - 95 * 86_400_000],
            )?;
            tx.execute(
                "INSERT INTO gates(id, task_id, kind, status, title, action_digest, choices_json, created_at, resolved_at) VALUES('g_new_res', 't_ov', 'permission', 'resolved', 'new', 'd2', '[]', ?1, ?1)",
                params![now - 5 * 86_400_000],
            )?;
            tx.execute(
                "INSERT INTO gates(id, task_id, kind, status, title, action_digest, choices_json, created_at, resolved_at) VALUES('g_old_open', 't_ov', 'permission', 'open', 'open', 'd3', '[]', ?1, NULL)",
                params![now - 120 * 86_400_000],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
        .unwrap();

        let shots_dir = dir.path().join("shots");
        std::fs::create_dir_all(&shots_dir).unwrap();
        let mut shot_paths = Vec::new();
        for i in 0..55i64 {
            let p = shots_dir.join(format!("shot_{:03}.png", i));
            std::fs::write(&p, b"pngdata").unwrap();
            let p_str = p.to_string_lossy().to_string();
            shot_paths.push(p);
            let rid = format!("mr_{:03}", i);
            let ts = now + i * 10;
            let ev_json = json!({
                "id": rid,
                "screenshots": [p_str, shots_dir.join(format!("missing_{}.png", i)).to_string_lossy()],
            })
            .to_string();
            db.run(move |conn| {
                conn.execute(
                    "INSERT INTO mobile_runs(id, task_id, platform, device_id, status, summary, evidence_json, created_at) VALUES(?1, 't_ov', 'ios', 'sim', 'passed', 'ok', ?2, ?3)",
                    params![rid, ev_json, ts],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        }

        let (deleted1, paths1) = maint.sweep_storage(100).await.unwrap();
        assert_eq!(deleted1, 149);
        for p in paths1 {
            let _ = std::fs::remove_file(p);
        }

        let (deleted2, _) = maint.sweep_storage(100).await.unwrap();
        assert_eq!(deleted2, 0);

        for (i, p) in shot_paths.iter().enumerate() {
            if i < 5 {
                assert!(!p.exists(), "expired screenshot {} should be unlinked", i);
            } else {
                assert!(p.exists(), "retained screenshot {} should still exist", i);
            }
        }

        let (old_null, new_null, old_res, new_res, old_open): (i64, i64, i64, i64, i64) = db
            .read(|conn| {
                let a = conn.query_row(
                    "SELECT COUNT(*) FROM events WHERE kind='sys_old'",
                    [],
                    |r| r.get(0),
                )?;
                let b = conn.query_row(
                    "SELECT COUNT(*) FROM events WHERE kind='sys_new'",
                    [],
                    |r| r.get(0),
                )?;
                let c =
                    conn.query_row("SELECT COUNT(*) FROM gates WHERE id='g_old_res'", [], |r| {
                        r.get(0)
                    })?;
                let d =
                    conn.query_row("SELECT COUNT(*) FROM gates WHERE id='g_new_res'", [], |r| {
                        r.get(0)
                    })?;
                let e = conn.query_row(
                    "SELECT COUNT(*) FROM gates WHERE id='g_old_open'",
                    [],
                    |r| r.get(0),
                )?;
                Ok((a, b, c, d, e))
            })
            .await
            .unwrap();
        assert_eq!(old_null, 0);
        assert_eq!(new_null, 1);
        assert_eq!(old_res, 0);
        assert_eq!(new_res, 1);
        assert_eq!(old_open, 1);

        db.close().await;
    }

    #[tokio::test]
    async fn sweep_storage_steady_state_is_fast_on_large_history() {
        use std::time::{Duration, Instant};

        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("bench.db")).await.unwrap();
        let maint = SqliteMaintenanceRepo::new(db.clone());
        let now = now_ms();

        db.run(move |conn| {
            let tx = conn.transaction()?;
            {
                let mut t_stmt = tx.prepare(
                    "INSERT INTO tasks(id,title,objective,status,mode,driver_kind,cwd,effective_cwd,workspace_mode,isolation_mode,autonomy_profile,last_task_seq,created_at,updated_at) \
                     VALUES(?1,?1,'obj','done','autonomy','omp-rpc','.','.','auto','auto','A2',2000,?2,?2)",
                )?;
                let mut e_stmt = tx.prepare(
                    "INSERT INTO events(task_id, task_seq, kind, ts, payload_json) VALUES(?1, ?2, 'agent_message', ?3, '{}')",
                )?;
                for t in 0..25 {
                    let tid = format!("task_bench_{:02}", t);
                    t_stmt.execute(params![tid, now])?;
                    for seq in 1..=2000i64 {
                        e_stmt.execute(params![tid, seq, now - 10 * 86_400_000])?;
                    }
                }
            }
            {
                let mut g_stmt = tx.prepare(
                    "INSERT INTO gates(id, task_id, kind, status, title, action_digest, choices_json, created_at, resolved_at) \
                     VALUES(?1, 'task_bench_00', 'permission', 'resolved', 't', 'd', '[]', ?2, ?2)",
                )?;
                for g in 0..1000 {
                    g_stmt.execute(params![format!("g_bench_{:04}", g), now - 5 * 86_400_000])?;
                }
            }
            tx.commit()?;
            Ok(())
        })
        .await
        .unwrap();

        let start = Instant::now();
        let (deleted, _) = maint.sweep_storage(20_000).await.unwrap();
        let elapsed = start.elapsed();
        assert_eq!(deleted, 0);
        assert!(
            elapsed < Duration::from_millis(250),
            "steady-state sweep_storage on 50k events + 1k resolved gates should be fast, took {:?}",
            elapsed
        );

        db.close().await;
    }
}
