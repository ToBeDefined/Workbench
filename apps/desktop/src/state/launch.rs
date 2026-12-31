use super::*;

impl Store {
    pub fn submit_steer(&self) {
        let tid = self.selected_id.get();
        let text = self.steer_text.get().trim().to_string();
        if tid.is_empty() || text.is_empty() {
            self.set_notice("插话前请先选择任务并填写内容", "warn");
            return;
        }
        let mode = self.steer_mode.get();
        let mode = if mode.is_empty() {
            "auto".to_string()
        } else {
            mode
        };
        self.rpc_do::<Value, _>(
            "prompt.submit",
            json!({"taskId": tid, "text": text, "mode": mode}),
            20,
            |st, res| {
                let status = res
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("ok")
                    .to_string();
                st.steer_text.set(String::new());
                st.set_notice(format!("插话已送达 Core 仲裁（{status}）"), "ok");
                st.refresh_ledger();
                st.load_timeline();
            },
        );
    }

    pub fn switch_harness(&self, target: &str) {
        let tid = self.selected_id.get();
        if tid.is_empty() {
            return;
        }
        let target_s = target.to_string();
        self.rpc_do::<Value, _>(
            "thread.switchDriver",
            json!({"taskId": tid, "targetDriverKind": target}),
            30,
            move |st, _| {
                st.set_notice(format!("已切换到 {target_s} 并交接上下文胶囊"), "ok");
                st.refresh_ledger();
                st.load_timeline();
            },
        );
    }

    pub fn open_composer(&self) {
        self.launch_busy.set(false);
        self.composer_open.set(true);
        self.refresh_studio_templates();
        if self.launch_cwd.get().is_empty() {
            let cwd = self.ledger.get().task.effective_cwd;
            if !cwd.is_empty() {
                self.launch_cwd.set(cwd);
            }
        }
    }

    pub fn build_launch_params(&self, goal: &str, mode: &str) -> Value {
        let mut m = if mode.is_empty() || mode == "auto" {
            "autonomy".to_string()
        } else {
            mode.to_string()
        };
        if m != "autonomy" && m != "workflow" && m != "session" {
            m = "autonomy".to_string();
        }
        let acp = self.launch_acp_cmd.get().trim().to_string();
        let mut driver = self.launch_driver.get().trim().to_string();
        if driver.is_empty() {
            driver = "omp-rpc".to_string();
        }
        let driver_kind = if !acp.is_empty() {
            format!("acp:{acp}")
        } else {
            driver
        };
        let mut p = json!({
            "goal": goal,
            "mode": m,
            "driverKind": driver_kind,
            "isolationMode": self.launch_iso.get(),
            "autonomyProfile": self.launch_auto.get(),
            "idempotencyKey": format!("nsh-{}", now_ms()),
        });
        let cwd = self.launch_cwd.get().trim().to_string();
        if !cwd.is_empty() {
            p["cwd"] = json!(cwd);
        }
        let vc = split_verify_commands(&self.launch_verify.get());
        if !vc.is_empty() {
            p["verifyCommands"] = json!(vc);
        }
        let pp = split_verify_commands(&self.launch_protected.get());
        if !pp.is_empty() {
            p["protectedPaths"] = json!(pp);
        }
        if let Ok(ma) = self.launch_max_attempts.get().trim().parse::<i64>()
            && ma > 0
        {
            p["maxAttempts"] = json!(ma.clamp(1, 20));
        }
        if let Ok(budget) = self.launch_budget.get().trim().parse::<f64>()
            && budget > 0.0
        {
            p["budgetUsd"] = json!(budget);
        }
        if m == "workflow" {
            let tpl = self.launch_tpl_choice.get().trim().to_string();
            if !tpl.is_empty() {
                p["templateId"] = json!(tpl);
            }
        }
        if self.launch_mobile_on.get() {
            let plat = self.launch_mobile_plat.get();
            let plat = if plat.is_empty() {
                "ios"
            } else {
                plat.as_str()
            };
            p["mobile"] = json!({
                "platform": plat,
                "steps": build_mobile_steps_from_text(&self.launch_mobile_assert.get(), ""),
            });
        }
        p
    }

    pub fn launch_from_composer(&self) {
        let goal = self.launch_goal.get().trim().to_string();
        if goal.is_empty() {
            self.set_notice("请先输入任务目标（Goal）", "bad");
            return;
        }
        if self.launch_busy.get() {
            return;
        }
        let cwd = self.launch_cwd.get().trim().to_string();
        if !cwd.is_empty() {
            self.record_recent_repo(&cwd);
        }
        self.launch_busy.set(true);
        let params = self.build_launch_params(&goal, &self.launch_mode.get());
        self.rpc_silent::<LaunchResult, _>("workstation.launch", params, 30, |st, res| {
            st.launch_busy.set(false);
            match res {
                Ok(r) => {
                    st.composer_open.set(false);
                    st.launch_goal.set(String::new());
                    st.omni_open.set(false);
                    st.select_task(&r.task_id);
                    st.set_notice(
                        format!("任务已启动：{}（进入 Super-agent 自主闭环）", r.task_id),
                        "ok",
                    );
                }
                Err(e) => st.set_notice(format!("发起失败: {e}"), "bad"),
            }
        });
    }

    pub fn launch_omni(&self) {
        let goal = self.omni_goal.get().trim().to_string();
        if goal.is_empty() {
            self.set_notice("请填写任务目标后再快速派发", "warn");
            return;
        }
        let cwd = self.launch_cwd.get().trim().to_string();
        if !cwd.is_empty() {
            self.record_recent_repo(&cwd);
        }
        let params = self.build_launch_params(&goal, &self.omni_mode.get());
        let warroom = self.omni_warroom.get();
        self.rpc_do::<LaunchResult, _>("workstation.launch", params, 30, move |st, r| {
            st.omni_open.set(false);
            st.omni_goal.set(String::new());
            st.select_task(&r.task_id);
            if warroom {
                st.set_notice(
                    format!(
                        "已派发 {}；可在终端执行 workstation omni-warroom {} 开启 Tern 作战室",
                        r.task_id, r.task_id
                    ),
                    "ok",
                );
            } else {
                st.set_notice(format!("已派发任务 {}", r.task_id), "ok");
            }
        });
    }
}
