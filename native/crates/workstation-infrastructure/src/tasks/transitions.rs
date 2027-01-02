use super::rows::{TASK_COLS, task_from_row};
use crate::outbox::{emit_event_tx, now_ms};
use crate::util::map_repo_anyhow;
use rusqlite::{OptionalExtension, params};
use serde_json::Value;
use workstation_application::BoxFuture;
use workstation_domain::model::truncate_chars;
use workstation_domain::{DomainError, TaskStatus, validate_task_status_transition};
use workstation_protocol::{EventEnvelope, TaskRecord};

impl super::SqliteTaskRepo {
    pub(super) fn transition_task_status_impl(
        &self,
        id: &str,
        to: TaskStatus,
        emit_kind: Option<String>,
    ) -> BoxFuture<'_, TaskRecord> {
        let db = self.db.clone();
        let bus = self.bus.clone();
        let id = id.to_string();
        Box::pin(async move {
            let (t, emitted) = db
                .run(move |conn| -> anyhow::Result<(TaskRecord, Option<EventEnvelope>)> {
                    let tx = conn.transaction()?;
                    let cur_status: Option<String> = tx
                        .query_row(
                            "SELECT status FROM tasks WHERE id = ?",
                            params![id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let Some(cur_status) = cur_status else {
                        return Err(anyhow::Error::new(DomainError::not_found("task", &id)));
                    };
                    let from = TaskStatus::parse(&cur_status).map_err(anyhow::Error::new)?;
                    validate_task_status_transition(from, to).map_err(anyhow::Error::new)?;
                    let clear_run = to.clears_active_run_id();
                    tx.execute(
                        "UPDATE tasks SET status = ?1, active_run_id = CASE WHEN ?2 THEN NULL ELSE active_run_id END, updated_at = ?3 WHERE id = ?4",
                        params![to.as_str(), clear_run, now_ms(), id],
                    )?;
                    let t: TaskRecord = tx.query_row(
                        &format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS),
                        params![id],
                        task_from_row,
                    )?;
                    let mut emitted = None;
                    if let Some(kind) = emit_kind {
                        emitted = Some(emit_event_tx(
                            &tx,
                            Some(&id),
                            t.active_run_id.as_deref(),
                            &kind,
                            serde_json::to_value(&t).unwrap_or(Value::Null),
                        )?);
                    }
                    tx.commit()?;
                    Ok((t, emitted))
                })
                .await
                .map_err(map_repo_anyhow)?;
            if let Some(e) = emitted {
                bus.broadcast(&e);
            }
            Ok(t)
        })
    }

    pub(super) fn transition_task_status_with_patch_impl(
        &self,
        id: &str,
        to: TaskStatus,
        patch: Value,
        emit_kind: Option<String>,
    ) -> BoxFuture<'_, TaskRecord> {
        let db = self.db.clone();
        let bus = self.bus.clone();
        let id = id.to_string();
        Box::pin(async move {
            if patch.get("status").is_some() {
                return Err(DomainError::field_invalid(
                    "status",
                    "task status must be passed as a typed TaskStatus, not inside patch JSON",
                )
                .into());
            }
            let (t, emitted) = db
                .run(move |conn| -> anyhow::Result<(TaskRecord, Option<EventEnvelope>)> {
                    let tx = conn.transaction()?;
                    let cur: Option<TaskRecord> = tx
                        .query_row(
                            &format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS),
                            params![id],
                            task_from_row,
                        )
                        .optional()?;
                    let Some(cur) = cur else {
                        return Err(anyhow::Error::new(DomainError::not_found("task", &id)));
                    };
                    let from = TaskStatus::parse(&cur.status).map_err(anyhow::Error::new)?;
                    validate_task_status_transition(from, to).map_err(anyhow::Error::new)?;
                    let eff = patch
                        .get("effectiveCwd")
                        .and_then(Value::as_str)
                        .unwrap_or(&cur.effective_cwd)
                        .to_string();
                    let workspace_mode = patch
                        .get("workspaceMode")
                        .and_then(Value::as_str)
                        .unwrap_or(&cur.workspace_mode)
                        .to_string();
                    let worktree_repo_root = match patch.get("worktreeRepoRoot") {
                        Some(Value::Null) => None,
                        Some(Value::String(s)) => Some(s.clone()),
                        _ => cur.worktree_repo_root.clone(),
                    };
                    let worktree_path = match patch.get("worktreePath") {
                        Some(Value::Null) => None,
                        Some(Value::String(s)) => Some(s.clone()),
                        _ => cur.worktree_path.clone(),
                    };
                    let attempt = patch
                        .get("attempt")
                        .and_then(Value::as_i64)
                        .unwrap_or(cur.attempt);
                    let spent = patch
                        .get("spentUsd")
                        .and_then(Value::as_f64)
                        .unwrap_or(cur.spent_usd);
                    let thread_id = match patch.get("threadId") {
                        Some(Value::Null) => None,
                        Some(Value::String(s)) => Some(s.clone()),
                        _ => cur.thread_id.clone(),
                    };
                    let active_run_id = match patch.get("activeRunId") {
                        Some(Value::Null) => None,
                        Some(Value::String(s)) => Some(s.clone()),
                        _ if to.clears_active_run_id() => None,
                        _ => cur.active_run_id.clone(),
                    };
                    let pool_slot_id = match patch.get("poolSlotId") {
                        Some(Value::Null) => None,
                        Some(Value::String(s)) => Some(s.clone()),
                        _ => cur.pool_slot_id.clone(),
                    };
                    let failure_sig = patch
                        .get("failureSig")
                        .and_then(Value::as_str)
                        .unwrap_or(&cur.failure_sig)
                        .to_string();
                    let repeat = patch
                        .get("repeatFailCount")
                        .and_then(Value::as_i64)
                        .unwrap_or(cur.repeat_fail_count);
                    let max_attempts = patch
                        .get("maxAttempts")
                        .and_then(Value::as_i64)
                        .unwrap_or(cur.max_attempts)
                        .clamp(1, 50);
                    let title = patch
                        .get("title")
                        .and_then(Value::as_str)
                        .map(|s| truncate_chars(s, 300))
                        .unwrap_or(cur.title);
                    let verify_json = patch
                        .get("verifyCommands")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            serde_json::to_string(
                                &arr.iter()
                                    .filter_map(Value::as_str)
                                    .map(|s| s.to_string())
                                    .collect::<Vec<_>>(),
                            )
                            .unwrap_or_else(|_| "[]".into())
                        })
                        .unwrap_or_else(|| {
                            serde_json::to_string(&cur.verify_commands)
                                .unwrap_or_else(|_| "[]".into())
                        });
                    let prot_json = patch
                        .get("protectedPaths")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            serde_json::to_string(
                                &arr.iter()
                                    .filter_map(Value::as_str)
                                    .map(|s| s.to_string())
                                    .collect::<Vec<_>>(),
                            )
                            .unwrap_or_else(|_| "[]".into())
                        })
                        .unwrap_or_else(|| {
                            serde_json::to_string(&cur.protected_paths)
                                .unwrap_or_else(|_| "[]".into())
                        });
                    let budget_usd: Option<f64> = match patch.get("budgetUsd") {
                        Some(Value::Null) => None,
                        Some(v) => v.as_f64().or(cur.budget_usd),
                        None => cur.budget_usd,
                    };
                    let archived_at: Option<i64> = match patch.get("archivedAt") {
                        Some(Value::Null) => None,
                        Some(v) => v.as_i64().or(cur.archived_at),
                        None => cur.archived_at,
                    };
                    let plan_mode_int: i64 = if patch
                        .get("planMode")
                        .and_then(Value::as_bool)
                        .unwrap_or(cur.plan_mode)
                    {
                        1
                    } else {
                        0
                    };
                    let plan_phase: Option<String> = match patch.get("planPhase") {
                        Some(Value::Null) => None,
                        Some(Value::String(s)) => Some(s.clone()),
                        _ => cur.plan_phase.clone(),
                    };
                    tx.execute(
                        "UPDATE tasks SET status=?, effective_cwd=?, workspace_mode=?, worktree_repo_root=?, worktree_path=?, attempt=?, spent_usd=?, thread_id=?, active_run_id=?, pool_slot_id=?, failure_sig=?, repeat_fail_count=?, max_attempts=?, updated_at=?, title=?, verify_commands_json=?, protected_paths_json=?, budget_usd=?, archived_at=?, plan_mode=?, plan_phase=? WHERE id=?",
                        params![
                            to.as_str(),
                            eff,
                            workspace_mode,
                            worktree_repo_root,
                            worktree_path,
                            attempt,
                            spent,
                            thread_id,
                            active_run_id,
                            pool_slot_id,
                            failure_sig,
                            repeat,
                            max_attempts,
                            now_ms(),
                            title,
                            verify_json,
                            prot_json,
                            budget_usd,
                            archived_at,
                            plan_mode_int,
                            plan_phase,
                            id
                        ],
                    )?;
                    let t: TaskRecord = tx.query_row(
                        &format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS),
                        params![id],
                        task_from_row,
                    )?;
                    let mut emitted = None;
                    if let Some(kind) = emit_kind {
                        emitted = Some(emit_event_tx(
                            &tx,
                            Some(&id),
                            t.active_run_id.as_deref(),
                            &kind,
                            serde_json::to_value(&t).unwrap_or(Value::Null),
                        )?);
                    }
                    tx.commit()?;
                    Ok((t, emitted))
                })
                .await
                .map_err(map_repo_anyhow)?;
            if let Some(e) = emitted {
                bus.broadcast(&e);
            }
            Ok(t)
        })
    }

    pub(super) fn patch_task_impl(&self, id: &str, patch: Value) -> BoxFuture<'_, TaskRecord> {
        let db = self.db.clone();
        let id = id.to_string();
        Box::pin(async move {
            if patch.get("status").is_some() {
                return Err(DomainError::field_invalid(
                    "status",
                    "task status cannot be mutated via patch_task; use Store::transition_task_status",
                )
                .into());
            }
            db.run(move |conn| -> anyhow::Result<TaskRecord> {
                let tx = conn.transaction()?;
                let cur: TaskRecord = tx.query_row(
                    &format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS),
                    params![id],
                    task_from_row,
                )?;
                let eff = patch
                    .get("effectiveCwd")
                    .and_then(Value::as_str)
                    .unwrap_or(&cur.effective_cwd)
                    .to_string();
                let workspace_mode = patch
                    .get("workspaceMode")
                    .and_then(Value::as_str)
                    .unwrap_or(&cur.workspace_mode)
                    .to_string();
                let worktree_repo_root = match patch.get("worktreeRepoRoot") {
                    Some(Value::Null) => None,
                    Some(Value::String(s)) => Some(s.clone()),
                    _ => cur.worktree_repo_root.clone(),
                };
                let worktree_path = match patch.get("worktreePath") {
                    Some(Value::Null) => None,
                    Some(Value::String(s)) => Some(s.clone()),
                    _ => cur.worktree_path.clone(),
                };
                let attempt = patch
                    .get("attempt")
                    .and_then(Value::as_i64)
                    .unwrap_or(cur.attempt);
                let spent = patch
                    .get("spentUsd")
                    .and_then(Value::as_f64)
                    .unwrap_or(cur.spent_usd);
                let thread_id = match patch.get("threadId") {
                    Some(Value::Null) => None,
                    Some(Value::String(s)) => Some(s.clone()),
                    _ => cur.thread_id.clone(),
                };
                let active_run_id = match patch.get("activeRunId") {
                    Some(Value::Null) => None,
                    Some(Value::String(s)) => Some(s.clone()),
                    _ => cur.active_run_id.clone(),
                };
                let pool_slot_id = patch
                    .get("poolSlotId")
                    .and_then(Value::as_str)
                    .map(|s| s.to_string())
                    .or(cur.pool_slot_id.clone());
                let failure_sig = patch
                    .get("failureSig")
                    .and_then(Value::as_str)
                    .unwrap_or(&cur.failure_sig)
                    .to_string();
                let repeat = patch
                    .get("repeatFailCount")
                    .and_then(Value::as_i64)
                    .unwrap_or(cur.repeat_fail_count);
                let max_attempts = patch
                    .get("maxAttempts")
                    .and_then(Value::as_i64)
                    .unwrap_or(cur.max_attempts)
                    .clamp(1, 50);
                let title = patch
                    .get("title")
                    .and_then(Value::as_str)
                    .map(|s| truncate_chars(s, 300))
                    .unwrap_or(cur.title);
                let verify_json = patch
                    .get("verifyCommands")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        serde_json::to_string(
                            &arr.iter()
                                .filter_map(Value::as_str)
                                .map(|s| s.to_string())
                                .collect::<Vec<_>>(),
                        )
                        .unwrap_or_else(|_| "[]".into())
                    })
                    .unwrap_or_else(|| {
                        serde_json::to_string(&cur.verify_commands).unwrap_or_else(|_| "[]".into())
                    });
                let prot_json = patch
                    .get("protectedPaths")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        serde_json::to_string(
                            &arr.iter()
                                .filter_map(Value::as_str)
                                .map(|s| s.to_string())
                                .collect::<Vec<_>>(),
                        )
                        .unwrap_or_else(|_| "[]".into())
                    })
                    .unwrap_or_else(|| {
                        serde_json::to_string(&cur.protected_paths).unwrap_or_else(|_| "[]".into())
                    });
                let budget_usd: Option<f64> = match patch.get("budgetUsd") {
                    Some(Value::Null) => None,
                    Some(v) => v.as_f64().or(cur.budget_usd),
                    None => cur.budget_usd,
                };
                let pool_slot_id = match patch.get("poolSlotId") {
                    Some(Value::Null) => None,
                    Some(Value::String(s)) => Some(s.clone()),
                    _ => pool_slot_id,
                };
                let archived_at: Option<i64> = match patch.get("archivedAt") {
                    Some(Value::Null) => None,
                    Some(v) => v.as_i64().or(cur.archived_at),
                    None => cur.archived_at,
                };
                let plan_mode_int: i64 = if patch
                    .get("planMode")
                    .and_then(Value::as_bool)
                    .unwrap_or(cur.plan_mode)
                {
                    1
                } else {
                    0
                };
                let plan_phase: Option<String> = match patch.get("planPhase") {
                    Some(Value::Null) => None,
                    Some(Value::String(s)) => Some(s.clone()),
                    _ => cur.plan_phase.clone(),
                };
                tx.execute(
                    "UPDATE tasks SET effective_cwd=?, workspace_mode=?, worktree_repo_root=?, worktree_path=?, attempt=?, spent_usd=?, thread_id=?, active_run_id=?, pool_slot_id=?, failure_sig=?, repeat_fail_count=?, max_attempts=?, updated_at=?, title=?, verify_commands_json=?, protected_paths_json=?, budget_usd=?, archived_at=?, plan_mode=?, plan_phase=? WHERE id=?",
                    params![
                        eff,
                        workspace_mode,
                        worktree_repo_root,
                        worktree_path,
                        attempt,
                        spent,
                        thread_id,
                        active_run_id,
                        pool_slot_id,
                        failure_sig,
                        repeat,
                        max_attempts,
                        now_ms(),
                        title,
                        verify_json,
                        prot_json,
                        budget_usd,
                        archived_at,
                        plan_mode_int,
                        plan_phase,
                        id
                    ],
                )?;
                let t: TaskRecord = tx.query_row(
                    &format!("SELECT {} FROM tasks WHERE id = ?", TASK_COLS),
                    params![id],
                    task_from_row,
                )?;
                tx.commit()?;
                Ok(t)
            })
            .await
            .map_err(map_repo_anyhow)
        })
    }
}
