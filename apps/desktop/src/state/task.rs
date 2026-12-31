use super::*;

impl Store {
    pub fn refresh_all(&self) {
        self.refresh_overview();
        if !self.selected_id.get().is_empty() {
            self.refresh_ledger();
            self.load_timeline();
            self.load_diff();
        }
        match self.active_tab.get().as_str() {
            "pool" => {
                self.refresh_resources();
                self.load_mobile_devices();
                self.load_recent_mobile_runs();
            }
            "mr" => self.load_gitlab_config_and_mrs(),
            "code" => self.ensure_code_loaded(),
            "settings" => self.load_gitlab_settings(),
            _ => {}
        }
    }

    pub fn refresh_overview(&self) {
        self.rpc_silent::<Overview, _>(
            "workstation.overview",
            json!({"limit": 100}),
            15,
            |st, res| match res {
                Ok(ov) => {
                    st.connected.set(true);
                    st.infra.dirty_overview.store(false, Ordering::SeqCst);
                    let has_sel = !st.selected_id.get().is_empty();
                    let sel_exists =
                        has_sel && ov.missions.iter().any(|m| m.id == st.selected_id.get());
                    st.overview.set(ov);
                    if !has_sel || (!sel_exists && st.active_tab.get() == "task") {
                        let missions = &st.overview.get().missions;
                        if let Some(pick) = missions
                            .iter()
                            .find(|m| {
                                matches!(
                                    m.status.as_str(),
                                    "waiting_gate" | "running" | "repairing" | "verifying"
                                )
                            })
                            .or_else(|| missions.first())
                        {
                            let id = pick.id.clone();
                            st.select_task(&id);
                        }
                    }
                }
                Err(e) => {
                    st.connected.set(false);
                    if st.last_conn_error.get().is_empty() {
                        st.last_conn_error.set(e.to_string());
                    }
                    if st.overview.get().missions.is_empty() {
                        st.set_notice(format!("连接 Server 失败: {e}"), "bad");
                    }
                }
            },
        );
    }

    pub fn refresh_ledger(&self) {
        let tid = self.selected_id.get();
        if tid.is_empty() {
            return;
        }
        let tid_check = tid.clone();
        self.rpc_silent::<Mission, _>(
            "workstation.mission",
            json!({"taskId": tid}),
            15,
            move |st, res| {
                if let Ok(m) = res {
                    if st.selected_id.get() == tid_check {
                        let is_wf = m.mode == "workflow";
                        let is_terminal = matches!(
                            m.task.status.as_str(),
                            "done"
                                | "succeeded"
                                | "completed"
                                | "failed"
                                | "cancelled"
                                | "canceled"
                                | "paused"
                                | "stagnated"
                        );
                        let is_non_streaming = !m.task.status.is_empty()
                            && !matches!(
                                m.task.status.as_str(),
                                "running" | "repairing" | "verifying"
                            )
                            && !m.steer_queue.turn_in_flight;
                        if (is_terminal || is_non_streaming) && !st.stream_text.get().is_empty() {
                            st.stream_text.set(String::new());
                        }
                        st.ledger.set(m);
                        st.infra.dirty_mission.store(false, Ordering::SeqCst);
                        if is_wf {
                            if st.ctx_subtab.get() == "dag" || st.wf_graph_supported.get() || st.wf_graph_nodes.get().is_empty() {
                                st.refresh_workflow_graph();
                            }
                        } else {
                            st.wf_graph_supported.set(false);
                        }
                    }
                }
            },
        );
    }

    pub fn load_timeline(&self) {
        let tid = self.selected_id.get();
        if tid.is_empty() {
            return;
        }
        let tid_check = tid.clone();
        self.rpc_silent::<Value, _>(
            "context.events",
            json!({"taskId": tid, "limit": 160, "tail": true}),
            15,
            move |st, res| {
                if let Ok(v) = res {
                    if st.selected_id.get() != tid_check {
                        return;
                    }
                    let events: Vec<Value> =
                        serde_json::from_value(v.get("events").cloned().unwrap_or(json!([])))
                            .unwrap_or_default();
                    let has_more = v.get("hasMore").and_then(Value::as_bool).unwrap_or(false);
                    let prev_latest = st.infra.timeline_latest_seq.load(Ordering::SeqCst);
                    let (should_clear, new_latest) =
                        check_newer_stream_terminal_event(&events, prev_latest);
                    if new_latest > prev_latest {
                        st.infra
                            .timeline_latest_seq
                            .store(new_latest, Ordering::SeqCst);
                    }
                    if should_clear && !st.stream_text.get().is_empty() {
                        st.stream_text.set(String::new());
                    }

                    let incoming_min = min_event_seq(&events);
                    let (built, oldest_seq, update_has_more) = {
                        let mut raw = st.infra.timeline_raw_events.lock().unwrap();
                        let prev_min = min_event_seq(&raw);
                        merge_timeline_events(&mut raw, events);
                        let merged_min = min_event_seq(&raw).unwrap_or(0);
                        let should_update_has_more = match (prev_min, incoming_min) {
                            (None, _) => true,
                            (Some(pm), Some(im)) => im <= pm,
                            (Some(_), None) => false,
                        };
                        (build_timeline(&raw), merged_min, should_update_has_more)
                    };

                    st.timeline_oldest_seq.set(oldest_seq);
                    if update_has_more {
                        st.timeline_has_more.set(has_more);
                    }
                    st.timeline.set(built);
                }
            },
        );
    }

    pub fn load_older_timeline(&self) {
        let tid = self.selected_id.get();
        let before_seq = self.timeline_oldest_seq.get();
        if tid.is_empty()
            || before_seq <= 0
            || self.timeline_loading_older.get()
            || !self.timeline_has_more.get()
        {
            return;
        }
        let tid_check = tid.clone();
        self.timeline_loading_older.set(true);
        self.rpc_silent::<Value, _>(
            "context.events",
            json!({"taskId": tid, "beforeSeq": before_seq, "limit": 160}),
            15,
            move |st, res| {
                if st.selected_id.get() != tid_check {
                    return;
                }
                st.timeline_loading_older.set(false);
                match res {
                    Ok(v) => {
                        let older_events: Vec<Value> = serde_json::from_value(
                            v.get("events").cloned().unwrap_or(json!([])),
                        )
                        .unwrap_or_default();
                        let has_more = !older_events.is_empty()
                            && v.get("hasMore").and_then(Value::as_bool).unwrap_or(false);
                        let (built, oldest_seq) = {
                            let mut raw = st.infra.timeline_raw_events.lock().unwrap();
                            merge_timeline_events(&mut raw, older_events);
                            let merged_min = min_event_seq(&raw).unwrap_or(0);
                            (build_timeline(&raw), merged_min)
                        };
                        st.timeline_oldest_seq.set(oldest_seq);
                        st.timeline_has_more.set(has_more);
                        st.timeline.set(built);
                    }
                    Err(e) => {
                        st.set_notice(format!("加载更早事件失败: {e}"), "bad");
                    }
                }
            },
        );
    }

    pub fn select_task(&self, task_id: &str) {
        if task_id.is_empty() {
            return;
        }
        self.selected_id.set(task_id.to_string());
        self.active_tab.set("task".to_string());
        self.detail_tab.set("session".to_string());
        self.stream_text.set(String::new());
        self.capsule_md.set(String::new());
        self.capsule_meta.set(String::new());
        self.diff_sel.set(0);
        self.diff_files.set(Vec::new());
        self.diff_patch.set(String::new());
        self.diff_summary.set(String::new());
        self.diff_discard_target.set(String::new());
        self.diff_discard_untracked.set(false);
        self.diff_review_line_range.set(String::new());
        self.diff_review_input.set(String::new());
        self.diff_review_queue.set(Vec::new());
        self.mobile_sel_run.set(0);
        self.mobile_shot_uri.set(String::new());
        let m = self.ledger.get();
        if m.task.id != task_id {
            self.ledger.set(Mission::default());
        }
        self.infra.timeline_raw_events.lock().unwrap().clear();
        self.infra.timeline_latest_seq.store(0, Ordering::SeqCst);
        self.timeline_has_more.set(false);
        self.timeline_oldest_seq.set(0);
        self.timeline_loading_older.set(false);
        self.timeline.set(Vec::new());
        self.wf_graph_nodes.set(Vec::new());
        self.wf_graph_version.set(0);
        self.wf_graph_error.set(String::new());
        self.wf_graph_supported.set(false);
        self.subscribe_streams_if_needed();
        self.refresh_ledger();
        self.load_timeline();
        self.load_diff();
        self.load_mobile_runs_task();
        self.mark_dirty(false);
    }

    pub fn set_tab(&self, tab: &str) {
        if tab == "workflow_studio" {
            self.studio_open_template_mode();
            return;
        }
        self.active_tab.set(tab.to_string());
        match tab {
            "task" => {
                self.refresh_overview();
                if !self.selected_id.get().is_empty() {
                    self.refresh_ledger();
                    self.load_timeline();
                    self.load_diff();
                }
            }
            "board" => self.refresh_overview(),
            "pool" => {
                self.refresh_resources();
                self.load_mobile_devices();
                self.load_recent_mobile_runs();
            }
            "mr" => self.load_gitlab_config_and_mrs(),
            "code" => self.ensure_code_loaded(),
            "settings" => self.load_gitlab_settings(),
            _ => {}
        }
    }

    pub fn set_detail_tab(&self, tab: &str) {
        self.detail_tab.set(tab.to_string());
        match tab {
            "changes" => self.load_diff(),
            "verify" => {
                self.load_mobile_runs_task();
                self.load_mobile_devices();
            }
            "session" => {
                self.refresh_ledger();
                self.load_timeline();
            }
            _ => {}
        }
    }

    pub fn cancel_task(&self, task_id: &str) {
        if task_id.is_empty() {
            return;
        }
        let tid = task_id.to_string();
        self.rpc_do::<Value, _>("task.cancel", json!({"taskId": tid}), 15, |st, _| {
            st.set_notice("已请求取消任务", "info");
            st.refresh_overview();
            st.refresh_ledger();
        });
    }

    pub fn pause_or_resume_task(&self, task_id: &str, pause: bool) {
        let method = if pause { "task.pause" } else { "task.resume" };
        self.rpc_silent::<Value, _>(method, json!({"taskId": task_id}), 15, |st, res| {
            if let Err(e) = res {
                st.set_notice(format!("操作失败: {e}"), "bad");
            } else {
                st.refresh_overview();
                st.refresh_ledger();
            }
        });
    }

    pub fn preview_capsule(&self) {
        let tid = self.selected_id.get();
        if tid.is_empty() {
            return;
        }
        let tid_check = tid.clone();
        let driver = self.capsule_driver.get();
        let driver = if driver.is_empty() {
            "omp-rpc".to_string()
        } else {
            driver
        };
        self.capsule_loading.set(true);
        self.rpc_silent::<Value, _>(
            "context.preview",
            json!({"taskId": tid, "targetDriverKind": driver}),
            20,
            move |st, res| {
                st.capsule_loading.set(false);
                if st.selected_id.get() != tid_check {
                    return;
                }
                match res {
                    Ok(v) => {
                        let md = v
                            .get("summaryMarkdown")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let est = v
                            .get("estimatedTokens")
                            .and_then(Value::as_i64)
                            .unwrap_or(0);
                        let omit = v.get("omittedCount").and_then(Value::as_i64).unwrap_or(0);
                        st.capsule_md.set(md);
                        st.capsule_meta
                            .set(format!("估算 {est} tokens · 省略 {omit} 条早期历史"));
                    }
                    Err(e) => st.set_notice(format!("胶囊预览失败: {e}"), "bad"),
                }
            },
        );
    }
}
