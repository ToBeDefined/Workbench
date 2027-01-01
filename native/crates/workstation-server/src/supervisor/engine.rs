use super::helpers::{
    build_repair_prompt, char_prefix_bytes, short6, tracing_eprintln, truncate_json,
};
use super::{LoopGuard, Supervisor, TaskRuntime};
use crate::AppState;
use crate::drivers::{AgentEvent, DriverHandle};
use crate::tail_buffer::TailBuffer;
use crate::types::*;
use crate::verify;
use crate::workspace;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use workstation_application::supervisor_policy;

impl Supervisor {
    pub(crate) async fn spawn_loop(
        self: &Arc<Self>,
        state: Arc<AppState>,
        task_id: &str,
        first_prompt: Option<String>,
    ) -> RpcResult<bool> {
        self.spawn_loop_with_attachments(state, task_id, first_prompt, Vec::new())
            .await
    }

    pub async fn spawn_loop_with_attachments(
        self: &Arc<Self>,
        state: Arc<AppState>,
        task_id: &str,
        first_prompt: Option<String>,
        first_attachments: Vec<PromptAttachment>,
    ) -> RpcResult<bool> {
        let rt = self.get_or_create_rt(task_id).await;
        {
            let mut lc = rt.loop_lifecycle.lock();
            if lc.running || rt.flags.loop_running.load(Ordering::SeqCst) {
                return Ok(false);
            }
            lc.running = true;
            lc.pending_restart = None;
            rt.flags.loop_running.store(true, Ordering::SeqCst);
        }
        self.spawn_loop_task(state, task_id, rt, first_prompt, first_attachments);
        Ok(true)
    }

    /// Ensures a task loop will process newly persisted work without losing
    /// reactivations during the window where an exiting loop has already left
    /// its inner loop (e.g. after persisting `done`/`failed`) but has not yet
    /// released `loop_running`.
    pub(crate) async fn ensure_loop_running(
        self: &Arc<Self>,
        state: Arc<AppState>,
        task_id: &str,
        first_prompt: Option<String>,
    ) -> RpcResult<bool> {
        let rt = self.get_or_create_rt(task_id).await;
        let spawn_prompt = {
            let mut lc = rt.loop_lifecycle.lock();
            if lc.running || rt.flags.loop_running.load(Ordering::SeqCst) {
                let (prev_prompt, prev_atts) =
                    lc.pending_restart.take().unwrap_or((None, Vec::new()));
                let merged_prompt = first_prompt.or(prev_prompt);
                lc.pending_restart = Some((merged_prompt, prev_atts));
                None
            } else {
                lc.running = true;
                lc.pending_restart = None;
                rt.flags.loop_running.store(true, Ordering::SeqCst);
                Some((first_prompt, Vec::new()))
            }
        };
        rt.wf_notify.notify_waiters();
        if let Some((prompt, atts)) = spawn_prompt {
            self.spawn_loop_task(state, task_id, rt, prompt, atts);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn spawn_loop_task(
        self: &Arc<Self>,
        state: Arc<AppState>,
        task_id: &str,
        rt: Arc<TaskRuntime>,
        first_prompt: Option<String>,
        first_attachments: Vec<PromptAttachment>,
    ) {
        rt.flags.cancel_requested.store(false, Ordering::SeqCst);
        rt.set_cancel(false);
        rt.flags.interrupt_requested.store(false, Ordering::SeqCst);
        rt.flags.pause_requested.store(false, Ordering::SeqCst);
        rt.flags.rewind_requested.store(false, Ordering::SeqCst);
        let s = self.clone();
        let tid = task_id.to_string();
        let rt_c = rt.clone();
        tokio::spawn(async move {
            let mut guard = LoopGuard {
                rt: rt.clone(),
                disarmed: false,
            };
            let mut next_prompt = first_prompt;
            let mut next_attachments = first_attachments;
            loop {
                if let Err(e) = s
                    .run_loop(
                        state.clone(),
                        tid.clone(),
                        rt_c.clone(),
                        next_prompt,
                        next_attachments,
                    )
                    .await
                {
                    let msg = e.to_string();
                    tracing_eprintln(&format!("task loop error: {}", msg));
                    if let Ok(Some(cur)) = state.store.get_task(&tid).await
                        && !matches!(cur.status.as_str(), "done" | "cancelled" | "paused")
                    {
                        state
                            .store
                            .patch_task(
                                &tid,
                                json!({ "status": "failed", "activeRunId": Value::Null }),
                            )
                            .await
                            .ok();
                        state
                            .store
                            .append_event(
                                Some(tid.clone()),
                                None,
                                "task_failed",
                                json!({ "error": msg }),
                            )
                            .await
                            .ok();
                        state.hub.publish_push(
                            "overview",
                            json!({ "reason": "task_failed", "taskId": tid }),
                        );
                    }
                    let ws_opt = {
                        let mut g = rt_c.workspace.lock();
                        g.take()
                    };
                    if let Some(ws) = ws_opt {
                        workspace::release_workspace(&state.store, &ws, &tid, false).await;
                    }
                }

                let pending = {
                    let mut lc = rt_c.loop_lifecycle.lock();
                    if let Some(prompt_opt) = lc.pending_restart.take() {
                        Some(prompt_opt)
                    } else {
                        lc.running = false;
                        rt_c.flags.loop_running.store(false, Ordering::SeqCst);
                        guard.disarmed = true;
                        None
                    }
                };
                match pending {
                    Some((prompt_opt, atts)) => {
                        rt_c.flags.cancel_requested.store(false, Ordering::SeqCst);
                        rt_c.set_cancel(false);
                        rt_c.flags
                            .interrupt_requested
                            .store(false, Ordering::SeqCst);
                        rt_c.flags.pause_requested.store(false, Ordering::SeqCst);
                        rt_c.flags.rewind_requested.store(false, Ordering::SeqCst);
                        next_prompt = prompt_opt;
                        next_attachments = atts;
                    }
                    None => {
                        rt_c.status_tx.send_modify(|_| {});
                        break;
                    }
                }
            }
        });
    }

    async fn run_loop(
        &self,
        state: Arc<AppState>,
        task_id: String,
        rt: Arc<TaskRuntime>,
        first_prompt: Option<String>,
        first_attachments: Vec<PromptAttachment>,
    ) -> anyhow::Result<()> {
        let mut task = self.store_task(&state.store, &task_id).await?;
        let ws_ref = match self
            .acquire_workspace_with_queue(&state, &task_id, &rt, &mut task)
            .await?
        {
            Some(ws) => ws,
            None => return Ok(()),
        };

        let hb_stop = self.spawn_lease_heartbeat(&state, &task_id, &ws_ref);

        if task.mode == "workflow" {
            let wf_res = crate::workflow::run_workflow_loop(
                self,
                &state,
                &task_id,
                &rt,
                &ws_ref,
                first_prompt,
                state.clone(),
            )
            .await;
            hb_stop.store(true, Ordering::SeqCst);
            let final_st = state
                .store
                .get_task(&task_id)
                .await
                .ok()
                .flatten()
                .map(|t| t.status)
                .unwrap_or_default();
            if matches!(final_st.as_str(), "done" | "cancelled" | "failed")
                && !rt.has_pending_restart()
            {
                workspace::release_workspace(&state.store, &ws_ref, &task_id, final_st == "done")
                    .await;
                *rt.workspace.lock() = None;
            }
            return wf_res;
        }

        self.seed_initial_work_units(&state, &task_id).await;

        let mut pending_attachments = first_attachments;
        let mut loop_state = TurnLoopState {
            next_prompt: first_prompt.unwrap_or_else(|| task.objective.clone()),
            repair_evidence: None,
            prev_failed_tree: String::new(),
            last_failed_sig: task.failure_sig.clone(),
            repeat_fail: task.repeat_fail_count,
            attempt: task.attempt,
        };
        let ctx = TurnContext {
            state: &state,
            task_id: &task_id,
            rt: &rt,
            task: &task,
            ws_ref: &ws_ref,
            hb_stop: &hb_stop,
        };

        'outer: loop {
            if self.check_loop_stop_flags(&state, &task_id, &rt).await {
                break 'outer;
            }

            'turn: loop {
                if self.check_loop_stop_flags(&state, &task_id, &rt).await {
                    break 'outer;
                }

                let steer_items = state
                    .store
                    .drain_queued_steer_items(&task_id, 30)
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
                let (interrupt_texts, normal_texts) =
                    supervisor_policy::partition_steers(steers_pairs);
                let mut turn_attachments = std::mem::take(&mut pending_attachments);
                if !interrupt_texts.is_empty() || !interrupt_attachments.is_empty() {
                    turn_attachments = interrupt_attachments;
                } else if !normal_attachments.is_empty() {
                    turn_attachments.extend(normal_attachments);
                }

                if self
                    .check_turn_budget_or_open_gate(
                        &state,
                        &task_id,
                        loop_state.attempt,
                        &normal_texts,
                    )
                    .await
                {
                    break 'outer;
                }

                loop_state.attempt += 1;
                let attempt = loop_state.attempt;
                state.store.patch_task(&task_id, json!({ "status": if attempt > 1 { "repairing" } else { "running" }, "attempt": attempt, "activeRunId": Value::Null })).await.ok();

                let prompt_text = supervisor_policy::build_turn_prompt(
                    &task.objective,
                    &loop_state.next_prompt,
                    &interrupt_texts,
                    &normal_texts,
                    loop_state.repair_evidence.as_deref(),
                );

                let eff_cwd = state
                    .store
                    .get_task(&task_id)
                    .await
                    .ok()
                    .flatten()
                    .map(|t| t.effective_cwd)
                    .unwrap_or_else(|| ws_ref.effective_cwd.clone());
                let (base_tree, _) = verify::tree_hash_of(std::path::Path::new(&eff_cwd)).await;
                let cur_prot = self
                    .store_task(&state.store, &task_id)
                    .await
                    .map(|t| t.protected_paths)
                    .unwrap_or_else(|_| task.protected_paths.clone());
                let prot_snap =
                    verify::snapshot_protected_async(std::path::Path::new(&eff_cwd), &cur_prot)
                        .await;

                let run_id = new_id("run");
                state
                    .store
                    .insert_run(&run_id, &task_id, attempt, "agent_turn", "running")
                    .await
                    .ok();
                self.create_turn_checkpoint(
                    &state, &task_id, &run_id, attempt, &eff_cwd, &base_tree,
                )
                .await;
                state.store.patch_task(&task_id, json!({ "activeRunId": run_id, "status": if attempt > 1 { "repairing" } else { "running" } })).await.ok();
                state.hub.publish_push(
                    "overview",
                    json!({ "reason": "turn_started", "taskId": task_id }),
                );

                // Ensure live driver
                let task_for_driver = self.store_task(&state.store, &task_id).await?;
                let mcp_servers = self
                    .resolve_mcp_servers_for_task(&state.store, &task_for_driver)
                    .await;
                let mut handle = match self
                    .ensure_driver_with_mcp(&task_for_driver, &rt, mcp_servers)
                    .await
                {
                    Ok(h) => h,
                    Err(e) => {
                        self.record_driver_spawn_failure(
                            &state, &task_id, &run_id, &base_tree, &e.message,
                        )
                        .await;
                        break 'outer;
                    }
                };

                if !handle.thread_id.is_empty()
                    && task.thread_id.as_deref() != Some(handle.thread_id.as_str())
                {
                    state
                        .store
                        .patch_task(&task_id, json!({ "threadId": handle.thread_id }))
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
                                .record_attachment_error(&task_id, &run_id, &e.message)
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
                    loop_state.repair_evidence = Some(format!(
                        "上一轮 prompt 发送失败：{}，请检查环境后重试。",
                        e.message
                    ));
                    self.clock
                        .sleep(std::time::Duration::from_millis(1000))
                        .await;
                    continue 'turn;
                }

                rt.flags.turn_in_flight.store(true, Ordering::SeqCst);
                state
                    .store
                    .upsert_work_unit(
                        &task_id,
                        &format!("wu_{}_0", short6(&task_id)),
                        "理解与设计",
                        "done",
                    )
                    .await
                    .ok();
                state
                    .store
                    .upsert_work_unit(
                        &task_id,
                        &format!("wu_{}_1", short6(&task_id)),
                        "代码实现",
                        "running",
                    )
                    .await
                    .ok();

                let pump_res = self
                    .pump_turn(&state, &task_id, &run_id, &mut handle, &rt)
                    .await;
                rt.flags.turn_in_flight.store(false, Ordering::SeqCst);
                *rt.active_driver_tx.lock() = None;

                match self
                    .handle_turn_outcome(
                        &ctx,
                        &mut loop_state,
                        &run_id,
                        &base_tree,
                        handle,
                        &pump_res,
                    )
                    .await
                {
                    TurnStep::ContinueTurn => continue 'turn,
                    TurnStep::BreakOuter => break 'outer,
                    TurnStep::ReturnOk => return Ok(()),
                    TurnStep::ProceedToVerify(handle) => {
                        match self
                            .run_and_process_verification(
                                &ctx,
                                &mut loop_state,
                                VerifyTurnInput {
                                    run_id: &run_id,
                                    eff_cwd: &eff_cwd,
                                    base_tree: &base_tree,
                                    prot_snap: &prot_snap,
                                    pump_res: &pump_res,
                                },
                                handle,
                            )
                            .await
                        {
                            VerifyStep::ReturnOk => return Ok(()),
                            VerifyStep::BreakOuter => break 'outer,
                            VerifyStep::BreakTurn => break 'turn,
                        }
                    }
                }
            }
        }

        // Loop paused for human gate (stagnated / budget / pool_exhausted) or session idle:
        // keep workspace & slot binding in rt.workspace so resume continues on the same files.
        hb_stop.store(true, Ordering::SeqCst);
        Ok(())
    }

    async fn check_loop_stop_flags(
        &self,
        state: &Arc<AppState>,
        task_id: &str,
        rt: &Arc<TaskRuntime>,
    ) -> bool {
        if rt.flags.cancel_requested.load(Ordering::SeqCst) {
            state
                .store
                .update_task_status(task_id, "cancelled", Some("task_cancelled"))
                .await
                .ok();
            return true;
        }
        rt.flags.rewind_requested.load(Ordering::SeqCst)
            || rt.flags.pause_requested.load(Ordering::SeqCst)
    }

    async fn acquire_workspace_with_queue(
        &self,
        state: &Arc<AppState>,
        task_id: &str,
        rt: &Arc<TaskRuntime>,
        task: &mut TaskRecord,
    ) -> anyhow::Result<Option<workspace::PreparedWorkspace>> {
        if let Some(ws) = rt.workspace.lock().clone() {
            return Ok(Some(ws));
        }
        let deadline = self.clock.now_ms() + 10 * 60_000;
        let mut attempt_wait = 0;
        let prepared = loop {
            if rt.flags.cancel_requested.load(Ordering::SeqCst) {
                return Ok(None);
            }
            if rt.flags.pause_requested.load(Ordering::SeqCst) {
                let target_st = supervisor_policy::pause_target_status(&task.mode);
                state
                    .store
                    .patch_task(
                        task_id,
                        json!({ "status": target_st, "activeRunId": Value::Null }),
                    )
                    .await
                    .ok();
                rt.flags.pause_requested.store(false, Ordering::SeqCst);
                rt.flags.interrupt_requested.store(false, Ordering::SeqCst);
                rt.set_cancel(false);
                return Ok(None);
            }
            match workspace::prepare_workspace(&state.store, task, &self.home).await {
                Ok(p) => break p,
                Err(e) if e.code == "WORKSPACE_BUSY" && task.isolation_mode != "pool" => {
                    if self.clock.now_ms() > deadline {
                        return Err(anyhow::anyhow!("workspace lease wait timed out"));
                    }
                    attempt_wait += 1;
                    if attempt_wait == 1 {
                        state
                            .store
                            .patch_task(task_id, json!({ "status": "queued_lease" }))
                            .await
                            .ok();
                        state
                            .store
                            .append_event(
                                Some(task_id.to_string()),
                                None,
                                "workspace_lease_queued",
                                json!({ "reason": e.message }),
                            )
                            .await
                            .ok();
                    }
                    self.clock
                        .sleep(std::time::Duration::from_millis(1000))
                        .await;
                    *task = self.store_task(&state.store, task_id).await?;
                }
                Err(e) if e.code == "WORKSPACE_BUSY" => {
                    let now = self.clock.now_ms();
                    if now > deadline.min(now + 10_000) && attempt_wait > 0 {
                        state
                            .store
                            .patch_task(task_id, json!({ "status": "stagnated" }))
                            .await
                            .ok();
                        let (g, _) = state
                            .store
                            .create_gate(
                                Some(task_id.to_string()),
                                "pool_exhausted",
                                "目录池槽位已全部占用",
                                &e.message,
                                "medium",
                                &json!({ "kind": "pool_exhausted" }),
                                vec![
                                    GateChoice {
                                        id: "retry_pool".into(),
                                        label: "重试分配槽位".into(),
                                    },
                                    GateChoice {
                                        id: "abort".into(),
                                        label: "终止任务".into(),
                                    },
                                ],
                                Some("retry_pool".into()),
                                json!({}),
                                None,
                            )
                            .await?;
                        let _ = g;
                        state
                            .hub
                            .publish_push("overview", json!({ "reason": "pool_exhausted" }));
                        return Ok(None);
                    }
                    attempt_wait += 1;
                    self.clock
                        .sleep(std::time::Duration::from_millis(1000))
                        .await;
                }
                Err(e) => {
                    state
                        .store
                        .patch_task(task_id, json!({ "status": "failed" }))
                        .await
                        .ok();
                    state
                        .store
                        .append_event(
                            Some(task_id.to_string()),
                            None,
                            "workspace_failed",
                            json!({ "error": e.message }),
                        )
                        .await
                        .ok();
                    return Ok(None);
                }
            }
        };
        state
            .store
            .patch_task(
                task_id,
                json!({ "effectiveCwd": prepared.effective_cwd, "status": "ready" }),
            )
            .await
            .ok();
        state
            .store
            .append_event(
                Some(task_id.to_string()),
                None,
                "workspace_prepared",
                json!({
                    "mode": prepared.workspace_mode,
                    "effectiveCwd": prepared.effective_cwd,
                    "poolSlotId": prepared.pool_slot_id
                }),
            )
            .await
            .ok();
        *rt.workspace.lock() = Some(prepared.clone());
        Ok(Some(prepared))
    }

    fn spawn_lease_heartbeat(
        &self,
        state: &Arc<AppState>,
        task_id: &str,
        ws_ref: &workspace::PreparedWorkspace,
    ) -> Arc<AtomicBool> {
        let hb_stop = Arc::new(AtomicBool::new(false));
        let hb_s = state.store.clone();
        let hb_ws = ws_ref.clone();
        let hb_tid = task_id.to_string();
        let hb_flag = hb_stop.clone();
        let hb_clock = self.clock.clone();
        tokio::spawn(async move {
            while !hb_flag.load(Ordering::SeqCst) {
                workspace::renew_workspace_lease(&hb_s, &hb_ws, &hb_tid).await;
                for _ in 0..60 {
                    if hb_flag.load(Ordering::SeqCst) {
                        return;
                    }
                    hb_clock.sleep(std::time::Duration::from_millis(1000)).await;
                }
            }
        });
        hb_stop
    }

    async fn seed_initial_work_units(&self, state: &Arc<AppState>, task_id: &str) {
        let existing_wus = state
            .store
            .list_work_units(task_id)
            .await
            .unwrap_or_default();
        if !existing_wus.is_empty() {
            return;
        }
        let criteria = state.acceptance_criteria(task_id).await;
        if !criteria.is_empty() {
            for (i, c) in criteria.iter().take(10).enumerate() {
                state
                    .store
                    .upsert_work_unit(
                        task_id,
                        &format!("wu_{}_{}", short6(task_id), i),
                        c,
                        "pending",
                    )
                    .await
                    .ok();
            }
        } else {
            for (i, title) in ["理解与设计", "代码实现", "独立验证与交付"]
                .iter()
                .enumerate()
            {
                state
                    .store
                    .upsert_work_unit(
                        task_id,
                        &format!("wu_{}_{}", short6(task_id), i),
                        title,
                        if i == 0 { "running" } else { "pending" },
                    )
                    .await
                    .ok();
            }
        }
    }

    async fn check_turn_budget_or_open_gate(
        &self,
        state: &Arc<AppState>,
        task_id: &str,
        attempt: i64,
        normal_texts: &[String],
    ) -> bool {
        if attempt > 0
            && normal_texts.is_empty()
            && let Some(max_a) = state.max_attempts(&state.store, task_id).await
            && attempt >= max_a
        {
            state
                .store
                .patch_task(task_id, json!({ "status": "budget_exhausted" }))
                .await
                .ok();
            state
                .store
                .create_gate(
                    Some(task_id.to_string()),
                    "budget",
                    "自动修复轮次已达上限",
                    &format!(
                        "已连续尝试 {} 轮仍未通过验收，是否追加预算轮次或终止？",
                        attempt
                    ),
                    "medium",
                    &json!({ "kind": "max_attempts", "attempt": attempt }),
                    vec![
                        GateChoice {
                            id: "continue_more".into(),
                            label: "追加轮次继续自修复".into(),
                        },
                        GateChoice {
                            id: "abort".into(),
                            label: "终止任务".into(),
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
            return true;
        }
        false
    }

    async fn create_turn_checkpoint(
        &self,
        state: &Arc<AppState>,
        task_id: &str,
        run_id: &str,
        attempt: i64,
        eff_cwd: &str,
        base_tree: &str,
    ) {
        if let Ok(Some((tree_oid, ref_name))) = crate::gitops::create_checkpoint_snapshot(
            std::path::Path::new(eff_cwd),
            &self.home,
            task_id,
            run_id,
        )
        .await
        {
            let cp = CheckpointRecord {
                id: new_id("chk"),
                task_id: task_id.to_string(),
                run_id: run_id.to_string(),
                attempt,
                tree_oid,
                tree_hash: base_tree.to_string(),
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
                    crate::gitops::delete_checkpoint_refs(std::path::Path::new(eff_cwd), &refs)
                        .await;
                }
            }
        }
    }

    async fn record_driver_spawn_failure(
        &self,
        state: &Arc<AppState>,
        task_id: &str,
        run_id: &str,
        base_tree: &str,
        err_message: &str,
    ) {
        state
            .store
            .finish_run(
                run_id,
                "failed",
                Some(1),
                err_message,
                base_tree,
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
                Some(task_id.to_string()),
                "infra_paused",
                "Agent 进程启动失败",
                err_message,
                "high",
                &json!({ "kind": "infra", "error": err_message }),
                vec![
                    GateChoice {
                        id: "retry_launch".into(),
                        label: "重试启动".into(),
                    },
                    GateChoice {
                        id: "abort".into(),
                        label: "终止任务".into(),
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
    }

    async fn handle_turn_outcome(
        &self,
        ctx: &TurnContext<'_>,
        loop_state: &mut TurnLoopState,
        run_id: &str,
        base_tree: &str,
        handle: DriverHandle,
        pump_res: &PumpResult,
    ) -> TurnStep {
        let state = ctx.state;
        let task_id = ctx.task_id;
        let rt = ctx.rt;
        let task = ctx.task;

        if rt.flags.cancel_requested.load(Ordering::SeqCst)
            && !matches!(pump_res.outcome, PumpOutcome::Cancelled)
        {
            handle.close();
            state
                .store
                .finish_run(
                    run_id,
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
                .update_task_status(task_id, "cancelled", Some("task_cancelled"))
                .await
                .ok();
            self.cancel_task_open_gates(state, task_id).await;
            workspace::release_workspace(&state.store, ctx.ws_ref, task_id, false).await;
            *rt.workspace.lock() = None;
            *rt.driver.lock().await = None;
            ctx.hb_stop.store(true, Ordering::SeqCst);
            return TurnStep::ReturnOk;
        }

        match &pump_res.outcome {
            PumpOutcome::DriverDied { reason } => {
                rt.driver.lock().await.take();
                state
                    .store
                    .finish_run(
                        run_id,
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
                loop_state.repair_evidence = Some(format!(
                    "Agent 进程异常退出（将自动重建会话并附带交接胶囊重试）：{}",
                    reason
                ));
                loop_state.attempt = loop_state.attempt.max(1);
                loop_state.next_prompt = build_repair_prompt(
                    &task.objective,
                    loop_state.repair_evidence.as_deref().unwrap_or(""),
                );
                return TurnStep::ContinueTurn;
            }
            PumpOutcome::Cancelled => {
                handle.close();
                state
                    .store
                    .finish_run(
                        run_id,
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
                    .update_task_status(task_id, "cancelled", Some("task_cancelled"))
                    .await
                    .ok();
                *rt.driver.lock().await = None;
                workspace::release_workspace(&state.store, ctx.ws_ref, task_id, false).await;
                *rt.workspace.lock() = None;
                ctx.hb_stop.store(true, Ordering::SeqCst);
                return TurnStep::ReturnOk;
            }
            PumpOutcome::Interrupted => {
                let pause_after = rt.flags.pause_requested.load(Ordering::SeqCst);
                state
                    .store
                    .finish_run(
                        run_id,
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
                    return TurnStep::BreakOuter;
                }
                if pause_after {
                    rt.flags.pause_requested.store(false, Ordering::SeqCst);
                    rt.set_cancel(false);
                    let target_st = supervisor_policy::pause_target_status(&task.mode);
                    state
                        .store
                        .patch_task(
                            task_id,
                            json!({ "status": target_st, "activeRunId": Value::Null }),
                        )
                        .await
                        .ok();
                    *rt.driver.lock().await = Some(handle);
                    return TurnStep::BreakOuter;
                }
                loop_state.next_prompt = pump_res.last_text.clone();
                return TurnStep::ContinueTurn;
            }
            PumpOutcome::Settled { status, error } => {
                state
                    .store
                    .append_event(
                        Some(task_id.to_string()),
                        Some(run_id.to_string()),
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
                        run_id,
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
                            Some(task_id.to_string()),
                            Some(run_id.to_string()),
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
                    return TurnStep::BreakOuter;
                }
                if rt.flags.pause_requested.load(Ordering::SeqCst) {
                    rt.flags.pause_requested.store(false, Ordering::SeqCst);
                    rt.flags.interrupt_requested.store(false, Ordering::SeqCst);
                    rt.set_cancel(false);
                    let target_st = supervisor_policy::pause_target_status(&task.mode);
                    state
                        .store
                        .patch_task(
                            task_id,
                            json!({ "status": target_st, "activeRunId": Value::Null }),
                        )
                        .await
                        .ok();
                    *rt.driver.lock().await = Some(handle);
                    return TurnStep::BreakOuter;
                }
            }
        }

        if task.mode == "session" {
            state
                .store
                .patch_task(
                    task_id,
                    json!({ "status": "ready", "activeRunId": Value::Null }),
                )
                .await
                .ok();
            state.hub.publish_push(
                "overview",
                json!({ "reason": "session_idle", "taskId": task_id }),
            );
            *rt.driver.lock().await = Some(handle);
            return TurnStep::BreakOuter;
        }

        TurnStep::ProceedToVerify(handle)
    }

    async fn run_and_process_verification(
        &self,
        ctx: &TurnContext<'_>,
        loop_state: &mut TurnLoopState,
        input: VerifyTurnInput<'_>,
        handle: DriverHandle,
    ) -> VerifyStep {
        let state = ctx.state;
        let task_id = ctx.task_id;
        let rt = ctx.rt;
        let task = ctx.task;
        let attempt = loop_state.attempt;

        state
            .store
            .upsert_work_unit(
                task_id,
                &format!("wu_{}_1", short6(task_id)),
                "代码实现",
                "done",
            )
            .await
            .ok();
        state
            .store
            .upsert_work_unit(
                task_id,
                &format!("wu_{}_2", short6(task_id)),
                "独立验证与交付",
                "running",
            )
            .await
            .ok();
        state
            .store
            .patch_task(task_id, json!({ "status": "verifying" }))
            .await
            .ok();
        state.hub.publish_push(
            "overview",
            json!({ "reason": "verifying", "taskId": task_id }),
        );

        let hyp_id = new_id("hyp");
        state
            .store
            .upsert_hypothesis(
                task_id,
                &hyp_id,
                &format!("第 {} 轮实现方案可满足目标并通过独立验收", attempt),
                "proposed",
                &truncate_chars(&input.pump_res.last_text, 600),
            )
            .await
            .ok();

        let cmds = self
            .store_task(&state.store, task_id)
            .await
            .map(|t| t.verify_commands)
            .unwrap_or_else(|_| task.verify_commands.clone());
        let verify_profile = self.effective_verify_policy_profile(task_id, &task.autonomy_profile);

        let mut ver = verify::execute_verification_with_policy(
            &cmds,
            std::path::Path::new(input.eff_cwd),
            input.prot_snap,
            verify::VERIFY_TIMEOUT_MS,
            Some(rt.cancel_signal.clone()),
            verify_profile,
        )
        .await;
        if rt.flags.rewind_requested.load(Ordering::SeqCst) {
            state
                .store
                .finish_run(
                    input.run_id,
                    "cancelled",
                    None,
                    "interrupted for workspace rewind",
                    input.base_tree,
                    "",
                    Some("cancelled"),
                    input.pump_res.cost_usd,
                    input.pump_res.tokens,
                )
                .await
                .ok();
            *rt.driver.lock().await = Some(handle);
            return VerifyStep::BreakOuter;
        }
        if rt.flags.pause_requested.load(Ordering::SeqCst) {
            rt.flags.pause_requested.store(false, Ordering::SeqCst);
            rt.flags.interrupt_requested.store(false, Ordering::SeqCst);
            rt.set_cancel(false);
            state
                .store
                .finish_run(
                    input.run_id,
                    "interrupted",
                    None,
                    "paused during verification",
                    input.base_tree,
                    "",
                    Some("cancelled"),
                    input.pump_res.cost_usd,
                    input.pump_res.tokens,
                )
                .await
                .ok();
            let target_st = supervisor_policy::pause_target_status(&task.mode);
            state
                .store
                .patch_task(
                    task_id,
                    json!({ "status": target_st, "activeRunId": Value::Null }),
                )
                .await
                .ok();
            *rt.driver.lock().await = Some(handle);
            return VerifyStep::BreakOuter;
        }
        if rt.flags.cancel_requested.load(Ordering::SeqCst) || ver.status == "cancelled" {
            handle.close();
            state
                .store
                .finish_run(
                    input.run_id,
                    "cancelled",
                    None,
                    "cancelled during verification",
                    input.base_tree,
                    "",
                    Some("cancelled"),
                    input.pump_res.cost_usd,
                    input.pump_res.tokens,
                )
                .await
                .ok();
            state
                .store
                .update_task_status(task_id, "cancelled", Some("task_cancelled"))
                .await
                .ok();
            self.cancel_task_open_gates(state, task_id).await;
            workspace::release_workspace(&state.store, ctx.ws_ref, task_id, false).await;
            *rt.workspace.lock() = None;
            *rt.driver.lock().await = None;
            ctx.hb_stop.store(true, Ordering::SeqCst);
            return VerifyStep::ReturnOk;
        }
        let artifact_name = format!("verify-attempt-{}.log", attempt);
        let log_path = verify::write_artifact_async(
            &state.store.artifacts_dir(),
            task_id,
            &artifact_name,
            &ver.full_log,
        )
        .await;

        if (ver.status == "passed" || ver.status == "none_configured")
            && task.mode != "session"
            && let Some(m_spec) = state.store.get_task_mobile_spec(task_id).await
        {
            state
                .store
                .append_event(
                    Some(task_id.to_string()),
                    None,
                    "mobile_verify_started",
                    json!({ "platform": m_spec.platform, "attempt": attempt }),
                )
                .await
                .ok();
            let tools = crate::app_runtime::mobile_tool_bins(&state.config);
            let m_res = crate::app_runtime::mobile_run_verify(
                &state.store,
                task_id,
                std::path::Path::new(input.eff_cwd),
                &m_spec,
                &tools,
            )
            .await;
            if m_res.status == "infra_busy" {
                state
                    .store
                    .create_gate(
                        Some(task_id.to_string()),
                        "device_busy",
                        "移动设备/模拟器正被占用",
                        &m_res.summary,
                        "medium",
                        &json!({ "kind": "device_busy" }),
                        vec![
                            GateChoice {
                                id: "retry_pool".into(),
                                label: "重试验证".into(),
                            },
                            GateChoice {
                                id: "abort".into(),
                                label: "终止任务".into(),
                            },
                        ],
                        Some("retry_pool".into()),
                        json!({}),
                        None,
                    )
                    .await
                    .ok();
                state
                    .store
                    .patch_task(
                        task_id,
                        json!({ "status": "stagnated", "activeRunId": Value::Null }),
                    )
                    .await
                    .ok();
                state.hub.publish_push(
                    "overview",
                    json!({ "reason": "device_busy", "taskId": task_id }),
                );
                *rt.driver.lock().await = Some(handle);
                ctx.hb_stop.store(true, Ordering::SeqCst);
                return VerifyStep::ReturnOk;
            }
            ver.summary = format!("{}\n\n[移动端验证] {}", ver.summary, m_res.summary);
            if let Some(obj) = ver.log_digest.as_object_mut() {
                obj.insert("mobile".into(), crate::app_runtime::mobile_to_value(&m_res));
                if !m_res.screenshots.is_empty() {
                    obj.insert("mobileScreenshots".into(), json!(m_res.screenshots));
                }
            }
            if m_res.passed {
                ver.status = "passed".into();
            } else {
                ver.status = "failed".into();
                ver.signature_hash =
                    sha256_hex(format!("mobile:{}:{}", m_res.platform, m_res.summary).as_bytes());
            }
        }

        let ver_rec = VerificationRecord {
            id: new_id("ver"),
            task_id: task_id.to_string(),
            run_id: Some(input.run_id.to_string()),
            attempt,
            status: ver.status.clone(),
            commands: if cmds.is_empty() {
                verify::detect_verify_commands_async(std::path::Path::new(input.eff_cwd)).await
            } else {
                cmds.clone()
            },
            tree_hash: ver.tree_hash.clone(),
            baseline_tree_hash: input.base_tree.to_string(),
            protected_violations: ver.protected_violations.clone(),
            log_digest: ver.log_digest.clone(),
            log_artifact_id: log_path.clone(),
            created_at: now_ms(),
        };
        state.store.save_verification(&ver_rec).await.ok();
        let run_status = match ver.status.as_str() {
            "passed" => "passed",
            "none_configured" => "unverified",
            _ => "failed",
        };
        state
            .store
            .finish_run(
                input.run_id,
                run_status,
                Some(if ver.status == "passed" { 0 } else { 1 }),
                &ver.summary,
                &ver.tree_hash,
                &ver.signature_hash,
                Some(&ver.status),
                input.pump_res.cost_usd,
                input.pump_res.tokens,
            )
            .await
            .ok();

        if ver.status == "none_configured" {
            state
                .store
                .upsert_work_unit(
                    task_id,
                    &format!("wu_{}_2", short6(task_id)),
                    "独立验证与交付",
                    "pending",
                )
                .await
                .ok();
            let _ = state.store.create_gate(
                Some(task_id.to_string()),
                "verify_required",
                "缺少独立验收命令，暂不标记完成",
                &format!(
                    "未检测到可运行的验收命令（仓库无 Cargo/Package.swift/go.mod/package.json/verify.sh，且未手动指定 verifyCommands）。Agent 自报完成不可直接采信。\n可在备注中按行填写验收命令后选择「补充命令后重验」，或审阅代码后显式选择「接受未验证交付」。\nAgent 说明：{}",
                    truncate_chars(&input.pump_res.last_text, 600)
                ),
                "high",
                &json!({ "kind": "verify_required", "attempt": attempt }),
                vec![
                    GateChoice {
                        id: "provide_and_retry".into(),
                        label: "补充命令后重验（备注填写命令）".into(),
                    },
                    GateChoice {
                        id: "accept_unverified".into(),
                        label: "接受未验证交付（明确知情确认）".into(),
                    },
                    GateChoice {
                        id: "abort".into(),
                        label: "终止任务".into(),
                    },
                ],
                Some("provide_and_retry".into()),
                json!({ "attempt": attempt }),
                Some(format!("verify-required:{}:a{}", task_id, attempt)),
            )
            .await
            .ok();
            state.hub.publish_push(
                "overview",
                json!({ "reason": "verify_required", "taskId": task_id }),
            );
            *rt.driver.lock().await = Some(handle);
            ctx.hb_stop.store(true, Ordering::SeqCst);
            return VerifyStep::ReturnOk;
        }

        if ver.status == "passed" {
            state
                .store
                .upsert_hypothesis(
                    task_id,
                    &hyp_id,
                    &format!("第 {} 轮实现方案可满足目标并通过独立验收", attempt),
                    "supported",
                    &ver.summary,
                )
                .await
                .ok();
            state
                .store
                .upsert_work_unit(
                    task_id,
                    &format!("wu_{}_2", short6(task_id)),
                    "独立验证与交付",
                    "done",
                )
                .await
                .ok();
            state
                .store
                .patch_task(
                    task_id,
                    json!({ "status": "done", "activeRunId": Value::Null, "failureSig": "", "repeatFailCount": 0 }),
                )
                .await
                .ok();
            state
                .store
                .append_task_done(
                    task_id,
                    Some(input.run_id.to_string()),
                    workstation_protocol::TaskDonePayload::new(ver.summary.clone())
                        .with_tree_hash(ver.tree_hash.clone()),
                )
                .await
                .ok();
            state.hub.publish_push(
                "overview",
                json!({ "reason": workstation_protocol::event::TASK_DONE_KIND, "taskId": task_id }),
            );
            workspace::release_workspace(&state.store, ctx.ws_ref, task_id, true).await;
            *rt.workspace.lock() = None;
            *rt.driver.lock().await = Some(handle);
            ctx.hb_stop.store(true, Ordering::SeqCst);
            return VerifyStep::ReturnOk;
        }

        let fail_sig = if !ver.signature_hash.is_empty() {
            ver.signature_hash.clone()
        } else {
            sha256_hex(ver.summary.as_bytes())
        };
        if fail_sig == loop_state.last_failed_sig && !fail_sig.is_empty() {
            loop_state.repeat_fail += 1;
        } else {
            loop_state.repeat_fail = 1;
            loop_state.last_failed_sig = fail_sig.clone();
        }
        state
            .store
            .upsert_hypothesis(
                task_id,
                &hyp_id,
                &format!("第 {} 轮方案可达成目标", attempt),
                "rejected",
                &ver.summary,
            )
            .await
            .ok();

        let tree_same =
            !loop_state.prev_failed_tree.is_empty() && loop_state.prev_failed_tree == ver.tree_hash;
        loop_state.prev_failed_tree = ver.tree_hash.clone();
        state
            .store
            .patch_task(
                task_id,
                json!({ "failureSig": fail_sig, "repeatFailCount": loop_state.repeat_fail }),
            )
            .await
            .ok();
        state
            .store
            .add_decision(
                task_id,
                &format!("第 {} 轮验收未过，转向下一轮修复", attempt),
                &truncate_chars(&ver.summary, 800),
            )
            .await
            .ok();

        if supervisor_policy::is_stagnated(loop_state.repeat_fail, tree_same) {
            state
                .store
                .patch_task(
                    task_id,
                    json!({ "status": "stagnated", "activeRunId": Value::Null }),
                )
                .await
                .ok();
            let rej = state
                .store
                .list_hypotheses(task_id)
                .await
                .unwrap_or_default();
            let dead_list: Vec<String> = rej
                .iter()
                .filter(|h| h.status == "rejected")
                .take(5)
                .map(|h| h.evidence.clone())
                .collect();
            state
                .store
                .create_gate(
                    Some(task_id.to_string()),
                    "stagnation",
                    "自动修复陷入语义停滞",
                    &format!(
                        "连续多轮出现相同失败特征（{}），已暂停自动重试以免空耗 token。\n最近证伪原因：{}",
                        loop_state.repeat_fail,
                        truncate_chars(&ver.summary, 600)
                    ),
                    "high",
                    &json!({
                        "kind": "stagnation",
                        "failureSig": fail_sig,
                        "attempts": attempt,
                        "deadEnds": dead_list
                    }),
                    vec![
                        GateChoice {
                            id: "retry_new_direction".into(),
                            label: "换方向继续自修复".into(),
                        },
                        GateChoice {
                            id: "abort".into(),
                            label: "终止任务".into(),
                        },
                    ],
                    Some("retry_new_direction".into()),
                    json!({}),
                    None,
                )
                .await
                .ok();
            state.hub.publish_push(
                "overview",
                json!({ "reason": "stagnation", "taskId": task_id }),
            );
            *rt.driver.lock().await = Some(handle);
            ctx.hb_stop.store(true, Ordering::SeqCst);
            return VerifyStep::ReturnOk;
        }

        loop_state.repair_evidence = Some(format!(
            "{}\n\n失败签名: {}\n日志摘要: {}",
            ver.summary,
            fail_sig,
            truncate_chars(
                ver.log_digest
                    .get("summary")
                    .and_then(Value::as_str)
                    .unwrap_or(""),
                1500
            )
        ));
        *rt.driver.lock().await = Some(handle);
        VerifyStep::BreakTurn
    }

    pub(super) async fn cancel_task_open_gates(&self, state: &Arc<AppState>, task_id: &str) {
        let open = state
            .store
            .list_gates(Some("open".into()), Some(task_id.to_string()), 200)
            .await
            .unwrap_or_default();
        for g in open {
            if let Ok(Some(cg)) = state.store.cancel_gate_from_driver(&g.id).await {
                self.notify_gate_resolved(cg);
            }
        }
    }

    async fn pump_turn(
        &self,
        state: &Arc<AppState>,
        task_id: &str,
        _run_id: &str,
        handle: &mut DriverHandle,
        rt: &Arc<TaskRuntime>,
    ) -> PumpResult {
        let mut out = PumpResult {
            outcome: PumpOutcome::Settled {
                status: "completed".into(),
                error: None,
            },
            last_text: String::new(),
            tokens: 0,
            input_tokens: 0,
            output_tokens: 0,
            reasoning_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cost_usd: 0.0,
            cost_known: false,
            context_used: None,
            context_size: None,
        };
        let prior_spent_usd = state
            .store
            .get_task(task_id)
            .await
            .ok()
            .flatten()
            .map(|t| t.spent_usd)
            .unwrap_or(0.0);
        let prior_total_tokens = state.store.task_total_tokens(task_id).await;
        let mut fallback_msg_tokens: i64 = 0;
        let mut fallback_msg_cost: f64 = 0.0;
        let mut saw_usage_event = false;
        let mut text_tail = TailBuffer::new(32 * 1024);
        let responder = handle.ui_responder();
        let turn_deadline_ms = self.clock.monotonic_ms().saturating_add(30 * 60 * 1000);
        let mut interrupt_sent_at_ms: Option<u64> = None;

        // Active Gate-blocking dialog runs as a cancellable future so `pump_turn` stays responsive to:
        // omp `method:"cancel"`, stream events, driver exit, user cancel/interrupt and turn timeout.
        type DialogFut<'a> = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>>;
        let mut dialog_fut: Option<DialogFut<'_>> = None;
        let mut pending_ui: std::collections::VecDeque<(String, String, Value)> =
            std::collections::VecDeque::new();

        let emit_stream_end = |reason: &str| {
            state.hub.publish_push(
                &format!("task_stream:{}", task_id),
                json!({ "kind": "stream_end", "reason": reason }),
            );
        };

        loop {
            if rt.flags.cancel_requested.load(Ordering::SeqCst) {
                self.cancel_task_open_gates(state, task_id).await;
                emit_stream_end("cancelled");
                out.outcome = PumpOutcome::Cancelled;
                break;
            }
            if rt.flags.interrupt_requested.load(Ordering::SeqCst)
                || rt.flags.pause_requested.load(Ordering::SeqCst)
            {
                let timeout_ms = if rt.flags.pause_requested.load(Ordering::SeqCst) {
                    3_000
                } else {
                    8_000
                };
                if interrupt_sent_at_ms.is_none() {
                    self.cancel_task_open_gates(state, task_id).await;
                    handle.interrupt().await.ok();
                    interrupt_sent_at_ms = Some(self.clock.monotonic_ms());
                } else if interrupt_sent_at_ms
                    .map(|t| self.clock.monotonic_ms().saturating_sub(t) >= timeout_ms)
                    .unwrap_or(false)
                {
                    rt.flags.interrupt_requested.store(false, Ordering::SeqCst);
                    emit_stream_end("interrupted");
                    out.outcome = PumpOutcome::Interrupted;
                    break;
                }
            }

            if self.clock.monotonic_ms() >= turn_deadline_ms {
                emit_stream_end("timeout");
                out.outcome = PumpOutcome::DriverDied {
                    reason: "turn timed out after 30 minutes".into(),
                };
                handle.interrupt().await.ok();
                break;
            }

            if dialog_fut.is_none()
                && let Some((id, method, params)) = pending_ui.pop_front()
            {
                let st_c = state.clone();
                let rt_c = rt.clone();
                let resp_c = responder.clone();
                let tid_c = task_id.to_string();
                dialog_fut = Some(Box::pin(async move {
                    self.handle_ui_request(&st_c, &tid_c, &resp_c, &rt_c, id, &method, params)
                        .await;
                }));
            }

            tokio::select! {
                _ = self.clock.sleep(std::time::Duration::from_millis(200)) => {}
                _ = async { if let Some(f) = dialog_fut.as_mut() { f.as_mut().await; } }, if dialog_fut.is_some() => {
                    drop(dialog_fut.take());
                }
                maybe_ev = handle.events.recv() => {
                    let Some(ev) = maybe_ev else {
                        drop(dialog_fut.take());
                        emit_stream_end("driver_closed");
                        out.outcome = PumpOutcome::DriverDied { reason: "driver event stream closed".into() };
                        break;
                    };
                    match ev {
                        AgentEvent::TextDelta(d) => {
                            text_tail.push_str(&d);
                            state.hub.publish_push(&format!("task_stream:{}", task_id), json!({ "kind": "text_delta", "text": d }));
                        }
                        AgentEvent::ThoughtDelta(d) => {
                            state.hub.publish_push(&format!("task_stream:{}", task_id), json!({ "kind": "thought_delta", "text": d }));
                        }
                        AgentEvent::AssistantMessage { text, tokens, cost_usd } => {
                            let tail = text_tail.as_tail();
                            if tail.is_empty() || tail.ends_with(&text) || text.len() > tail.len() / 2 {
                                let pfx = char_prefix_bytes(&text, 80);
                                if pfx.is_empty() || !tail.contains(pfx) {
                                    text_tail.push_str(&text);
                                }
                            }
                            fallback_msg_tokens = fallback_msg_tokens.saturating_add(tokens.max(0));
                            if cost_usd.is_finite() && cost_usd > 0.0 {
                                fallback_msg_cost += cost_usd;
                            }
                            state.store.append_event(Some(task_id.to_string()), None, "agent_message", json!({ "text": truncate_chars(&text, 4000) })).await.ok();
                            emit_stream_end("assistant_message");
                        }
                        AgentEvent::Usage {
                            input_tokens,
                            output_tokens,
                            reasoning_tokens,
                            cache_read_tokens,
                            cache_write_tokens,
                            total_tokens,
                            cost_usd,
                            cost_known,
                            context_used,
                            context_size,
                        } => {
                            saw_usage_event = true;
                            out.input_tokens = out.input_tokens.saturating_add(input_tokens.max(0));
                            out.output_tokens = out.output_tokens.saturating_add(output_tokens.max(0));
                            out.reasoning_tokens = out.reasoning_tokens.saturating_add(reasoning_tokens.max(0));
                            out.cache_read_tokens = out.cache_read_tokens.saturating_add(cache_read_tokens.max(0));
                            out.cache_write_tokens = out.cache_write_tokens.saturating_add(cache_write_tokens.max(0));
                            out.tokens = out.tokens.saturating_add(total_tokens.max(0));
                            if cost_known {
                                if let Some(c) = cost_usd.filter(|v| v.is_finite() && *v >= 0.0) {
                                    out.cost_usd += c;
                                }
                                out.cost_known = true;
                            }
                            if context_used.is_some() {
                                out.context_used = context_used;
                            }
                            if context_size.is_some() {
                                out.context_size = context_size;
                            }
                            let cum_cost_known = out.cost_known || prior_spent_usd > 0.0;
                            let cum_spent = prior_spent_usd + out.cost_usd;
                            let cum_tokens = prior_total_tokens.saturating_add(out.tokens);
                            state.hub.publish_push(
                                &format!("task_stream:{}", task_id),
                                json!({
                                    "kind": "usage_update",
                                    "tokens": out.tokens,
                                    "totalTokens": cum_tokens,
                                    "inputTokens": out.input_tokens,
                                    "outputTokens": out.output_tokens,
                                    "reasoningTokens": out.reasoning_tokens,
                                    "cacheReadTokens": out.cache_read_tokens,
                                    "cacheWriteTokens": out.cache_write_tokens,
                                    "costUsd": if out.cost_known { Value::from(out.cost_usd) } else { Value::Null },
                                    "spentUsd": if cum_cost_known { Value::from(cum_spent) } else { Value::Null },
                                    "costKnown": cum_cost_known,
                                    "contextUsed": out.context_used,
                                    "contextSize": out.context_size,
                                }),
                            );
                        }
                        AgentEvent::ToolStart { id, name, args } => {
                            let short_args = truncate_json(&args, 800);
                            state.store.append_event(Some(task_id.to_string()), None, "tool_started", json!({ "id": id, "toolName": name, "args": short_args })).await.ok();
                        }
                        AgentEvent::ToolEnd { id, name, is_error, preview } => {
                            state.store.append_event(Some(task_id.to_string()), None, "tool_finished", json!({ "id": id, "toolName": name, "isError": is_error, "preview": preview })).await.ok();
                        }
                        AgentEvent::PlanUpdated { items } => {
                            if let Some(arr) = items.as_array() {
                                for (i, it) in arr.iter().take(20).enumerate() {
                                    let title = it.get("title").or_else(|| it.get("content")).and_then(Value::as_str).unwrap_or("步骤");
                                    let st_raw = it.get("status").and_then(Value::as_str).unwrap_or("pending");
                                    let st = if st_raw.contains("completed") || st_raw == "done" { "done" } else if st_raw.contains("progress") || st_raw == "running" { "running" } else { "pending" };
                                    state.store.upsert_work_unit(task_id, &format!("wu_{}_{}", short6(task_id), i), title, st).await.ok();
                                }
                            }
                            state.hub.publish_push(&format!("task_stream:{}", task_id), json!({ "kind": "plan", "items": items }));
                        }
                        AgentEvent::UiRequest { id, method, params } => {
                            match method.as_str() {
                                // Fast / non-blocking UI notifications & auto-cancelled dialogs are handled inline (never wait on a Gate).
                                "cancel" | "notify" | "setStatus" | "setWidget" | "setTitle" | "set_editor_text" | "open_url" | "form" | "ask" => {
                                    self.handle_ui_request(state, task_id, &responder, rt, id, &method, params).await;
                                }
                                // Gate-blocking dialogs are queued into the async dialog future slot so pump_turn never blocks on them.
                                _ => {
                                    pending_ui.push_back((id, method, params));
                                }
                            }
                        }
                        AgentEvent::TurnSettled { status, error, .. } => {
                            drop(dialog_fut.take());
                            if rt.flags.interrupt_requested.load(Ordering::SeqCst)
                                || rt.flags.pause_requested.load(Ordering::SeqCst)
                            {
                                emit_stream_end("interrupted");
                                out.outcome = PumpOutcome::Interrupted;
                                break;
                            }
                            emit_stream_end("turn_settled");
                            out.outcome = PumpOutcome::Settled { status, error };
                            break;
                        }
                        AgentEvent::SystemNotice { kind, message, metadata } => {
                            state
                                .store
                                .record_system_notice(task_id, &kind, &message, metadata)
                                .await;
                        }
                        AgentEvent::Exited { code, stderr_tail } => {
                            drop(dialog_fut.take());
                            emit_stream_end("driver_exited");
                            out.outcome = PumpOutcome::DriverDied { reason: format!("exit code {}, stderr: {}", code, truncate_chars(&stderr_tail, 1000)) };
                            break;
                        }
                    }
                }
            }
        }
        if !saw_usage_event {
            out.tokens = fallback_msg_tokens;
            out.cost_usd = fallback_msg_cost;
            out.cost_known = fallback_msg_cost > 0.0;
        } else if out.tokens == 0 && fallback_msg_tokens > 0 {
            out.tokens = fallback_msg_tokens;
        }
        out.last_text = text_tail.into_tail_string();
        out
    }
}

struct PumpResult {
    outcome: PumpOutcome,
    last_text: String,
    tokens: i64,
    input_tokens: i64,
    output_tokens: i64,
    reasoning_tokens: i64,
    cache_read_tokens: i64,
    cache_write_tokens: i64,
    cost_usd: f64,
    cost_known: bool,
    context_used: Option<i64>,
    context_size: Option<i64>,
}

enum PumpOutcome {
    Settled {
        status: String,
        error: Option<String>,
    },
    DriverDied {
        reason: String,
    },
    Cancelled,
    Interrupted,
}

struct TurnLoopState {
    next_prompt: String,
    repair_evidence: Option<String>,
    prev_failed_tree: String,
    last_failed_sig: String,
    repeat_fail: i64,
    attempt: i64,
}

struct TurnContext<'a> {
    state: &'a Arc<AppState>,
    task_id: &'a str,
    rt: &'a Arc<TaskRuntime>,
    task: &'a TaskRecord,
    ws_ref: &'a workspace::PreparedWorkspace,
    hb_stop: &'a Arc<AtomicBool>,
}

struct VerifyTurnInput<'a> {
    run_id: &'a str,
    eff_cwd: &'a str,
    base_tree: &'a str,
    prot_snap: &'a verify::ProtectedSnapshot,
    pump_res: &'a PumpResult,
}

enum TurnStep {
    ContinueTurn,
    BreakOuter,
    ReturnOk,
    ProceedToVerify(DriverHandle),
}

enum VerifyStep {
    ReturnOk,
    BreakOuter,
    BreakTurn,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drivers::{AgentEvent, DriverCmd, DriverHandle};
    use crate::supervisor::AgentDriverRegistry;
    use crate::supervisor::clock::test_support::FakeClock;
    use crate::supervisor::test_support::{
        FakeAgentDriver, create_test_task, make_test_state_with,
    };
    use std::sync::atomic::AtomicUsize;
    use tokio::sync::mpsc;

    #[tokio::test]
    async fn run_loop_retries_after_prompt_error_and_settles() {
        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let prompt_calls = Arc::new(AtomicUsize::new(0));
        let prompt_calls_c = prompt_calls.clone();
        let fake = Arc::new(FakeAgentDriver::new(
            "omp-rpc",
            move |_spec, mut cmd_rx, ev_tx| {
                let calls = prompt_calls_c.clone();
                tokio::spawn(async move {
                    while let Some(cmd) = cmd_rx.recv().await {
                        match cmd {
                            DriverCmd::Prompt { reply, .. } => {
                                let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
                                if n == 1 {
                                    let _ = reply.send(Err(RpcError::internal("transient error")));
                                    break;
                                } else {
                                    let _ = reply.send(Ok(json!({ "ok": true })));
                                    let _ = ev_tx.send(AgentEvent::AssistantMessage {
                                        text: "done".into(),
                                        tokens: 10,
                                        cost_usd: 0.01,
                                    });
                                    let _ = ev_tx.send(AgentEvent::TurnSettled {
                                        status: "completed".into(),
                                        error: None,
                                        prompt_id: None,
                                    });
                                }
                            }
                            DriverCmd::Close => break,
                            _ => {}
                        }
                    }
                });
            },
        ));

        let registry = Arc::new(AgentDriverRegistry::new(fake.clone()));
        let clock = Arc::new(FakeClock::instant_sleep(1_000));
        let supervisor = Arc::new(Supervisor::with_registry_and_clock(
            dir.path().to_path_buf(),
            None,
            registry,
            clock.clone(),
        ));
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;
        let task = create_test_task(&state, "session", &ws_dir, "omp-rpc").await;
        let rt = supervisor.get_or_create_rt(&task.id).await;

        supervisor
            .run_loop(
                state.clone(),
                task.id.clone(),
                rt,
                Some("hello".into()),
                Vec::new(),
            )
            .await
            .unwrap();

        assert_eq!(prompt_calls.load(Ordering::SeqCst), 2);
        assert_eq!(fake.spawn_count.load(Ordering::SeqCst), 2);
        let updated = state.store.get_task(&task.id).await.unwrap().unwrap();
        assert_eq!(updated.status, "ready");
        assert!(
            clock
                .recorded_sleeps()
                .contains(&std::time::Duration::from_millis(1000))
        );
    }

    #[tokio::test]
    async fn run_loop_cancels_mid_turn_and_persists_cancelled_status() {
        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
        let started_slot = Arc::new(parking_lot::Mutex::new(Some(started_tx)));
        let started_slot_c = started_slot.clone();

        let fake = Arc::new(FakeAgentDriver::new(
            "omp-rpc",
            move |_spec, mut cmd_rx, _ev_tx| {
                let slot = started_slot_c.clone();
                tokio::spawn(async move {
                    while let Some(cmd) = cmd_rx.recv().await {
                        match cmd {
                            DriverCmd::Prompt { reply, .. } => {
                                let _ = reply.send(Ok(json!({ "ok": true })));
                                if let Some(tx) = slot.lock().take() {
                                    let _ = tx.send(());
                                }
                            }
                            DriverCmd::Interrupt { reply } => {
                                let _ = reply.send(Ok(()));
                            }
                            DriverCmd::Close => break,
                            _ => {}
                        }
                    }
                });
            },
        ));

        let registry = Arc::new(AgentDriverRegistry::new(fake));
        let clock = Arc::new(FakeClock::instant_sleep(1_000));
        let supervisor = Arc::new(Supervisor::with_registry_and_clock(
            dir.path().to_path_buf(),
            None,
            registry,
            clock,
        ));
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;
        let task = create_test_task(&state, "session", &ws_dir, "omp-rpc").await;
        let rt = supervisor.get_or_create_rt(&task.id).await;

        let sup_c = supervisor.clone();
        let st_c = state.clone();
        let tid_c = task.id.clone();
        let rt_c = rt.clone();
        let loop_handle = tokio::spawn(async move {
            sup_c
                .run_loop(st_c, tid_c, rt_c, Some("long turn".into()), Vec::new())
                .await
        });

        started_rx.await.unwrap();
        rt.flags.cancel_requested.store(true, Ordering::SeqCst);

        loop_handle.await.unwrap().unwrap();
        let updated = state.store.get_task(&task.id).await.unwrap().unwrap();
        assert_eq!(updated.status, "cancelled");
    }

    #[tokio::test]
    async fn pump_turn_interrupt_timeout_returns_interrupted_fast() {
        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let clock = Arc::new(FakeClock::auto_advance(1_000));
        let supervisor =
            Arc::new(Supervisor::new(dir.path().to_path_buf(), None).with_clock(clock.clone()));
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;
        let task = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        let rt = supervisor.get_or_create_rt(&task.id).await;
        rt.flags.pause_requested.store(true, Ordering::SeqCst);

        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
        let (_ev_tx, ev_rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Some(cmd) = cmd_rx.recv().await {
                if let DriverCmd::Interrupt { reply } = cmd {
                    let _ = reply.send(Ok(()));
                }
            }
        });

        let mut handle = DriverHandle {
            tx: cmd_tx,
            events: ev_rx,
            pgid: 0,
            thread_id: "t1".into(),
            driver_kind: "omp-rpc".into(),
            closing: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        };

        let res = supervisor
            .pump_turn(&state, &task.id, "run_1", &mut handle, &rt)
            .await;
        assert!(matches!(res.outcome, PumpOutcome::Interrupted));
        assert!(!clock.recorded_sleeps().is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn ensure_loop_running_restarts_workflow_across_rapid_done_to_mutate_windows() {
        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let supervisor = Arc::new(Supervisor::new(dir.path().to_path_buf(), None));
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;
        let task = create_test_task(&state, "workflow", &ws_dir, "omp-rpc").await;
        supervisor.authorize_local_task(&task.id);

        let initial_spec = json!({
            "name": "rapid-reactivate",
            "nodes": [
                { "id": "n0", "title": "N0", "kind": "command", "command": "echo n0 >> run.log" }
            ]
        });
        state
            .store
            .set_task_workflow_spec(&task.id, &initial_spec.to_string())
            .await
            .unwrap();
        supervisor
            .ensure_loop_running(state.clone(), &task.id, None)
            .await
            .unwrap();

        let wait_done = |st: Arc<AppState>, tid: String, target_node: String| async move {
            let dl = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
            loop {
                let t_done = st
                    .store
                    .get_task(&tid)
                    .await
                    .unwrap()
                    .map(|t| t.status == "done")
                    .unwrap_or(false);
                let n_done = st
                    .store
                    .list_workflow_nodes(&tid)
                    .await
                    .iter()
                    .find(|n| n.get("nodeId").and_then(Value::as_str) == Some(target_node.as_str()))
                    .and_then(|n| n.get("status").and_then(Value::as_str))
                    == Some("done");
                if t_done && n_done {
                    return;
                }
                assert!(
                    tokio::time::Instant::now() < dl,
                    "timed out waiting for node {target_node} and task {tid} to reach done"
                );
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        };

        wait_done(state.clone(), task.id.clone(), "n0".into()).await;

        // Immediately append 12 nodes back-to-back as soon as `done` is visible in SQLite,
        // exercising the exact window where the prior loop has persisted `done` but may not
        // yet have finished workspace cleanup and released `loop_running`.
        for i in 1..=12 {
            let prev = format!("n{}", i - 1);
            let nid = format!("n{}", i);
            let op: crate::workflow_edit::GraphOp = serde_json::from_value(json!({
                "op": "addNode",
                "node": {
                    "id": nid,
                    "title": format!("N{}", i),
                    "kind": "command",
                    "command": format!("echo {} >> run.log", nid)
                },
                "insertAfter": [prev]
            }))
            .unwrap();
            let res = supervisor
                .mutate_workflow_request(
                    &state,
                    workstation_protocol::WorkflowMutateRequest {
                        task_id: task.id.clone(),
                        ops: vec![op],
                        expected_graph_version: None,
                        idempotency_key: None,
                        actor: Some("test".to_string()),
                        reason: Some("rapid append".to_string()),
                    },
                )
                .await
                .unwrap();
            assert_eq!(res["parentShouldRun"], true);
            wait_done(state.clone(), task.id.clone(), nid).await;
        }

        let log = std::fs::read_to_string(ws_dir.join("run.log")).unwrap();
        let lines: Vec<&str> = log.lines().collect();
        assert_eq!(lines.len(), 13, "each node n0..=n12 must run exactly once");
        for (i, line) in lines.iter().enumerate() {
            assert_eq!(*line, format!("n{}", i));
        }
    }

    #[tokio::test]
    async fn cancel_task_clears_pending_restart_flag() {
        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let supervisor = Arc::new(Supervisor::new(dir.path().to_path_buf(), None));
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;
        let task = create_test_task(&state, "workflow", &ws_dir, "omp-rpc").await;
        let rt = supervisor.get_or_create_rt(&task.id).await;

        {
            let mut lc = rt.loop_lifecycle.lock();
            lc.running = true;
            rt.flags.loop_running.store(true, Ordering::SeqCst);
        }

        let spawned = supervisor
            .ensure_loop_running(state.clone(), &task.id, None)
            .await
            .unwrap();
        assert!(!spawned, "must queue pending restart while loop is active");
        assert!(rt.has_pending_restart());

        supervisor.cancel_task(&state, &task.id).await.unwrap();
        assert!(
            !rt.has_pending_restart(),
            "cancel_task must clear pending_restart to prevent spurious relaunch"
        );
    }

    #[tokio::test]
    async fn run_loop_queues_and_times_out_when_workspace_lease_busy() {
        use crate::supervisor::test_support::make_supervisor_with_driver_and_clock;

        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let fake = Arc::new(FakeAgentDriver::new("omp-rpc", |_spec, _cmd_rx, _ev_tx| {}));
        let clock = Arc::new(FakeClock::auto_advance(1_000));
        let supervisor = make_supervisor_with_driver_and_clock(dir.path(), fake, clock.clone());
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;

        let holder = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        let waiter = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;

        // Hold the in-place workspace lease with `holder`.
        let _prepared = workspace::prepare_workspace(&state.store, &holder, dir.path())
            .await
            .unwrap();

        let rt = supervisor.get_or_create_rt(&waiter.id).await;
        let err = supervisor
            .run_loop(state.clone(), waiter.id.clone(), rt, None, Vec::new())
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("workspace lease wait timed out"),
            "unexpected error: {}",
            err
        );

        let updated = state.store.get_task(&waiter.id).await.unwrap().unwrap();
        assert_eq!(updated.status, "queued_lease");
        let events = state.store.recent_events(&waiter.id, 50).await;
        assert!(
            events.iter().any(|e| e.kind == "workspace_lease_queued"),
            "expected workspace_lease_queued event"
        );
        assert!(clock.recorded_sleeps().len() >= 600);
    }

    #[tokio::test]
    async fn run_loop_applies_steer_and_interrupt_precedence() {
        use crate::supervisor::test_support::make_supervisor_with_driver_and_clock;

        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let captured_prompts = Arc::new(parking_lot::Mutex::new(Vec::<String>::new()));
        let captured_c = captured_prompts.clone();
        let fake = Arc::new(FakeAgentDriver::new(
            "omp-rpc",
            move |_spec, mut cmd_rx, ev_tx| {
                let cap = captured_c.clone();
                tokio::spawn(async move {
                    while let Some(cmd) = cmd_rx.recv().await {
                        match cmd {
                            DriverCmd::Prompt { text, reply, .. } => {
                                cap.lock().push(text);
                                let _ = reply.send(Ok(json!({ "ok": true })));
                                let _ = ev_tx.send(AgentEvent::TurnSettled {
                                    status: "completed".into(),
                                    error: None,
                                    prompt_id: None,
                                });
                            }
                            DriverCmd::Close => break,
                            _ => {}
                        }
                    }
                });
            },
        ));

        let clock = Arc::new(FakeClock::instant_sleep(1_000));
        let supervisor = make_supervisor_with_driver_and_clock(dir.path(), fake, clock);
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;
        let task = create_test_task(&state, "session", &ws_dir, "omp-rpc").await;

        state
            .store
            .enqueue_steer(&task.id, "normal follow-up guidance", "user")
            .await
            .unwrap();
        state
            .store
            .enqueue_steer(&task.id, "__INTERRUPT__urgent redirect", "user")
            .await
            .unwrap();

        let rt = supervisor.get_or_create_rt(&task.id).await;
        supervisor
            .run_loop(
                state.clone(),
                task.id.clone(),
                rt.clone(),
                Some("initial".into()),
                Vec::new(),
            )
            .await
            .unwrap();

        // Second run with only a normal steer queued verifies normal steer delivery.
        state
            .store
            .enqueue_steer(&task.id, "only normal follow-up", "user")
            .await
            .unwrap();
        supervisor
            .run_loop(
                state.clone(),
                task.id.clone(),
                rt,
                Some("second".into()),
                Vec::new(),
            )
            .await
            .unwrap();

        let prompts = captured_prompts.lock().clone();
        assert_eq!(prompts.len(), 2);
        assert!(
            prompts[0].contains("urgent redirect"),
            "interrupt steer should be delivered: {}",
            prompts[0]
        );
        assert!(
            !prompts[0].contains("normal follow-up guidance"),
            "interrupt steer should supersede normal steers: {}",
            prompts[0]
        );
        assert!(
            prompts[1].contains("only normal follow-up"),
            "normal steer should be delivered when no interrupt is queued: {}",
            prompts[1]
        );
    }

    #[tokio::test]
    async fn run_loop_opens_budget_gate_when_max_attempts_reached() {
        use crate::supervisor::test_support::{
            create_test_task_with, make_supervisor_with_driver_and_clock,
        };

        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let fake = Arc::new(FakeAgentDriver::new("omp-rpc", |_spec, _cmd_rx, _ev_tx| {}));
        let clock = Arc::new(FakeClock::instant_sleep(1_000));
        let supervisor = make_supervisor_with_driver_and_clock(dir.path(), fake.clone(), clock);
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;
        let task = create_test_task_with(
            &state,
            json!({
                "mode": "task",
                "cwd": ws_dir.to_string_lossy(),
                "driverKind": "omp-rpc",
                "maxAttempts": 2
            }),
        )
        .await;
        state
            .store
            .patch_task(&task.id, json!({ "attempt": 2 }))
            .await
            .unwrap();

        let rt = supervisor.get_or_create_rt(&task.id).await;
        supervisor
            .run_loop(state.clone(), task.id.clone(), rt, None, Vec::new())
            .await
            .unwrap();

        assert_eq!(
            fake.spawn_count.load(Ordering::SeqCst),
            0,
            "driver must not spawn once attempt budget is exhausted"
        );
        let updated = state.store.get_task(&task.id).await.unwrap().unwrap();
        assert_eq!(updated.status, "budget_exhausted");
        let gates = state
            .store
            .list_gates(Some("open".into()), Some(task.id.clone()), 10)
            .await
            .unwrap();
        assert!(gates.iter().any(|g| g.kind == "budget"));
    }

    #[tokio::test]
    async fn run_loop_recovers_from_driver_crash_and_retries() {
        use crate::supervisor::test_support::make_supervisor_with_driver_and_clock;

        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let attempt_num = Arc::new(AtomicUsize::new(0));
        let attempt_c = attempt_num.clone();
        let fake = Arc::new(FakeAgentDriver::new(
            "omp-rpc",
            move |_spec, mut cmd_rx, ev_tx| {
                let n = attempt_c.fetch_add(1, Ordering::SeqCst) + 1;
                tokio::spawn(async move {
                    while let Some(cmd) = cmd_rx.recv().await {
                        match cmd {
                            DriverCmd::Prompt { reply, .. } => {
                                let _ = reply.send(Ok(json!({ "ok": true })));
                                if n == 1 {
                                    let _ = ev_tx.send(AgentEvent::Exited {
                                        code: 137,
                                        stderr_tail: "killed".into(),
                                    });
                                    break;
                                } else {
                                    let _ = ev_tx.send(AgentEvent::TurnSettled {
                                        status: "completed".into(),
                                        error: None,
                                        prompt_id: None,
                                    });
                                }
                            }
                            DriverCmd::Close => break,
                            _ => {}
                        }
                    }
                });
            },
        ));

        let clock = Arc::new(FakeClock::instant_sleep(1_000));
        let supervisor = make_supervisor_with_driver_and_clock(dir.path(), fake.clone(), clock);
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;
        let task = create_test_task(&state, "session", &ws_dir, "omp-rpc").await;
        let rt = supervisor.get_or_create_rt(&task.id).await;

        supervisor
            .run_loop(
                state.clone(),
                task.id.clone(),
                rt,
                Some("recover".into()),
                Vec::new(),
            )
            .await
            .unwrap();

        assert_eq!(fake.spawn_count.load(Ordering::SeqCst), 2);
        let updated = state.store.get_task(&task.id).await.unwrap().unwrap();
        assert_eq!(updated.status, "ready");
        let runs = state.store.recent_runs(&task.id, 10).await.unwrap();
        assert!(runs.iter().any(|r| r.failure_sig == "driver_exited"));
    }

    #[tokio::test]
    async fn run_loop_handles_pause_and_rewind_flags_cleanly() {
        use crate::supervisor::test_support::make_supervisor_with_driver_and_clock;

        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let fake = Arc::new(FakeAgentDriver::new(
            "omp-rpc",
            move |_spec, mut cmd_rx, ev_tx| {
                tokio::spawn(async move {
                    while let Some(cmd) = cmd_rx.recv().await {
                        match cmd {
                            DriverCmd::Prompt { reply, .. } => {
                                let _ = reply.send(Ok(json!({ "ok": true })));
                                let _ = ev_tx.send(AgentEvent::TurnSettled {
                                    status: "completed".into(),
                                    error: None,
                                    prompt_id: None,
                                });
                            }
                            DriverCmd::Close => break,
                            _ => {}
                        }
                    }
                });
            },
        ));
        let clock = Arc::new(FakeClock::instant_sleep(1_000));
        let supervisor = make_supervisor_with_driver_and_clock(dir.path(), fake, clock);
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;

        // 1. Pause requested before workspace acquisition exits cleanly with paused status.
        let t_pause = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        let rt_pause = supervisor.get_or_create_rt(&t_pause.id).await;
        rt_pause.flags.pause_requested.store(true, Ordering::SeqCst);
        supervisor
            .run_loop(
                state.clone(),
                t_pause.id.clone(),
                rt_pause.clone(),
                None,
                Vec::new(),
            )
            .await
            .unwrap();
        assert_eq!(
            state
                .store
                .get_task(&t_pause.id)
                .await
                .unwrap()
                .unwrap()
                .status,
            "paused"
        );
        assert!(!rt_pause.flags.pause_requested.load(Ordering::SeqCst));

        // 2. Rewind requested after workspace acquisition exits cleanly before spawning driver.
        let t_rewind = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        let rt_rewind = supervisor.get_or_create_rt(&t_rewind.id).await;
        rt_rewind
            .flags
            .rewind_requested
            .store(true, Ordering::SeqCst);
        supervisor
            .run_loop(
                state.clone(),
                t_rewind.id.clone(),
                rt_rewind.clone(),
                None,
                Vec::new(),
            )
            .await
            .unwrap();
        assert!(rt_rewind.workspace.lock().is_some());
    }

    #[tokio::test]
    async fn run_loop_opens_stagnation_gate_on_repeated_verification_failure() {
        use crate::supervisor::test_support::{
            create_test_task_with, make_supervisor_with_driver_and_clock,
        };

        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();
        std::fs::write(ws_dir.join("main.txt"), "unchanged\n").unwrap();

        let fake = Arc::new(FakeAgentDriver::new(
            "omp-rpc",
            move |_spec, mut cmd_rx, ev_tx| {
                tokio::spawn(async move {
                    while let Some(cmd) = cmd_rx.recv().await {
                        match cmd {
                            DriverCmd::Prompt { reply, .. } => {
                                let _ = reply.send(Ok(json!({ "ok": true })));
                                let _ = ev_tx.send(AgentEvent::TurnSettled {
                                    status: "completed".into(),
                                    error: None,
                                    prompt_id: None,
                                });
                            }
                            DriverCmd::Close => break,
                            _ => {}
                        }
                    }
                });
            },
        ));
        let clock = Arc::new(FakeClock::instant_sleep(1_000));
        let supervisor = make_supervisor_with_driver_and_clock(dir.path(), fake, clock);
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;
        let task = create_test_task_with(
            &state,
            json!({
                "mode": "task",
                "cwd": ws_dir.to_string_lossy(),
                "driverKind": "omp-rpc",
                "maxAttempts": 5,
                "verifyCommands": ["false"]
            }),
        )
        .await;
        supervisor.authorize_local_task(&task.id);

        let rt = supervisor.get_or_create_rt(&task.id).await;
        supervisor
            .run_loop(state.clone(), task.id.clone(), rt, None, Vec::new())
            .await
            .unwrap();

        let updated = state.store.get_task(&task.id).await.unwrap().unwrap();
        assert_eq!(updated.status, "stagnated");
        let gates = state
            .store
            .list_gates(Some("open".into()), Some(task.id.clone()), 10)
            .await
            .unwrap();
        assert!(gates.iter().any(|g| g.kind == "stagnation"));
    }
}
