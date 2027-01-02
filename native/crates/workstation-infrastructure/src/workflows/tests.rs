//! 覆盖原 server store/workflows 门面：子任务运行态查询、child 创建与 layout/origin。

use super::*;
use crate::db::Db;
use crate::repositories::SqliteRepositories;
use crate::tasks::SqliteTaskRepo;
use parking_lot::Mutex;
use rusqlite::{OptionalExtension, params};
use serde_json::json;
use std::sync::Arc;
use workstation_application::{EventBroadcaster, TaskRepository, WorkflowRepository};
use workstation_domain::TaskStatus;
use workstation_protocol::{
    CreateGateInput, EventEnvelope, LaunchRequest, MobileRunEvidence, WorkflowLayoutJson,
};

struct RecordingBus(Mutex<Vec<EventEnvelope>>);

impl RecordingBus {
    fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(Vec::new())))
    }

    fn events(&self) -> Vec<EventEnvelope> {
        self.0.lock().clone()
    }
}

impl EventBroadcaster for RecordingBus {
    fn broadcast(&self, ev: &EventEnvelope) {
        self.0.lock().push(ev.clone());
    }
}

struct NoopBus;
impl EventBroadcaster for NoopBus {
    fn broadcast(&self, _ev: &EventEnvelope) {}
}

async fn test_repos() -> (tempfile::TempDir, SqliteRepositories) {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("wf-repos.db")).await.unwrap();
    let repos = SqliteRepositories::new(db, Arc::new(NoopBus));
    (dir, repos)
}

async fn test_repos_with_bus() -> (tempfile::TempDir, SqliteRepositories, Arc<RecordingBus>) {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("wf-bus.db")).await.unwrap();
    let bus = RecordingBus::new();
    let repos = SqliteRepositories::new(db, bus.clone());
    (dir, repos, bus)
}

fn launch_req(goal: &str, cwd: &std::path::Path) -> LaunchRequest {
    serde_json::from_value(json!({
        "goal": goal,
        "cwd": cwd.to_string_lossy().to_string(),
    }))
    .expect("valid LaunchRequest")
}

#[tokio::test]
async fn complete_workflow_node_ok_prunes_hypotheses_to_200_and_emits_two_events() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("wf.db")).await.unwrap();
    let bus = RecordingBus::new();
    let tasks = SqliteTaskRepo::new(db.clone(), bus.clone());
    let workflows = SqliteWorkflowRepo::new(db.clone(), bus.clone());

    let (parent, _) = tasks
        .create_task(launch_req("wf complete", dir.path()), "workflow".into())
        .await
        .unwrap();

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

    // 预置 205 条假设，完成节点时应触发裁剪到 200。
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

    bus.0.lock().clear();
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
    assert_eq!(rows[0].node_id, "node_build");
    assert_eq!(rows[0].status, "done");
    assert_eq!(rows[0].summary, "all checks passed");
    assert_eq!(rows[0].child_task_id.as_deref(), Some("child_123"));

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

    let events = bus.events();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].kind, "hypothesis_recorded");
    assert_eq!(events[0].payload["id"], "wf_node_build");
    assert_eq!(events[1].kind, "workflow_node_done");
    assert_eq!(events[1].payload["nodeId"], "node_build");
}

#[tokio::test]
async fn repository_dtos_roundtrip_persisted_json_exactly() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("dto-roundtrip.db"))
        .await
        .unwrap();
    let bus = Arc::new(NoopBus);
    let tasks = SqliteTaskRepo::new(db.clone(), bus.clone());
    let workflows = SqliteWorkflowRepo::new(db.clone(), bus);

    let (parent, _) = tasks
        .create_task(launch_req("dto roundtrip", dir.path()), "workflow".into())
        .await
        .unwrap();

    let capsule_json = json!({
        "schemaVersion": 1,
        "nested": { "items": [true, null, "x"] },
        "ratio": 1.5
    });
    let cap_id = tasks
        .save_capsule(
            &parent.id,
            "omp-rpc",
            "acp",
            "summary",
            12,
            0,
            workstation_protocol::CapsulePayload::from(capsule_json.clone()),
        )
        .await
        .unwrap();
    let stored_cap: String = db
        .read(move |conn| -> anyhow::Result<String> {
            Ok(conn.query_row(
                "SELECT capsule_json FROM capsules WHERE id=?1",
                params![cap_id],
                |r| r.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(stored_cap, capsule_json.to_string());
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&stored_cap).unwrap(),
        capsule_json
    );

    let mobile_spec = json!({
        "platform": "ios",
        "appBundleId": "com.example.app",
        "checks": ["launch"]
    });
    workflows
        .set_task_mobile_spec(&parent.id, &mobile_spec.to_string())
        .await
        .unwrap();
    let loaded_mobile = workflows.get_task_mobile_spec(&parent.id).await.unwrap();
    assert_eq!(loaded_mobile.unwrap().platform, "ios");

    let spec_raw = "{ \"name\": \"CI\", \"nodes\": [] }";
    workflows
        .set_task_workflow_spec(&parent.id, spec_raw)
        .await
        .unwrap();
    assert_eq!(
        workflows.get_workflow_spec(&parent.id).await.unwrap(),
        Some(spec_raw.to_string())
    );

    let evidence_value = json!({ "id": "mr-1", "screenshots": [] });
    let evidence: MobileRunEvidence = serde_json::from_value(evidence_value.clone()).unwrap();
    workflows
        .insert_mobile_run("mr-1", &parent.id, "ios", "sim-1", "passed", "ok", evidence)
        .await
        .unwrap();
    let runs = workflows
        .list_mobile_runs(Some(parent.id.clone()), 10)
        .await
        .unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(serde_json::to_value(&runs[0]).unwrap(), evidence_value);

    workflows
        .upsert_workflow_node(
            &parent.id,
            "n1",
            "Build",
            "agent",
            "running",
            None,
            "starting",
            Some(3),
        )
        .await
        .unwrap();
    workflows
        .upsert_workflow_node(
            &parent.id,
            "n1",
            "Build",
            "agent",
            "done",
            None,
            "finished",
            Some(1),
        )
        .await
        .unwrap();
    let node_rows = workflows.list_workflow_nodes(&parent.id).await.unwrap();
    assert_eq!(node_rows.len(), 1);
    assert_eq!(node_rows[0].status, "done");
    assert_eq!(node_rows[0].summary, "finished");
    let updated_at = node_rows[0].updated_at;
    assert_eq!(
        node_rows[0].to_value(),
        json!({
            "nodeId": "n1",
            "id": "n1",
            "title": "Build",
            "kind": "agent",
            "kindLabel": "智能体实现",
            "status": "done",
            "childTaskId": null,
            "childStatus": null,
            "childOpenGates": 0,
            "blockedByChildGate": false,
            "attempt": 1,
            "summary": "finished",
            "updatedAt": updated_at,
            "dependsOn": [],
            "verifyCommands": [],
            "optional": false,
            "locked": false,
            "protectedPaths": []
        })
    );

    let layout_value = json!({ "nodes": { "n1": { "x": 10, "y": 20, "note": null } } });
    workflows
        .save_workflow_layout(&parent.id, WorkflowLayoutJson::from(layout_value.clone()))
        .await
        .unwrap();
    workflows
        .set_task_workflow_origin_and_layout(&parent.id, Some("tpl-ci".into()), Some(2), None)
        .await
        .unwrap();
    let (loaded_layout, tpl_id, tpl_ver) = workflows
        .get_workflow_layout_and_origin(&parent.id)
        .await
        .unwrap();
    assert_eq!(loaded_layout.to_value(), layout_value);
    assert_eq!(tpl_id.as_deref(), Some("tpl-ci"));
    assert_eq!(tpl_ver, Some(2));
    assert_eq!(
        workflows
            .get_workflow_graph_version(&parent.id)
            .await
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn child_runtime_map_gates_spent_and_paused_queries_work() {
    let (dir, repos) = test_repos().await;
    let (parent, _) = repos
        .tasks
        .create_task(launch_req("parent", dir.path()), "workflow".into())
        .await
        .unwrap();

    let mut c1_req = launch_req("child 1", dir.path());
    c1_req.parent_task_id = Some(parent.id.clone());
    let (c1, _) = repos
        .tasks
        .create_task(c1_req, "autonomy".into())
        .await
        .unwrap();
    repos
        .tasks
        .transition_task_status(&c1.id, TaskStatus::Paused, None)
        .await
        .unwrap();
    // 直接写入 spent_usd，覆盖 child sum 查询路径。
    let c1_id = c1.id.clone();
    repos
        .uow
        .db
        .run(move |conn| -> anyhow::Result<()> {
            conn.execute(
                "UPDATE tasks SET spent_usd = ?1 WHERE id = ?2",
                params![1.5_f64, c1_id],
            )?;
            Ok(())
        })
        .await
        .unwrap();

    let mut c2_req = launch_req("child 2", dir.path());
    c2_req.parent_task_id = Some(parent.id.clone());
    let (c2, _) = repos
        .tasks
        .create_task(c2_req, "autonomy".into())
        .await
        .unwrap();
    repos
        .tasks
        .transition_task_status(&c2.id, TaskStatus::Running, None)
        .await
        .unwrap();
    let c2_id = c2.id.clone();
    repos
        .uow
        .db
        .run(move |conn| -> anyhow::Result<()> {
            conn.execute(
                "UPDATE tasks SET spent_usd = ?1 WHERE id = ?2",
                params![2.25_f64, c2_id],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    repos
        .gates
        .create_gate(CreateGateInput {
            task_id: Some(c2.id.clone()),
            kind: "permission".into(),
            title: "Child gate".into(),
            summary: "Approve".into(),
            risk_class: "low".into(),
            action: json!({}),
            choices: vec![],
            recommended: None,
            context: json!({}),
            idempotency_key: None,
        })
        .await
        .unwrap();

    let map = repos.workflows.child_runtime_map(&parent.id).await.unwrap();
    assert_eq!(map.get(&c1.id), Some(&("paused".to_string(), 0)));
    assert_eq!(map.get(&c2.id), Some(&("waiting_gate".to_string(), 1)));

    let child_gates = repos
        .workflows
        .list_child_open_gates(&parent.id)
        .await
        .unwrap();
    assert_eq!(child_gates.len(), 1);
    assert_eq!(child_gates[0].task_id.as_deref(), Some(c2.id.as_str()));

    let total_spent = repos.workflows.sum_child_spent(&parent.id).await.unwrap();
    assert!((total_spent - 3.75).abs() < 1e-6);

    let paused = repos
        .workflows
        .list_child_paused_tasks(&parent.id)
        .await
        .unwrap();
    assert_eq!(paused.len(), 2);
}

#[tokio::test]
async fn create_workflow_child_task_handles_validation_trust_tagging_and_idempotency() {
    let (dir, repos, bus) = test_repos_with_bus().await;
    let (parent, _) = repos
        .tasks
        .create_task(launch_req("wf parent", dir.path()), "workflow".into())
        .await
        .unwrap();

    // 空/空白 goal 直接拒绝，且不创建 workflow node。
    let mut empty_req = launch_req("   ", dir.path());
    empty_req.parent_task_id = Some(parent.id.clone());
    let err = repos
        .workflows
        .create_workflow_child_task(empty_req, &parent.id, "node_bad", "Bad", "agent", 1, true)
        .await
        .unwrap_err();
    assert_eq!(err.rpc_code(), "INVALID_INPUT");
    assert!(
        repos
            .workflows
            .list_workflow_nodes(&parent.id)
            .await
            .unwrap()
            .is_empty()
    );

    bus.0.lock().clear();
    let mut req = launch_req("run unit tests", dir.path());
    req.parent_task_id = Some(parent.id.clone());
    req.idempotency_key = Some("wf-child-idem-1".into());
    let (child, hit1) = repos
        .workflows
        .create_workflow_child_task(
            req.clone(),
            &parent.id,
            "node_test",
            "Test",
            "agent",
            1,
            true,
        )
        .await
        .unwrap();
    assert!(!hit1);
    assert_eq!(child.parent_task_id.as_deref(), Some(parent.id.as_str()));
    assert_eq!(child.status, "ready");

    let events = bus.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, "task_created");
    assert_eq!(events[0].task_id.as_deref(), Some(child.id.as_str()));

    let origin_key = format!("task_origin:{}", child.id);
    let origin_val = repos.meta.meta_get(&origin_key).await.unwrap();
    assert_eq!(origin_val.as_deref(), Some("local"));

    let nodes = repos
        .workflows
        .list_workflow_nodes(&parent.id)
        .await
        .unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].node_id, "node_test");
    assert_eq!(nodes[0].status, "running");
    assert_eq!(nodes[0].child_task_id.as_deref(), Some(child.id.as_str()));
    assert_eq!(nodes[0].attempt, 1);

    bus.0.lock().clear();
    let (child_again, hit2) = repos
        .workflows
        .create_workflow_child_task(req, &parent.id, "node_test", "Test", "agent", 2, false)
        .await
        .unwrap();
    assert!(hit2);
    assert_eq!(child_again.id, child.id);
    assert!(bus.events().is_empty());

    let nodes_after = repos
        .workflows
        .list_workflow_nodes(&parent.id)
        .await
        .unwrap();
    assert_eq!(nodes_after.len(), 1);
    assert_eq!(nodes_after[0].attempt, 2);

    let mut req_untrusted = launch_req("remote child", dir.path());
    req_untrusted.parent_task_id = Some(parent.id.clone());
    let (untrusted_child, hit3) = repos
        .workflows
        .create_workflow_child_task(
            req_untrusted,
            &parent.id,
            "node_remote",
            "Remote",
            "agent",
            1,
            false,
        )
        .await
        .unwrap();
    assert!(!hit3);
    let untrusted_key = format!("task_origin:{}", untrusted_child.id);
    let untrusted_origin = repos.meta.meta_get(&untrusted_key).await.unwrap();
    assert_eq!(untrusted_origin, None);
}
