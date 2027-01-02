use super::*;
use crate::supervisor::LoopCtx;
use workstation_application::ports::TaskPatch;

/// 构造 typed prompt.submit 响应，避免 Value 中转后再 decode。
fn prompt_submit_ok(
    local_prompt_id: String,
    status: &str,
    task_id: String,
    forwarded_count: Option<i64>,
) -> PromptSubmitResponse {
    PromptSubmitResponse {
        local_prompt_id,
        status: status.to_string(),
        task_id,
        forwarded_count,
    }
}

impl Supervisor {
    pub(crate) async fn submit_prompt(
        self: &Arc<Self>,
        state: &LoopCtx,
        req: &PromptSubmitRequest,
    ) -> RpcResult<PromptSubmitResponse> {
        if req.text.trim().is_empty() && req.attachments.is_empty() {
            return Err(RpcError::invalid(
                "prompt text or attachments must not be empty",
            ));
        }
        let task_opt = if let Some(tid) = &req.task_id {
            state.store.repos.tasks.get_task(tid).await?
        } else if let Some(th) = &req.thread_id {
            state.store.repos.tasks.get_task_by_thread(th).await?
        } else {
            None
        };
        let Some(task) = task_opt else {
            return Err(RpcError::not_found("task not found for prompt.submit"));
        };
        if !req.attachments.is_empty() {
            crate::attachments::validate_attachments(
                std::path::Path::new(&task.effective_cwd),
                &state.config.home,
                &req.attachments,
            )?;
        }
        let att_summary = crate::attachments::summarize_attachments_for_event(&req.attachments);
        let task_id = task.id.clone();
        if task.mode == "workflow" {
            let rows = state
                .store
                .repos
                .workflows
                .list_workflow_nodes(&task_id)
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|row| row.to_value())
                .collect::<Vec<Value>>();
            let mut forwarded = 0usize;
            for r in &rows {
                if r.get("status").and_then(Value::as_str) != Some("running") {
                    continue;
                }
                if let Some(cid) = r.get("childTaskId").and_then(Value::as_str) {
                    let sub = PromptSubmitRequest {
                        task_id: Some(cid.to_string()),
                        run_id: None,
                        thread_id: None,
                        text: req.text.clone(),
                        mode: req.mode.clone(),
                        attachments: req.attachments.clone(),
                    };
                    if Box::pin(self.submit_prompt(state, &sub)).await.is_ok() {
                        forwarded += 1;
                    }
                }
            }
            let rt = self.get_or_create_rt(&task_id).await;
            let loop_running_now = rt.flags.loop_running.load(Ordering::SeqCst);
            state
                .store
                .repos
                .record_task_event(
                    &task_id,
                    None,
                    "workflow_user_prompt",
                    json!({
                        "text": truncate_chars(&req.text, 2000),
                        "forwardedCount": forwarded,
                        "loopRunning": loop_running_now,
                        "attachments": att_summary,
                    }),
                )
                .await
                .ok();
            if forwarded > 0 {
                return Ok(prompt_submit_ok(
                    new_id("lp"),
                    "forwarded",
                    task_id,
                    Some(forwarded as i64),
                ));
            }
            if loop_running_now {
                state
                    .store
                    .repos
                    .gates
                    .enqueue_steer_with_attachments(
                        &task_id,
                        &req.text,
                        "workflow",
                        req.attachments.clone(),
                    )
                    .await
                    .ok();
                rt.wf_notify.notify_waiters();
                return Ok(prompt_submit_ok(
                    new_id("lp"),
                    "queued_for_next_node",
                    task_id,
                    None,
                ));
            }
            return Err(RpcError::invalid(
                "工作流当前未在运行且没有正在执行的子任务可接收插话。文本已记录在任务时间线（未丢弃、未触发全量重跑）；请在 DAG 面板使用「重跑」或「添加节点」恢复执行。",
            ));
        }
        let rt = self.get_or_create_rt(&task_id).await;
        let loop_running = rt.flags.loop_running.load(Ordering::SeqCst);
        let in_flight = rt.flags.turn_in_flight.load(Ordering::SeqCst);

        if loop_running || in_flight {
            match req.mode.as_str() {
                "interrupt" => {
                    // Store interrupt instruction with marker so outer turn loop consumes it first after abort settles.
                    let marker_text = format!("__INTERRUPT__{}", req.text);
                    let sid = state
                        .store
                        .repos
                        .gates
                        .enqueue_steer_with_attachments(
                            &task_id,
                            &marker_text,
                            "interrupt",
                            req.attachments.clone(),
                        )
                        .await?;
                    rt.flags.interrupt_requested.store(true, Ordering::SeqCst);
                    {
                        let guard = rt.driver.lock().await;
                        if let Some(h) = guard.as_ref() {
                            let _ = h.interrupt().await;
                        }
                    }
                    state
                        .store
                        .repos
                        .record_prompt_queued(
                            &task_id,
                            &sid,
                            "interrupt",
                            &req.text,
                            att_summary.clone(),
                        )
                        .await
                        .ok();
                    return Ok(prompt_submit_ok(sid, "interrupting", task_id, None));
                }
                "steer" => {
                    if in_flight {
                        let resolved = crate::attachments::resolve_attachments(
                            std::path::Path::new(&task.effective_cwd),
                            &state.config.home,
                            &req.attachments,
                        )
                        .await?;
                        let active_tx = rt.active_driver_tx.lock().clone();
                        let steered = if let Some(cmd_tx) = active_tx {
                            matches!(
                                crate::drivers::DriverHandle::send_steer_via_tx(
                                    &cmd_tx, &req.text, resolved
                                )
                                .await,
                                Ok(true)
                            )
                        } else {
                            let hguard = rt.driver.lock().await;
                            if let Some(h) = hguard.as_ref() {
                                matches!(
                                    h.steer_with_attachments(&req.text, resolved).await,
                                    Ok(true)
                                )
                            } else {
                                false
                            }
                        };
                        if steered {
                            state
                                .store
                                .repos
                                .record_prompt_sent(&task_id, true, &req.text, att_summary.clone())
                                .await
                                .ok();
                            return Ok(prompt_submit_ok(new_id("lp"), "steered", task_id, None));
                        }
                    }
                    let sid = state
                        .store
                        .repos
                        .gates
                        .enqueue_steer_with_attachments(
                            &task_id,
                            &req.text,
                            "steer",
                            req.attachments.clone(),
                        )
                        .await?;
                    state
                        .store
                        .repos
                        .record_prompt_queued(
                            &task_id,
                            &sid,
                            "steer",
                            &req.text,
                            att_summary.clone(),
                        )
                        .await
                        .ok();
                    return Ok(prompt_submit_ok(sid, "queued", task_id, None));
                }
                _ => {
                    let sid = state
                        .store
                        .repos
                        .gates
                        .enqueue_steer_with_attachments(
                            &task_id,
                            &req.text,
                            "auto",
                            req.attachments.clone(),
                        )
                        .await?;
                    state
                        .store
                        .repos
                        .record_prompt_queued(
                            &task_id,
                            &sid,
                            "auto",
                            &req.text,
                            att_summary.clone(),
                        )
                        .await
                        .ok();
                    return Ok(prompt_submit_ok(sid, "queued", task_id, None));
                }
            }
        }

        // Idle/done/stagnated task: reset failure loop guard and run new turn on existing session
        rt.flags.loop_running.store(false, Ordering::SeqCst);
        state
            .store
            .transition_task_status_with_patch(
                &task_id,
                TaskStatus::Ready,
                TaskPatch {
                    repeat_fail_count: Some(0),
                    failure_sig: Some(String::new()),
                    ..Default::default()
                },
                None,
            )
            .await
            .ok();
        let att_summary = crate::attachments::summarize_attachments_for_event(&req.attachments);
        let _ = state
            .store
            .repos
            .record_prompt_submitted(&task_id, &req.text, att_summary)
            .await;
        self.spawn_loop_with_attachments(
            state,
            &task_id,
            Some(req.text.clone()),
            req.attachments.clone(),
        )
        .await?;
        Ok(prompt_submit_ok(new_id("lp"), "accepted", task_id, None))
    }

    async fn stop_loop_for_pause(&self, rt: &Arc<crate::supervisor::TaskRuntime>) {
        rt.clear_pending_restart();
        rt.flags.pause_requested.store(true, Ordering::SeqCst);
        rt.flags.interrupt_requested.store(true, Ordering::SeqCst);
        rt.set_cancel(true);
        rt.wf_notify.notify_waiters();
        {
            let guard = rt.driver.lock().await;
            if let Some(h) = guard.as_ref() {
                let _ = h.interrupt().await;
            }
        }
        let deadline_ms = self.clock.monotonic_ms().saturating_add(5_000);
        while (rt.flags.turn_in_flight.load(Ordering::SeqCst)
            || rt.flags.loop_running.load(Ordering::SeqCst))
            && self.clock.monotonic_ms() < deadline_ms
        {
            self.clock.sleep(std::time::Duration::from_millis(50)).await;
        }
        rt.flags.turn_in_flight.store(false, Ordering::SeqCst);
        rt.flags.pause_requested.store(false, Ordering::SeqCst);
        rt.flags.interrupt_requested.store(false, Ordering::SeqCst);
        rt.set_cancel(false);
    }

    pub(crate) async fn interrupt_turn(
        &self,
        store: &crate::store::Store,
        hub: &crate::hub::Hub,
        task_id: &str,
    ) -> RpcResult<TaskRecord> {
        // 仅依赖 store/hub，避免 Port 层继续经 AppState 过渡桥转发。
        let task = self.store_task(store, task_id).await?;
        let rt = self.get_or_create_rt(task_id).await;
        self.stop_loop_for_pause(&rt).await;
        let target_status = pause_target_task_status(&task.mode);
        let updated = if matches!(task.status.as_str(), "done" | "failed" | "cancelled") {
            self.store_task(store, task_id).await?
        } else {
            store
                .transition_task_status(task_id, target_status, Some("turn_interrupted"))
                .await?
        };
        hub.publish_push(
            "overview",
            json!({ "reason": "turn_interrupted", "taskId": task_id, "status": updated.status }),
        );
        Ok(updated)
    }

    pub(crate) async fn pause_task(
        &self,
        store: &crate::store::Store,
        hub: &crate::hub::Hub,
        task_id: &str,
    ) -> RpcResult<TaskRecord> {
        let task = self.store_task(store, task_id).await?;
        supervisor_policy::validate_pause_transition(&task.id, &task.status)
            .map_err(map_lifecycle_err)?;
        let rt = self.get_or_create_rt(task_id).await;
        self.stop_loop_for_pause(&rt).await;
        let updated = store
            .transition_task_status(task_id, TaskStatus::Paused, Some("task_paused"))
            .await?;
        hub.publish_push(
            "overview",
            json!({ "reason": "task_paused", "taskId": task_id }),
        );
        Ok(updated)
    }

    pub(crate) async fn resume_task(
        self: &Arc<Self>,
        state: &LoopCtx,
        task_id: &str,
    ) -> RpcResult<TaskRecord> {
        let task = self.store_task(&state.store, task_id).await?;
        supervisor_policy::validate_resume_transition(&task.id, &task.status)
            .map_err(map_lifecycle_err)?;
        let updated = state
            .store
            .transition_task_status(task_id, TaskStatus::Ready, Some("task_resumed"))
            .await?;
        self.ensure_loop_running(state, task_id, None).await?;
        state.hub.publish_push(
            "overview",
            json!({ "reason": "task_resumed", "taskId": task_id }),
        );
        Ok(updated)
    }
}
