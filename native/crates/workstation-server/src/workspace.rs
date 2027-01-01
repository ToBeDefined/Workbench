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

pub async fn is_git_repo(path: &Path) -> bool {
    gitops::is_git_repo(path).await
}

pub fn is_inside_server_home(canon_path: &Path, server_home: &Path) -> bool {
    let canon_home =
        std::fs::canonicalize(server_home).unwrap_or_else(|_| server_home.to_path_buf());
    canon_path.starts_with(&canon_home)
}

fn is_disallowed_workspace_root(
    canon_root: &Path,
    canon_home: &Path,
    canon_user_home: Option<&Path>,
) -> bool {
    if canon_root.parent().is_none() {
        return true;
    }
    if canon_root.starts_with(canon_home) {
        return true;
    }
    if canon_user_home.is_some_and(|uh| uh.starts_with(canon_root)) {
        return true;
    }
    crate::drivers::has_sensitive_dir_component(canon_root)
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
    let canon_cwd = match tokio::fs::canonicalize(trimmed).await {
        Ok(p) => p,
        Err(e) => {
            if auth.full {
                return Err(RpcError::not_found(format!("工程目录不存在: {}", e)));
            }
            return Err(RpcError::forbidden("workspace root is not allowed")
                .with_reason("workspace_root_forbidden"));
        }
    };

    let canon_home = tokio::fs::canonicalize(&state.config.home)
        .await
        .unwrap_or_else(|_| state.config.home.clone());
    if canon_cwd.starts_with(&canon_home) {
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

    let canon_user_home = match std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        Some(h) => tokio::fs::canonicalize(PathBuf::from(h)).await.ok(),
        None => None,
    };

    let mut allowed_roots: Vec<PathBuf> = Vec::new();
    for raw in state.store.list_registered_workspace_roots().await {
        if let Ok(canon_root) = tokio::fs::canonicalize(&raw).await
            && !is_disallowed_workspace_root(&canon_root, &canon_home, canon_user_home.as_deref())
        {
            allowed_roots.push(canon_root);
        }
    }
    for cfg_root in &state.config.allowed_workspace_roots {
        if let Ok(canon_root) = tokio::fs::canonicalize(cfg_root).await
            && !is_disallowed_workspace_root(&canon_root, &canon_home, canon_user_home.as_deref())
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
            if gitops::is_git_repo(&cwd).await && !has_nested_git_async(&cwd).await {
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
            if tokio::fs::try_exists(&wt_dir).await.unwrap_or(false) {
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
            let canon = tokio::fs::canonicalize(&cwd).await.unwrap_or(cwd);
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

async fn has_nested_git_async(cwd: &Path) -> bool {
    let cwd_owned = cwd.to_path_buf();
    tokio::task::spawn_blocking(move || has_nested_git(&cwd_owned))
        .await
        .unwrap_or(false)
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

/// Bounded timeout for device discovery probes (`xcrun simctl`, `adb`) used by
/// `workstation.resources` / `device.list`. Kept well below the 10s desktop
/// `--self-test` RPC timeout so cold simulator daemons degrade gracefully
/// instead of timing out the RPC.
pub const DEVICE_PROBE_TIMEOUT_MS: u64 = 3_000;

fn parse_ios_simulators(stdout: &str) -> Vec<DeviceLease> {
    let mut devices = Vec::new();
    if stdout.trim().is_empty() {
        return devices;
    }
    if let Ok(v) = serde_json::from_str::<Value>(stdout)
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
    devices
}

fn parse_adb_devices(stdout: &str) -> Vec<DeviceLease> {
    let mut devices = Vec::new();
    for line in stdout.lines().skip(1) {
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
    devices
}

pub async fn discover_devices_with_tools(
    store: &Store,
    tools: &workstation_application::MobileToolBins,
    timeout_ms: u64,
) -> Vec<DeviceLease> {
    let xcrun_bin = crate::app_runtime::mobile_resolve_xcrun_bin(tools);
    let adb_bin = crate::app_runtime::mobile_resolve_adb_bin(tools);
    let sim_args: Vec<String> = ["simctl", "list", "devices", "available", "-j"]
        .into_iter()
        .map(String::from)
        .collect();
    let adb_args = vec!["devices".to_string()];

    let (
        (sim_code, sim_out, _sim_err, sim_timed_out),
        (adb_code, adb_out, _adb_err, adb_timed_out),
    ) = tokio::join!(
        crate::app_runtime::mobile_run_tool(&xcrun_bin, &sim_args, timeout_ms),
        crate::app_runtime::mobile_run_tool(&adb_bin, &adb_args, timeout_ms),
    );

    let mut devices = Vec::new();
    if sim_timed_out {
        eprintln!(
            "workstation: iOS simulator probe ({xcrun_bin} simctl) timed out after {timeout_ms}ms; degrading gracefully"
        );
    } else if sim_code == 0 {
        devices.extend(parse_ios_simulators(&sim_out));
    }

    if adb_timed_out {
        eprintln!(
            "workstation: Android device probe ({adb_bin} devices) timed out after {timeout_ms}ms; degrading gracefully"
        );
    } else if adb_code == 0 {
        devices.extend(parse_adb_devices(&adb_out));
    }

    if devices.is_empty() {
        return store.list_devices().await;
    }
    store.upsert_devices(devices).await.unwrap_or_default()
}

pub async fn discover_devices(store: &Store) -> Vec<DeviceLease> {
    let tools = workstation_application::MobileToolBins::default();
    discover_devices_with_tools(store, &tools, DEVICE_PROBE_TIMEOUT_MS).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use crate::hub::Hub;
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use workstation_application::MobileToolBins;

    #[cfg(unix)]
    fn write_exec_script(path: &Path, content: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, content).unwrap();
        let mut perms = std::fs::metadata(path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(path, perms).unwrap();
    }

    async fn test_store(dir: &Path) -> Store {
        let db = Db::open(&dir.join("test.db")).await.unwrap();
        Store::new(db, Arc::new(Hub::new()))
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn discover_devices_times_out_concurrently_and_kills_child_process_group() {
        let dir = tempfile::tempdir().unwrap();
        let store = test_store(dir.path()).await;
        let child_pid_file = dir.path().join("child.pid");

        // Fake xcrun that spawns a grandchild (`sleep 60`, simulating `simctl`),
        // records its PID, and hangs forever.
        let fake_xcrun = dir.path().join("fake-xcrun");
        write_exec_script(
            &fake_xcrun,
            &format!(
                "#!/bin/sh\nsleep 60 &\necho $! > \"{}\"\nwait\n",
                child_pid_file.display()
            ),
        );

        // Fake adb that also hangs forever.
        let fake_adb = dir.path().join("fake-adb");
        write_exec_script(&fake_adb, "#!/bin/sh\nsleep 60\n");

        let tools = MobileToolBins {
            baguette: None,
            xcrun: Some(fake_xcrun.to_string_lossy().into_owned()),
            adb: Some(fake_adb.to_string_lossy().into_owned()),
            emulator: None,
        };

        let started = Instant::now();
        let devices = discover_devices_with_tools(&store, &tools, 300).await;
        let elapsed = started.elapsed();

        assert!(
            devices.is_empty(),
            "timed out probes should degrade cleanly"
        );
        assert!(
            elapsed < Duration::from_secs(2),
            "probes should run concurrently with bounded timeout, took {elapsed:?}"
        );

        // Verify the grandchild process in xcrun's process group was killed and not orphaned.
        if let Ok(pid_txt) = std::fs::read_to_string(&child_pid_file)
            && let Ok(pid) = pid_txt.trim().parse::<i32>()
            && pid > 0
        {
            // Give the kernel a brief moment to finalize SIGKILL delivery.
            let mut alive = true;
            for _ in 0..20 {
                let rc = unsafe { libc::kill(pid, 0) };
                if rc != 0 {
                    alive = false;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            assert!(
                !alive,
                "grandchild process {pid} should have been killed with process group on timeout"
            );
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn discover_devices_degrades_gracefully_when_one_probe_times_out() {
        let dir = tempfile::tempdir().unwrap();
        let store = test_store(dir.path()).await;

        let fake_xcrun = dir.path().join("fake-xcrun");
        write_exec_script(&fake_xcrun, "#!/bin/sh\nsleep 60\n");

        let fake_adb = dir.path().join("fake-adb");
        write_exec_script(
            &fake_adb,
            "#!/bin/sh\nprintf 'List of devices attached\\nemulator-5554\\tdevice\\n'\n",
        );

        let tools = MobileToolBins {
            baguette: None,
            xcrun: Some(fake_xcrun.to_string_lossy().into_owned()),
            adb: Some(fake_adb.to_string_lossy().into_owned()),
            emulator: None,
        };

        let devices = discover_devices_with_tools(&store, &tools, 1_500).await;
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].device_id, "adb:emulator-5554");
        assert_eq!(devices[0].platform, "android");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn discover_devices_parses_ios_and_android_devices() {
        let dir = tempfile::tempdir().unwrap();
        let store = test_store(dir.path()).await;

        let fake_xcrun = dir.path().join("fake-xcrun");
        write_exec_script(
            &fake_xcrun,
            r#"#!/bin/sh
cat <<'JSON'
{
  "devices": {
    "com.apple.CoreSimulator.SimRuntime.iOS-18-0": [
      { "udid": "UDID-1", "name": "iPhone 16", "isAvailable": true },
      { "udid": "UDID-2", "name": "iPhone Old", "isAvailable": false }
    ],
    "com.apple.CoreSimulator.SimRuntime.watchOS-11-0": [
      { "udid": "WATCH-1", "name": "Apple Watch", "isAvailable": true }
    ]
  }
}
JSON
"#,
        );

        let fake_adb = dir.path().join("fake-adb");
        write_exec_script(
            &fake_adb,
            "#!/bin/sh\nprintf 'List of devices attached\\npixel-9\\tdevice\\noffline-1\\toffline\\n'\n",
        );

        let tools = MobileToolBins {
            baguette: None,
            xcrun: Some(fake_xcrun.to_string_lossy().into_owned()),
            adb: Some(fake_adb.to_string_lossy().into_owned()),
            emulator: None,
        };

        let devices = discover_devices_with_tools(&store, &tools, 2_000).await;
        assert_eq!(devices.len(), 2);
        assert!(
            devices
                .iter()
                .any(|d| d.device_id == "UDID-1" && d.platform == "ios")
        );
        assert!(
            devices
                .iter()
                .any(|d| d.device_id == "adb:pixel-9" && d.platform == "android")
        );
    }

    #[test]
    fn disallowed_workspace_root_rejects_fs_root_home_and_server_home() {
        let dir = tempfile::tempdir().unwrap();
        let server_home = dir.path().join("server_home");
        let user_home = dir.path().join("user_home");
        let project = user_home.join("projects/app");
        std::fs::create_dir_all(&server_home).unwrap();
        std::fs::create_dir_all(&project).unwrap();

        let canon_server_home = std::fs::canonicalize(&server_home).unwrap();
        let canon_user_home = std::fs::canonicalize(&user_home).unwrap();
        let canon_project = std::fs::canonicalize(&project).unwrap();

        assert!(is_disallowed_workspace_root(
            Path::new("/"),
            &canon_server_home,
            Some(&canon_user_home)
        ));
        assert!(is_disallowed_workspace_root(
            &canon_user_home,
            &canon_server_home,
            Some(&canon_user_home)
        ));
        assert!(is_disallowed_workspace_root(
            &canon_server_home,
            &canon_server_home,
            Some(&canon_user_home)
        ));
        assert!(!is_disallowed_workspace_root(
            &canon_project,
            &canon_server_home,
            Some(&canon_user_home)
        ));
    }
}
