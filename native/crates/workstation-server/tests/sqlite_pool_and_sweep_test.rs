use rusqlite::params;
use serde_json::json;
use std::sync::Arc;
use std::time::{Duration, Instant};
use workstation_server::auth::AuthManager;
use workstation_server::capsule::build_capsule;
use workstation_server::db::Db;
use workstation_server::gitlab::GitlabClient;
use workstation_server::hub::Hub;
use workstation_server::read_model::{build_mission, build_overview};
use workstation_server::store::Store;
use workstation_server::supervisor::Supervisor;
use workstation_server::types::{
    GateChoice, GateResolveRequest, LaunchRequest, VerificationRecord, now_ms,
};
use workstation_server::{AppState, ServerConfig};

async fn make_test_state(dir: &std::path::Path) -> Arc<AppState> {
    let db = Db::open(&dir.join("test.db")).await.unwrap();
    let hub = Arc::new(Hub::new());
    let store = Store::new(db, hub.clone());
    let auth = AuthManager::load_or_init(store.clone(), dir);
    let supervisor = Arc::new(Supervisor::new(dir.to_path_buf(), None));
    let cfg = ServerConfig {
        home: dir.to_path_buf(),
        socket_path: dir.join("workstation.sock"),
        ..Default::default()
    };
    let (shutdown_tx, _) = tokio::sync::watch::channel(false);
    let workspace_roots_cache = workstation_server::workspace::WorkspaceRootsCache::new(&cfg);
    Arc::new_cyclic(|weak| AppState {
        config: cfg,
        app_runtime: Arc::new(workstation_server::app_runtime::AppRuntime::new(
            weak.clone(),
            store.clone(),
            hub.clone(),
        )),
        store,
        hub,
        supervisor,
        gitlab: GitlabClient::from_env(),
        auth,
        workspace_roots_cache,
        started_at: now_ms(),
        shutdown_tx,
    })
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
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("wal_concurrency.db"))
        .await
        .unwrap();

    // Seed a row on the writer thread.
    db.run(|conn| {
        conn.execute(
            "INSERT INTO meta(key, value) VALUES('probe', 'ok')",
            params![],
        )?;
        Ok(())
    })
    .await
    .unwrap();

    // Verify reader connections enforce PRAGMA query_only=ON.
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

    // Block the single writer thread with a barrier channel.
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

    // Wait until the writer thread is actively inside an open write transaction.
    entered_rx.await.unwrap();

    // Concurrent reads on Db::read must complete promptly without waiting for the writer.
    let read_start = Instant::now();
    let mut read_handles = Vec::new();
    for _ in 0..8 {
        let rdb = db.clone();
        read_handles.push(tokio::spawn(async move {
            rdb.read(|conn| {
                let val: String =
                    conn.query_row("SELECT value FROM meta WHERE key='probe'", params![], |r| {
                        r.get(0)
                    })?;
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
    assert!(
        read_start.elapsed() < Duration::from_secs(2),
        "reads took too long while writer was blocked: {:?}",
        read_start.elapsed()
    );

    // Release writer and verify committed write is immediately visible on Db::read.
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

    // Verify Db::close drains in-flight readers cleanly and completes checkpoint without SQLITE_BUSY.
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

    // After close, new reads must fail cleanly.
    let post_close = db.read(|_| Ok(())).await;
    assert!(post_close.is_err(), "Db::read after Db::close should fail");
}

#[tokio::test]
async fn verify_token_reads_concurrently_while_writer_is_busy() {
    let dir = tempfile::tempdir().unwrap();
    let state = make_test_state(dir.path()).await;

    let tok_val = state
        .auth
        .create_token(
            "user-1",
            vec!["task:read".into()],
            Some(60_000),
            None,
            "access",
        )
        .await
        .unwrap();
    let token = tok_val["token"].as_str().unwrap().to_string();

    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let writer_db = state.store.db.clone();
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

    let verified = tokio::time::timeout(Duration::from_secs(2), state.auth.verify_token(&token))
        .await
        .expect("verify_token must run on read pool without waiting for writer");
    assert!(verified.is_some());
    assert_eq!(verified.unwrap().1, "user-1");

    let _ = release_tx.send(());
    writer.await.unwrap();
    state.store.db.close().await;
}

#[tokio::test]
async fn batched_snapshots_match_individual_queries_and_filter_open_gates_in_sql() {
    let dir = tempfile::tempdir().unwrap();
    let state = make_test_state(dir.path()).await;
    let store = &state.store;

    let req: LaunchRequest = serde_json::from_value(json!({
        "goal": "snapshot parity test",
        "cwd": dir.path().to_string_lossy().to_string(),
    }))
    .unwrap();
    let (task, _) = store.create_task(&req, "autonomy").await.unwrap();

    // Populate hypotheses, decisions, work units, runs, verifications, steer items, mobile runs.
    store
        .upsert_hypothesis(
            &task.id,
            "hyp_1",
            "try approach A",
            "rejected",
            "failed test",
        )
        .await
        .unwrap();
    store
        .upsert_hypothesis(
            &task.id,
            "hyp_2",
            "try approach B",
            "supported",
            "passed test",
        )
        .await
        .unwrap();
    store
        .add_decision(&task.id, "Use WAL", "Allows concurrent readers")
        .await
        .unwrap();
    store
        .upsert_work_unit(&task.id, "wu_1", "Implement read pool", "done")
        .await
        .unwrap();
    store
        .insert_run("run_1", &task.id, 1, "agent", "done")
        .await
        .unwrap();
    store
        .finish_run(
            "run_1",
            "done",
            Some(0),
            "completed run",
            "tree1",
            "",
            Some("passed"),
            0.12,
            0,
        )
        .await
        .unwrap();
    store
        .save_verification(&VerificationRecord {
            id: "ver_1".into(),
            task_id: task.id.clone(),
            run_id: Some("run_1".into()),
            attempt: 1,
            status: "passed".into(),
            commands: vec!["cargo test".into()],
            tree_hash: "tree1".into(),
            baseline_tree_hash: "base0".into(),
            protected_violations: vec![],
            log_digest: json!({ "summary": "all green" }),
            log_artifact_id: None,
            created_at: now_ms(),
        })
        .await
        .unwrap();
    store
        .enqueue_steer(&task.id, "focus on perf", "next")
        .await
        .unwrap();
    store
        .insert_mobile_run(
            "mrun_1",
            &task.id,
            "ios",
            "sim-1",
            "passed",
            "ok",
            &json!({ "id": "mrun_1", "status": "passed" }),
        )
        .await
        .unwrap();

    // Create 1 open gate FIRST, then 105 resolved gates AFTER it.
    // With the old Rust-side filter over `LIMIT 100`, the older open gate would have been hidden!
    // With SQL-side `WHERE status = 'open'`, it MUST still be returned.
    let (open_gate, _) = store
        .create_gate(
            Some(task.id.clone()),
            "permission",
            "Approve deploy",
            "needs approval",
            "high",
            &json!({ "op": "deploy" }),
            vec![GateChoice {
                id: "approve".into(),
                label: "Approve".into(),
                rule_prefixes: Vec::new(),
            }],
            Some("approve".into()),
            json!({}),
            None,
        )
        .await
        .unwrap();

    for i in 0..105 {
        let (g, _) = store
            .create_gate(
                Some(task.id.clone()),
                "permission",
                &format!("Old gate {}", i),
                "summary",
                "low",
                &json!({ "i": i }),
                vec![GateChoice {
                    id: "ok".into(),
                    label: "OK".into(),
                    rule_prefixes: Vec::new(),
                }],
                Some("ok".into()),
                json!({}),
                None,
            )
            .await
            .unwrap();
        store
            .resolve_gate(&GateResolveRequest {
                gate_id: g.id,
                choice: "ok".into(),
                note: None,
                expected_revision: None,
                action_digest: None,
                idempotency_key: None,
            })
            .await
            .unwrap();
    }

    // Verify build_mission snapshot matches individual queries + SQL open-gate filter.
    let mission = build_mission(&state, &task.id, true).await.unwrap();
    assert_eq!(mission["task"]["id"], task.id);
    assert_eq!(mission["hypotheses"].as_array().unwrap().len(), 2);
    assert_eq!(mission["decisions"].as_array().unwrap().len(), 1);
    assert_eq!(mission["workUnits"].as_array().unwrap().len(), 1);
    assert_eq!(mission["verifications"].as_array().unwrap().len(), 1);
    assert_eq!(mission["runs"].as_array().unwrap().len(), 1);
    assert_eq!(mission["runs"][0]["verification"]["status"], "passed");
    assert_eq!(mission["steerQueue"]["queuedCount"], 1);
    assert_eq!(mission["mobileRuns"].as_array().unwrap().len(), 1);
    let open_gates = mission["openGates"].as_array().unwrap();
    assert_eq!(open_gates.len(), 1);
    assert_eq!(open_gates[0]["id"], open_gate.id);

    // Verify build_overview snapshot returns task and open gate.
    let overview = build_overview(&state, 50, true).await;
    assert_eq!(overview["missions"].as_array().unwrap().len(), 1);
    assert_eq!(overview["openGates"].as_array().unwrap().len(), 1);
    assert_eq!(overview["openGates"][0]["id"], open_gate.id);

    // Verify build_capsule omitted_count cap at 500 matches events_after(..., 0, 500).
    // Insert 550 events for this task in one transaction so total > 500.
    let tid_c = task.id.clone();
    store
        .db
        .run(move |conn| {
            let tx = conn.transaction()?;
            let now = now_ms();
            let base_seq: i64 = tx.query_row(
                "SELECT last_task_seq FROM tasks WHERE id=?1",
                params![tid_c],
                |r| r.get(0),
            )?;
            let mut stmt = tx.prepare(
                "INSERT INTO events(task_id, task_seq, kind, ts, payload_json) VALUES(?1, ?2, 'agent_message', ?3, '{}')",
            )?;
            for i in 1..=550i64 {
                stmt.execute(params![tid_c, base_seq + i, now])?;
            }
            tx.execute(
                "UPDATE tasks SET last_task_seq=?1 WHERE id=?2",
                params![base_seq + 550, tid_c],
            )?;
            drop(stmt);
            tx.commit()?;
            Ok(())
        })
        .await
        .unwrap();

    let cap = build_capsule(store, &task, "acp-v1").await;
    // 500 capped events - 40 kept = 460 omitted
    assert_eq!(cap.omitted_count, 460);
    assert_eq!(cap.capsule["omittedCount"], 460);
    assert_eq!(
        cap.capsule["rejectedHypotheses"].as_array().unwrap().len(),
        1
    );
    assert_eq!(
        cap.capsule["supportedHypotheses"].as_array().unwrap().len(),
        1
    );

    state.store.db.close().await;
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
    let state = make_test_state(dir.path()).await;
    let store = &state.store;

    let req1: LaunchRequest = serde_json::from_value(json!({
        "goal": "overflowing task",
        "cwd": dir.path().to_string_lossy().to_string(),
    }))
    .unwrap();
    let (t_overflow, _) = store.create_task(&req1, "autonomy").await.unwrap();

    let req2: LaunchRequest = serde_json::from_value(json!({
        "goal": "small task",
        "cwd": dir.path().to_string_lossy().to_string(),
    }))
    .unwrap();
    let (t_small, _) = store.create_task(&req2, "autonomy").await.unwrap();

    // Seed 250 events on t_overflow (cap = 100 -> should prune down to 101 remaining, i.e. delete 149).
    let tid_ov = t_overflow.id.clone();
    let now = now_ms();
    store
        .db
        .run(move |conn| {
            let tx = conn.transaction()?;
            tx.execute("DELETE FROM events WHERE task_id=?1", params![tid_ov])?;
            let mut stmt = tx.prepare(
                "INSERT INTO events(task_id, task_seq, kind, ts, payload_json) VALUES(?1, ?2, 'agent_message', ?3, '{}')",
            )?;
            for seq in 1..=250i64 {
                stmt.execute(params![tid_ov, seq, now])?;
            }
            drop(stmt);
            tx.execute(
                "UPDATE tasks SET last_task_seq=250 WHERE id=?1",
                params![tid_ov],
            )?;
            // Also seed 1 old null-task event (>7d) and 1 fresh null-task event.
            tx.execute(
                "INSERT INTO events(task_id, task_seq, kind, ts, payload_json) VALUES(NULL, 0, 'sys_old', ?1, '{}')",
                params![now - 8 * 86_400_000],
            )?;
            tx.execute(
                "INSERT INTO events(task_id, task_seq, kind, ts, payload_json) VALUES(NULL, 0, 'sys_new', ?1, '{}')",
                params![now - 1_000],
            )?;
            // Seed 1 old resolved gate (>90d), 1 recent resolved gate, and 1 old open gate.
            tx.execute(
                "INSERT INTO gates(id, task_id, kind, status, title, action_digest, choices_json, created_at, resolved_at) VALUES('g_old_res', ?1, 'permission', 'resolved', 'old', 'd1', '[]', ?2, ?2)",
                params![tid_ov, now - 95 * 86_400_000],
            )?;
            tx.execute(
                "INSERT INTO gates(id, task_id, kind, status, title, action_digest, choices_json, created_at, resolved_at) VALUES('g_new_res', ?1, 'permission', 'resolved', 'new', 'd2', '[]', ?2, ?2)",
                params![tid_ov, now - 5 * 86_400_000],
            )?;
            tx.execute(
                "INSERT INTO gates(id, task_id, kind, status, title, action_digest, choices_json, created_at, resolved_at) VALUES('g_old_open', ?1, 'permission', 'open', 'open', 'd3', '[]', ?2, NULL)",
                params![tid_ov, now - 120 * 86_400_000],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
        .unwrap();

    // Seed 55 mobile_runs with real screenshot files on disk (5 oldest should be deleted, 50 newest kept).
    let shots_dir = dir.path().join("shots");
    std::fs::create_dir_all(&shots_dir).unwrap();
    let mut shot_paths = Vec::new();
    for i in 0..55i64 {
        let p = shots_dir.join(format!("shot_{:03}.png", i));
        std::fs::write(&p, b"pngdata").unwrap();
        let p_str = p.to_string_lossy().to_string();
        shot_paths.push(p.clone());
        let tid = t_overflow.id.clone();
        let rid = format!("mr_{:03}", i);
        let ts = now + i * 10;
        let ev_json = json!({
            "id": rid,
            "screenshots": [p_str, shots_dir.join(format!("missing_{}.png", i)).to_string_lossy()],
        })
        .to_string();
        store
            .db
            .run(move |conn| {
                conn.execute(
                    "INSERT INTO mobile_runs(id, task_id, platform, device_id, status, summary, evidence_json, created_at) VALUES(?1, ?2, 'ios', 'sim', 'passed', 'ok', ?3, ?4)",
                    params![rid, tid, ev_json, ts],
                )?;
                Ok(())
            })
            .await
            .unwrap();
    }

    // First sweep with cap=100.
    let deleted1 = store.sweep_storage(100).await.unwrap();
    assert_eq!(
        deleted1, 149,
        "250 events with cap=100 deletes task_seq 1..149"
    );

    // Second sweep on already-pruned tasks should delete 0 events.
    let deleted2 = store.sweep_storage(100).await.unwrap();
    assert_eq!(
        deleted2, 0,
        "steady-state second sweep should delete 0 rows"
    );

    // Verify small task was untouched.
    let small_events = store
        .events_after(Some(t_small.id.clone()), 0, 50)
        .await
        .unwrap();
    assert_eq!(small_events.len(), 1);

    // Verify mobile_runs kept newest 50 and deleted oldest 5 + their screenshot files.
    let remaining_mruns = store
        .list_mobile_runs(Some(t_overflow.id.clone()), 100)
        .await;
    assert_eq!(remaining_mruns.len(), 50);
    for (i, p) in shot_paths.iter().enumerate() {
        if i < 5 {
            assert!(!p.exists(), "expired screenshot {} should be unlinked", i);
        } else {
            assert!(p.exists(), "retained screenshot {} should still exist", i);
        }
    }

    // Verify null-task events and resolved gates retention.
    let (old_null, new_null, old_res, new_res, old_open): (i64, i64, i64, i64, i64) = store
        .db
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
            let c = conn.query_row("SELECT COUNT(*) FROM gates WHERE id='g_old_res'", [], |r| {
                r.get(0)
            })?;
            let d = conn.query_row("SELECT COUNT(*) FROM gates WHERE id='g_new_res'", [], |r| {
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
    assert_eq!(old_null, 0, "old null-task event should be deleted");
    assert_eq!(new_null, 1, "recent null-task event should remain");
    assert_eq!(old_res, 0, "old resolved gate should be deleted");
    assert_eq!(new_res, 1, "recent resolved gate should remain");
    assert_eq!(
        old_open, 1,
        "open gate should never be deleted regardless of age"
    );

    state.store.db.close().await;
}

#[tokio::test]
async fn sweep_storage_steady_state_is_fast_on_large_history() {
    let dir = tempfile::tempdir().unwrap();
    let state = make_test_state(dir.path()).await;
    let store = &state.store;

    // Seed 25 tasks with 2,000 events each (50,000 events total) and 1,000 resolved gates,
    // all within retention limits (cap = 20_000, gates < 90d old).
    let now = now_ms();
    store
        .db
        .run(move |conn| {
            let tx = conn.transaction()?;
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
            drop(t_stmt);
            drop(e_stmt);

            let mut g_stmt = tx.prepare(
                "INSERT INTO gates(id, task_id, kind, status, title, action_digest, choices_json, created_at, resolved_at) \
                 VALUES(?1, 'task_bench_00', 'permission', 'resolved', 't', 'd', '[]', ?2, ?2)",
            )?;
            for g in 0..1000 {
                g_stmt.execute(params![format!("g_bench_{:04}", g), now - 5 * 86_400_000])?;
            }
            drop(g_stmt);
            tx.commit()?;
            Ok(())
        })
        .await
        .unwrap();

    let start = Instant::now();
    let deleted = store.sweep_storage(20_000).await.unwrap();
    let elapsed = start.elapsed();
    assert_eq!(deleted, 0);
    assert!(
        elapsed < Duration::from_millis(250),
        "steady-state sweep_storage on 50k events + 1k resolved gates should be fast, took {:?}",
        elapsed
    );

    state.store.db.close().await;
}
