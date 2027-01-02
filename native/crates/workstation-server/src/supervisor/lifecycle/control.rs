use super::*;
use crate::supervisor::LoopCtx;
use workstation_application::ports::TaskPatch;

impl Supervisor {
    pub(crate) async fn retry_task(
        self: &Arc<Self>,
        state: &LoopCtx,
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
        self.cancel_task_open_gates(&state.store, task_id).await;
        let updated = state
            .store
            .transition_task_status_with_patch(
                task_id,
                TaskStatus::Ready,
                TaskPatch {
                    active_run_id: Some(None),
                    failure_sig: Some(String::new()),
                    repeat_fail_count: Some(0),
                    max_attempts: Some(next_max_attempts),
                    archived_at: Some(None),
                    ..Default::default()
                },
                None,
            )
            .await?;
        let _ = state
            .store
            .repos
            .record_task_event(
                task_id,
                None,
                "task_retried",
                json!({
                    "taskId": task_id,
                    "previousStatus": task.status,
                    "attempt": updated.attempt,
                    "maxAttempts": updated.max_attempts,
                }),
            )
            .await;
        self.ensure_loop_running(state, task_id, None).await?;
        state.hub.publish_push(
            "overview",
            json!({ "reason": "task_retried", "taskId": task_id }),
        );
        Ok(updated)
    }

    pub(crate) async fn cancel_task(
        &self,
        store: &crate::store::Store,
        hub: &crate::hub::Hub,
        task_id: &str,
    ) -> RpcResult<TaskRecord> {
        // 仅依赖 store/hub，Port 层可直接注入细粒度句柄。
        let rt = self.get_or_create_rt(task_id).await;
        rt.clear_pending_restart();
        rt.flags.cancel_requested.store(true, Ordering::SeqCst);
        rt.set_cancel(true);
        rt.flags.turn_in_flight.store(false, Ordering::SeqCst);
        rt.wf_notify.notify_waiters();
        if let Some(h) = rt.driver.lock().await.take() {
            h.close();
        }
        self.cancel_task_open_gates(store, task_id).await;
        store
            .transition_task_status(task_id, TaskStatus::Cancelled, Some("task_cancelled"))
            .await?;
        let ws_opt = {
            let mut g = rt.workspace.lock();
            g.take()
        };
        if let Some(ws) = ws_opt {
            workspace::release_workspace(store, &ws, task_id, false).await;
        }
        hub.publish_push(
            "overview",
            json!({ "reason": "task_cancelled", "taskId": task_id }),
        );
        store
            .repos
            .tasks
            .get_task(task_id)
            .await?
            .ok_or_else(|| RpcError::not_found("task not found"))
    }

    pub(crate) async fn rewind_task(
        &self,
        store: &crate::store::Store,
        hub: &crate::hub::Hub,
        task_id: &str,
        checkpoint_id: &str,
    ) -> RpcResult<RewindTaskResponse> {
        // 仅依赖 store/hub，Port 层可直接注入细粒度句柄。
        let task = store
            .repos
            .tasks
            .get_task(task_id)
            .await?
            .ok_or_else(|| RpcError::not_found("task not found"))?;
        let cp = store
            .repos
            .checkpoints
            .get_checkpoint(checkpoint_id)
            .await
            .map_err(RpcError::from)?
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
        let updated_task = store
            .repos
            .checkpoints
            .record_workspace_rewound(task_id, cp.clone(), &restored_tree_hash, removed.clone())
            .await
            .map_err(RpcError::from)?;
        hub.publish_push(
            "overview",
            json!({ "reason": "workspace_rewound", "taskId": task_id, "checkpointId": cp.id }),
        );
        Ok(RewindTaskResponse {
            ok: true,
            task_id: task_id.to_string(),
            checkpoint: cp,
            tree_hash: restored_tree_hash,
            removed_files: removed,
            task: updated_task,
        })
    }
}
