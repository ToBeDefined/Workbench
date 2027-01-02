use crate::{Db, SqliteUnitOfWork};
use crate::{
    SqliteAuthRepo, SqliteCheckpointRepo, SqliteEventRepo, SqliteGateRepo, SqliteLeaseRepo,
    SqliteMaintenanceRepo, SqliteMetaRepo, SqlitePolicyRuleRepo, SqliteTaskRepo,
    SqliteTemplateRepo, SqliteWorkflowRepo,
};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use workstation_application::BoxFuture;
use workstation_application::{
    AuthRepository, CheckpointRepository, EventBroadcaster, EventRepository, GateRepository,
    LeaseRepository, MaintenanceRepository, MetaRepository, PolicyRuleRepository, TaskRepository,
    TemplateRepository, WorkflowRepository,
};
use workstation_domain::TaskStatus;
use workstation_protocol::{
    CreateGateInput, GateChoice, RecoveryGateOpened, RestartRecoverySummary,
};

mod events;
mod policy;

/// One repository set per database and event bus. Cloned server handles
/// share the same adapters, graph transaction manager and template gateway.
pub struct SqliteRepositories {
    pub uow: Arc<SqliteUnitOfWork>,
    pub tasks: Arc<dyn TaskRepository>,
    pub gates: Arc<dyn GateRepository>,
    pub leases: Arc<dyn LeaseRepository>,
    pub workflows: Arc<dyn WorkflowRepository>,
    pub checkpoints: Arc<dyn CheckpointRepository>,
    pub events: Arc<dyn EventRepository>,
    pub policy_rules: Arc<dyn PolicyRuleRepository>,
    pub templates: Arc<dyn TemplateRepository>,
    pub auth: Arc<dyn AuthRepository>,
    pub meta: Arc<dyn MetaRepository>,
    pub maintenance: Arc<dyn MaintenanceRepository>,
}

impl SqliteRepositories {
    pub fn new(db: Db, broadcaster: Arc<dyn EventBroadcaster>) -> Self {
        let uow = SqliteUnitOfWork::new(db.clone(), broadcaster.clone());
        Self {
            uow: uow.clone(),
            tasks: SqliteTaskRepo::with_uow(uow.clone()),
            gates: SqliteGateRepo::new(db.clone(), broadcaster.clone()),
            leases: SqliteLeaseRepo::new(db.clone()),
            workflows: SqliteWorkflowRepo::new(db.clone(), broadcaster.clone()),
            checkpoints: SqliteCheckpointRepo::new(db.clone(), broadcaster),
            events: SqliteEventRepo::with_uow(uow),
            policy_rules: SqlitePolicyRuleRepo::new(db.clone()),
            templates: SqliteTemplateRepo::new(db.clone()),
            auth: SqliteAuthRepo::new(db.clone()),
            meta: SqliteMetaRepo::new(db.clone()),
            maintenance: SqliteMaintenanceRepo::new(db),
        }
    }

    /// 服务重启恢复：先事务暂停中断任务，再为需要的任务补开 interrupted gate。
    pub fn recover_after_restart(&self) -> BoxFuture<'_, RestartRecoverySummary> {
        let tasks = self.tasks.clone();
        let gates = self.gates.clone();
        Box::pin(async move {
            let interrupted = tasks.recover_after_restart_tx().await?;
            let mut gates_created = 0usize;
            let mut overview_pushes = Vec::new();
            for (tid, _mode, needs_gate) in &interrupted {
                if !*needs_gate {
                    continue;
                }
                let input = CreateGateInput {
                    task_id: Some(tid.clone()),
                    kind: "interrupted".into(),
                    title: "服务重启导致任务中断".into(),
                    summary: "后台服务进程重启，正在执行的轮次已安全停止；已完成的工作流节点与代码改动均已保留。".into(),
                    risk_class: "medium".into(),
                    action: json!({ "kind": "interrupted", "reason": "server_restart" }),
                    choices: vec![
                        GateChoice {
                            id: "resume_interrupted".into(),
                            label: "恢复继续执行".into(),
                            rule_prefixes: Vec::new(),
                        },
                        GateChoice {
                            id: "abort".into(),
                            label: "终止任务".into(),
                            rule_prefixes: Vec::new(),
                        },
                    ],
                    recommended: Some("resume_interrupted".into()),
                    context: json!({ "reason": "server_restart" }),
                    idempotency_key: None,
                };
                // create_gate 第二返回值是 deduped（true=命中幂等键），不是 created。
                let Ok((g, deduped, _)) = gates.create_gate(input).await else {
                    continue;
                };
                if deduped {
                    continue;
                }
                gates_created += 1;
                // create_gate 不会从 Paused 自动转入 WaitingGate，需显式过渡。
                let _ = tasks
                    .transition_task_status(tid, TaskStatus::WaitingGate, None)
                    .await;
                overview_pushes.push(RecoveryGateOpened {
                    task_id: tid.clone(),
                    gate_id: g.id,
                });
            }
            Ok(RestartRecoverySummary {
                interrupted_tasks: interrupted.len(),
                recovery_gates_created: gates_created,
                overview_pushes,
            })
        })
    }

    /// 清理存储并删除 sweep 返回的截图文件（best-effort）。
    pub fn sweep_storage_and_unlink(&self, max_events_per_task: i64) -> BoxFuture<'_, u64> {
        let maintenance = self.maintenance.clone();
        Box::pin(async move {
            let (total_deleted, screenshot_paths) =
                maintenance.sweep_storage(max_events_per_task).await?;
            if !screenshot_paths.is_empty() {
                let _ = tokio::task::spawn_blocking(move || {
                    for p in screenshot_paths {
                        let _ = std::fs::remove_file(p);
                    }
                })
                .await;
            }
            Ok(total_deleted)
        })
    }

    /// artifacts 目录：与 server Store::artifacts_dir 语义一致。
    pub fn artifacts_dir(db_path: &std::path::Path) -> PathBuf {
        db_path
            .parent()
            .map(|p| p.join("artifacts"))
            .unwrap_or_else(|| PathBuf::from("/tmp/workstation-artifacts"))
    }
}
