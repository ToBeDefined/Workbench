use crate::gitops;
use crate::store::Store;
use crate::types::*;
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub struct PreparedWorkspace {
    pub effective_cwd: String,
    pub workspace_mode: String,
    pub pool_slot_id: Option<String>,
    pub worktree_repo_root: Option<String>,
    pub worktree_path: Option<String>,
    pub writer_scope: String,
    pub lease_holder: String,
    pub family_shared: bool,
}

pub fn is_git_repo_sync(path: &Path) -> bool {
    gitops::is_git_repo(path)
}

pub fn is_inside_server_home(canon_path: &Path, server_home: &Path) -> bool {
    let canon_home =
        std::fs::canonicalize(server_home).unwrap_or_else(|_| server_home.to_path_buf());
    canon_path.starts_with(&canon_home)
}

pub async fn resolve_allowed_workspace_root(
    state: &crate::AppState,
    auth: &crate::server::ConnAuth,
    requested_cwd: &str,
) -> RpcResult<PathBuf> {
    let trimmed = requested_cwd.trim();
    if trimmed.is_empty() {
        return Err(RpcError::invalid("cwd required"));
    }
    let canon_cwd = match std::fs::canonicalize(trimmed) {
        Ok(p) => p,
        Err(e) => {
            if auth.full {
                return Err(RpcError::not_found(format!("工程目录不存在: {}", e)));
            }
            return Err(RpcError::forbidden("workspace root is not allowed")
                .with_reason("workspace_root_forbidden"));
        }
    };

    if is_inside_server_home(&canon_cwd, &state.config.home) {
        return Err(
            RpcError::forbidden("access to server home directory is forbidden")
                .with_reason("server_home_forbidden"),
        );
    }
    if crate::drivers::has_sensitive_dir_component(&canon_cwd) {
        return Err(
            RpcError::forbidden("access to sensitive or .git directory is forbidden")
                .with_reason("sensitive_path_forbidden"),
        );
    }

    if auth.full {
        return Ok(canon_cwd);
    }

    let mut allowed_roots: Vec<PathBuf> = Vec::new();
    for raw in state.store.list_registered_workspace_roots().await {
        if let Ok(canon_root) = std::fs::canonicalize(&raw)
            && !is_inside_server_home(&canon_root, &state.config.home)
            && !crate::drivers::has_sensitive_dir_component(&canon_root)
        {
            allowed_roots.push(canon_root);
        }
    }
    for cfg_root in &state.config.allowed_workspace_roots {
        if let Ok(canon_root) = std::fs::canonicalize(cfg_root)
            && !is_inside_server_home(&canon_root, &state.config.home)
            && !crate::drivers::has_sensitive_dir_component(&canon_root)
        {
            allowed_roots.push(canon_root);
        }
    }

    if allowed_roots.iter().any(|root| canon_cwd.starts_with(root)) {
        Ok(canon_cwd)
    } else {
        Err(
            RpcError::forbidden("cwd is outside registered workspace roots")
                .with_reason("workspace_root_forbidden"),
        )
    }
}

pub async fn prepare_workspace(
    store: &Store,
    task: &TaskRecord,
    home: &Path,
) -> RpcResult<PreparedWorkspace> {
    let iso = task.isolation_mode.as_str();
    let cwd = PathBuf::from(&task.cwd);
    let resolved_mode = match iso {
        "worktree" | "pool" | "in-place" => iso.to_string(),
        _ => {
            // auto: single git repo with no nested .git subdirs -> worktree; explicit pool preferred if pool preferred or multi-repo.
            if is_git_repo_sync(&cwd) && !has_nested_git(&cwd) {
                "worktree".to_string()
            } else {
                let slots = store.list_pool_slots().await;
                let has_idle = slots.iter().any(|s| s.state == "idle");
                if has_idle {
                    "pool".to_string()
                } else {
                    "in-place".to_string()
                }
            }
        }
    };

    match resolved_mode.as_str() {
        "pool" => {
            // Global lock order: pool slot (implies its slot writer lease atomically in DB) -> later device leases.
            let slot = store
                .acquire_pool_slot(&task.id, task.pool_slot_id.clone(), 30 * 60_000)
                .await?;
            Ok(PreparedWorkspace {
                effective_cwd: slot.root_path.clone(),
                workspace_mode: "pool".into(),
                pool_slot_id: Some(slot.id.clone()),
                worktree_repo_root: None,
                worktree_path: None,
                writer_scope: format!("slot:{}", slot.id),
                lease_holder: task.id.clone(),
                family_shared: false,
            })
        }
        "worktree" => {
            // Acquire canonical repo lease scope for metadata then create isolated worktree path and release repo lock?
            // Worktrees have separate directories; mutual exclusion is by worktree path, branch/checkout isolation via git.
            let repo_root_out =
                gitops::run_git(&cwd, &["rev-parse", "--show-toplevel"], 10_000).await;
            let repo_root = repo_root_out.1.trim().to_string();
            let repo_root_path = if repo_root.is_empty() {
                cwd.clone()
            } else {
                PathBuf::from(&repo_root)
            };
            let wt_dir = home.join("worktrees").join(&task.id);
            if wt_dir.exists() {
                return Ok(PreparedWorkspace {
                    effective_cwd: wt_dir.to_string_lossy().into_owned(),
                    workspace_mode: "worktree".into(),
                    pool_slot_id: None,
                    worktree_repo_root: Some(repo_root_path.to_string_lossy().into_owned()),
                    worktree_path: Some(wt_dir.to_string_lossy().into_owned()),
                    writer_scope: format!("wt:{}", task.id),
                    lease_holder: task.id.clone(),
                    family_shared: false,
                });
            }
            let t = gitops::create_worktree(&repo_root_path, &wt_dir).await?;
            Ok(PreparedWorkspace {
                effective_cwd: t.clone(),
                workspace_mode: "worktree".into(),
                pool_slot_id: None,
                worktree_repo_root: Some(repo_root_path.to_string_lossy().into_owned()),
                worktree_path: Some(t.clone()),
                writer_scope: format!("wt:{}", task.id),
                lease_holder: task.id.clone(),
                family_shared: false,
            })
        }
        _ => {
            let canon = std::fs::canonicalize(&cwd).unwrap_or(cwd);
            let scope = format!("repo:{}", canon.to_string_lossy());
            let holder = task
                .parent_task_id
                .clone()
                .unwrap_or_else(|| task.id.clone());
            store
                .acquire_writer_lease(&scope, &holder, 30 * 60_000)
                .await?;
            Ok(PreparedWorkspace {
                effective_cwd: canon.to_string_lossy().into_owned(),
                workspace_mode: "in-place".into(),
                pool_slot_id: None,
                worktree_repo_root: None,
                worktree_path: None,
                writer_scope: scope,
                lease_holder: holder,
                family_shared: task.parent_task_id.is_some(),
            })
        }
    }
}

fn has_nested_git(cwd: &Path) -> bool {
    if cwd.join(".gitmodules").exists() {
        return true;
    }
    if let Ok(rd) = std::fs::read_dir(cwd) {
        let mut count_git = 0;
        for e in rd.flatten().take(80) {
            let p = e.path();
            if p.join(".git").exists() {
                count_git += 1;
                if count_git >= 2 {
                    return true;
                }
            }
        }
    }
    false
}

pub async fn release_workspace(
    store: &Store,
    ws: &PreparedWorkspace,
    _task_id: &str,
    _success: bool,
) {
    match ws.workspace_mode.as_str() {
        "pool" => {
            if let Some(sid) = &ws.pool_slot_id {
                let _ = store.release_pool_slot(sid, &ws.lease_holder, false).await;
            }
        }
        "in-place" => {
            if !ws.family_shared {
                let _ = store
                    .release_writer_lease(&ws.writer_scope, &ws.lease_holder)
                    .await;
            }
        }
        "worktree" => {
            let _ = store
                .release_writer_lease(&ws.writer_scope, &ws.lease_holder)
                .await;
        }
        _ => {}
    }
}

pub async fn renew_workspace_lease(store: &Store, ws: &PreparedWorkspace, task_id: &str) {
    let exp = now_ms() + 30 * 60_000;
    let scope = ws.writer_scope.clone();
    let holder = ws.lease_holder.clone();
    let tid = task_id.to_string();
    let sid = ws.pool_slot_id.clone();
    let _ = store
        .db
        .run(move |conn| -> anyhow::Result<()> {
            conn.execute(
                "UPDATE writer_leases SET expires_at=?1 WHERE scope=?2 AND holder_task_id=?3",
                rusqlite::params![exp, scope, holder],
            )?;
            conn.execute(
                "UPDATE writer_leases SET expires_at=?1 WHERE scope=?2 AND holder_task_id=?3",
                rusqlite::params![exp, scope, tid],
            )?;
            if let Some(s) = sid {
                conn.execute(
                    "UPDATE pool_slots SET lease_expires_at=? WHERE id=? AND holder_task_id=?",
                    rusqlite::params![exp, s, holder],
                )?;
            }
            Ok(())
        })
        .await;
}

pub async fn discover_devices(store: &Store) -> Vec<DeviceLease> {
    let mut devices = Vec::new();
    // iOS simulators via simctl
    let sim = crate::verify::run_shell_capture(
        "xcrun simctl list devices available -j 2>/dev/null || true",
        Path::new("/tmp"),
        15_000,
    )
    .await;
    if !sim.stdout.trim().is_empty()
        && let Ok(v) = serde_json::from_str::<Value>(&sim.stdout)
        && let Some(map) = v.get("devices").and_then(Value::as_object)
    {
        for (runtime, list) in map {
            if !runtime.contains("iOS") {
                continue;
            }
            if let Some(arr) = list.as_array() {
                for d in arr {
                    let is_avail = d
                        .get("isAvailable")
                        .and_then(Value::as_bool)
                        .unwrap_or(true);
                    if !is_avail {
                        continue;
                    }
                    if let Some(udid) = d.get("udid").and_then(Value::as_str) {
                        devices.push(DeviceLease {
                            device_id: udid.to_string(),
                            platform: "ios".into(),
                            name: d
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or("iOS Simulator")
                                .to_string(),
                            state: "idle".into(),
                            holder_task_id: None,
                            lease_expires_at: None,
                        });
                    }
                }
            }
        }
    }
    // Android via adb
    let adb = crate::verify::run_shell_capture(
        "adb devices 2>/dev/null || true",
        Path::new("/tmp"),
        10_000,
    )
    .await;
    for line in adb.stdout.lines().skip(1) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 2 && parts[1] == "device" {
            devices.push(DeviceLease {
                device_id: format!("adb:{}", parts[0]),
                platform: "android".into(),
                name: format!("Android ({})", parts[0]),
                state: "idle".into(),
                holder_task_id: None,
                lease_expires_at: None,
            });
        }
    }
    if devices.is_empty() {
        return store.list_devices().await;
    }
    store.upsert_devices(devices).await.unwrap_or_default()
}
