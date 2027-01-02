use crate::hub::Hub;
use crate::store::Store;
use crate::types::*;
use serde_json::{Value, json};
use std::sync::Arc;

pub(crate) async fn build_worktree_inventory(
    store: &Store,
    worktrees_home: &std::path::Path,
) -> Vec<WorktreeEntry> {
    use std::collections::{HashMap, HashSet};
    use std::path::{Path, PathBuf};

    let tasks = store
        .repos
        .tasks
        .list_tasks(
            None,
            crate::store::ArchiveFilter::IncludeAll,
            200,
            None,
            None,
        )
        .await
        .unwrap_or_default();

    let worktrees_root = worktrees_home.join("worktrees");
    let mut entries: Vec<WorktreeEntry> = Vec::new();
    let mut seen_paths: HashSet<PathBuf> = HashSet::new();
    let mut tasks_by_id: HashMap<String, TaskRecord> = HashMap::new();

    for task in &tasks {
        tasks_by_id.insert(task.id.clone(), task.clone());
        let expected_legacy = worktrees_root.join(&task.id);
        let wt_path = if let Some(p) = task.worktree_path.as_deref().filter(|s| !s.is_empty()) {
            Some(PathBuf::from(p))
        } else if Path::new(&task.effective_cwd) == expected_legacy
            || (task.workspace_mode == "worktree"
                && tokio::fs::try_exists(&expected_legacy)
                    .await
                    .unwrap_or(false))
        {
            Some(expected_legacy)
        } else {
            None
        };

        let Some(wt_path) = wt_path else {
            continue;
        };
        let canon_key = tokio::fs::canonicalize(&wt_path)
            .await
            .unwrap_or_else(|_| wt_path.clone());
        if !seen_paths.insert(canon_key) {
            continue;
        }
        let repo_root =
            if let Some(rr) = task.worktree_repo_root.as_deref().filter(|s| !s.is_empty()) {
                Some(PathBuf::from(rr))
            } else {
                crate::gitops::resolve_worktree_repo_root(&wt_path)
                    .await
                    .or_else(|| {
                        if !task.cwd.is_empty() {
                            Some(PathBuf::from(&task.cwd))
                        } else {
                            None
                        }
                    })
            };
        let insp = crate::gitops::inspect_worktree(repo_root.as_deref(), &wt_path).await;
        entries.push(WorktreeEntry {
            path: wt_path.to_string_lossy().into_owned(),
            repo_root: repo_root.map(|p| p.to_string_lossy().into_owned()),
            task_id: Some(task.id.clone()),
            task_title: Some(task.title.clone()),
            task_status: Some(task.status.clone()),
            orphan: false,
            exists: insp.exists,
            dirty_count: insp.dirty_count,
            untracked_count: insp.untracked_count,
            ahead_of_repo_head: insp.ahead_of_repo_head,
            clean: insp.clean,
            branch: insp.branch,
            detached: insp.detached,
        });
    }

    if let Ok(mut rd) = tokio::fs::read_dir(&worktrees_root).await {
        while let Ok(Some(ent)) = rd.next_entry().await {
            let p = ent.path();
            if !tokio::fs::metadata(&p)
                .await
                .map(|m| m.is_dir())
                .unwrap_or(false)
            {
                continue;
            }
            let canon_key = tokio::fs::canonicalize(&p)
                .await
                .unwrap_or_else(|_| p.clone());
            if !seen_paths.insert(canon_key) {
                continue;
            }
            let dir_name = ent.file_name().to_string_lossy().into_owned();
            let linked_task = tasks_by_id.get(&dir_name);
            let repo_root = linked_task
                .and_then(|t| t.worktree_repo_root.as_deref())
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .or(crate::gitops::resolve_worktree_repo_root(&p).await);
            let insp = crate::gitops::inspect_worktree(repo_root.as_deref(), &p).await;
            entries.push(WorktreeEntry {
                path: p.to_string_lossy().into_owned(),
                repo_root: repo_root.map(|r| r.to_string_lossy().into_owned()),
                task_id: linked_task.map(|t| t.id.clone()),
                task_title: linked_task.map(|t| t.title.clone()),
                task_status: linked_task.map(|t| t.status.clone()),
                orphan: linked_task.is_none(),
                exists: insp.exists,
                dirty_count: insp.dirty_count,
                untracked_count: insp.untracked_count,
                ahead_of_repo_head: insp.ahead_of_repo_head,
                clean: insp.clean,
                branch: insp.branch,
                detached: insp.detached,
            });
        }
    }

    entries.sort_by(|a, b| a.orphan.cmp(&b.orphan).then_with(|| a.path.cmp(&b.path)));
    entries
}

pub(crate) async fn build_resources(
    store: &Store,
    hub: &Arc<Hub>,
    config: &crate::ServerConfig,
) -> Value {
    // 资源面板只依赖 store/hub/config，避免经 AppState 过渡桥。
    let pool = store
        .repos
        .leases
        .list_pool_slots()
        .await
        .unwrap_or_default();
    let devices = hub
        .device_cache
        .get_or_refresh(|| async {
            let tools = crate::app_runtime::mobile_tool_bins(config);
            crate::workspace::discover_devices_with_tools(
                store,
                &tools,
                crate::workspace::DEVICE_PROBE_TIMEOUT_MS,
            )
            .await
        })
        .await;
    let worktrees = build_worktree_inventory(store, std::path::Path::new(&config.home)).await;
    let leased_slots = pool.iter().filter(|s| s.state == "leased").count();
    let dirty_worktrees = worktrees.iter().filter(|w| !w.clean).count();
    let orphan_worktrees = worktrees.iter().filter(|w| w.orphan).count();
    json!({
        "poolSlots": pool,
        "devices": devices,
        "worktrees": worktrees,
        "summary": {
            "poolTotal": pool.len(),
            "poolLeased": leased_slots,
            "devicesTotal": devices.len(),
            "worktreesTotal": worktrees.len(),
            "worktreesDirty": dirty_worktrees,
            "worktreesOrphan": orphan_worktrees,
        }
    })
}
