use super::*;

impl Store {
    pub fn refresh_resources(&self) {
        if self.pool.resources.get().pool_slots.is_empty()
            && !self.pool.resources_state.get().is_loading()
        {
            self.pool.resources_state.set(LoadState::Loading);
        }
        self.rpc_silent::<Resources, _>(
            "workstation.resources",
            json!({}),
            15,
            |st, res| match res {
                Ok(r) => {
                    let is_empty = r.pool_slots.is_empty() && r.devices.is_empty();
                    st.pool.resources.set(r);
                    st.pool.resources_state.set(if is_empty {
                        LoadState::Empty
                    } else {
                        LoadState::Ready(())
                    });
                }
                Err(e) => {
                    st.pool.resources_state.set(LoadState::Error(e.to_string()));
                }
            },
        );
    }

    pub fn import_pool(&self) {
        let p = self.pool.pool_path.get().trim().to_string();
        if p.is_empty() {
            self.set_notice(crate::ui_copy::POOL_IMPORT_EMPTY_NOTICE, "warn");
            return;
        }
        self.rpc_do::<Value, _>("pool.import", json!({"paths": [p]}), 20, |st, _| {
            st.pool.pool_path.set(String::new());
            st.set_notice("已导入目录池槽位", "ok");
            st.refresh_resources();
        });
    }

    pub fn load_mobile_devices(&self) {
        let pf = self.mobile.mobile_platform_filter.get();
        let p = if pf == "all" || pf.is_empty() {
            json!({})
        } else {
            json!({"platform": pf})
        };
        self.rpc_silent::<MobileDevicesResponse, _>("mobile.devices", p, 20, |st, res| {
            if let Ok(r) = res {
                st.mobile.mobile_devices.set(r.devices);
            }
        });
    }

    pub fn set_mobile_platform_filter(&self, pf: &str) {
        self.mobile.mobile_platform_filter.set(pf.to_string());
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
        let tid = self.nav.selected_id.get();
        if tid.is_empty() {
            return;
        }
        if self.mobile.mobile_runs.get().is_empty() {
            self.mobile.mobile_runs_state.set(LoadState::Loading);
        }
        let tid_check = tid.clone();
        self.rpc_silent::<MobileRunsResponse, _>(
            "mobile.runs",
            json!({"taskId": tid, "limit": 20}),
            15,
            move |st, res| {
                if st.nav.selected_id.get() != tid_check {
                    return;
                }
                match res {
                    Ok(r) => {
                        let is_empty = r.runs.is_empty();
                        st.mobile.mobile_runs.set(r.runs.clone());
                        st.pick_first_screenshot(&r.runs);
                        st.mobile.mobile_runs_state.set(if is_empty {
                            LoadState::Empty
                        } else {
                            LoadState::Ready(())
                        });
                    }
                    Err(e) => {
                        st.mobile
                            .mobile_runs_state
                            .set(LoadState::Error(e.to_string()));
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
                    st.mobile.mobile_all_runs.set(r.runs);
                }
            },
        );
    }

    pub(super) fn pick_first_screenshot(&self, runs: &[MobileRun]) {
        for (run_idx, r) in runs.iter().enumerate() {
            if let Some(path) = r.screenshots.first() {
                if self.mobile.mobile_shot_uri.get().is_empty() {
                    self.mobile.mobile_sel_run.set(run_idx);
                    self.mobile.mobile_sel_from_all.set(false);
                    self.select_mobile_shot_at(0, path);
                }
                return;
            }
        }
    }

    pub fn select_mobile_run(&self, idx: usize, from_all: bool) {
        let runs = if from_all {
            self.mobile.mobile_all_runs.get()
        } else {
            self.mobile.mobile_runs.get()
        };
        if let Some(r) = runs.get(idx) {
            self.mobile.mobile_sel_run.set(idx);
            self.mobile.mobile_sel_from_all.set(from_all);
            if let Some(path) = r.screenshots.first() {
                self.select_mobile_shot_at(0, path);
            } else {
                self.mobile.mobile_sel_shot.set(0);
                self.mobile.mobile_shot_uri.set(String::new());
            }
        }
    }

    pub fn select_mobile_shot_at(&self, shot_idx: usize, path: &str) {
        self.mobile.mobile_sel_shot.set(shot_idx);
        self.select_mobile_shot(path);
    }

    pub fn select_mobile_shot(&self, path: &str) {
        let p = path.to_string();
        *self.infra.last_shot_req.lock().unwrap() = p.clone();
        self.rpc_silent::<Value, _>("mobile.artifact", json!({"path": p}), 20, |st, res| {
            let req = st.infra.last_shot_req.lock().unwrap().clone();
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
                                st.mobile
                                    .mobile_shot_uri
                                    .set(format!("file://{}", file.to_string_lossy()));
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
            self.launch.launch_cwd.get().trim().to_string()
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
        if self.mobile.mobile_busy.get() {
            return;
        }
        self.mobile.mobile_busy.set(true);
        self.rpc_silent::<Value, _>("mobile.verify", p, 35, |st, res| {
            st.mobile.mobile_busy.set(false);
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
        if self.mobile.mobile_busy.get() {
            return;
        }
        let tid = self.nav.selected_id.get();
        if tid.is_empty() {
            self.set_notice("请先选择任务", "warn");
            return;
        }
        let pf = self.mobile.mobile_platform_filter.get();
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
        self.mobile.mobile_busy.set(true);
        self.rpc_silent::<Value, _>("mobile.verify", p, 35, |st, res| {
            st.mobile.mobile_busy.set(false);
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
