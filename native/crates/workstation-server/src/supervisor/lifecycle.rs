use super::Supervisor;
use crate::AppState;
use crate::types::*;
use crate::verify;
use crate::workspace;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::Ordering;

impl Supervisor {
    pub async fn submit_prompt(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        req: &PromptSubmitRequest,
    ) -> RpcResult<Value> {
        if req.text.trim().is_empty() {
            return Err(RpcError::invalid("prompt text must not be empty"));
        }
        let task_opt = if let Some(tid) = &req.task_id {
            state.store.get_task(tid).await?
        } else if let Some(th) = &req.thread_id {
            state.store.get_task_by_thread(th).await?
        } else {
            None
        };
        let Some(task) = task_opt else {
            return Err(RpcError::not_found("task not found for prompt.submit"));
        };
        let task_id = task.id.clone();
        if task.mode == "workflow" {
            let rows = state.store.list_workflow_nodes(&task_id).await;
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
                    };
                    if Box::pin(self.submit_prompt(state, &sub)).await.is_ok() {
                        forwarded += 1;
                    }
                }
            }
            let loop_running_now = self
                .get_or_create_rt(&task_id)
                .await
                .flags
                .loop_running
                .load(Ordering::SeqCst);
            state.store.append_event(Some(task_id.clone()), None, "workflow_user_prompt", json!({
                "text": truncate_chars(&req.text, 2000), "forwardedCount": forwarded, "loopRunning": loop_running_now,
            })).await.ok();
            if forwarded > 0 {
                return Ok(
                    json!({ "localPromptId": new_id("lp"), "status": "forwarded", "taskId": task_id, "forwardedCount": forwarded }),
                );
            }
            if loop_running_now {
                state
                    .store
                    .enqueue_steer(&task_id, &req.text, "workflow")
                    .await
                    .ok();
                return Ok(
                    json!({ "localPromptId": new_id("lp"), "status": "queued_for_next_node", "taskId": task_id }),
                );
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
                        .enqueue_steer(&task_id, &marker_text, "interrupt")
                        .await?;
                    rt.flags.interrupt_requested.store(true, Ordering::SeqCst);
                    {
                        let guard = rt.driver.lock().await;
                        if let Some(h) = guard.as_ref() {
                            let _ = h.interrupt().await;
                        }
                    }
                    state.store.append_event(Some(task_id.clone()), None, "prompt_queued", json!({ "steerId": sid, "mode": "interrupt", "preview": truncate_chars(&req.text, 120) })).await.ok();
                    return Ok(
                        json!({ "localPromptId": sid, "status": "interrupting", "taskId": task_id }),
                    );
                }
                "steer" => {
                    if in_flight {
                        let hguard = rt.driver.lock().await;
                        if let Some(h) = hguard.as_ref()
                            && let Ok(true) = h.steer(&req.text).await
                        {
                            state.store.append_event(Some(task_id.clone()), None, "prompt_sent", json!({ "steered": true, "preview": truncate_chars(&req.text, 120) })).await.ok();
                            return Ok(
                                json!({ "localPromptId": new_id("lp"), "status": "steered", "taskId": task_id }),
                            );
                        }
                    }
                    let sid = state
                        .store
                        .enqueue_steer(&task_id, &req.text, "steer")
                        .await?;
                    return Ok(
                        json!({ "localPromptId": sid, "status": "queued", "taskId": task_id }),
                    );
                }
                _ => {
                    let sid = state
                        .store
                        .enqueue_steer(&task_id, &req.text, "auto")
                        .await?;
                    return Ok(
                        json!({ "localPromptId": sid, "status": "queued", "taskId": task_id }),
                    );
                }
            }
        }

        // Idle/done/stagnated task: reset failure loop guard and run new turn on existing session
        rt.flags.loop_running.store(false, Ordering::SeqCst);
        state
            .store
            .patch_task(
                &task_id,
                json!({ "status": "ready", "repeatFailCount": 0, "failureSig": "" }),
            )
            .await
            .ok();
        state
            .store
            .append_event(
                Some(task_id.clone()),
                None,
                "prompt_submitted",
                json!({ "text": truncate_chars(&req.text, 500) }),
            )
            .await
            .ok();
        self.spawn_loop(state.clone(), &task_id, Some(req.text.clone()))
            .await?;
        Ok(json!({ "localPromptId": new_id("lp"), "status": "accepted", "taskId": task_id }))
    }

    async fn stop_loop_for_pause(&self, rt: &Arc<super::TaskRuntime>) {
        rt.flags.pause_requested.store(true, Ordering::SeqCst);
        rt.flags.interrupt_requested.store(true, Ordering::SeqCst);
        rt.cancel_signal.store(true, Ordering::SeqCst);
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
        rt.cancel_signal.store(false, Ordering::SeqCst);
    }

    pub async fn interrupt_turn(
        &self,
        state: &Arc<AppState>,
        task_id: &str,
    ) -> RpcResult<TaskRecord> {
        let task = self.store_task(&state.store, task_id).await?;
        let rt = self.get_or_create_rt(task_id).await;
        self.stop_loop_for_pause(&rt).await;
        let target_status = if task.mode == "session" {
            "ready"
        } else {
            "paused"
        };
        let updated = if matches!(task.status.as_str(), "done" | "failed" | "cancelled") {
            self.store_task(&state.store, task_id).await?
        } else {
            state
                .store
                .update_task_status(task_id, target_status, Some("turn_interrupted"))
                .await?
        };
        state.hub.publish_push(
            "overview",
            json!({ "reason": "turn_interrupted", "taskId": task_id, "status": updated.status }),
        );
        Ok(updated)
    }

    pub async fn pause_task(&self, state: &Arc<AppState>, task_id: &str) -> RpcResult<TaskRecord> {
        let task = self.store_task(&state.store, task_id).await?;
        if matches!(task.status.as_str(), "done" | "failed" | "cancelled") {
            return Err(RpcError::invalid(format!(
                "task '{}' is '{}' and cannot be paused",
                task.id, task.status
            ))
            .with_reason("invalid_task_state"));
        }
        let rt = self.get_or_create_rt(task_id).await;
        self.stop_loop_for_pause(&rt).await;
        let updated = state
            .store
            .update_task_status(task_id, "paused", Some("task_paused"))
            .await?;
        state.hub.publish_push(
            "overview",
            json!({ "reason": "task_paused", "taskId": task_id }),
        );
        Ok(updated)
    }

    pub async fn resume_task(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        task_id: &str,
    ) -> RpcResult<TaskRecord> {
        let task = self.store_task(&state.store, task_id).await?;
        if task.status != "paused" {
            return Err(RpcError::invalid(format!(
                "task '{}' is '{}' and cannot be resumed (must be paused)",
                task.id, task.status
            ))
            .with_reason("invalid_task_state"));
        }
        let updated = state
            .store
            .update_task_status(task_id, "ready", Some("task_resumed"))
            .await?;
        self.spawn_loop(state.clone(), task_id, None).await?;
        state.hub.publish_push(
            "overview",
            json!({ "reason": "task_resumed", "taskId": task_id }),
        );
        Ok(updated)
    }

    pub async fn retry_task(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        task_id: &str,
    ) -> RpcResult<TaskRecord> {
        let task = self.store_task(&state.store, task_id).await?;
        if !matches!(
            task.status.as_str(),
            "failed" | "cancelled" | "stagnated" | "budget_exhausted"
        ) {
            return Err(RpcError::invalid(format!(
                "task '{}' is '{}' and cannot be retried (must be failed, cancelled, stagnated, or budget_exhausted)",
                task.id, task.status
            ))
            .with_reason("invalid_task_state"));
        }
        let next_max_attempts = if task.attempt >= task.max_attempts {
            (task.attempt + 1).max(task.max_attempts + 1).clamp(1, 50)
        } else {
            task.max_attempts
        };
        self.cancel_task_open_gates(state, task_id).await;
        let updated = state
            .store
            .patch_task(
                task_id,
                json!({
                    "status": "ready",
                    "activeRunId": Value::Null,
                    "failureSig": "",
                    "repeatFailCount": 0,
                    "maxAttempts": next_max_attempts,
                    "archivedAt": Value::Null,
                }),
            )
            .await?;
        state
            .store
            .append_event(
                Some(task_id.to_string()),
                None,
                "task_retried",
                json!({
                    "taskId": task_id,
                    "previousStatus": task.status,
                    "attempt": updated.attempt,
                    "maxAttempts": updated.max_attempts,
                }),
            )
            .await
            .ok();
        self.spawn_loop(state.clone(), task_id, None).await?;
        state.hub.publish_push(
            "overview",
            json!({ "reason": "task_retried", "taskId": task_id }),
        );
        Ok(updated)
    }

    pub async fn cancel_task(&self, state: &Arc<AppState>, task_id: &str) -> RpcResult<TaskRecord> {
        let rt = self.get_or_create_rt(task_id).await;
        rt.flags.cancel_requested.store(true, Ordering::SeqCst);
        rt.cancel_signal.store(true, Ordering::SeqCst);
        rt.flags.turn_in_flight.store(false, Ordering::SeqCst);
        rt.wf_notify.notify_waiters();
        if let Some(h) = rt.driver.lock().await.take() {
            h.close();
        }
        self.cancel_task_open_gates(state, task_id).await;
        state
            .store
            .update_task_status(task_id, "cancelled", Some("task_cancelled"))
            .await?;
        let ws_opt = {
            let mut g = rt.workspace.lock();
            g.take()
        };
        if let Some(ws) = ws_opt {
            workspace::release_workspace(&state.store, &ws, task_id, false).await;
        }
        state.hub.publish_push(
            "overview",
            json!({ "reason": "task_cancelled", "taskId": task_id }),
        );
        state
            .store
            .get_task(task_id)
            .await?
            .ok_or_else(|| RpcError::not_found("task not found"))
    }

    pub async fn rewind_task(
        &self,
        state: &Arc<AppState>,
        task_id: &str,
        checkpoint_id: &str,
    ) -> RpcResult<Value> {
        let task = state
            .store
            .get_task(task_id)
            .await?
            .ok_or_else(|| RpcError::not_found("task not found"))?;
        let cp = state
            .store
            .get_checkpoint(checkpoint_id)
            .await?
            .ok_or_else(|| RpcError::not_found("checkpoint not found"))?;
        if cp.task_id != task_id {
            return Err(
                RpcError::invalid("checkpoint does not belong to the requested task")
                    .with_reason("checkpoint_task_mismatch"),
            );
        }
        let eff_cwd = std::path::PathBuf::from(&task.effective_cwd);
        if !crate::gitops::is_git_repo(&eff_cwd).await {
            return Err(
                RpcError::invalid("workspace is not a git repository").with_reason("not_git_repo")
            );
        }

        let rt = self.get_or_create_rt(task_id).await;
        if rt.flags.turn_in_flight.load(Ordering::SeqCst)
            || rt.flags.loop_running.load(Ordering::SeqCst)
        {
            rt.flags.rewind_requested.store(true, Ordering::SeqCst);
            rt.flags.interrupt_requested.store(true, Ordering::SeqCst);
            rt.cancel_signal.store(true, Ordering::SeqCst);
            rt.wf_notify.notify_waiters();
            {
                let guard = rt.driver.lock().await;
                if let Some(h) = guard.as_ref() {
                    let _ = h.interrupt().await;
                }
            }
            let deadline_ms = self.clock.monotonic_ms().saturating_add(15_000);
            while (rt.flags.turn_in_flight.load(Ordering::SeqCst)
                || rt.flags.loop_running.load(Ordering::SeqCst))
                && self.clock.monotonic_ms() < deadline_ms
            {
                self.clock.sleep(std::time::Duration::from_millis(50)).await;
            }
            if rt.flags.turn_in_flight.load(Ordering::SeqCst)
                || rt.flags.loop_running.load(Ordering::SeqCst)
            {
                rt.flags.rewind_requested.store(false, Ordering::SeqCst);
                rt.flags.interrupt_requested.store(false, Ordering::SeqCst);
                rt.cancel_signal.store(false, Ordering::SeqCst);
                return Err(RpcError::conflict(
                    "REWIND_BUSY",
                    "active turn did not stop before rewind timeout",
                ));
            }
        }
        rt.flags.rewind_requested.store(false, Ordering::SeqCst);
        rt.flags.interrupt_requested.store(false, Ordering::SeqCst);
        rt.cancel_signal.store(false, Ordering::SeqCst);

        let removed =
            crate::gitops::restore_checkpoint_snapshot(&eff_cwd, &self.home, task_id, &cp.tree_oid)
                .await?;
        let (restored_tree_hash, _) = verify::tree_hash_of(&eff_cwd).await;
        let updated_task = state
            .store
            .record_workspace_rewound(task_id, &cp, &restored_tree_hash, &removed)
            .await?;
        state.hub.publish_push(
            "overview",
            json!({ "reason": "workspace_rewound", "taskId": task_id, "checkpointId": cp.id }),
        );
        Ok(json!({
            "ok": true,
            "taskId": task_id,
            "checkpoint": cp,
            "treeHash": restored_tree_hash,
            "removedFiles": removed,
            "task": updated_task,
        }))
    }

    pub async fn cleanup_task_checkpoints(
        &self,
        state: &Arc<AppState>,
        task_id: &str,
        cwd_hint: Option<&str>,
    ) {
        let deleted = state
            .store
            .delete_task_checkpoints(task_id)
            .await
            .unwrap_or_default();
        if let Some(cwd) = cwd_hint {
            let p = std::path::Path::new(cwd);
            let refs: Vec<&str> = deleted.iter().map(|cp| cp.ref_name.as_str()).collect();
            crate::gitops::delete_checkpoint_refs(p, &refs).await;
        }
        crate::gitops::cleanup_checkpoint_dir(&self.home, task_id);
    }

    pub async fn archive_task(
        &self,
        state: &Arc<AppState>,
        task_id: &str,
        archived: bool,
    ) -> RpcResult<Value> {
        let task = self.store_task(&state.store, task_id).await?;
        if archived {
            let is_active_status = matches!(
                task.status.as_str(),
                "running" | "repairing" | "verifying" | "queued_lease" | "waiting_gate"
            );
            let is_terminal_status = matches!(
                task.status.as_str(),
                "done" | "failed" | "cancelled" | "stagnated" | "budget_exhausted"
            );
            if is_active_status || (!is_terminal_status && self.is_turn_in_flight(task_id).await) {
                return Err(RpcError::invalid(format!(
                    "cannot archive active task '{}' in status '{}'; pause or cancel it first",
                    task.id, task.status
                ))
                .with_reason("invalid_task_state"));
            }
            self.cleanup_task_checkpoints(state, task_id, Some(&task.effective_cwd))
                .await;
        }
        let updated = state.store.set_task_archived(task_id, archived).await?;
        let reason = if archived {
            "task_archived"
        } else {
            "task_restored"
        };
        state.hub.publish_push(
            "overview",
            json!({ "reason": reason, "taskId": task_id, "archived": archived }),
        );
        Ok(json!({
            "ok": true,
            "taskId": task_id,
            "archived": archived,
            "archivedAt": updated.archived_at,
            "status": if archived { "archived" } else { updated.status.as_str() },
            "task": updated,
        }))
    }

    pub async fn delete_task(&self, state: &Arc<AppState>, task_id: &str) -> RpcResult<Value> {
        let task = state
            .store
            .get_task(task_id)
            .await?
            .ok_or_else(|| RpcError::not_found("task not found"))?;
        if self.is_turn_in_flight(task_id).await {
            self.cancel_task(state, task_id).await.ok();
        }
        self.cleanup_task_checkpoints(state, task_id, Some(&task.effective_cwd))
            .await;
        state.store.archive_or_delete_task(task_id, true).await?;
        state.hub.publish_push(
            "overview",
            json!({ "reason": "task_deleted", "taskId": task_id }),
        );
        Ok(json!({ "ok": true, "taskId": task_id, "deleted": true }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::supervisor::clock::test_support::FakeClock;
    use crate::supervisor::test_support::{create_test_task, make_test_state_with};

    #[tokio::test]
    async fn pause_task_times_out_fast_with_fake_clock_and_marks_paused() {
        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let clock = Arc::new(FakeClock::auto_advance(1_000));
        let supervisor =
            Arc::new(Supervisor::new(dir.path().to_path_buf(), None).with_clock(clock.clone()));
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;
        let task = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;
        let rt = supervisor.get_or_create_rt(&task.id).await;
        rt.flags.loop_running.store(true, Ordering::SeqCst);
        rt.flags.turn_in_flight.store(true, Ordering::SeqCst);

        let updated = supervisor.pause_task(&state, &task.id).await.unwrap();
        assert_eq!(updated.status, "paused");
        assert!(!rt.flags.turn_in_flight.load(Ordering::SeqCst));
        assert!(!rt.flags.pause_requested.load(Ordering::SeqCst));
        assert!(!clock.recorded_sleeps().is_empty());
    }

    #[tokio::test]
    async fn rewind_workspace_returns_rewind_busy_fast_on_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();
        let init = tokio::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&ws_dir)
            .status()
            .await
            .unwrap();
        assert!(init.success());

        let clock = Arc::new(FakeClock::auto_advance(1_000));
        let supervisor =
            Arc::new(Supervisor::new(dir.path().to_path_buf(), None).with_clock(clock.clone()));
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;
        let task = create_test_task(&state, "task", &ws_dir, "omp-rpc").await;

        let cp = CheckpointRecord {
            id: "cp_test_1".into(),
            task_id: task.id.clone(),
            run_id: "run_1".into(),
            attempt: 1,
            tree_oid: "4b825dc642cb6eb9a060e54bf8d69288fbee4904".into(),
            tree_hash: "hash1".into(),
            ref_name: "refs/workstation/test".into(),
            created_at: 1_000,
        };
        state.store.insert_checkpoint(&cp).await.unwrap();

        let rt = supervisor.get_or_create_rt(&task.id).await;
        rt.flags.turn_in_flight.store(true, Ordering::SeqCst);

        let err = supervisor
            .rewind_task(&state, &task.id, &cp.id)
            .await
            .unwrap_err();
        assert_eq!(err.code, "REWIND_BUSY");
        assert!(!rt.flags.rewind_requested.load(Ordering::SeqCst));
        assert!(!clock.recorded_sleeps().is_empty());
    }
}
