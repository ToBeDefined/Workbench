use crate::{Db, SqliteUnitOfWork};
use crate::{
    SqliteAuthRepo, SqliteCheckpointRepo, SqliteEventRepo, SqliteGateRepo, SqliteLeaseRepo,
    SqliteMaintenanceRepo, SqliteMetaRepo, SqlitePolicyRuleRepo, SqliteTaskRepo,
    SqliteTemplateRepo, SqliteWorkflowRepo,
};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use workstation_application::{
    AuthRepository, CheckpointRepository, EventBroadcaster, EventRepository, GateRepository,
    LeaseRepository, MaintenanceRepository, MetaRepository, PolicyRuleRepository, TaskRepository,
    TemplateRepository, WorkflowRepository,
};
use workstation_application::{BoxFuture, OutboxEvent};
use workstation_domain::TaskStatus;
use workstation_domain::model::truncate_chars;
use workstation_protocol::{
    CreateGateInput, EventEnvelope, GateChoice, PolicyRuleRecord, RecoveryGateOpened,
    RestartRecoverySummary,
};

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
                let Ok((g, created, _)) = gates.create_gate(input).await else {
                    continue;
                };
                if !created {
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

    // —— Policy rules：校验 + 规范化后转发底层仓储 ——

    pub fn list_policy_rules_normalized(
        &self,
        scope: Option<String>,
        workspace_root: Option<String>,
    ) -> BoxFuture<'_, Vec<PolicyRuleRecord>> {
        let repo = self.policy_rules.clone();
        Box::pin(async move {
            let scope_f = scope
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let ws_f = match workspace_root {
                Some(s) => {
                    let norm = canonical_workspace_root_async(&s).await;
                    if norm.is_empty() { None } else { Some(norm) }
                }
                None => None,
            };
            repo.list_policy_rules(scope_f, ws_f).await
        })
    }

    pub fn list_active_policy_rules_for_workspace_normalized(
        &self,
        workspace_root: &str,
    ) -> BoxFuture<'_, Vec<PolicyRuleRecord>> {
        let repo = self.policy_rules.clone();
        let raw = workspace_root.to_string();
        Box::pin(async move {
            let ws = canonical_workspace_root_async(&raw).await;
            Ok(repo
                .list_active_policy_rules_for_workspace(&ws)
                .await
                .unwrap_or_default())
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_policy_rule_validated(
        &self,
        scope: &str,
        workspace_root: Option<&str>,
        program: &str,
        prefix_tokens: Vec<String>,
        max_risk_class: &str,
        created_by: &str,
    ) -> BoxFuture<'_, PolicyRuleRecord> {
        let repo = self.policy_rules.clone();
        let scope = scope.to_string();
        let workspace_root = workspace_root.map(str::to_string);
        let program = program.to_string();
        let max_risk_class = max_risk_class.to_string();
        let created_by = created_by.to_string();
        Box::pin(async move {
            let scope_norm = scope.trim().to_ascii_lowercase();
            if !matches!(scope_norm.as_str(), "workspace" | "global") {
                return Err(workstation_application::AppError::invalid(
                    "scope must be 'workspace' or 'global'",
                ));
            }
            let ws_norm = if scope_norm == "workspace" {
                let ws = match workspace_root.as_deref() {
                    Some(raw) => canonical_workspace_root_async(raw).await,
                    None => String::new(),
                };
                if ws.is_empty() {
                    return Err(workstation_application::AppError::invalid(
                        "workspaceRoot is required for workspace-scoped policy rules",
                    ));
                }
                ws
            } else {
                String::new()
            };
            let (prog_norm, tokens_clean) =
                workstation_application::policy::validate_policy_rule_spec(
                    &program,
                    &prefix_tokens,
                )
                .map_err(workstation_application::AppError::invalid)?;
            let risk_norm = max_risk_class.trim().to_ascii_lowercase();
            if !matches!(risk_norm.as_str(), "low" | "medium") {
                return Err(workstation_application::AppError::invalid(
                    "maxRiskClass must be 'low' or 'medium' (high/critical cannot be allowlisted)",
                ));
            }
            let creator = if created_by.trim().is_empty() {
                "user".to_string()
            } else {
                truncate_chars(created_by.trim(), 128)
            };
            repo.upsert_policy_rule(
                &scope_norm,
                &ws_norm,
                &prog_norm,
                tokens_clean,
                &risk_norm,
                &creator,
            )
            .await
        })
    }

    pub fn delete_policy_rule_checked(&self, id: &str) -> BoxFuture<'_, bool> {
        let repo = self.policy_rules.clone();
        let rid = id.trim().to_string();
        Box::pin(async move {
            if rid.is_empty() {
                return Err(workstation_application::AppError::invalid(
                    "policy rule id required",
                ));
            }
            let changed = repo.delete_policy_rule(&rid).await?;
            if changed == 0 {
                return Err(workstation_application::AppError::not_found(
                    "policy rule not found",
                ));
            }
            Ok(true)
        })
    }

    // —— Event 便捷写入：载荷整形后走统一 Outbox 批次 ——

    pub fn emit_event(
        &self,
        task_id: Option<String>,
        run_id: Option<String>,
        kind: &str,
        payload: serde_json::Value,
    ) -> BoxFuture<'_, EventEnvelope> {
        let events = self.events.clone();
        let kind = kind.to_owned();
        Box::pin(async move {
            let batch = events
                .append_events_batch(
                    vec![OutboxEvent {
                        task_id,
                        run_id,
                        kind,
                        payload: payload.into(),
                    }],
                    true,
                )
                .await?;
            let [envelope] = batch.try_into().map_err(|_: Vec<EventEnvelope>| {
                workstation_application::AppError::internal("expected exactly one outbox envelope")
            })?;
            Ok(envelope)
        })
    }

    pub fn record_task_event(
        &self,
        task_id: &str,
        run_id: Option<String>,
        kind: &str,
        payload: serde_json::Value,
    ) -> BoxFuture<'_, ()> {
        let fut = self.emit_event(Some(task_id.to_string()), run_id, kind, payload);
        Box::pin(async move {
            let _ = fut.await;
            Ok(())
        })
    }

    pub fn record_prompt_sent(
        &self,
        task_id: &str,
        steered: bool,
        text: &str,
        attachments: Vec<serde_json::Value>,
    ) -> BoxFuture<'_, ()> {
        self.record_task_event(
            task_id,
            None,
            "prompt_sent",
            json!({
                "steered": steered,
                "preview": truncate_chars(text, 120),
                "attachments": attachments,
            }),
        )
    }

    pub fn record_agent_message(&self, task_id: &str, text: &str) -> BoxFuture<'_, ()> {
        self.record_task_event(
            task_id,
            None,
            "agent_message",
            json!({ "text": truncate_chars(text, 4000) }),
        )
    }

    pub fn record_tool_started(
        &self,
        task_id: &str,
        id: &str,
        tool_name: &str,
        args: serde_json::Value,
    ) -> BoxFuture<'_, ()> {
        self.record_task_event(
            task_id,
            None,
            "tool_started",
            json!({ "id": id, "toolName": tool_name, "args": args }),
        )
    }

    pub fn record_tool_finished(
        &self,
        task_id: &str,
        id: &str,
        tool_name: &str,
        is_error: bool,
        preview: &str,
    ) -> BoxFuture<'_, ()> {
        self.record_task_event(
            task_id,
            None,
            "tool_finished",
            json!({ "id": id, "toolName": tool_name, "isError": is_error, "preview": preview }),
        )
    }

    pub fn record_prompt_submitted(
        &self,
        task_id: &str,
        text: &str,
        attachment_summary: Vec<serde_json::Value>,
    ) -> BoxFuture<'_, ()> {
        self.record_task_event(
            task_id,
            None,
            "prompt_submitted",
            json!({
                "text": truncate_chars(text, 500),
                "attachments": attachment_summary,
            }),
        )
    }

    pub fn record_prompt_queued(
        &self,
        task_id: &str,
        steer_id: &str,
        mode: &str,
        text: &str,
        attachments: Vec<serde_json::Value>,
    ) -> BoxFuture<'_, ()> {
        self.record_task_event(
            task_id,
            None,
            "prompt_queued",
            json!({
                "steerId": steer_id,
                "mode": mode,
                "preview": truncate_chars(text, 120),
                "attachments": attachments,
            }),
        )
    }

    pub fn record_attachment_error(
        &self,
        task_id: &str,
        run_id: &str,
        error: &str,
    ) -> BoxFuture<'_, ()> {
        self.record_task_event(
            task_id,
            Some(run_id.to_string()),
            "attachment_error",
            json!({ "error": error }),
        )
    }

    pub fn record_system_notice(
        &self,
        task_id: &str,
        kind: &str,
        message: &str,
        metadata: serde_json::Value,
    ) -> BoxFuture<'_, ()> {
        self.record_task_event(
            task_id,
            None,
            "system_notice",
            json!({ "kind": kind, "message": message, "metadata": metadata }),
        )
    }

    /// artifacts 目录：与 server Store::artifacts_dir 语义一致。
    pub fn artifacts_dir(db_path: &std::path::Path) -> PathBuf {
        db_path
            .parent()
            .map(|p| p.join("artifacts"))
            .unwrap_or_else(|| PathBuf::from("/tmp/workstation-artifacts"))
    }
}

fn format_canonical_path(canon: PathBuf) -> String {
    let s = canon.to_string_lossy().into_owned();
    if s.len() > 1 {
        s.trim_end_matches('/').to_string()
    } else {
        s
    }
}

async fn canonical_workspace_root_async(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let canon = tokio::fs::canonicalize(trimmed)
        .await
        .unwrap_or_else(|_| PathBuf::from(trimmed));
    format_canonical_path(canon)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn canonical_workspace_root_trims_and_canonicalizes() {
        assert_eq!(canonical_workspace_root_async("").await, "");
        assert_eq!(canonical_workspace_root_async("   ").await, "");
        assert_eq!(canonical_workspace_root_async("/").await, "/");
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("repo");
        std::fs::create_dir_all(&nested).unwrap();
        let expected = std::fs::canonicalize(&nested)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let raw = format!("  {}///  ", nested.display());
        assert_eq!(canonical_workspace_root_async(&raw).await, expected);
    }
}
