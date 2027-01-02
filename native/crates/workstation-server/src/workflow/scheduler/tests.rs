use super::*;
use crate::supervisor::LoopCtx;
use crate::supervisor::Supervisor;
use crate::supervisor::test_support::{create_test_task, make_test_state_with};
use std::sync::Arc;

#[tokio::test]
async fn finalize_workflow_failed_marks_parent_failed_and_skips_pending_nodes() {
    let dir = tempfile::tempdir().unwrap();
    let ws_dir = dir.path().join("ws");
    std::fs::create_dir_all(&ws_dir).unwrap();

    let supervisor = Arc::new(Supervisor::new(dir.path().to_path_buf(), None));
    let state = make_test_state_with(dir.path(), supervisor.clone()).await;
    let ctx = LoopCtx::from_state(&state);
    let task = create_test_task(&ctx, "workflow", &ws_dir, "omp-rpc").await;
    state
        .store
        .transition_task_status(&task.id, TaskStatus::Running, None)
        .await
        .unwrap();
    state
        .store
        .repos
        .workflows
        .upsert_workflow_node(&task.id, "a", "A", "command", "running", None, "", Some(1))
        .await
        .unwrap();
    state
        .store
        .repos
        .workflows
        .upsert_workflow_node(&task.id, "b", "B", "command", "pending", None, "", Some(0))
        .await
        .unwrap();

    let rt = supervisor.get_or_create_rt(&task.id).await;
    let spec = WorkflowSpec {
        name: Some("fail-test".into()),
        max_parallel: Some(2),
        nodes: Vec::new(),
        graph_version: 1,
    };

    // 复用已派生的 LoopCtx，避免同测例反复 from_state。
    finalize_workflow_failed(&Arc::new(ctx.clone()), &task.id, &spec, "a", "boom", &rt).await;

    let updated = state
        .store
        .repos
        .tasks
        .get_task(&task.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(updated.status, "failed");
    let rows = state
        .store
        .repos
        .workflows
        .list_workflow_nodes(&task.id)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|row| row.to_value())
        .collect::<Vec<Value>>();
    let status_of = |id: &str| {
        rows.iter()
            .find(|r| r.get("nodeId").and_then(Value::as_str) == Some(id))
            .and_then(|r| r.get("status").and_then(Value::as_str))
            .unwrap_or("")
            .to_string()
    };
    assert_eq!(status_of("a"), "failed");
    assert_eq!(status_of("b"), "skipped");
}
