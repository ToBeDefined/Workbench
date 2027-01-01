use super::*;

impl Store {
    pub fn refresh_resources(&self) {
        if self.resources.get().pool_slots.is_empty() && !self.resources_state.get().is_loading() {
            self.resources_state.set(LoadState::Loading);
        }
        self.rpc_silent::<Resources, _>(
            "workstation.resources",
            json!({}),
            15,
            |st, res| match res {
                Ok(r) => {
                    let is_empty = r.pool_slots.is_empty() && r.devices.is_empty();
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
        if self.mobile_devices.get_untracked().is_empty()
            && !self.mobile_devices_state.get_untracked().is_loading()
        {
            self.mobile_devices_state.set(LoadState::Loading);
        }
        let pf = self.mobile_platform_filter.get();
        let p = if pf == "all" || pf.is_empty() {
            json!({})
        } else {
            json!({"platform": pf})
        };
        self.rpc_silent::<MobileDevicesResponse, _>("mobile.devices", p, 20, |st, res| match res {
            Ok(r) => {
                let is_empty = r.devices.is_empty();
                st.mobile_devices.set(r.devices);
                st.mobile_devices_state.set(if is_empty {
                    LoadState::Empty
                } else {
                    LoadState::Ready(())
                });
            }
            Err(e) => {
                let msg = e.to_string();
                if !st.mobile_devices.get_untracked().is_empty() {
                    st.set_notice(format!("刷新移动设备失败：{msg}"), "warn");
                }
                st.mobile_devices_state.set(LoadState::Error(msg));
            }
        });
    }

    pub fn set_mobile_platform_filter(&self, pf: &str) {
        self.mobile_platform_filter.set(pf.to_string());
        self.load_mobile_devices();
    }

    pub fn mobile_device_busy_action(&self, key: &str) -> Option<&'static str> {
        if key.is_empty() {
            return None;
        }
        self.mobile_device_busy.get().get(key).copied()
    }

    pub(crate) fn try_begin_mobile_device_action(&self, key: &str, action: &'static str) -> bool {
        if key.trim().is_empty() || self.mobile_device_busy.get_untracked().contains_key(key) {
            return false;
        }
        let mut acquired = false;
        self.mobile_device_busy.update(|map| {
            if !map.contains_key(key) {
                map.insert(key.to_string(), action);
                acquired = true;
            }
        });
        acquired
    }

    pub(crate) fn finish_mobile_device_action(&self, key: &str) {
        if key.trim().is_empty() {
            return;
        }
        self.mobile_device_busy.update(|map| {
            map.remove(key);
        });
    }

    pub fn boot_mobile(&self, key: &str) {
        if !self.try_begin_mobile_device_action(key, "boot") {
            return;
        }
        let k = key.to_string();
        let k_done = k.clone();
        self.rpc_silent::<Value, _>(
            "mobile.boot",
            json!({"deviceKey": k}),
            60,
            move |st, res| {
                st.finish_mobile_device_action(&k_done);
                match res {
                    Ok(_) => {
                        st.set_notice("模拟器已启动（无头模式，不弹 Simulator 窗口）", "ok");
                        st.load_mobile_devices();
                    }
                    Err(e) => st.set_notice(format!("启动模拟器失败: {e}"), "bad"),
                }
            },
        );
    }

    pub fn shutdown_mobile(&self, key: &str) {
        if !self.try_begin_mobile_device_action(key, "shutdown") {
            return;
        }
        let k = key.to_string();
        let k_done = k.clone();
        self.rpc_silent::<Value, _>(
            "mobile.shutdown",
            json!({"deviceKey": k}),
            60,
            move |st, res| {
                st.finish_mobile_device_action(&k_done);
                match res {
                    Ok(_) => {
                        st.set_notice("模拟器已关闭", "ok");
                        st.load_mobile_devices();
                    }
                    Err(e) => st.set_notice(format!("关闭模拟器失败: {e}"), "bad"),
                }
            },
        );
    }

    pub fn load_mobile_runs_task(&self) {
        let tid = self.selected_id.get();
        if tid.is_empty() {
            return;
        }
        if self.mobile_runs.get_untracked().is_empty()
            && !self.mobile_runs_state.get_untracked().is_loading()
        {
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
                        st.reconcile_mobile_selection(false, &r.runs);
                        st.mobile_runs_state.set(if is_empty {
                            LoadState::Empty
                        } else {
                            LoadState::Ready(())
                        });
                    }
                    Err(e) => {
                        let msg = e.to_string();
                        if !st.mobile_runs.get_untracked().is_empty() {
                            st.set_notice(format!("刷新验证记录失败：{msg}"), "warn");
                        }
                        st.mobile_runs_state.set(LoadState::Error(msg));
                    }
                }
            },
        );
    }

    pub fn load_recent_mobile_runs(&self) {
        if self.mobile_all_runs.get_untracked().is_empty()
            && !self.mobile_all_runs_state.get_untracked().is_loading()
        {
            self.mobile_all_runs_state.set(LoadState::Loading);
        }
        self.rpc_silent::<MobileRunsResponse, _>(
            "mobile.runs",
            json!({"limit": 30}),
            15,
            |st, res| match res {
                Ok(r) => {
                    let is_empty = r.runs.is_empty();
                    st.mobile_all_runs.set(r.runs.clone());
                    st.reconcile_mobile_selection(true, &r.runs);
                    st.mobile_all_runs_state.set(if is_empty {
                        LoadState::Empty
                    } else {
                        LoadState::Ready(())
                    });
                }
                Err(e) => {
                    let msg = e.to_string();
                    if !st.mobile_all_runs.get_untracked().is_empty() {
                        st.set_notice(format!("刷新验证记录失败：{msg}"), "warn");
                    }
                    st.mobile_all_runs_state.set(LoadState::Error(msg));
                }
            },
        );
    }

    pub(super) fn reconcile_mobile_selection(&self, from_all: bool, runs: &[MobileRun]) {
        let (sel_run_sig, sel_shot_sig, shot_uri_sig, req_lock) = if from_all {
            (
                self.mobile_all_sel_run,
                self.mobile_all_sel_shot,
                self.mobile_all_shot_uri,
                &self.infra.last_all_shot_req,
            )
        } else {
            (
                self.mobile_sel_run,
                self.mobile_sel_shot,
                self.mobile_shot_uri,
                &self.infra.last_shot_req,
            )
        };

        if runs.is_empty() {
            if sel_run_sig.get_untracked() != 0 {
                sel_run_sig.set(0);
            }
            if sel_shot_sig.get_untracked() != 0 {
                sel_shot_sig.set(0);
            }
            if !shot_uri_sig.get_untracked().is_empty() {
                shot_uri_sig.set(String::new());
            }
            req_lock.lock().unwrap().clear();
            return;
        }

        let cur_run = sel_run_sig.get_untracked();
        let cur_shot = sel_shot_sig.get_untracked();
        let cur_uri = shot_uri_sig.get_untracked();

        if let Some(r) = runs.get(cur_run)
            && let Some(path) = r.screenshots.get(cur_shot)
        {
            let last_req = req_lock.lock().unwrap().clone();
            if cur_uri.is_empty() || (!last_req.is_empty() && last_req != *path) {
                self.select_mobile_shot_at_scoped(from_all, cur_shot, path);
            }
            return;
        }

        for (run_idx, r) in runs.iter().enumerate() {
            if let Some(path) = r.screenshots.first() {
                if sel_run_sig.get_untracked() != run_idx {
                    sel_run_sig.set(run_idx);
                }
                self.select_mobile_shot_at_scoped(from_all, 0, path);
                return;
            }
        }

        let clamped_run = cur_run.min(runs.len().saturating_sub(1));
        if sel_run_sig.get_untracked() != clamped_run {
            sel_run_sig.set(clamped_run);
        }
        if sel_shot_sig.get_untracked() != 0 {
            sel_shot_sig.set(0);
        }
        if !cur_uri.is_empty() {
            shot_uri_sig.set(String::new());
        }
        req_lock.lock().unwrap().clear();
    }

    pub fn select_mobile_run(&self, idx: usize, from_all: bool) {
        let runs = if from_all {
            self.mobile_all_runs.get()
        } else {
            self.mobile_runs.get()
        };
        let (sel_run_sig, sel_shot_sig, shot_uri_sig, req_lock) = if from_all {
            (
                self.mobile_all_sel_run,
                self.mobile_all_sel_shot,
                self.mobile_all_shot_uri,
                &self.infra.last_all_shot_req,
            )
        } else {
            (
                self.mobile_sel_run,
                self.mobile_sel_shot,
                self.mobile_shot_uri,
                &self.infra.last_shot_req,
            )
        };
        if let Some(r) = runs.get(idx) {
            sel_run_sig.set(idx);
            if let Some(path) = r.screenshots.first() {
                self.select_mobile_shot_at_scoped(from_all, 0, path);
            } else {
                sel_shot_sig.set(0);
                shot_uri_sig.set(String::new());
                req_lock.lock().unwrap().clear();
            }
        }
    }

    pub fn select_mobile_shot_at(&self, shot_idx: usize, path: &str) {
        self.select_mobile_shot_at_scoped(false, shot_idx, path);
    }

    pub fn select_mobile_shot_at_scoped(&self, from_all: bool, shot_idx: usize, path: &str) {
        if from_all {
            self.mobile_all_sel_shot.set(shot_idx);
        } else {
            self.mobile_sel_shot.set(shot_idx);
        }
        self.select_mobile_shot_scoped(from_all, path);
    }

    pub fn select_mobile_shot(&self, path: &str) {
        self.select_mobile_shot_scoped(false, path);
    }

    pub fn select_mobile_shot_scoped(&self, from_all: bool, path: &str) {
        let p = path.to_string();
        if from_all {
            *self.infra.last_all_shot_req.lock().unwrap() = p.clone();
        } else {
            *self.infra.last_shot_req.lock().unwrap() = p.clone();
        }
        self.rpc_silent::<Value, _>("mobile.artifact", json!({"path": p}), 20, move |st, res| {
            let req = if from_all {
                st.infra.last_all_shot_req.lock().unwrap().clone()
            } else {
                st.infra.last_shot_req.lock().unwrap().clone()
            };
            if req.is_empty() {
                return;
            }
            if let Ok(v) = res.as_ref()
                && let Some(rp) = v.get("path").and_then(Value::as_str)
                && rp != req
                && !req.ends_with(rp)
            {
                return;
            }
            match res {
                Ok(v) => {
                    let b64 = v.get("base64").and_then(Value::as_str).unwrap_or("");
                    match STANDARD.decode(b64) {
                        Ok(bytes) => {
                            let h = Sha256::digest(&bytes);
                            let dir = std::env::temp_dir().join("workstation-nsh-shots");
                            let _ = std::fs::create_dir_all(&dir);
                            let file = dir.join(format!("shot-{}.png", hex::encode(&h[..8])));
                            if std::fs::write(&file, &bytes).is_ok() {
                                let uri = format!("file://{}", file.to_string_lossy());
                                if from_all {
                                    st.mobile_all_shot_uri.set(uri);
                                } else {
                                    st.mobile_shot_uri.set(uri);
                                }
                            }
                        }
                        Err(_) => st.set_notice("截图 base64 解码失败", "bad"),
                    }
                }
                Err(e) => st.set_notice(format!("加载截图失败: {e}"), "bad"),
            }
        });
    }

    pub fn run_adhoc_mobile_verify(
        &self,
        cwd: &str,
        platform: &str,
        assert_text: &str,
        steps_text: &str,
    ) {
        let cwd_s = if cwd.trim().is_empty() {
            self.launch_cwd.get().trim().to_string()
        } else {
            cwd.trim().to_string()
        };
        if cwd_s.is_empty() {
            self.set_notice("请先填写移动工程目录（cwd）", "warn");
            return;
        }
        let plat = if platform == "android" {
            "android"
        } else {
            "ios"
        };
        let p = json!({
            "background": true,
            "cwd": cwd_s,
            "spec": {
                "platform": plat,
                "skipBuild": false,
                "steps": build_mobile_steps_from_text(assert_text, steps_text),
            }
        });
        if self.mobile_busy.get() {
            return;
        }
        self.mobile_busy.set(true);
        self.rpc_silent::<Value, _>("mobile.verify", p, 35, |st, res| {
            st.mobile_busy.set(false);
            match res {
                Ok(_) => {
                    st.set_notice(
                        "移动验证已在后台开始：自动申请设备、构建装机并执行 UI 步骤",
                        "ok",
                    );
                    st.schedule_mobile_refresh();
                }
                Err(e) => st.set_notice(format!("操作失败: {e}"), "bad"),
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
