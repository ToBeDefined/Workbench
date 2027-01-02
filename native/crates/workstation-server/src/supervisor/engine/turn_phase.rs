use super::super::helpers::{build_repair_prompt, short6};
use super::super::{Supervisor, TaskRuntime};
use super::{PumpOutcome, PumpResult};
use crate::AppState;
use crate::drivers::DriverHandle;
use crate::types::*;
use crate::verify::{self, ProtectedSnapshot};
use crate::workspace::{self, PreparedWorkspace};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use workstation_application::supervisor_policy;
use workstation_domain::TaskStatus;

pub(super) struct TurnContext {
    pub next_prompt: String,
    pub pending_attachments: Vec<PromptAttachment>,
    pub repair_evidence: Option<String>,
    pub prev_failed_tree: String,
    pub last_failed_sig: String,
    pub repeat_fail: i64,
    pub attempt: i64,
    pub in_planning: bool,
}

impl TurnContext {
    pub(super) fn from_task(
        task: &TaskRecord,
        first_prompt: Option<String>,
        first_attachments: Vec<PromptAttachment>,
    ) -> Self {
        Self {
            next_prompt: first_prompt.unwrap_or_else(|| task.objective.clone()),
            pending_attachments: first_attachments,
            repair_evidence: None,
            prev_failed_tree: String::new(),
            last_failed_sig: task.failure_sig.clone(),
            repeat_fail: task.repeat_fail_count,
            attempt: task.attempt,
            in_planning: false,
        }
    }
}

pub(super) struct CompletedTurn {
    pub run_id: String,
    pub attempt: i64,
    pub eff_cwd: String,
    pub base_tree: String,
    pub prot_snap: ProtectedSnapshot,
    pub handle: DriverHandle,
    pub pump_res: PumpResult,
}

pub(super) enum TurnStepOutcome {
    /// Retry immediately inside the turn loop (e.g. prompt rejected, driver died, interrupted for steer).
    ContinueTurn,
    /// Turn settled on a non-session task; proceed to independent verification.
    ReadyToVerify(Box<CompletedTurn>),
    /// Pause/exit the outer loop while keeping workspace binding (budget gate, infra gate, pause, rewind, session idle).
    ExitLoop,
    /// Task was cancelled; workspace and driver have already been released.
    ExitCancelled,
}

impl Supervisor {
    pub(super) async fn execute_turn_step(
        &self,
        state: &Arc<AppState>,
        task: &TaskRecord,
        rt: &Arc<TaskRuntime>,
        ws_ref: &PreparedWorkspace,
        ctx: &mut TurnContext,
    ) -> anyhow::Result<TurnStepOutcome> {
        let task_id = &task.id;

        if rt.flags.cancel_requested.load(Ordering::SeqCst) {
            state
                .store
                .transition_task_status(task_id, TaskStatus::Cancelled, Some("task_cancelled"))
                .await
                .ok();
            return Ok(TurnStepOutcome::ExitLoop);
        }
        if rt.flags.rewind_requested.load(Ordering::SeqCst)
            || rt.flags.pause_requested.load(Ordering::SeqCst)
        {
            return Ok(TurnStepOutcome::ExitLoop);
        }

        let steer_items = state
            .store
            .drain_queued_steer_items(task_id, 30)
            .await
            .unwrap_or_default();
        let mut interrupt_attachments: Vec<PromptAttachment> = Vec::new();
        let mut normal_attachments: Vec<PromptAttachment> = Vec::new();
        let mut steers_pairs: Vec<(String, String)> = Vec::with_capacity(steer_items.len());
        for item in steer_items {
            if item.text.starts_with("__INTERRUPT__") {
                interrupt_attachments.extend(item.attachments);
                steers_pairs.push((item.id, item.text));
            } else {
                normal_attachments.extend(item.attachments);
                if !item.text.trim().is_empty() {
                    steers_pairs.push((item.id, item.text));
                }
            }
        }
        let (interrupt_texts, normal_texts) = supervisor_policy::partition_steers(steers_pairs);
        let mut turn_attachments = std::mem::take(&mut ctx.pending_attachments);
        if !interrupt_texts.is_empty() || !interrupt_attachments.is_empty() {
            turn_attachments = interrupt_attachments;
        } else if !normal_attachments.is_empty() {
            turn_attachments.extend(normal_attachments);
        }

        let cur_task_snap = state.store.get_task(task_id).await.ok().flatten();
        let in_planning = cur_task_snap.as_ref().is_some_and(|t| {
            supervisor_policy::is_in_planning_phase(t.plan_mode, t.plan_phase.as_deref())
        });
        ctx.in_planning = in_planning;

        if !in_planning
            && ctx.attempt > 0
            && normal_texts.is_empty()
            && let Some(max_a) = state.max_attempts(&state.store, task_id).await
            && ctx.attempt >= max_a
        {
            state
                .store
                .transition_task_status(task_id, TaskStatus::BudgetExhausted, None)
                .await
                .ok();
            state
                .store
                .create_gate(
                    Some(task_id.clone()),
                    "budget",
                    "自动修复轮次已达上限",
                    &format!(
                        "已连续尝试 {} 轮仍未通过验收，是否追加预算轮次或终止？",
                        ctx.attempt
                    ),
                    "medium",
                    &json!({ "kind": "max_attempts", "attempt": ctx.attempt }),
                    vec![
                        GateChoice {
                            id: "continue_more".into(),
                            label: "追加轮次继续自修复".into(),
                            rule_prefixes: Vec::new(),
                        },
                        GateChoice {
                            id: "abort".into(),
                            label: "终止任务".into(),
                            rule_prefixes: Vec::new(),
                        },
                    ],
                    Some("abort".into()),
                    json!({}),
                    None,
                )
                .await
                .ok();
            state
                .hub
                .publish_push("overview", json!({ "reason": "budget" }));
            return Ok(TurnStepOutcome::ExitLoop);
        }

        ctx.attempt += 1;
        let attempt = ctx.attempt;
        let active_status = if in_planning || attempt <= 1 {
            TaskStatus::Running
        } else {
            TaskStatus::Repairing
        };
        state
            .store
            .transition_task_status_with_patch(
                task_id,
                active_status,
                json!({ "attempt": attempt, "activeRunId": Value::Null }),
                None,
            )
            .await
            .ok();

        // Build prompt for this turn
        let raw_prompt_text = supervisor_policy::build_turn_prompt(
            &task.objective,
            &ctx.next_prompt,
            &interrupt_texts,
            &normal_texts,
            ctx.repair_evidence.as_deref(),
        );
        let prompt_text = if in_planning
            && !raw_prompt_text.starts_with("[只读规划模式 / READ-ONLY PLAN MODE]")
        {
            supervisor_policy::build_plan_mode_prompt(&raw_prompt_text, None)
        } else {
            raw_prompt_text
        };

        let eff_cwd = state
            .store
            .get_task(task_id)
            .await
            .ok()
            .flatten()
            .map(|t| t.effective_cwd)
            .unwrap_or_else(|| ws_ref.effective_cwd.clone());
        let (base_tree, _) = verify::tree_hash_of(std::path::Path::new(&eff_cwd)).await;
        let cur_prot = self
            .store_task(&state.store, task_id)
            .await
            .map(|t| t.protected_paths)
            .unwrap_or_else(|_| task.protected_paths.clone());
        let prot_snap =
            verify::snapshot_protected_async(std::path::Path::new(&eff_cwd), &cur_prot).await;

        let run_id = new_id("run");
        state
            .store
            .insert_run(&run_id, task_id, attempt, "agent_turn", "running")
            .await
            .ok();
        if let Ok(Some((tree_oid, ref_name))) = crate::gitops::create_checkpoint_snapshot(
            std::path::Path::new(&eff_cwd),
            &self.home,
            task_id,
            &run_id,
        )
        .await
        {
            let cp = CheckpointRecord {
                id: new_id("chk"),
                task_id: task_id.clone(),
                run_id: run_id.clone(),
                attempt,
                tree_oid,
                tree_hash: base_tree.clone(),
                ref_name,
                created_at: now_ms(),
            };
            if state.store.insert_checkpoint(&cp).await.is_ok() {
                let keep = self
                    .checkpoint_retention_limit
                    .load(Ordering::SeqCst)
                    .max(1);
                if let Ok(pruned) = state.store.prune_old_checkpoints(task_id, keep).await {
                    let refs: Vec<&str> = pruned.iter().map(|old| old.ref_name.as_str()).collect();
                    crate::gitops::delete_checkpoint_refs(std::path::Path::new(&eff_cwd), &refs)
                        .await;
                }
            }
        }
        state
            .store
            .transition_task_status_with_patch(
                task_id,
                active_status,
                json!({ "activeRunId": run_id }),
                None,
            )
            .await
            .ok();
        state.hub.publish_push(
            "overview",
            json!({ "reason": "turn_started", "taskId": task_id }),
        );

        // Ensure live driver
        let task_for_driver = self.store_task(&state.store, task_id).await?;
        let mcp_servers = self
            .resolve_mcp_servers_for_task(&state.store, &task_for_driver)
            .await;
        let mut handle = match self
            .ensure_driver_with_mcp(&task_for_driver, rt, mcp_servers)
            .await
        {
            Ok(h) => h,
            Err(e) => {
                state
                    .store
                    .finish_run(
                        &run_id,
                        "failed",
                        Some(1),
                        &e.message,
                        &base_tree,
                        "driver_spawn_failed",
                        None,
                        0.0,
                        0,
                    )
                    .await
                    .ok();
                state
                    .store
                    .create_gate(
                        Some(task_id.clone()),
                        "infra_paused",
                        "Agent 进程启动失败",
                        &e.message,
                        "high",
                        &json!({ "kind": "infra", "error": e.message }),
                        vec![
                            GateChoice {
                                id: "retry_launch".into(),
                                label: "重试启动".into(),
                                rule_prefixes: Vec::new(),
                            },
                            GateChoice {
                                id: "abort".into(),
                                label: "终止任务".into(),
                                rule_prefixes: Vec::new(),
                            },
                        ],
                        Some("retry_launch".into()),
                        json!({}),
                        None,
                    )
                    .await
                    .ok();
                state
                    .hub
                    .publish_push("overview", json!({ "reason": "infra_paused" }));
                return Ok(TurnStepOutcome::ExitLoop);
            }
        };

        if !handle.thread_id.is_empty()
            && task.thread_id.as_deref() != Some(handle.thread_id.as_str())
        {
            state
                .store
                .patch_task(task_id, json!({ "threadId": handle.thread_id }))
                .await
                .ok();
        }

        let native_pid = new_id("omp_p");
        let resolved_attachments = if turn_attachments.is_empty() {
            Vec::new()
        } else {
            crate::attachments::rebase_attachments_for_worktree(
                std::path::Path::new(&task.cwd),
                std::path::Path::new(&eff_cwd),
                &mut turn_attachments,
            );
            match crate::attachments::resolve_attachments(
                std::path::Path::new(&eff_cwd),
                &state.config.home,
                &turn_attachments,
            )
            .await
            {
                Ok(r) => r,
                Err(e) => {
                    state
                        .store
                        .record_attachment_error(task_id, &run_id, &e.message)
                        .await;
                    Vec::new()
                }
            }
        };
        *rt.active_driver_tx.lock() = Some(handle.cmd_sender());
        if let Err(e) = handle
            .prompt_with_attachments(&native_pid, &prompt_text, resolved_attachments)
            .await
        {
            *rt.active_driver_tx.lock() = None;
            rt.driver.lock().await.take();
            state
                .store
                .finish_run(
                    &run_id,
                    "failed",
                    Some(1),
                    &e.message,
                    &base_tree,
                    "prompt_rejected",
                    None,
                    0.0,
                    0,
                )
                .await
                .ok();
            ctx.repair_evidence = Some(format!(
                "上一轮 prompt 发送失败：{}，请检查环境后重试。",
                e.message
            ));
            self.clock
                .sleep(std::time::Duration::from_millis(1000))
                .await;
            return Ok(TurnStepOutcome::ContinueTurn);
        }

        rt.flags.turn_in_flight.store(true, Ordering::SeqCst);
        if in_planning {
            state
                .store
                .upsert_work_unit(
                    task_id,
                    &format!("wu_{}_0", short6(task_id)),
                    "理解与设计",
                    "running",
                )
                .await
                .ok();
        } else {
            state
                .store
                .upsert_work_unit(
                    task_id,
                    &format!("wu_{}_0", short6(task_id)),
                    "理解与设计",
                    "done",
                )
                .await
                .ok();
            state
                .store
                .upsert_work_unit(
                    task_id,
                    &format!("wu_{}_1", short6(task_id)),
                    "代码实现",
                    "running",
                )
                .await
                .ok();
        }

        let pump_res = self
            .pump_turn(state, task_id, &run_id, &mut handle, rt)
            .await;
        rt.flags.turn_in_flight.store(false, Ordering::SeqCst);
        *rt.active_driver_tx.lock() = None;
        if rt.flags.cancel_requested.load(Ordering::SeqCst)
            && !matches!(pump_res.outcome, PumpOutcome::Cancelled)
        {
            handle.close();
            state
                .store
                .finish_run(
                    &run_id,
                    "cancelled",
                    None,
                    "cancelled by user",
                    &base_tree,
                    "",
                    None,
                    pump_res.cost_usd,
                    pump_res.tokens,
                )
                .await
                .ok();
            state
                .store
                .transition_task_status(task_id, TaskStatus::Cancelled, Some("task_cancelled"))
                .await
                .ok();
            self.cancel_task_open_gates(state, task_id).await;
            workspace::release_workspace(&state.store, ws_ref, task_id, false).await;
            *rt.workspace.lock() = None;
            *rt.driver.lock().await = None;
            return Ok(TurnStepOutcome::ExitCancelled);
        }

        match &pump_res.outcome {
            PumpOutcome::DriverDied { reason } => {
                rt.driver.lock().await.take();
                state
                    .store
                    .finish_run(
                        &run_id,
                        "failed",
                        Some(1),
                        reason,
                        &base_tree,
                        "driver_exited",
                        None,
                        pump_res.cost_usd,
                        pump_res.tokens,
                    )
                    .await
                    .ok();
                ctx.repair_evidence = Some(format!(
                    "Agent 进程异常退出（将自动重建会话并附带交接胶囊重试）：{}",
                    reason
                ));
                ctx.attempt = ctx.attempt.max(1);
                ctx.next_prompt = build_repair_prompt(
                    &task.objective,
                    ctx.repair_evidence.as_deref().unwrap_or(""),
                );
                return Ok(TurnStepOutcome::ContinueTurn);
            }
            PumpOutcome::Cancelled => {
                handle.close();
                state
                    .store
                    .finish_run(
                        &run_id,
                        "cancelled",
                        None,
                        "cancelled by user",
                        &base_tree,
                        "",
                        None,
                        pump_res.cost_usd,
                        pump_res.tokens,
                    )
                    .await
                    .ok();
                state
                    .store
                    .transition_task_status(task_id, TaskStatus::Cancelled, Some("task_cancelled"))
                    .await
                    .ok();
                *rt.driver.lock().await = None;
                workspace::release_workspace(&state.store, ws_ref, task_id, false).await;
                *rt.workspace.lock() = None;
                return Ok(TurnStepOutcome::ExitCancelled);
            }
            PumpOutcome::Interrupted => {
                let pause_after = rt.flags.pause_requested.load(Ordering::SeqCst);
                state
                    .store
                    .finish_run(
                        &run_id,
                        if pause_after {
                            "interrupted"
                        } else {
                            "cancelled"
                        },
                        None,
                        if pause_after {
                            "interrupted by user"
                        } else {
                            "interrupted for new steer"
                        },
                        &base_tree,
                        "",
                        None,
                        pump_res.cost_usd,
                        pump_res.tokens,
                    )
                    .await
                    .ok();
                rt.flags.interrupt_requested.store(false, Ordering::SeqCst);
                if rt.flags.rewind_requested.load(Ordering::SeqCst) {
                    *rt.driver.lock().await = Some(handle);
                    return Ok(TurnStepOutcome::ExitLoop);
                }
                if pause_after {
                    rt.flags.pause_requested.store(false, Ordering::SeqCst);
                    rt.set_cancel(false);
                    let target_st = supervisor_policy::pause_target_task_status(&task.mode);
                    state
                        .store
                        .transition_task_status_with_patch(
                            task_id,
                            target_st,
                            json!({ "activeRunId": Value::Null }),
                            None,
                        )
                        .await
                        .ok();
                    *rt.driver.lock().await = Some(handle);
                    return Ok(TurnStepOutcome::ExitLoop);
                }
                ctx.next_prompt = pump_res.last_text.clone();
                // loop immediately into next turn with interrupt prompt from queue
                return Ok(TurnStepOutcome::ContinueTurn);
            }
            PumpOutcome::Settled { status, error } => {
                state
                    .store
                    .append_event(
                        Some(task_id.clone()),
                        Some(run_id.clone()),
                        "turn_completed",
                        json!({ "status": status, "error": error }),
                    )
                    .await
                    .ok();
                let summary = if pump_res.last_text.is_empty() {
                    format!("turn {}", status)
                } else {
                    truncate_chars(&pump_res.last_text, 2000)
                };
                state
                    .store
                    .finish_run(
                        &run_id,
                        if error.is_some() {
                            "failed"
                        } else {
                            "completed"
                        },
                        Some(if error.is_some() { 1 } else { 0 }),
                        &summary,
                        &base_tree,
                        "",
                        None,
                        pump_res.cost_usd,
                        pump_res.tokens,
                    )
                    .await
                    .ok();
                let cur_spent = state
                    .store
                    .get_task(task_id)
                    .await
                    .ok()
                    .flatten()
                    .map(|t| t.spent_usd)
                    .unwrap_or(0.0);
                let new_spent = if pump_res.cost_known && pump_res.cost_usd > 0.0 {
                    let updated = cur_spent + pump_res.cost_usd;
                    state
                        .store
                        .patch_task(task_id, json!({ "spentUsd": updated }))
                        .await
                        .ok();
                    updated
                } else {
                    cur_spent
                };
                if pump_res.tokens > 0
                    || pump_res.cost_known
                    || pump_res.context_used.is_some()
                    || pump_res.context_size.is_some()
                {
                    let total_tokens = state.store.task_total_tokens(task_id).await;
                    let cost_val = if pump_res.cost_known {
                        Value::from(pump_res.cost_usd)
                    } else {
                        Value::Null
                    };
                    let usage_payload = json!({
                        "tokens": pump_res.tokens,
                        "totalTokens": total_tokens,
                        "inputTokens": pump_res.input_tokens,
                        "outputTokens": pump_res.output_tokens,
                        "reasoningTokens": pump_res.reasoning_tokens,
                        "cacheReadTokens": pump_res.cache_read_tokens,
                        "cacheWriteTokens": pump_res.cache_write_tokens,
                        "costUsd": cost_val,
                        "spentUsd": if pump_res.cost_known || new_spent > 0.0 { Value::from(new_spent) } else { Value::Null },
                        "costKnown": pump_res.cost_known || new_spent > 0.0,
                        "contextUsed": pump_res.context_used,
                        "contextSize": pump_res.context_size,
                    });
                    state
                        .store
                        .append_event(
                            Some(task_id.clone()),
                            Some(run_id.clone()),
                            "turn_usage",
                            usage_payload.clone(),
                        )
                        .await
                        .ok();
                    let mut push_payload = usage_payload;
                    if let Some(obj) = push_payload.as_object_mut() {
                        obj.insert("kind".into(), Value::String("usage_update".into()));
                    }
                    state
                        .hub
                        .publish_push(&format!("task_stream:{}", task_id), push_payload);
                }
                if rt.flags.rewind_requested.load(Ordering::SeqCst) {
                    *rt.driver.lock().await = Some(handle);
                    return Ok(TurnStepOutcome::ExitLoop);
                }
                if rt.flags.pause_requested.load(Ordering::SeqCst) {
                    rt.flags.pause_requested.store(false, Ordering::SeqCst);
                    rt.flags.interrupt_requested.store(false, Ordering::SeqCst);
                    rt.set_cancel(false);
                    let target_st = supervisor_policy::pause_target_task_status(&task.mode);
                    state
                        .store
                        .transition_task_status_with_patch(
                            task_id,
                            target_st,
                            json!({ "activeRunId": Value::Null }),
                            None,
                        )
                        .await
                        .ok();
                    *rt.driver.lock().await = Some(handle);
                    return Ok(TurnStepOutcome::ExitLoop);
                }
            }
        }

        if ctx.in_planning {
            state
                .store
                .transition_task_status_with_patch(
                    task_id,
                    TaskStatus::WaitingGate,
                    json!({
                        "planPhase": "awaiting_plan_approval",
                        "activeRunId": Value::Null,
                    }),
                    None,
                )
                .await
                .ok();
            let plan_summary = if pump_res.last_text.trim().is_empty() {
                "当前仅完成代码库只读分析，尚未对工作区文件进行任何修改。请审阅计划后选择「批准并开始实现」或「修改计划」。".to_string()
            } else {
                format!(
                    "当前仅完成代码库只读分析，尚未对工作区文件进行任何修改。\n\n{}",
                    truncate_chars(&pump_res.last_text, 1200)
                )
            };
            let _ = state
                .store
                .create_gate(
                    Some(task_id.clone()),
                    "plan_approval",
                    "只读计划已生成 · 等待确认后开始修改文件",
                    &plan_summary,
                    "medium",
                    &json!({ "kind": "plan_approval", "attempt": attempt }),
                    vec![
                        GateChoice::new("approve_implement", "批准并开始实现"),
                        GateChoice::new("revise_plan", "修改计划"),
                    ],
                    Some("approve_implement".into()),
                    json!({ "attempt": attempt }),
                    Some(format!("plan-approval:{}:a{}", task_id, attempt)),
                )
                .await
                .ok();
            state.hub.publish_push(
                "overview",
                json!({ "reason": "plan_approval", "taskId": task_id }),
            );
            *rt.driver.lock().await = Some(handle);
            return Ok(TurnStepOutcome::ExitLoop);
        }

        if task.mode == "session" {
            state
                .store
                .transition_task_status_with_patch(
                    task_id,
                    TaskStatus::Ready,
                    json!({ "activeRunId": Value::Null }),
                    None,
                )
                .await
                .ok();
            state.hub.publish_push(
                "overview",
                json!({ "reason": "session_idle", "taskId": task_id }),
            );
            *rt.driver.lock().await = Some(handle);
            return Ok(TurnStepOutcome::ExitLoop);
        }

        Ok(TurnStepOutcome::ReadyToVerify(Box::new(CompletedTurn {
            run_id,
            attempt,
            eff_cwd,
            base_tree,
            prot_snap,
            handle,
            pump_res,
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::supervisor::test_support::{create_test_task, make_test_state_with};

    #[tokio::test]
    async fn execute_turn_step_opens_budget_gate_when_max_attempts_reached() {
        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let supervisor = Arc::new(Supervisor::new(dir.path().to_path_buf(), None));
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;
        let task = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        state
            .store
            .patch_task(&task.id, json!({ "maxAttempts": 2 }))
            .await
            .unwrap();
        let rt = supervisor.get_or_create_rt(&task.id).await;
        let ws = PreparedWorkspace {
            workspace_mode: "in_place".into(),
            effective_cwd: ws_dir.to_string_lossy().into_owned(),
            pool_slot_id: None,
            worktree_repo_root: None,
            worktree_path: None,
            writer_scope: "in_place".into(),
            lease_holder: task.id.clone(),
            family_shared: false,
        };
        let mut ctx = TurnContext::from_task(&task, None, Vec::new());
        ctx.attempt = 2;

        let outcome = supervisor
            .execute_turn_step(&state, &task, &rt, &ws, &mut ctx)
            .await
            .unwrap();
        assert!(matches!(outcome, TurnStepOutcome::ExitLoop));
        let updated = state.store.get_task(&task.id).await.unwrap().unwrap();
        assert_eq!(updated.status, "budget_exhausted");
        let gates = state
            .store
            .list_gates(Some("open".into()), Some(task.id.clone()), 10)
            .await
            .unwrap();
        assert!(gates.iter().any(|g| g.kind == "budget"));
    }
}
