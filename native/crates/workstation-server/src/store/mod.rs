mod pool_reset;
mod workflows;

pub use pool_reset::{
    PoolResetRunner, SharedPoolResetRunner, noop_pool_reset_runner, verify_pool_reset_runner,
};
pub use workstation_protocol::{
    ArchiveFilter, CapsuleInputs, LaunchTaskBundle, LaunchWorkflowNodeSeed, MissionSnapshot,
    OverviewSnapshot, RestartRecoverySummary, WorkflowGraphSnapshot, WorkflowNodesSnapshot,
};

use crate::db::Db;
use crate::hub::{Hub, HubEventBroadcaster};
use crate::types::*;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use workstation_application::ports::TaskPatch;
use workstation_application::{EventBroadcaster, NoopTaskStatusPublisher, TaskStatusPublisher};
use workstation_domain::TaskStatus;
use workstation_infrastructure::SqliteRepositories;
use workstation_protocol::CreateGateInput;

/// 解码 `patch_task` 边界上的遗留 JSON；未知/类型错误字段忽略，显式 null 才清除可空字段。
fn decode_task_patch(value: Value) -> RpcResult<TaskPatch> {
    decode_patch(
        value,
        "task status cannot be mutated via patch_task; use Store::transition_task_status",
    )
}

/// 解码 `transition_task_status_with_patch` 边界上的遗留 JSON；status 必须走 typed TaskStatus。
fn decode_task_patch_for_transition(value: Value) -> RpcResult<TaskPatch> {
    decode_patch(
        value,
        "task status must be passed as a typed TaskStatus, not inside patch JSON",
    )
}

fn decode_patch(value: Value, status_error: &str) -> RpcResult<TaskPatch> {
    if value.get("status").is_some() {
        return Err(workstation_domain::DomainError::field_invalid("status", status_error).into());
    }
    let get = |key: &str| value.get(key);
    let string = |v: &Value| v.as_str().map(str::to_owned);
    let strings = |v: &Value| {
        v.as_array()
            .map(|items| items.iter().filter_map(string).collect())
    };
    Ok(TaskPatch {
        effective_cwd: get("effectiveCwd").and_then(string),
        workspace_mode: get("workspaceMode").and_then(string),
        worktree_repo_root: nullable(get("worktreeRepoRoot"), string),
        worktree_path: nullable(get("worktreePath"), string),
        attempt: get("attempt").and_then(Value::as_i64),
        spent_usd: get("spentUsd").and_then(Value::as_f64),
        thread_id: nullable(get("threadId"), string),
        active_run_id: nullable(get("activeRunId"), string),
        pool_slot_id: nullable(get("poolSlotId"), string),
        failure_sig: get("failureSig").and_then(string),
        repeat_fail_count: get("repeatFailCount").and_then(Value::as_i64),
        max_attempts: get("maxAttempts").and_then(Value::as_i64),
        title: get("title").and_then(string),
        verify_commands: get("verifyCommands").and_then(strings),
        protected_paths: get("protectedPaths").and_then(strings),
        budget_usd: nullable(get("budgetUsd"), Value::as_f64),
        archived_at: nullable(get("archivedAt"), Value::as_i64),
        plan_mode: get("planMode").and_then(Value::as_bool),
        plan_phase: nullable(get("planPhase"), string),
    })
}

fn nullable<T>(
    value: Option<&Value>,
    parse: impl FnOnce(&Value) -> Option<T>,
) -> Option<Option<T>> {
    match value? {
        Value::Null => Some(None),
        other => parse(other).map(Some),
    }
}

#[derive(Clone)]
pub struct Store {
    pub db: Db,
    /// 直连 infrastructure 仓储；只读/meta/checkpoint/policy/mission/维护类调用方应优先走 repos，避免再叠 Store 薄门面。
    pub repos: Arc<SqliteRepositories>,
    /// 构造期注入的任务状态发布 Port（测试默认 noop）。
    status_publisher: Arc<dyn TaskStatusPublisher>,
    pool_roots_generation: Arc<AtomicU64>,
    /// 池槽位 reset 命令执行器（生产为 verify；测试默认 noop）。
    pub(crate) pool_reset: SharedPoolResetRunner,
}

impl Store {
    /// 由装配层注入 EventBroadcaster（通常为 HubEventBroadcaster）；Store 不再持有 Hub。
    /// 状态发布默认 noop，生产装配应再链式 `with_status_publisher`。
    pub fn with_broadcaster(db: Db, broadcaster: Arc<dyn EventBroadcaster>) -> Self {
        Self {
            repos: Arc::new(SqliteRepositories::new(db.clone(), broadcaster)),
            db,
            status_publisher: Arc::new(NoopTaskStatusPublisher),
            pool_roots_generation: Arc::new(AtomicU64::new(0)),
            pool_reset: noop_pool_reset_runner(),
        }
    }

    /// 测试与装配便捷入口：瞬时包装 Hub 为 broadcaster，不把 Hub 留在 Store 上。
    pub fn new(db: Db, hub: Arc<Hub>) -> Self {
        Self::with_broadcaster(db, Arc::new(HubEventBroadcaster(hub)))
    }

    /// 覆盖任务状态发布 Port（服务端启动时接入 SupervisorStatusPublisher）。
    pub fn with_status_publisher(mut self, publisher: Arc<dyn TaskStatusPublisher>) -> Self {
        self.status_publisher = publisher;
        self
    }

    /// 覆盖池槽位 reset 执行器（服务端启动时接入 verify 实现）。
    pub fn with_pool_reset_runner(mut self, runner: SharedPoolResetRunner) -> Self {
        self.pool_reset = runner;
        self
    }

    pub fn pool_roots_generation(&self) -> u64 {
        self.pool_roots_generation.load(Ordering::Acquire)
    }

    pub(super) fn bump_pool_roots_generation(&self) {
        self.pool_roots_generation.fetch_add(1, Ordering::Release);
    }

    /// 经构造期注入的 TaskStatusPublisher 旁路发布任务状态。
    pub(crate) fn notify_status_change(&self, task_id: &str, status: &str) {
        self.status_publisher.publish_task_status(task_id, status);
    }

    /// 创建门禁：持久化走 repos.gates，waiting_gate 状态旁路仍经 Store.status_publisher。
    #[allow(clippy::too_many_arguments)]
    pub async fn create_gate(
        &self,
        task_id: Option<String>,
        kind: &str,
        title: &str,
        summary: &str,
        risk_class: &str,
        action: &Value,
        choices: Vec<GateChoice>,
        recommended: Option<String>,
        context: Value,
        idempotency_key: Option<String>,
    ) -> RpcResult<(GateRecord, bool)> {
        let input = CreateGateInput {
            task_id,
            kind: kind.to_string(),
            title: title.to_string(),
            summary: summary.to_string(),
            risk_class: risk_class.to_string(),
            action: action.clone(),
            choices,
            recommended,
            context,
            idempotency_key,
        };
        let (g, deduped, updated_waiting_gate) = self
            .repos
            .gates
            .create_gate(input)
            .await
            .map_err(RpcError::from)?;
        if updated_waiting_gate && let Some(tid) = g.task_id.as_deref() {
            self.notify_status_change(tid, "waiting_gate");
        }
        Ok((g, deduped))
    }

    /// 任务状态迁移：持久化走 repos.tasks，成功后经 TaskStatusPublisher 旁路发布。
    pub async fn transition_task_status(
        &self,
        id: &str,
        to: TaskStatus,
        emit_kind: Option<&str>,
    ) -> RpcResult<TaskRecord> {
        let res = self
            .repos
            .tasks
            .transition_task_status(id, to, emit_kind.map(str::to_string))
            .await
            .map_err(RpcError::from)?;
        self.notify_status_change(&res.id, &res.status);
        Ok(res)
    }

    /// 带 Value→TaskPatch 解码的状态迁移；成功后旁路发布任务状态。
    pub async fn transition_task_status_with_patch(
        &self,
        id: &str,
        to: TaskStatus,
        patch: Value,
        emit_kind: Option<&str>,
    ) -> RpcResult<TaskRecord> {
        let res = self
            .repos
            .tasks
            .transition_task_status_with_patch(
                id,
                to,
                decode_task_patch_for_transition(patch)?,
                emit_kind.map(str::to_string),
            )
            .await
            .map_err(RpcError::from)?;
        self.notify_status_change(&res.id, &res.status);
        Ok(res)
    }

    /// 元数据补丁：解码遗留 JSON 后转发 repos.tasks（不含 status 旁路）。
    pub(crate) async fn patch_task(&self, id: &str, patch: Value) -> RpcResult<TaskRecord> {
        self.repos
            .tasks
            .patch_task(id, decode_task_patch(patch)?)
            .await
            .map_err(RpcError::from)
    }

    /// 纯 DB 恢复：Hub overview 推送与状态发布由装配层在接线后应用。
    pub async fn recover_after_restart(&self) -> RpcResult<RestartRecoverySummary> {
        self.repos
            .recover_after_restart()
            .await
            .map_err(RpcError::from)
    }

    pub fn artifacts_dir(&self) -> PathBuf {
        SqliteRepositories::artifacts_dir(self.db.path())
    }
}

#[allow(dead_code)] // Retained for Guard 4 DomainError downcast contract verification.
pub(crate) fn map_anyhow_err(e: anyhow::Error) -> RpcError {
    if let Some(d) = e.downcast_ref::<workstation_domain::DomainError>() {
        return RpcError::from_domain(d);
    }
    if let Some(a) = e.downcast_ref::<workstation_application::AppError>() {
        return RpcError::from(a.clone());
    }
    let s = e.to_string();
    if let Some((code, msg)) = s.split_once(':') {
        match code {
            "INVALID_INPUT" => return RpcError::invalid(msg),
            "NOT_FOUND" => return RpcError::not_found(msg),
            "GATE_NOT_FOUND" => return RpcError::not_found(msg).with_reason("gate_not_found"),
            "GATE_ALREADY_RESOLVED" => return RpcError::conflict("GATE_ALREADY_RESOLVED", msg),
            "VERSION_CONFLICT" => return RpcError::conflict("VERSION_CONFLICT", msg),
            "WORKSPACE_BUSY" => return RpcError::conflict("WORKSPACE_BUSY", msg),
            _ => {}
        }
    }
    RpcError::internal(s)
}

#[cfg(test)]
pub(crate) async fn test_store() -> (tempfile::TempDir, Store) {
    let (dir, store, _hub) = test_store_with_hub().await;
    (dir, store)
}

/// 需要订阅 Outbox/Hub 事件广播时使用（Store 本身不再暴露 hub）。
#[cfg(test)]
pub(crate) async fn test_store_with_hub() -> (tempfile::TempDir, Store, Arc<Hub>) {
    let dir = tempfile::tempdir().expect("create tempdir");
    let db = Db::open(&dir.path().join("test.db"))
        .await
        .expect("open test db");
    let hub = Arc::new(Hub::new());
    let store = Store::new(db, hub.clone());
    (dir, store, hub)
}

#[cfg(test)]
pub(crate) fn test_launch_req(goal: &str, cwd: &std::path::Path) -> LaunchRequest {
    serde_json::from_value(serde_json::json!({
        "goal": goal,
        "cwd": cwd.to_string_lossy().to_string(),
    }))
    .expect("valid test LaunchRequest")
}

/// 测试专用：经 Outbox 批次写入事件，替代已删除的 store/events 门面。
#[cfg(test)]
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use workstation_infrastructure::extract_input_gate_metadata;

    #[test]
    fn task_patch_distinguishes_omission_clear_and_update() {
        let patch = decode_task_patch(json!({
            "budgetUsd": null,
            "activeRunId": "run",
            "threadId": false,
            "protectedPaths": ["src", 42],
            "planMode": false,
            "archivedAt": 0
        }))
        .unwrap();
        assert_eq!(patch.budget_usd, Some(None));
        assert_eq!(patch.active_run_id, Some(Some("run".into())));
        assert_eq!(patch.thread_id, None);
        assert_eq!(patch.plan_phase, None);
        assert_eq!(patch.protected_paths, Some(vec!["src".into()]));
        assert_eq!(patch.archived_at, Some(Some(0)));
        assert_eq!(patch.plan_mode, Some(false));
        assert!(decode_task_patch(json!({"status": null})).is_err());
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
}
