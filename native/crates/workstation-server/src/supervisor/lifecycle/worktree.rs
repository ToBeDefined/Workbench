use super::*;
use workstation_application::ports::TaskPatch;

impl Supervisor {
    pub async fn cleanup_task_checkpoints(
        &self,
        store: &crate::store::Store,
        task_id: &str,
        cwd_hint: Option<&str>,
    ) {
        // 经 repos 直连 checkpoint 仓储，避免 Store 薄门面。
        let deleted = store
            .repos
            .checkpoints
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
        store: &crate::store::Store,
        task: &TaskRecord,
        opts: WorktreeCleanupOptions,
        clear_task_record: bool,
    ) -> RpcResult<Value> {
        // 仅依赖 Store：system/worktree Port 可绕过 AppState 过渡桥。
        if opts.keep_worktree {
            return Ok(json!({ "skipped": true, "reason": "keep_worktree" }));
        }
        let Some((repo_root, wt_path)) = self.resolve_task_worktree(task).await else {
            return Ok(json!({ "skipped": true, "reason": "no_worktree" }));
        };
        let res = crate::gitops::remove_worktree_safe(&repo_root, &wt_path, opts.force).await?;
        if clear_task_record && task.worktree_path.is_some() {
            store
                .patch_task(
                    &task.id,
                    TaskPatch {
                        worktree_path: Some(None),
                        ..Default::default()
                    },
                )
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
        store: &crate::store::Store,
        hub: &crate::hub::Hub,
        task_id: &str,
        archived: bool,
        opts: WorktreeCleanupOptions,
    ) -> RpcResult<ArchiveTaskResponse> {
        // 仅依赖 store/hub，Port 层可直接注入细粒度句柄。
        let task = self.store_task(store, task_id).await?;
        let mut worktree_cleanup = json!({ "skipped": true });
        if archived {
            let in_flight = self.is_turn_in_flight(task_id).await;
            supervisor_policy::validate_archive_transition(&task.id, &task.status, in_flight)
                .map_err(map_lifecycle_err)?;
            let _ = self.preflight_worktree_cleanup(&task, opts).await?;
            self.cleanup_task_checkpoints(store, task_id, Some(&task.effective_cwd))
                .await;
            worktree_cleanup = self.cleanup_task_worktree(store, &task, opts, true).await?;
        }
        let updated = store
            .repos
            .tasks
            .set_task_archived(task_id, archived)
            .await?;
        let reason = if archived {
            "task_archived"
        } else {
            "task_restored"
        };
        hub.publish_push(
            "overview",
            json!({ "reason": reason, "taskId": task_id, "archived": archived }),
        );
        Ok(ArchiveTaskResponse {
            ok: true,
            task_id: task_id.to_string(),
            archived,
            archived_at: updated.archived_at,
            status: if archived {
                "archived".into()
            } else {
                updated.status.as_str().to_string()
            },
            task: updated,
            worktree_cleanup,
        })
    }

    pub(crate) async fn delete_task(
        &self,
        store: &crate::store::Store,
        hub: &crate::hub::Hub,
        task_id: &str,
        opts: WorktreeCleanupOptions,
    ) -> RpcResult<DeleteTaskResponse> {
        // 仅依赖 store/hub，Port 层可直接注入细粒度句柄。
        let task = store
            .repos
            .tasks
            .get_task(task_id)
            .await?
            .ok_or_else(|| RpcError::not_found("task not found"))?;
        let _ = self.preflight_worktree_cleanup(&task, opts).await?;
        if self.is_turn_in_flight(task_id).await {
            self.cancel_task(store, hub, task_id).await.ok();
        }
        self.cleanup_task_checkpoints(store, task_id, Some(&task.effective_cwd))
            .await;
        let worktree_cleanup = self
            .cleanup_task_worktree(store, &task, opts, false)
            .await?;
        store
            .repos
            .tasks
            .archive_or_delete_task(task_id, true)
            .await?;
        hub.publish_push(
            "overview",
            json!({ "reason": "task_deleted", "taskId": task_id }),
        );
        Ok(DeleteTaskResponse {
            ok: true,
            task_id: task_id.to_string(),
            deleted: true,
            worktree_cleanup,
        })
    }
}
