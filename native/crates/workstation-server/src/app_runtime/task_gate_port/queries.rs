use super::super::app_err_from_rpc;
use crate::store::Store;
use serde_json::Value;
use std::path::Path;
use std::sync::Arc;
use workstation_application::{
    AppError, BoxFuture, GateListResponse, ListCheckpointsResponse, MissionResponse,
    TaskListParams, TaskListResponse, ThreadListResponse,
};
use workstation_protocol::{
    ArchiveFilter, GateRecord, TaskListCursor, TaskRecord, TaskSearchResponse, ThreadListItem,
};

/// read_model::build_mission 仍返回 Value；本批保留唯一 decode 入口（后续 batch 再类型化）。
fn decode_mission(value: Value) -> Result<MissionResponse, AppError> {
    serde_json::from_value(value).map_err(|e| AppError::internal(e.to_string()))
}

pub(super) fn list_tasks(
    store: &Store,
    params: TaskListParams,
    include_gates: bool,
) -> BoxFuture<'static, TaskListResponse> {
    let store = store.clone();
    Box::pin(async move {
        let tasks = store
            .repos
            .tasks
            .list_tasks(
                params.status,
                params.archive_filter,
                params.limit,
                params.cursor_updated_at,
                params.cursor_id,
            )
            .await?;
        let next_cursor = tasks.last().map(|t| TaskListCursor {
            cursor_updated_at: t.updated_at,
            cursor_id: t.id.clone(),
        });
        let open_gates: Vec<GateRecord> = if include_gates {
            store
                .repos
                .gates
                .list_gates(Some("open".into()), None, 200)
                .await
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let seq_max = tasks.iter().map(|t| t.last_seq).max().unwrap_or(0);
        Ok(TaskListResponse {
            tasks,
            gates: open_gates,
            next_cursor,
            seq: seq_max,
            version: seq_max,
        })
    })
}

pub(super) fn search_tasks_and_events(
    store: &Store,
    query: String,
    limit: Option<i64>,
    include_gates: bool,
    include_evidence: bool,
) -> BoxFuture<'static, TaskSearchResponse> {
    let store = store.clone();
    Box::pin(async move {
        store
            .repos
            .events
            .search_tasks_and_events(query, limit, include_gates, include_evidence)
            .await
            .map_err(app_err_from_rpc)
    })
}

pub(super) fn list_threads(
    store: &Store,
    task_id: Option<String>,
    limit: i64,
) -> BoxFuture<'static, ThreadListResponse> {
    let store = store.clone();
    Box::pin(async move {
        let mut threads = Vec::new();
        if let Some(tid) = task_id {
            if let Some(t) = store.repos.tasks.get_task(&tid).await? {
                threads.push(thread_item(&t));
            }
        } else {
            let ts = store
                .repos
                .tasks
                .list_tasks(None, ArchiveFilter::ActiveOnly, limit, None, None)
                .await
                .unwrap_or_default();
            for t in &ts {
                threads.push(thread_item(t));
            }
        }
        Ok(ThreadListResponse { threads })
    })
}

fn thread_item(t: &TaskRecord) -> ThreadListItem {
    let id = t.thread_id.clone().unwrap_or_else(|| t.id.clone());
    ThreadListItem {
        id: id.clone(),
        thread_id: id,
        task_id: t.id.clone(),
        driver_kind: t.driver_kind.clone(),
        status: t.status.clone(),
        title: t.title.clone(),
    }
}

pub(super) fn get_mission(
    store: &Store,
    supervisor: &Arc<crate::supervisor::Supervisor>,
    task_id: &str,
    include_gates: bool,
) -> BoxFuture<'static, MissionResponse> {
    let store = store.clone();
    let supervisor = Arc::clone(supervisor);
    let tid = task_id.to_string();
    Box::pin(async move {
        let value = crate::read_model::build_mission(&store, &supervisor, &tid, include_gates)
            .await
            .map_err(app_err_from_rpc)?;
        decode_mission(value)
    })
}

pub(super) fn list_checkpoints(
    store: &Store,
    task_id: &str,
    limit: i64,
) -> BoxFuture<'static, ListCheckpointsResponse> {
    let store = store.clone();
    let tid = task_id.to_string();
    Box::pin(async move {
        let task = store
            .repos
            .tasks
            .get_task(&tid)
            .await?
            .ok_or_else(|| AppError::not_found("task not found"))?;
        let checkpoints = store
            .repos
            .checkpoints
            .list_checkpoints(&task.id, limit)
            .await?;
        let is_git_repo = crate::gitops::is_git_repo(Path::new(&task.effective_cwd)).await;
        Ok(ListCheckpointsResponse {
            task_id: task.id,
            is_git_repo,
            checkpoints,
        })
    })
}

pub(super) fn list_gates(
    store: &Store,
    status: Option<String>,
    task_id: Option<String>,
    limit: i64,
) -> BoxFuture<'static, GateListResponse> {
    let store = store.clone();
    Box::pin(async move {
        let gates = store.repos.gates.list_gates(status, task_id, limit).await?;
        Ok(GateListResponse { gates })
    })
}
