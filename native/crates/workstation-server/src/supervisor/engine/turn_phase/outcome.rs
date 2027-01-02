use super::super::{PumpOutcome, PumpResult};
use super::{TurnContext, TurnStepOutcome};
use crate::drivers::DriverHandle;
use crate::supervisor::LoopCtx;
use crate::supervisor::helpers::build_repair_prompt;
use crate::supervisor::{Supervisor, TaskRuntime};
use crate::types::*;
use crate::workspace::{self, PreparedWorkspace};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use workstation_application::{ports::TaskPatch, supervisor_policy};
use workstation_domain::TaskStatus;

pub(super) struct HandlePumpedTurn<'a> {
    pub(super) state: &'a LoopCtx,
    pub(super) task: &'a TaskRecord,
    pub(super) rt: &'a Arc<TaskRuntime>,
    pub(super) ws_ref: &'a PreparedWorkspace,
    pub(super) ctx: &'a mut TurnContext,
    pub(super) handle: DriverHandle,
    pub(super) pump_res: PumpResult,
    pub(super) base_tree: &'a str,
    pub(super) run_id: &'a str,
}

impl Supervisor {
    pub(super) async fn handle_pumped_turn(
        &self,
        req: HandlePumpedTurn<'_>,
    ) -> Result<(DriverHandle, PumpResult), TurnStepOutcome> {
        let HandlePumpedTurn {
            state,
            task,
            rt,
            ws_ref,
            ctx,
            handle,
            pump_res,
            base_tree,
            run_id,
        } = req;
        let task_id = &task.id;
        let run_id = run_id.to_string();
        if rt.flags.cancel_requested.load(Ordering::SeqCst)
            && !matches!(pump_res.outcome, PumpOutcome::Cancelled)
        {
            handle.close();
            state
                .store
                .repos
                .tasks
                .finish_run(
                    &run_id,
                    "cancelled",
                    None,
                    "cancelled by user",
                    base_tree,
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
            self.cancel_task_open_gates(&state.store, task_id).await;
            workspace::release_workspace(&state.store, ws_ref, task_id, false).await;
            *rt.workspace.lock() = None;
            *rt.driver.lock().await = None;
            return Err(TurnStepOutcome::ExitCancelled);
        }

        match &pump_res.outcome {
            PumpOutcome::DriverDied { reason } => {
                rt.driver.lock().await.take();
                state
                    .store
                    .repos
                    .tasks
                    .finish_run(
                        &run_id,
                        "failed",
                        Some(1),
                        reason,
                        base_tree,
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
                return Err(TurnStepOutcome::ContinueTurn);
            }
            PumpOutcome::Cancelled => {
                handle.close();
                state
                    .store
                    .repos
                    .tasks
                    .finish_run(
                        &run_id,
                        "cancelled",
                        None,
                        "cancelled by user",
                        base_tree,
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
                return Err(TurnStepOutcome::ExitCancelled);
            }
            PumpOutcome::Interrupted => {
                let pause_after = rt.flags.pause_requested.load(Ordering::SeqCst);
                state
                    .store
                    .repos
                    .tasks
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
                        base_tree,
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
                    return Err(TurnStepOutcome::ExitLoop);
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
                            TaskPatch {
                                active_run_id: Some(None),
                                ..Default::default()
                            },
                            None,
                        )
                        .await
                        .ok();
                    *rt.driver.lock().await = Some(handle);
                    return Err(TurnStepOutcome::ExitLoop);
                }
                ctx.next_prompt = pump_res.last_text.clone();
                // loop immediately into next turn with interrupt prompt from queue
                return Err(TurnStepOutcome::ContinueTurn);
            }
            PumpOutcome::Settled { status, error } => {
                state
                    .store
                    .repos
                    .record_task_event(
                        task_id,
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
                    .repos
                    .tasks
                    .finish_run(
                        &run_id,
                        if error.is_some() {
                            "failed"
                        } else {
                            "completed"
                        },
                        Some(if error.is_some() { 1 } else { 0 }),
                        &summary,
                        base_tree,
                        "",
                        None,
                        pump_res.cost_usd,
                        pump_res.tokens,
                    )
                    .await
                    .ok();
                let cur_spent = state
                    .store
                    .repos
                    .tasks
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
                        .patch_task(
                            task_id,
                            TaskPatch {
                                spent_usd: Some(updated),
                                ..Default::default()
                            },
                        )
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
                    let total_tokens = state
                        .store
                        .repos
                        .tasks
                        .task_total_tokens(task_id)
                        .await
                        .unwrap_or(0);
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
                        .repos
                        .record_task_event(
                            task_id,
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
                    return Err(TurnStepOutcome::ExitLoop);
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
                            TaskPatch {
                                active_run_id: Some(None),
                                ..Default::default()
                            },
                            None,
                        )
                        .await
                        .ok();
                    *rt.driver.lock().await = Some(handle);
                    return Err(TurnStepOutcome::ExitLoop);
                }
            }
        }
        Ok((handle, pump_res))
    }
}
