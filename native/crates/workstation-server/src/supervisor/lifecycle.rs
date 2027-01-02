use super::Supervisor;
use crate::AppState;
use crate::types::*;
use crate::verify;
use crate::workspace;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use workstation_application::supervisor_policy::{
    self, SupervisorLifecycleError, pause_target_task_status,
};
use workstation_domain::TaskStatus;

#[derive(Debug, Clone, Copy, Default)]
pub struct WorktreeCleanupOptions {
    pub force: bool,
    pub keep_worktree: bool,
}

impl WorktreeCleanupOptions {
    pub fn from_rpc_params(params: &Value) -> Self {
        Self {
            force: params
                .get("force")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            keep_worktree: params
                .get("keepWorktree")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }
    }
}

fn map_lifecycle_err(err: SupervisorLifecycleError) -> RpcError {
    match err {
        SupervisorLifecycleError::InvalidState { reason, message } => {
            RpcError::invalid(message).with_reason(reason)
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ForkTaskOptions {
    pub title: Option<String>,
    pub prompt: Option<String>,
    pub driver_kind: Option<String>,
    pub authorize_local: bool,
}

impl Supervisor {
    pub(crate) async fn submit_prompt(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        req: &PromptSubmitRequest,
    ) -> RpcResult<Value> {
        if req.text.trim().is_empty() && req.attachments.is_empty() {
            return Err(RpcError::invalid(
                "prompt text or attachments must not be empty",
            ));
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
                .append_event(
                    Some(task_id.clone()),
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
                return Ok(
                    json!({ "localPromptId": new_id("lp"), "status": "forwarded", "taskId": task_id, "forwardedCount": forwarded }),
                );
            }
            if loop_running_now {
                state
                    .store
                    .enqueue_steer_with_attachments(
                        &task_id,
                        &req.text,
                        "workflow",
                        &req.attachments,
                    )
                    .await
                    .ok();
                rt.wf_notify.notify_waiters();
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
                        .enqueue_steer_with_attachments(
                            &task_id,
                            &marker_text,
                            "interrupt",
                            &req.attachments,
                        )
                        .await?;
                    rt.flags.interrupt_requested.store(true, Ordering::SeqCst);
                    {
                        let guard = rt.driver.lock().await;
                        if let Some(h) = guard.as_ref() {
                            let _ = h.interrupt().await;
                        }
                    }
                    state.store.append_event(Some(task_id.clone()), None, "prompt_queued", json!({ "steerId": sid, "mode": "interrupt", "preview": truncate_chars(&req.text, 120), "attachments": att_summary })).await.ok();
                    return Ok(
                        json!({ "localPromptId": sid, "status": "interrupting", "taskId": task_id }),
                    );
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
                            state.store.append_event(Some(task_id.clone()), None, "prompt_sent", json!({ "steered": true, "preview": truncate_chars(&req.text, 120), "attachments": att_summary })).await.ok();
                            return Ok(
                                json!({ "localPromptId": new_id("lp"), "status": "steered", "taskId": task_id }),
                            );
                        }
                    }
                    let sid = state
                        .store
                        .enqueue_steer_with_attachments(
                            &task_id,
                            &req.text,
                            "steer",
                            &req.attachments,
                        )
                        .await?;
                    state
                        .store
                        .record_prompt_queued(&task_id, &sid, "steer", &req.text, att_summary)
                        .await;
                    return Ok(
                        json!({ "localPromptId": sid, "status": "queued", "taskId": task_id }),
                    );
                }
                _ => {
                    let sid = state
                        .store
                        .enqueue_steer_with_attachments(
                            &task_id,
                            &req.text,
                            "auto",
                            &req.attachments,
                        )
                        .await?;
                    state
                        .store
                        .record_prompt_queued(&task_id, &sid, "auto", &req.text, att_summary)
                        .await;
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
            .transition_task_status_with_patch(
                &task_id,
                TaskStatus::Ready,
                json!({ "repeatFailCount": 0, "failureSig": "" }),
                None,
            )
            .await
            .ok();
        state
            .store
            .append_event(
                Some(task_id.clone()),
                None,
                "prompt_submitted",
                json!({ "text": truncate_chars(&req.text, 500), "attachments": att_summary }),
            )
            .await
            .ok();
        self.spawn_loop_with_attachments(
            state.clone(),
            &task_id,
            Some(req.text.clone()),
            req.attachments.clone(),
        )
        .await?;
        Ok(json!({ "localPromptId": new_id("lp"), "status": "accepted", "taskId": task_id }))
    }

    async fn stop_loop_for_pause(&self, rt: &Arc<super::TaskRuntime>) {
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
        state: &Arc<AppState>,
        task_id: &str,
    ) -> RpcResult<TaskRecord> {
        let task = self.store_task(&state.store, task_id).await?;
        let rt = self.get_or_create_rt(task_id).await;
        self.stop_loop_for_pause(&rt).await;
        let target_status = pause_target_task_status(&task.mode);
        let updated = if matches!(task.status.as_str(), "done" | "failed" | "cancelled") {
            self.store_task(&state.store, task_id).await?
        } else {
            state
                .store
                .transition_task_status(task_id, target_status, Some("turn_interrupted"))
                .await?
        };
        state.hub.publish_push(
            "overview",
            json!({ "reason": "turn_interrupted", "taskId": task_id, "status": updated.status }),
        );
        Ok(updated)
    }

    pub(crate) async fn pause_task(
        &self,
        state: &Arc<AppState>,
        task_id: &str,
    ) -> RpcResult<TaskRecord> {
        let task = self.store_task(&state.store, task_id).await?;
        supervisor_policy::validate_pause_transition(&task.id, &task.status)
            .map_err(map_lifecycle_err)?;
        let rt = self.get_or_create_rt(task_id).await;
        self.stop_loop_for_pause(&rt).await;
        let updated = state
            .store
            .transition_task_status(task_id, TaskStatus::Paused, Some("task_paused"))
            .await?;
        state.hub.publish_push(
            "overview",
            json!({ "reason": "task_paused", "taskId": task_id }),
        );
        Ok(updated)
    }

    pub(crate) async fn resume_task(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        task_id: &str,
    ) -> RpcResult<TaskRecord> {
        let task = self.store_task(&state.store, task_id).await?;
        supervisor_policy::validate_resume_transition(&task.id, &task.status)
            .map_err(map_lifecycle_err)?;
        let updated = state
            .store
            .transition_task_status(task_id, TaskStatus::Ready, Some("task_resumed"))
            .await?;
        self.ensure_loop_running(state.clone(), task_id, None)
            .await?;
        state.hub.publish_push(
            "overview",
            json!({ "reason": "task_resumed", "taskId": task_id }),
        );
        Ok(updated)
    }

    pub(crate) async fn retry_task(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        task_id: &str,
    ) -> RpcResult<TaskRecord> {
        let task = self.store_task(&state.store, task_id).await?;
        let next_max_attempts = supervisor_policy::plan_retry_transition(
            &task.id,
            &task.status,
            task.attempt,
            task.max_attempts,
        )
        .map_err(map_lifecycle_err)?;
        self.cancel_task_open_gates(state, task_id).await;
        let updated = state
            .store
            .transition_task_status_with_patch(
                task_id,
                TaskStatus::Ready,
                json!({
                    "activeRunId": Value::Null,
                    "failureSig": "",
                    "repeatFailCount": 0,
                    "maxAttempts": next_max_attempts,
                    "archivedAt": Value::Null,
                }),
                None,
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
        self.ensure_loop_running(state.clone(), task_id, None)
            .await?;
        state.hub.publish_push(
            "overview",
            json!({ "reason": "task_retried", "taskId": task_id }),
        );
        Ok(updated)
    }

    pub(crate) async fn cancel_task(
        &self,
        state: &Arc<AppState>,
        task_id: &str,
    ) -> RpcResult<TaskRecord> {
        let rt = self.get_or_create_rt(task_id).await;
        rt.clear_pending_restart();
        rt.flags.cancel_requested.store(true, Ordering::SeqCst);
        rt.set_cancel(true);
        rt.flags.turn_in_flight.store(false, Ordering::SeqCst);
        rt.wf_notify.notify_waiters();
        if let Some(h) = rt.driver.lock().await.take() {
            h.close();
        }
        self.cancel_task_open_gates(state, task_id).await;
        state
            .store
            .transition_task_status(task_id, TaskStatus::Cancelled, Some("task_cancelled"))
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

    pub(crate) async fn rewind_task(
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
            rt.clear_pending_restart();
            rt.flags.rewind_requested.store(true, Ordering::SeqCst);
            rt.flags.interrupt_requested.store(true, Ordering::SeqCst);
            rt.set_cancel(true);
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
                rt.set_cancel(false);
                return Err(RpcError::conflict(
                    "REWIND_BUSY",
                    "active turn did not stop before rewind timeout",
                ));
            }
        }
        rt.flags.rewind_requested.store(false, Ordering::SeqCst);
        rt.flags.interrupt_requested.store(false, Ordering::SeqCst);
        rt.set_cancel(false);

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

    pub async fn fork_task(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        task_id: &str,
        checkpoint_id: &str,
        opts: ForkTaskOptions,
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

        let (code, root_out, err) =
            crate::gitops::run_git(&eff_cwd, &["rev-parse", "--show-toplevel"], 10_000).await;
        if code != 0 || root_out.trim().is_empty() {
            return Err(RpcError::new(
                "WORKSPACE_ERROR",
                format!("git rev-parse --show-toplevel failed: {}", err.trim()),
            ));
        }
        let repo_root = std::path::PathBuf::from(root_out.trim());

        let target_driver = opts
            .driver_kind
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&task.driver_kind)
            .to_string();
        let fork_title = opts
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| truncate_chars(s, 300))
            .unwrap_or_else(|| {
                truncate_chars(&format!("{} (Fork #{})", task.title, cp.attempt), 300)
            });
        let fork_mode = if task.mode == "workflow" {
            "autonomy".to_string()
        } else {
            task.mode.clone()
        };

        let launch_req = LaunchRequest {
            goal: task.objective.clone(),
            title: Some(fork_title),
            mode: Some(fork_mode.clone()),
            cwd: Some(task.cwd.clone()),
            driver_kind: Some(target_driver.clone()),
            isolation_mode: Some("worktree".to_string()),
            autonomy_profile: Some(task.autonomy_profile.clone()),
            verify_commands: task.verify_commands.clone(),
            protected_paths: task.protected_paths.clone(),
            acceptance_contract: None,
            budget_usd: task.budget_usd,
            max_attempts: Some(task.max_attempts),
            idempotency_key: None,
            auto_start: false,
            parent_task_id: None,
            pool_slot_id: None,
            driver_command: None,
            model: task.model.clone(),
            reasoning_effort: task.reasoning_effort.clone(),
            plan_mode: false,
            mobile: None,
            workflow_spec: None,
            template_id: None,
            template_version: None,
            workflow_layout: None,
            mcp_servers: state.store.get_task_mcp_servers(&task.id).await,
            attachments: vec![],
        };

        let (created_task, _) = state.store.create_task(&launch_req, &fork_mode).await?;
        let wt_dir = self.home.join("worktrees").join(&created_task.id);
        let wt_path = match crate::gitops::create_worktree_from_tree(
            &repo_root,
            &wt_dir,
            &self.home,
            &created_task.id,
            &cp.tree_oid,
        )
        .await
        {
            Ok(path) => path,
            Err(err) => {
                let _ = state
                    .store
                    .archive_or_delete_task(&created_task.id, true)
                    .await;
                return Err(err);
            }
        };

        let repo_root_str = repo_root.to_string_lossy().into_owned();
        let forked_task = match state
            .store
            .record_task_forked(
                &created_task.id,
                &wt_path,
                &repo_root_str,
                &task.id,
                &cp.id,
                cp.attempt,
                &cp.tree_oid,
            )
            .await
        {
            Ok(t) => t,
            Err(err) => {
                crate::gitops::remove_worktree(&repo_root, &wt_dir).await;
                if wt_dir.exists() {
                    let _ = std::fs::remove_dir_all(&wt_dir);
                }
                let _ = state
                    .store
                    .archive_or_delete_task(&created_task.id, true)
                    .await;
                return Err(err);
            }
        };

        if opts.authorize_local {
            self.authorize_local_task(&forked_task.id);
        }

        let cap = crate::capsule::build_capsule_at_attempt(
            &state.store,
            &task,
            &target_driver,
            Some(cp.attempt),
            Some(std::path::Path::new(&wt_path)),
        )
        .await;
        state
            .store
            .save_capsule(
                &forked_task.id,
                &task.driver_kind,
                &target_driver,
                &cap.summary_markdown,
                cap.estimated_tokens,
                cap.omitted_count,
                &cap.capsule,
            )
            .await
            .ok();

        let opening_context = format!(
            "你正在从任务 `{}` 的第 {} 轮检查点（`{}`）分叉出的独立工作区中继续开发。以下是截至该检查点的上下文胶囊：\n\n{}",
            task.id, cp.attempt, cp.id, cap.summary_markdown
        );
        let user_prompt = opts
            .prompt
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let started = if let Some(prompt_text) = user_prompt {
            let first_prompt = format!("{opening_context}\n\n## 用户新指令\n{prompt_text}");
            self.spawn_loop(state.clone(), &forked_task.id, Some(first_prompt))
                .await?
        } else {
            state
                .store
                .enqueue_steer(&forked_task.id, &opening_context, "auto")
                .await
                .ok();
            false
        };

        state.hub.publish_push(
            "overview",
            json!({
                "reason": "task_forked",
                "taskId": forked_task.id,
                "forkedFromTaskId": task.id,
                "forkedFromCheckpointId": cp.id,
            }),
        );

        Ok(json!({
            "ok": true,
            "task": forked_task,
            "forkedFromTaskId": task.id,
            "forkedFromCheckpointId": cp.id,
            "worktreePath": wt_path,
            "started": started,
            "estimatedTokens": cap.estimated_tokens,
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

    pub(crate) async fn resolve_task_worktree(
        &self,
        task: &TaskRecord,
    ) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
        if let Some(wt) = task.worktree_path.as_deref().filter(|s| !s.is_empty()) {
            let wt_path = std::path::PathBuf::from(wt);
            let repo_root = if let Some(rr) =
                task.worktree_repo_root.as_deref().filter(|s| !s.is_empty())
            {
                std::path::PathBuf::from(rr)
            } else if let Some(resolved) = crate::gitops::resolve_worktree_repo_root(&wt_path).await
            {
                resolved
            } else {
                std::path::PathBuf::from(&task.cwd)
            };
            return Some((repo_root, wt_path));
        }

        // Legacy fallback for tasks created before worktree_path persistence:
        // match effective_cwd under <home>/worktrees/<task_id>.
        let expected_wt = self.home.join("worktrees").join(&task.id);
        let eff_path = std::path::PathBuf::from(&task.effective_cwd);
        let matches_legacy = eff_path == expected_wt
            || (tokio::fs::canonicalize(&eff_path).await.ok()
                == tokio::fs::canonicalize(&expected_wt).await.ok()
                && tokio::fs::try_exists(&expected_wt).await.unwrap_or(false))
            || (task.workspace_mode == "worktree"
                && tokio::fs::try_exists(&expected_wt).await.unwrap_or(false));

        if matches_legacy {
            let repo_root =
                if let Some(rr) = task.worktree_repo_root.as_deref().filter(|s| !s.is_empty()) {
                    std::path::PathBuf::from(rr)
                } else if let Some(resolved) =
                    crate::gitops::resolve_worktree_repo_root(&expected_wt).await
                {
                    resolved
                } else {
                    std::path::PathBuf::from(&task.cwd)
                };
            return Some((repo_root, expected_wt));
        }
        None
    }

    async fn preflight_worktree_cleanup(
        &self,
        task: &TaskRecord,
        opts: WorktreeCleanupOptions,
    ) -> RpcResult<Option<(std::path::PathBuf, std::path::PathBuf)>> {
        if opts.keep_worktree {
            return Ok(None);
        }
        let Some((repo_root, wt_path)) = self.resolve_task_worktree(task).await else {
            return Ok(None);
        };
        if !opts.force && tokio::fs::try_exists(&wt_path).await.unwrap_or(false) {
            let insp = crate::gitops::inspect_worktree(Some(&repo_root), &wt_path).await;
            if !insp.clean {
                return Err(RpcError::conflict(
                    "WORKTREE_DIRTY",
                    format!(
                        "worktree has uncommitted or unmerged changes (dirty={}, untracked={}, ahead={})",
                        insp.dirty_count, insp.untracked_count, insp.ahead_of_repo_head
                    ),
                )
                .with_reason("worktree_dirty")
                .with_details(json!({
                    "taskId": task.id,
                    "worktreePath": wt_path.to_string_lossy(),
                    "repoRoot": repo_root.to_string_lossy(),
                    "dirtyCount": insp.dirty_count,
                    "untrackedCount": insp.untracked_count,
                    "stagedCount": insp.staged_count,
                    "unstagedCount": insp.unstaged_count,
                    "aheadOfRepoHead": insp.ahead_of_repo_head,
                })));
            }
        }
        Ok(Some((repo_root, wt_path)))
    }

    pub(crate) async fn cleanup_task_worktree(
        &self,
        state: &Arc<AppState>,
        task: &TaskRecord,
        opts: WorktreeCleanupOptions,
        clear_task_record: bool,
    ) -> RpcResult<Value> {
        if opts.keep_worktree {
            return Ok(json!({ "skipped": true, "reason": "keep_worktree" }));
        }
        let Some((repo_root, wt_path)) = self.resolve_task_worktree(task).await else {
            return Ok(json!({ "skipped": true, "reason": "no_worktree" }));
        };
        let res = crate::gitops::remove_worktree_safe(&repo_root, &wt_path, opts.force).await?;
        if clear_task_record && task.worktree_path.is_some() {
            state
                .store
                .patch_task(&task.id, json!({ "worktreePath": Value::Null }))
                .await
                .ok();
        }
        Ok(json!({
            "skipped": false,
            "path": wt_path.to_string_lossy(),
            "repoRoot": repo_root.to_string_lossy(),
            "removed": res.removed,
            "pruned": res.pruned,
            "alreadyMissing": res.already_missing,
        }))
    }

    pub(crate) async fn archive_task(
        &self,
        state: &Arc<AppState>,
        task_id: &str,
        archived: bool,
        opts: WorktreeCleanupOptions,
    ) -> RpcResult<Value> {
        let task = self.store_task(&state.store, task_id).await?;
        let mut worktree_cleanup = json!({ "skipped": true });
        if archived {
            let in_flight = self.is_turn_in_flight(task_id).await;
            supervisor_policy::validate_archive_transition(&task.id, &task.status, in_flight)
                .map_err(map_lifecycle_err)?;
            let _ = self.preflight_worktree_cleanup(&task, opts).await?;
            self.cleanup_task_checkpoints(state, task_id, Some(&task.effective_cwd))
                .await;
            worktree_cleanup = self.cleanup_task_worktree(state, &task, opts, true).await?;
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
            "worktreeCleanup": worktree_cleanup,
        }))
    }

    pub(crate) async fn delete_task(
        &self,
        state: &Arc<AppState>,
        task_id: &str,
        opts: WorktreeCleanupOptions,
    ) -> RpcResult<Value> {
        let task = state
            .store
            .get_task(task_id)
            .await?
            .ok_or_else(|| RpcError::not_found("task not found"))?;
        let _ = self.preflight_worktree_cleanup(&task, opts).await?;
        if self.is_turn_in_flight(task_id).await {
            self.cancel_task(state, task_id).await.ok();
        }
        self.cleanup_task_checkpoints(state, task_id, Some(&task.effective_cwd))
            .await;
        let worktree_cleanup = self
            .cleanup_task_worktree(state, &task, opts, false)
            .await?;
        state.store.archive_or_delete_task(task_id, true).await?;
        state.hub.publish_push(
            "overview",
            json!({ "reason": "task_deleted", "taskId": task_id }),
        );
        Ok(json!({
            "ok": true,
            "taskId": task_id,
            "deleted": true,
            "worktreeCleanup": worktree_cleanup,
        }))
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
