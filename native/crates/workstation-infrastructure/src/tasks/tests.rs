//! 覆盖原 server store/tasks 门面：创建/补丁/归档/runs/关联记录主路径。

use super::*;
use crate::db::Db;
use crate::repositories::SqliteRepositories;
use rusqlite::params;
use serde_json::json;
use std::sync::Arc;
use workstation_application::EventBroadcaster;
use workstation_application::ports::TaskPatch;
use workstation_domain::TaskStatus;
use workstation_protocol::{ArchiveFilter, EventEnvelope, LaunchRequest, VerificationRecord};

struct NoopBus;
impl EventBroadcaster for NoopBus {
    fn broadcast(&self, _ev: &EventEnvelope) {}
}

async fn test_repos() -> (tempfile::TempDir, SqliteRepositories) {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("tasks-repos.db")).await.unwrap();
    let repos = SqliteRepositories::new(db, Arc::new(NoopBus));
    (dir, repos)
}

fn launch_req(goal: &str, cwd: &std::path::Path) -> LaunchRequest {
    serde_json::from_value(json!({
        "goal": goal,
        "cwd": cwd.to_string_lossy().to_string(),
    }))
    .expect("valid LaunchRequest")
}

#[tokio::test]
async fn set_task_driver_kind_updates_row_and_decodes() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("tasks.db")).await.unwrap();
    db.run(|conn| {
            conn.execute(
                "INSERT INTO tasks(id, title, objective, status, mode, driver_kind, cwd, effective_cwd, workspace_mode, isolation_mode, autonomy_profile, created_at, updated_at) \
                 VALUES ('t1', 't', 'obj', 'ready', 'autonomy', 'omp-rpc', '/tmp', '/tmp', 'shared', 'none', 'A2', 100, 100)",
                [],
            )?;
            let changed = set_task_driver_kind_conn(conn, "t1", "acp-v1")?;
            assert_eq!(changed, 1);
            let task = conn.query_row(
                &format!("SELECT {} FROM tasks WHERE id = ?1", TASK_COLS),
                params!["t1"],
                task_from_row,
            )?;
            assert_eq!(task.driver_kind, "acp-v1");
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn create_launched_task_bundle_rolls_back_completely_on_failure() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use workstation_protocol::LaunchWorkflowNodeSeed;

    struct CountingBroadcaster(AtomicUsize);
    impl EventBroadcaster for CountingBroadcaster {
        fn broadcast(&self, _ev: &EventEnvelope) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let db = Db::open(&tmp.path().join("rollback.db")).await.unwrap();
    let bus = Arc::new(CountingBroadcaster(AtomicUsize::new(0)));
    let repo = SqliteTaskRepo::new(db.clone(), bus.clone());

    db.run(|conn| {
            conn.execute_batch(
                "CREATE TRIGGER fail_wu_insert BEFORE INSERT ON work_units BEGIN SELECT RAISE(ABORT, 'injected_wu_failure'); END;",
            )?;
            Ok(())
        })
        .await
        .unwrap();

    let req: LaunchRequest = serde_json::from_value(json!({
        "goal": "Rollback atomicity test",
        "cwd": tmp.path().to_string_lossy().to_string(),
    }))
    .unwrap();
    let bundle = LaunchTaskBundle {
        req,
        mode: "workflow".into(),
        origin: "local".into(),
        mobile_spec_json: None,
        workflow_spec_json: Some("{\"nodes\":[]}".into()),
        source_template_id: None,
        source_template_version: None,
        layout_json: Some("{}".into()),
        workflow_nodes: vec![LaunchWorkflowNodeSeed {
            node_id: "n0".into(),
            title: "Node 0".into(),
            kind: "agent".into(),
        }],
        initial_graph_version_spec_json: Some("{\"nodes\":[]}".into()),
        initial_graph_version_actor: Some("launch".into()),
        initial_graph_version_reason: Some("test".into()),
        touch_template_id: None,
        work_units: vec![("wu_crit_0".into(), "Criterion 0".into(), "pending".into())],
    };

    let err = repo.create_launched_task_bundle(bundle).await;
    assert!(
        err.is_err(),
        "expected injected trigger error to fail transaction"
    );

    let counts: (i64, i64, i64, i64, i64, i64) = db
        .read(|conn| {
            Ok((
                conn.query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))?,
                conn.query_row("SELECT COUNT(*) FROM task_specs", [], |r| r.get(0))?,
                conn.query_row("SELECT COUNT(*) FROM workflow_nodes", [], |r| r.get(0))?,
                conn.query_row("SELECT COUNT(*) FROM workflow_graph_versions", [], |r| {
                    r.get(0)
                })?,
                conn.query_row("SELECT COUNT(*) FROM work_units", [], |r| r.get(0))?,
                conn.query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))?,
            ))
        })
        .await
        .unwrap();
    assert_eq!(
        counts,
        (0, 0, 0, 0, 0, 0),
        "all rows must roll back atomically"
    );
    assert_eq!(
        bus.0.load(Ordering::Relaxed),
        0,
        "task_created must not be published when transaction rolls back"
    );
}

#[tokio::test]
async fn create_task_validates_goal_and_honors_idempotency() {
    let (dir, repos) = test_repos().await;
    let empty = launch_req("   ", dir.path());
    let err = repos
        .tasks
        .create_task(empty, "autonomy".into())
        .await
        .unwrap_err();
    assert_eq!(err.rpc_code(), "INVALID_INPUT");

    let mut req = launch_req("ship unit tests", dir.path());
    req.idempotency_key = Some("idem-1".into());
    let (t1, dedup1) = repos
        .tasks
        .create_task(req.clone(), "autonomy".into())
        .await
        .unwrap();
    assert!(!dedup1);
    assert_eq!(t1.status, "ready");

    let (t2, dedup2) = repos
        .tasks
        .create_task(req, "autonomy".into())
        .await
        .unwrap();
    assert!(dedup2);
    assert_eq!(t1.id, t2.id);
}

#[tokio::test]
async fn patch_archive_filter_and_delete_task_lifecycle() {
    let (dir, repos) = test_repos().await;
    let (t1, _) = repos
        .tasks
        .create_task(launch_req("task one", dir.path()), "autonomy".into())
        .await
        .unwrap();
    let (t2, _) = repos
        .tasks
        .create_task(launch_req("task two", dir.path()), "autonomy".into())
        .await
        .unwrap();

    let patched = repos
        .tasks
        .transition_task_status_with_patch(
            &t1.id,
            TaskStatus::Running,
            TaskPatch {
                title: Some("Renamed One".into()),
                thread_id: Some(Some("thread-1".into())),
                attempt: Some(2),
                spent_usd: Some(1.25),
                verify_commands: Some(vec!["cargo test".into()]),
                protected_paths: Some(vec!["Cargo.lock".into()]),
                ..TaskPatch::default()
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(patched.title, "Renamed One");
    assert_eq!(patched.status, "running");
    assert_eq!(patched.thread_id.as_deref(), Some("thread-1"));
    assert_eq!(patched.verify_commands, vec!["cargo test"]);
    assert_eq!(patched.protected_paths, vec!["Cargo.lock"]);

    let meta_only = repos
        .tasks
        .patch_task(
            &t1.id,
            TaskPatch {
                spent_usd: Some(2.5),
                ..TaskPatch::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(meta_only.spent_usd, 2.5);
    assert_eq!(meta_only.status, "running");

    let by_thread = repos
        .tasks
        .get_task_by_thread("thread-1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(by_thread.id, t1.id);

    let archived = repos.tasks.set_task_archived(&t1.id, true).await.unwrap();
    assert!(archived.archived_at.is_some());

    let active = repos
        .tasks
        .list_tasks(None, ArchiveFilter::ActiveOnly, 20, None, None)
        .await
        .unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].id, t2.id);

    let only_archived = repos
        .tasks
        .list_tasks(None, ArchiveFilter::ArchivedOnly, 20, None, None)
        .await
        .unwrap();
    assert_eq!(only_archived.len(), 1);
    assert_eq!(only_archived[0].id, t1.id);

    let all = repos
        .tasks
        .list_tasks(None, ArchiveFilter::IncludeAll, 20, None, None)
        .await
        .unwrap();
    assert_eq!(all.len(), 2);

    repos
        .tasks
        .archive_or_delete_task(&t1.id, true)
        .await
        .unwrap();
    assert!(repos.tasks.get_task(&t1.id).await.unwrap().is_none());
}

#[tokio::test]
async fn runs_verifications_hypotheses_decisions_and_work_units_persist() {
    let (dir, repos) = test_repos().await;
    let (task, _) = repos
        .tasks
        .create_task(launch_req("records test", dir.path()), "autonomy".into())
        .await
        .unwrap();

    let run = repos
        .tasks
        .insert_run("run-1", &task.id, 1, "agent", "running")
        .await
        .unwrap();
    assert_eq!(run.id, "run-1");
    repos
        .tasks
        .finish_run(
            "run-1",
            "done",
            Some(0),
            "completed cleanly",
            "tree123",
            "",
            Some("passed".into()),
            0.42,
            1250,
        )
        .await
        .unwrap();
    let runs = repos.tasks.recent_runs(&task.id, 10).await.unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].status, "done");
    assert_eq!(runs[0].exit_code, Some(0));
    assert_eq!(runs[0].verify_status.as_deref(), Some("passed"));
    assert_eq!(runs[0].tokens, 1250);

    let ver = VerificationRecord {
        id: "ver-1".into(),
        task_id: task.id.clone(),
        run_id: Some("run-1".into()),
        attempt: 1,
        status: "passed".into(),
        commands: vec!["cargo test".into()],
        tree_hash: "abc123".into(),
        baseline_tree_hash: "abc000".into(),
        protected_violations: vec![],
        log_digest: json!({ "summary": "all green" }),
        log_artifact_id: None,
        created_at: crate::outbox::now_ms(),
    };
    repos.tasks.save_verification(ver).await.unwrap();
    let vers = repos.tasks.list_verifications(&task.id, 10).await.unwrap();
    assert_eq!(vers.len(), 1);
    assert_eq!(vers[0].status, "passed");

    repos
        .tasks
        .upsert_hypothesis(&task.id, "h1", "initial", "open", "pending")
        .await
        .unwrap();
    repos
        .tasks
        .upsert_hypothesis(&task.id, "h1", "initial", "rejected", "failed test")
        .await
        .unwrap();
    let hyps = repos.tasks.list_hypotheses(&task.id).await.unwrap();
    assert_eq!(hyps.len(), 1);
    assert_eq!(hyps[0].status, "rejected");

    repos
        .tasks
        .add_decision(&task.id, "Use pure builder", "Easier to test")
        .await
        .unwrap();
    assert_eq!(repos.tasks.list_decisions(&task.id).await.unwrap().len(), 1);

    repos
        .tasks
        .upsert_work_unit(&task.id, "wu-1", "Add tests", "in_progress")
        .await
        .unwrap();
    repos
        .tasks
        .upsert_work_unit(&task.id, "wu-1", "Add tests", "done")
        .await
        .unwrap();
    let wus = repos.tasks.list_work_units(&task.id).await.unwrap();
    assert_eq!(wus.len(), 1);
    assert_eq!(wus[0].status, "done");

    let cap_id = repos
        .tasks
        .save_capsule(
            &task.id,
            "omp-rpc",
            "codex-rpc",
            "# Summary",
            42,
            3,
            json!({ "ok": true }).into(),
        )
        .await
        .unwrap();
    assert!(cap_id.starts_with("cap_"));

    let linked = repos
        .tasks
        .set_task_pr_link(
            &task.id,
            "github",
            "https://github.com/ToBeDefined/Workstation/pull/142",
            Some(142),
            Some("deadbeef".into()),
            Some("pending".into()),
        )
        .await
        .unwrap()
        .expect("task should exist");
    assert_eq!(linked.pr_provider.as_deref(), Some("github"));
    assert_eq!(
        linked.pr_url.as_deref(),
        Some("https://github.com/ToBeDefined/Workstation/pull/142")
    );
    assert_eq!(linked.pr_number, Some(142));
    assert_eq!(linked.pr_head_sha.as_deref(), Some("deadbeef"));
    assert_eq!(linked.ci_status.as_deref(), Some("pending"));

    assert!(
        repos
            .tasks
            .set_task_ci_status(&task.id, "fail", None)
            .await
            .unwrap()
    );
    let reloaded = repos.tasks.get_task(&task.id).await.unwrap().unwrap();
    assert_eq!(reloaded.ci_status.as_deref(), Some("fail"));
    assert_eq!(reloaded.pr_head_sha.as_deref(), Some("deadbeef"));
}

#[tokio::test]
async fn transition_task_status_enforces_domain_rules_and_rejects_invalid_jumps() {
    let (dir, repos) = test_repos().await;
    let (task, _) = repos
        .tasks
        .create_task(
            launch_req("transition guard", dir.path()),
            "autonomy".into(),
        )
        .await
        .unwrap();
    assert_eq!(task.status, "ready");

    let err = repos
        .tasks
        .transition_task_status(&task.id, TaskStatus::Done, None)
        .await
        .unwrap_err();
    assert_eq!(err.rpc_code(), "INVALID_INPUT");
    assert_eq!(
        repos
            .tasks
            .get_task(&task.id)
            .await
            .unwrap()
            .unwrap()
            .status,
        "ready"
    );

    let t = repos
        .tasks
        .transition_task_status(&task.id, TaskStatus::Running, None)
        .await
        .unwrap();
    assert_eq!(t.status, "running");
    let t = repos
        .tasks
        .transition_task_status(&task.id, TaskStatus::Verifying, None)
        .await
        .unwrap();
    assert_eq!(t.status, "verifying");
    let t = repos
        .tasks
        .transition_task_status(&task.id, TaskStatus::Done, None)
        .await
        .unwrap();
    assert_eq!(t.status, "done");

    let err = repos
        .tasks
        .transition_task_status(&task.id, TaskStatus::Running, None)
        .await
        .unwrap_err();
    assert_eq!(err.rpc_code(), "INVALID_INPUT");

    let t = repos
        .tasks
        .transition_task_status(&task.id, TaskStatus::Ready, None)
        .await
        .unwrap();
    assert_eq!(t.status, "ready");
    let t = repos
        .tasks
        .transition_task_status(&task.id, TaskStatus::Running, None)
        .await
        .unwrap();
    assert_eq!(t.status, "running");
}
