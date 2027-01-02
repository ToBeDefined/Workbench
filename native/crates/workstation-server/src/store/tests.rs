//! Store 装配层测试助手与回归用例（生产 `mod.rs` 保持装配-only）。

use super::*;
use crate::db::Db;
use crate::hub::Hub;
use crate::types::{EventEnvelope, GateChoice, LaunchRequest, RpcResult};
use serde_json::json;
use std::sync::Arc;
use workstation_application::ports::TaskPatch;
use workstation_domain::TaskStatus;

pub(crate) async fn test_store() -> (tempfile::TempDir, Store) {
    let (dir, store, _hub) = test_store_with_hub().await;
    (dir, store)
}

/// 需要订阅 Outbox/Hub 事件广播时使用（Store 本身不再暴露 hub）。
pub(crate) async fn test_store_with_hub() -> (tempfile::TempDir, Store, Arc<Hub>) {
    let dir = tempfile::tempdir().expect("create tempdir");
    let db = Db::open(&dir.path().join("test.db"))
        .await
        .expect("open test db");
    let hub = Arc::new(Hub::new());
    let store = Store::new(db, hub.clone());
    (dir, store, hub)
}

pub(crate) fn test_launch_req(goal: &str, cwd: &std::path::Path) -> LaunchRequest {
    serde_json::from_value(serde_json::json!({
        "goal": goal,
        "cwd": cwd.to_string_lossy().to_string(),
    }))
    .expect("valid test LaunchRequest")
}

/// 测试专用：经 Outbox 批次写入事件，替代已删除的 store/events 门面。
impl Store {
    pub(crate) async fn seed_events_for_test(
        &self,
        events: Vec<(Option<String>, String, serde_json::Value)>,
    ) -> RpcResult<Vec<EventEnvelope>> {
        use workstation_application::OutboxEvent;
        let batch = events
            .into_iter()
            .map(|(task_id, kind, payload)| OutboxEvent {
                task_id,
                run_id: None,
                kind,
                payload: payload.into(),
            })
            .collect();
        self.repos
            .events
            .append_events_batch(batch, false)
            .await
            .map_err(RpcError::from)
    }
}

#[test]
fn task_patch_distinguishes_omission_clear_and_update() {
    // typed TaskPatch：None=省略，Some(None)=清除，Some(Some(_))=写入。
    let patch = TaskPatch {
        budget_usd: Some(None),
        active_run_id: Some(Some("run".into())),
        protected_paths: Some(vec!["src".into()]),
        plan_mode: Some(false),
        archived_at: Some(Some(0)),
        ..Default::default()
    };
    assert_eq!(patch.budget_usd, Some(None));
    assert_eq!(patch.active_run_id, Some(Some("run".into())));
    assert_eq!(patch.thread_id, None);
    assert_eq!(patch.plan_phase, None);
    assert_eq!(patch.protected_paths, Some(vec!["src".into()]));
    assert_eq!(patch.archived_at, Some(Some(0)));
    assert_eq!(patch.plan_mode, Some(false));
}

#[test]
fn extract_input_gate_metadata_handles_secret_editor_and_non_input_kinds() {
    assert_eq!(
        extract_input_gate_metadata("permission", r#"{"prefill":"abc"}"#),
        (None, None, None)
    );
    assert_eq!(
        extract_input_gate_metadata(
            "input_request",
            r#"{"isSecret":true,"prefill":"top-secret","multiline":false}"#,
        ),
        (Some(true), None, Some(false))
    );
    assert_eq!(
        extract_input_gate_metadata(
            "input_request",
            r#"{"method":"editor","prefill":"initial text"}"#,
        ),
        (Some(false), Some("initial text".to_string()), Some(true))
    );
    assert_eq!(
        extract_input_gate_metadata("input_request", "not-json"),
        (Some(false), None, Some(false))
    );
}

#[test]
fn map_anyhow_err_maps_known_prefixes_and_domain_errors() {
    assert_eq!(
        map_anyhow_err(anyhow::anyhow!("INVALID_INPUT:bad field")).code,
        "INVALID_INPUT"
    );
    assert_eq!(
        map_anyhow_err(anyhow::anyhow!("NOT_FOUND:missing")).code,
        "NOT_FOUND"
    );
    let gate_nf = map_anyhow_err(anyhow::anyhow!("GATE_NOT_FOUND:gone"));
    assert_eq!(gate_nf.code, "NOT_FOUND");
    assert_eq!(gate_nf.reason_code.as_deref(), Some("gate_not_found"));
    assert_eq!(
        map_anyhow_err(anyhow::anyhow!("GATE_ALREADY_RESOLVED:done")).code,
        "GATE_ALREADY_RESOLVED"
    );
    assert_eq!(
        map_anyhow_err(anyhow::anyhow!("VERSION_CONFLICT:stale")).code,
        "VERSION_CONFLICT"
    );
    assert_eq!(
        map_anyhow_err(anyhow::anyhow!("WORKSPACE_BUSY:locked")).code,
        "WORKSPACE_BUSY"
    );
    assert_eq!(
        map_anyhow_err(anyhow::anyhow!("unexpected failure")).code,
        "INTERNAL_ERROR"
    );
}

#[tokio::test]
async fn meta_and_trusted_task_ids_round_trip() {
    let (_dir, store) = test_store().await;
    assert_eq!(
        store.repos.meta.meta_get("missing.key").await.unwrap(),
        None
    );
    store
        .repos
        .meta
        .meta_set("ui.defaultTab", "missions")
        .await
        .unwrap();
    assert_eq!(
        store
            .repos
            .meta
            .meta_get("ui.defaultTab")
            .await
            .unwrap()
            .as_deref(),
        Some("missions")
    );
    store
        .repos
        .meta
        .meta_set("ui.defaultTab", "overview")
        .await
        .unwrap();
    assert_eq!(
        store
            .repos
            .meta
            .meta_get("ui.defaultTab")
            .await
            .unwrap()
            .as_deref(),
        Some("overview")
    );

    store
        .repos
        .meta
        .meta_set("task_origin:t-local", "local")
        .await
        .unwrap();
    store
        .repos
        .meta
        .meta_set("task_origin:t-remote", "remote")
        .await
        .unwrap();
    let trusted = store
        .repos
        .meta
        .list_local_trusted_task_ids()
        .await
        .unwrap();
    assert_eq!(trusted, vec!["t-local".to_string()]);
}

#[tokio::test]
async fn snapshots_and_db_stats_aggregate_task_data() {
    let (dir, store) = test_store().await;
    let (task, _) = store
        .repos
        .tasks
        .create_task(
            test_launch_req("snapshot goal", dir.path()),
            "autonomy".into(),
        )
        .await
        .unwrap();
    store
        .repos
        .tasks
        .upsert_hypothesis(&task.id, "h1", "use wal", "supported", "fast")
        .await
        .unwrap();
    store
        .repos
        .tasks
        .add_decision(&task.id, "keep sqlite", "zero external deps")
        .await
        .unwrap();
    store
        .repos
        .tasks
        .upsert_work_unit(&task.id, "wu1", "write tests", "done")
        .await
        .unwrap();
    let (gate, _) = store
        .create_gate(
            Some(task.id.clone()),
            "permission",
            "Approve command",
            "Run cargo test",
            "low",
            &json!({ "cmd": "cargo test" }),
            vec![GateChoice {
                id: "allow".into(),
                label: "Allow".into(),
                rule_prefixes: Vec::new(),
            }],
            Some("allow".into()),
            json!({}),
            None,
        )
        .await
        .unwrap();

    let overview = store
        .repos
        .tasks
        .get_overview_snapshot(20, ArchiveFilter::ActiveOnly)
        .await
        .unwrap();
    assert_eq!(overview.tasks.len(), 1);
    assert_eq!(overview.open_gates.len(), 1);
    assert_eq!(overview.open_gates[0].id, gate.id);

    let mission = store
        .repos
        .tasks
        .get_mission_snapshot(&task.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(mission.task.id, task.id);
    assert_eq!(mission.hypotheses.len(), 1);
    assert_eq!(mission.decisions.len(), 1);
    assert_eq!(mission.work_units.len(), 1);
    assert_eq!(mission.open_gates.len(), 1);
    assert!(
        store
            .repos
            .tasks
            .get_mission_snapshot("missing-id")
            .await
            .unwrap()
            .is_none()
    );

    let capsule = store
        .repos
        .tasks
        .get_capsule_inputs(&task.id)
        .await
        .unwrap();
    assert_eq!(capsule.hypotheses.len(), 1);
    assert_eq!(capsule.decisions.len(), 1);
    assert_eq!(capsule.work_units.len(), 1);
    assert!(capsule.event_count >= 2);

    let stats = store.repos.maintenance.db_stats().await.unwrap().to_value();
    assert_eq!(stats["openGates"].as_i64(), Some(1));
    assert!(stats["eventsMaxSeq"].as_i64().unwrap_or(0) >= 2);
    assert!(store.artifacts_dir().ends_with("artifacts"));
}

#[tokio::test]
async fn recover_after_restart_cancels_orphan_gates_and_pauses_running_tasks() {
    let (dir, store) = test_store().await;
    let (task, _) = store
        .repos
        .tasks
        .create_task(
            test_launch_req("running task", dir.path()),
            "autonomy".into(),
        )
        .await
        .unwrap();
    store
        .transition_task_status(&task.id, TaskStatus::Running, None)
        .await
        .unwrap();
    let (perm_gate, _) = store
        .create_gate(
            Some(task.id.clone()),
            "permission",
            "Orphan dialog",
            "Waiting on driver",
            "medium",
            &json!({ "op": "exec" }),
            vec![GateChoice {
                id: "allow".into(),
                label: "Allow".into(),
                rule_prefixes: Vec::new(),
            }],
            None,
            json!({}),
            None,
        )
        .await
        .unwrap();

    let summary = store.recover_after_restart().await.unwrap();
    assert_eq!(summary.interrupted_tasks, 1);
    assert_eq!(summary.recovery_gates_created, 1);

    let cancelled = store
        .repos
        .gates
        .get_gate(&perm_gate.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cancelled.status, "cancelled");

    // 恢复门创建后会显式转入 waiting_gate，供装配层推送 overview。
    let recovered_task = store.repos.tasks.get_task(&task.id).await.unwrap().unwrap();
    assert_eq!(recovered_task.status, "waiting_gate");

    let open_gates = store
        .repos
        .gates
        .list_gates(Some("open".into()), Some(task.id.clone()), 10)
        .await
        .unwrap();
    assert_eq!(open_gates.len(), 1);
    assert_eq!(open_gates[0].kind, "interrupted");
    assert_eq!(summary.overview_pushes.len(), 1);
    assert_eq!(summary.overview_pushes[0].task_id, task.id);
    assert_eq!(summary.overview_pushes[0].gate_id, open_gates[0].id);
}
