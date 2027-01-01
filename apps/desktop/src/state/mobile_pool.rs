use super::*;

#[derive(Debug)]
pub(crate) enum ShotLoadError {
    Rpc(RpcError),
    Base64Decode,
    Io,
}

pub(crate) fn resolve_mobile_shot_blocking(
    path: &str,
    tr: Option<&Arc<dyn RpcTransport>>,
    cached: Option<std::path::PathBuf>,
    shots_dir: &std::path::Path,
) -> Result<std::path::PathBuf, ShotLoadError> {
    if let Some(cached_path) = cached
        && cached_path.exists()
    {
        return Ok(cached_path);
    }
    let tr = tr.ok_or_else(|| ShotLoadError::Rpc(RpcError::new("BRIDGE_UNAVAILABLE", "未连接")))?;
    let v = tr
        .call(
            "mobile.artifact",
            json!({"path": path}),
            Duration::from_secs(20),
        )
        .map_err(ShotLoadError::Rpc)?;
    let b64 = v.get("base64").and_then(Value::as_str).unwrap_or("");
    let bytes = STANDARD
        .decode(b64)
        .map_err(|_| ShotLoadError::Base64Decode)?;
    let h = Sha256::digest(&bytes);
    let hash_hex = hex::encode(&h[..8]);
    std::fs::create_dir_all(shots_dir).map_err(|_| ShotLoadError::Io)?;
    let file = shots_dir.join(format!("shot-{hash_hex}.png"));
    if !file.exists() {
        static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
        let tmp_id = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_file = shots_dir.join(format!(
            ".shot-{hash_hex}-{}-{tmp_id}.tmp",
            std::process::id()
        ));
        std::fs::write(&tmp_file, &bytes).map_err(|_| ShotLoadError::Io)?;
        if std::fs::rename(&tmp_file, &file).is_err() {
            let _ = std::fs::remove_file(&tmp_file);
            if !file.exists() {
                return Err(ShotLoadError::Io);
            }
        }
    }
    Ok(file)
}

impl Store {
    pub fn refresh_resources(&self) {
        let cur = self.resources.get();
        if cur.pool_slots.is_empty()
            && cur.worktrees.is_empty()
            && !self.resources_state.get().is_loading()
        {
            self.resources_state.set(LoadState::Loading);
        }
        self.rpc_silent::<Resources, _>(
            "workstation.resources",
            json!({}),
            15,
            |st, res| match res {
                Ok(r) => {
                    let is_empty =
                        r.pool_slots.is_empty() && r.devices.is_empty() && r.worktrees.is_empty();
                    st.resources.set(r);
                    st.resources_state.set(if is_empty {
                        LoadState::Empty
                    } else {
                        LoadState::Ready(())
                    });
                }
                Err(e) => {
                    st.resources_state.set(LoadState::Error(e.to_string()));
                }
            },
        );
    }

    pub fn open_path_in_finder(&self, path: &str) {
        let target = path.trim().to_string();
        if target.is_empty() {
            self.set_notice("工作区路径为空，无法打开", "warn");
            return;
        }
        let target_clone = target.clone();
        std::thread::spawn(move || {
            #[cfg(target_os = "macos")]
            let _ = std::process::Command::new("open")
                .arg(&target_clone)
                .spawn();
            #[cfg(not(target_os = "macos"))]
            let _ = std::process::Command::new("xdg-open")
                .arg(&target_clone)
                .spawn();
        });
        self.set_notice(format!("已在 Finder 打开：{target}"), "info");
    }

    pub fn remove_worktree(&self, path: &str, task_id: Option<&str>, force: bool) {
        let mut params = json!({ "force": force });
        if let Some(tid) = task_id.filter(|s| !s.trim().is_empty()) {
            params["taskId"] = json!(tid);
        } else if !path.trim().is_empty() {
            params["path"] = json!(path.trim());
        } else {
            self.set_notice("缺少 Worktree 路径或任务 ID", "warn");
            return;
        }
        self.rpc_silent::<Value, _>("worktree.remove", params, 30, move |st, res| match res {
            Ok(_) => {
                st.set_notice(
                    if force {
                        "已强制移除 Worktree 并清理 Git 元数据"
                    } else {
                        "已移除干净 Worktree 并清理 Git 元数据"
                    },
                    "ok",
                );
                st.refresh_resources();
                st.refresh_overview();
                st.refresh_ledger();
            }
            Err(e) => {
                let msg = e.to_string();
                if msg.contains("WORKTREE_DIRTY") {
                    st.set_notice(
                        "Worktree 存在未提交或未合并改动，请先提交/清理或点击「强制移除」",
                        "warn",
                    );
                } else {
                    st.set_notice(format!("移除 Worktree 失败: {msg}"), "bad");
                }
            }
        });
    }

    pub fn prune_worktrees(&self) {
        self.rpc_do::<Value, _>("worktree.prune", json!({}), 30, |st, res| {
            let repos = res
                .get("prunedRepos")
                .and_then(Value::as_array)
                .map(|a| a.len())
                .unwrap_or(0);
            st.set_notice(
                format!("已执行 git worktree prune（涉及 {repos} 个仓库）"),
                "ok",
            );
            st.refresh_resources();
            st.refresh_overview();
            st.refresh_ledger();
        });
    }

    pub fn import_pool(&self) {
        let p = self.pool_path.get().trim().to_string();
        if p.is_empty() {
            self.set_notice(crate::ui_copy::POOL_IMPORT_EMPTY_NOTICE, "warn");
            return;
        }
        self.rpc_do::<Value, _>("pool.import", json!({"paths": [p]}), 20, |st, _| {
            st.pool_path.set(String::new());
            st.set_notice("已导入目录池槽位", "ok");
            st.refresh_resources();
        });
    }

    pub fn load_mobile_devices(&self) {
        let pf = self.mobile_platform_filter.get();
        let p = if pf == "all" || pf.is_empty() {
            json!({})
        } else {
            json!({"platform": pf})
        };
        self.rpc_silent::<MobileDevicesResponse, _>("mobile.devices", p, 20, |st, res| {
            if let Ok(r) = res {
                st.mobile_devices.set(r.devices);
            }
        });
    }

    pub fn set_mobile_platform_filter(&self, pf: &str) {
        self.mobile_platform_filter.set(pf.to_string());
        self.load_mobile_devices();
    }

    pub fn boot_mobile(&self, key: &str) {
        let k = key.to_string();
        self.rpc_do::<Value, _>("mobile.boot", json!({"deviceKey": k}), 60, |st, _| {
            st.set_notice("模拟器已启动（无头模式，不弹 Simulator 窗口）", "ok");
            st.load_mobile_devices();
        });
    }

    pub fn shutdown_mobile(&self, key: &str) {
        let k = key.to_string();
        self.rpc_do::<Value, _>("mobile.shutdown", json!({"deviceKey": k}), 60, |st, _| {
            st.set_notice("模拟器已关闭", "ok");
            st.load_mobile_devices();
        });
    }

    pub fn load_mobile_runs_task(&self) {
        let tid = self.selected_id.get();
        if tid.is_empty() {
            return;
        }
        if self.mobile_runs.get().is_empty() {
            self.mobile_runs_state.set(LoadState::Loading);
        }
        let tid_check = tid.clone();
        self.rpc_silent::<MobileRunsResponse, _>(
            "mobile.runs",
            json!({"taskId": tid, "limit": 20}),
            15,
            move |st, res| {
                if st.selected_id.get() != tid_check {
                    return;
                }
                match res {
                    Ok(r) => {
                        let is_empty = r.runs.is_empty();
                        st.mobile_runs.set(r.runs.clone());
                        st.pick_first_screenshot(&r.runs);
                        st.mobile_runs_state.set(if is_empty {
                            LoadState::Empty
                        } else {
                            LoadState::Ready(())
                        });
                    }
                    Err(e) => {
                        st.mobile_runs_state.set(LoadState::Error(e.to_string()));
                    }
                }
            },
        );
    }

    pub fn load_recent_mobile_runs(&self) {
        self.rpc_silent::<MobileRunsResponse, _>(
            "mobile.runs",
            json!({"limit": 30}),
            15,
            |st, res| {
                if let Ok(r) = res {
                    st.mobile_all_runs.set(r.runs);
                }
            },
        );
    }

    pub(super) fn pick_first_screenshot(&self, runs: &[MobileRun]) {
        for (run_idx, r) in runs.iter().enumerate() {
            if let Some(path) = r.screenshots.first() {
                if self.mobile_shot_uri.get().is_empty() {
                    self.mobile_sel_run.set(run_idx);
                    self.mobile_sel_from_all.set(false);
                    self.select_mobile_shot_at(0, path);
                }
                return;
            }
        }
    }

    pub fn select_mobile_run(&self, idx: usize, from_all: bool) {
        let runs = if from_all {
            self.mobile_all_runs.get()
        } else {
            self.mobile_runs.get()
        };
        if let Some(r) = runs.get(idx) {
            self.mobile_sel_run.set(idx);
            self.mobile_sel_from_all.set(from_all);
            if let Some(path) = r.screenshots.first() {
                self.select_mobile_shot_at(0, path);
            } else {
                self.infra.shot_req_seq.fetch_add(1, Ordering::SeqCst);
                self.mobile_sel_shot.set(0);
                self.mobile_shot_uri.set(String::new());
            }
        }
    }

    pub fn select_mobile_shot_at(&self, shot_idx: usize, path: &str) {
        self.mobile_sel_shot.set(shot_idx);
        self.select_mobile_shot(path);
    }

    pub fn select_mobile_shot(&self, path: &str) {
        const MAX_SHOT_CACHE_ENTRIES: usize = 128;
        let p = path.to_string();
        let my_seq = self.infra.shot_req_seq.fetch_add(1, Ordering::SeqCst) + 1;
        *self.infra.last_shot_req.lock().unwrap() = p.clone();
        let cached = self.infra.shot_path_cache.lock().unwrap().get(&p).cloned();
        let tr = self.transport();
        let st = self.clone();
        let p_cache = p.clone();
        rpc_spawn(async move {
            let join = blocking(move || {
                let dir = std::env::temp_dir().join("workstation-nsh-shots");
                resolve_mobile_shot_blocking(&p, tr.as_ref(), cached, &dir)
            })
            .await;
            if st.infra.shot_req_seq.load(Ordering::SeqCst) != my_seq {
                return;
            }
            match join {
                Ok(Ok(file)) => {
                    {
                        let mut cache = st.infra.shot_path_cache.lock().unwrap();
                        if cache.len() >= MAX_SHOT_CACHE_ENTRIES
                            && !cache.contains_key(&p_cache)
                            && let Some(evict_key) = cache.keys().next().cloned()
                        {
                            cache.remove(&evict_key);
                        }
                        cache.insert(p_cache, file.clone());
                    }
                    st.mobile_shot_uri
                        .set(format!("file://{}", file.to_string_lossy()));
                }
                Ok(Err(ShotLoadError::Base64Decode)) => {
                    st.set_notice("截图 base64 解码失败", "bad");
                }
                Ok(Err(ShotLoadError::Rpc(e))) => {
                    st.set_notice(format!("加载截图失败: {e}"), "bad");
                }
                Ok(Err(ShotLoadError::Io)) => {}
                Err(e) => {
                    st.set_notice(
                        format!(
                            "加载截图失败: {}",
                            RpcError::new("JOIN_ERROR", e.to_string())
                        ),
                        "bad",
                    );
                }
            }
        });
    }

    pub fn run_mobile_for_task(&self) {
        if self.mobile_busy.get() {
            return;
        }
        let tid = self.selected_id.get();
        if tid.is_empty() {
            self.set_notice("请先选择任务", "warn");
            return;
        }
        let pf = self.mobile_platform_filter.get();
        let plat = if pf == "android" { "android" } else { "ios" };
        let p = json!({
            "taskId": tid,
            "background": true,
            "spec": {
                "platform": plat,
                "skipBuild": false,
                "steps": [{"action": "screenshot", "label": "launched_screen"}]
            }
        });
        self.mobile_busy.set(true);
        self.rpc_silent::<Value, _>("mobile.verify", p, 35, |st, res| {
            st.mobile_busy.set(false);
            match res {
                Ok(_) => {
                    st.set_notice("已在后台启动移动构建、安装、启动与截图流程", "ok");
                    st.schedule_mobile_refresh();
                }
                Err(e) => st.set_notice(format!("操作失败: {e}"), "bad"),
            }
        });
    }

    pub(super) fn schedule_mobile_refresh(&self) {
        let st = self.clone();
        rpc_spawn(async move {
            for _ in 0..4 {
                timer(Duration::from_secs(4)).await;
                st.load_mobile_runs_task();
                st.load_recent_mobile_runs();
            }
        });
    }
}
