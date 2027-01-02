use super::*;
use workstation_desktop_core::{
    TaskCandidate, select_auto_task, select_first_pending_gate_task, should_clear_stream,
};

impl Store {
    pub fn refresh_all(&self) {
        self.refresh_overview();
        if !self.nav.selected_id.get().is_empty() {
            self.refresh_ledger();
            self.load_timeline();
            if self.is_diff_surface_visible() {
                self.load_diff();
            }
        }
        match self.nav.active_tab.get().as_str() {
            "pool" => {
                self.refresh_resources();
                if self.supports_feature(workstation_desktop_core::DesktopFeature::MobileVerify) {
                    self.load_mobile_devices();
                    self.load_recent_mobile_runs();
                }
            }
            "mr" => {
                if self.supports_feature(workstation_desktop_core::DesktopFeature::Mr) {
                    self.load_gitlab_config_and_mrs();
                }
            }
            "code" => {
                if self.supports_feature(workstation_desktop_core::DesktopFeature::Code) {
                    self.ensure_code_loaded();
                }
            }
            "settings" => {
                self.load_gitlab_settings();
                self.load_policy_rules();
                self.load_mcp_servers();
            }
            _ => {}
        }
    }

    pub fn refresh_overview(&self) {
        if self.nav.overview.get_untracked().missions.is_empty()
            && !self.nav.overview_state.get_untracked().is_loading()
        {
            self.nav.overview_state.set(LoadState::Loading);
        }
        let tgen = self.infra.transport_gen.load(Ordering::SeqCst);
        let params = if self.nav.task_filter.get_untracked() == "archived" {
            json!({"limit": 100, "includeArchived": true})
        } else {
            json!({"limit": 100})
        };
        self.rpc_silent::<Overview, _>("workstation.overview", params, 15, move |st, res| {
            if st.infra.transport_gen.load(Ordering::SeqCst) != tgen {
                return;
            }
            match res {
                Ok(ov) => {
                    if !st.conn.connected.get_untracked() {
                        st.set_connection_state(
                            workstation_desktop_core::ConnectionState::Connected,
                        );
                    }
                    if !st.conn.last_conn_error.get_untracked().is_empty() {
                        st.conn.last_conn_error.set(String::new());
                    }
                    st.infra.dirty_overview.store(false, Ordering::SeqCst);
                    let open_gates = ov.stats.open_gates.max(0) as usize;
                    let candidates: Vec<TaskCandidate> = ov
                        .missions
                        .iter()
                        .map(|m| TaskCandidate {
                            id: m.id.clone(),
                            status: m.status.clone(),
                            archived: m.archived_at.is_some(),
                        })
                        .collect();
                    let is_empty = ov.missions.is_empty();
                    let next_state = if is_empty {
                        LoadState::Empty
                    } else {
                        LoadState::Ready(())
                    };
                    if *st.nav.overview.get_untracked() != ov {
                        st.nav.overview.set(Arc::new(ov));
                    }
                    if st.nav.overview_state.get_untracked() != next_state {
                        st.nav.overview_state.set(next_state);
                    }
                    st.set_dock_badge(open_gates);
                    if let Some(pick_id) = select_auto_task(
                        &candidates,
                        &st.nav.selected_id.get_untracked(),
                        &st.nav.active_tab.get_untracked(),
                        &st.nav.task_filter.get_untracked(),
                    ) {
                        st.select_task(&pick_id);
                    }
                }
                Err(e) => {
                    st.set_connection_state(
                        workstation_desktop_core::ConnectionState::Disconnected,
                    );
                    st.set_dock_badge(0);
                    let existing_err = st.conn.last_conn_error.get_untracked();
                    let transport_err = st
                        .transport()
                        .and_then(|tr| tr.last_error())
                        .filter(|s| !s.is_empty())
                        .map(|s| crate::ui_copy::format_connection_error(&s));
                    let overview_empty = st.nav.overview.get_untracked().missions.is_empty();
                    let res = workstation_desktop_core::resolve_overview_error(
                        &e.to_string(),
                        e.is_generic_disconnect(),
                        transport_err.as_deref(),
                        &existing_err,
                        overview_empty,
                    );
                    if st.conn.last_conn_error.get_untracked() != res.display_error {
                        st.conn.last_conn_error.set(res.display_error.clone());
                    }
                    if overview_empty {
                        st.nav
                            .overview_state
                            .set(LoadState::Error(res.display_error.clone()));
                        if res.show_notice {
                            st.set_notice(
                                format!("连接 Server 失败: {}", res.display_error),
                                "bad",
                            );
                        }
                    }
                }
            }
        });
    }

    pub fn set_task_filter(&self, filter: &str) {
        self.nav.task_filter.set(filter.to_string());
        self.refresh_overview();
    }

    pub fn refresh_ledger(&self) {
        let tid = self.nav.selected_id.get_untracked();
        if tid.is_empty() {
            return;
        }
        if self.mission.ledger.get_untracked().task.id != tid
            && !self.mission.ledger_state.get_untracked().is_loading()
        {
            self.mission.ledger_state.set(LoadState::Loading);
        }
        let tid_check = tid.clone();
        let req_seq = self.infra.mission_req_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let cached_is_wf = self
            .nav
            .overview
            .get_untracked()
            .missions
            .iter()
            .any(|m| m.id == tid && m.mode == "workflow");
        let should_load_graph = self.capsule.ctx_subtab.get_untracked() == "dag"
            || self.wf.wf_graph_supported.get_untracked()
            || self.wf.wf_graph_nodes.get_untracked().is_empty();
        let prefetched_wf_graph = cached_is_wf && should_load_graph;
        if prefetched_wf_graph {
            self.refresh_workflow_graph();
        }
        self.rpc_silent::<Mission, _>(
            "workstation.mission",
            json!({"taskId": tid}),
            15,
            move |st, res| {
                if st.nav.selected_id.get_untracked() != tid_check
                    || st.infra.mission_req_seq.load(Ordering::SeqCst) != req_seq
                {
                    return;
                }
                match res {
                    Ok(m) => {
                        let is_wf = m.mode == "workflow";
                        if should_clear_stream(&m.task.status, m.steer_queue.turn_in_flight) {
                            if !st.mission.stream_text.get_untracked().is_empty() {
                                st.mission.stream_text.set(String::new());
                            }
                            if !st.mission.stream_thought.get_untracked().is_empty() {
                                st.mission.stream_thought.set(String::new());
                            }
                        }
                        let mobile_empty = m.mobile_runs.is_empty();
                        let next_mobile_state = if mobile_empty {
                            LoadState::Empty
                        } else {
                            LoadState::Ready(())
                        };
                        if st.mobile.mobile_runs.get_untracked() != m.mobile_runs {
                            st.mobile.mobile_runs.set(m.mobile_runs.clone());
                        }
                        st.reconcile_mobile_selection(false, &m.mobile_runs);
                        if st.mobile.mobile_runs_state.get_untracked() != next_mobile_state {
                            st.mobile.mobile_runs_state.set(next_mobile_state);
                        }
                        if *st.mission.ledger.get_untracked() != m {
                            st.mission.ledger.set(Arc::new(m));
                        }
                        if st.mission.ledger_state.get_untracked() != LoadState::Ready(()) {
                            st.mission.ledger_state.set(LoadState::Ready(()));
                        }
                        st.infra.dirty_mission.store(false, Ordering::SeqCst);
                        if is_wf {
                            if !prefetched_wf_graph
                                && (st.capsule.ctx_subtab.get_untracked() == "dag"
                                    || st.wf.wf_graph_supported.get_untracked()
                                    || st.wf.wf_graph_nodes.get_untracked().is_empty())
                            {
                                st.refresh_workflow_graph();
                            }
                        } else {
                            if st.wf.wf_graph_supported.get_untracked() {
                                st.wf.wf_graph_supported.set(false);
                            }
                            if !st.wf.wf_graph_nodes.get_untracked().is_empty() {
                                st.wf.wf_graph_nodes.set(Vec::new());
                            }
                            if prefetched_wf_graph {
                                st.infra.wf_graph_req_seq.fetch_add(1, Ordering::SeqCst);
                                if !st.wf.wf_graph_error.get_untracked().is_empty() {
                                    st.wf.wf_graph_error.set(String::new());
                                }
                            }
                        }
                    }
                    Err(e) => {
                        st.mission.ledger_state.set(LoadState::Error(e.to_string()));
                    }
                }
            },
        );
    }

    pub fn load_timeline(&self) {
        let tid = self.nav.selected_id.get();
        if tid.is_empty() {
            return;
        }
        if self.mission.timeline.get().is_empty() {
            self.mission.timeline_state.set(LoadState::Loading);
        }
        let tid_check = tid.clone();
        let after_seq = self.infra.timeline_latest_seq.load(Ordering::SeqCst);
        let is_incremental = after_seq > 0;
        let params = if is_incremental {
            json!({"taskId": tid, "afterSeq": after_seq, "limit": 200})
        } else {
            json!({"taskId": tid, "limit": 160, "tail": true})
        };
        let req_seq = self.infra.timeline_req_seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.rpc_silent::<Value, _>("context.events", params, 15, move |st, res| {
            if st.nav.selected_id.get() != tid_check
                || st.infra.timeline_req_seq.load(Ordering::SeqCst) != req_seq
            {
                return;
            }
            match res {
                Ok(v) => {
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
                    if should_clear {
                        if !st.mission.stream_text.get().is_empty() {
                            st.mission.stream_text.set(String::new());
                        }
                        if !st.mission.stream_thought.get().is_empty() {
                            st.mission.stream_thought.set(String::new());
                        }
                    }

                    if is_incremental {
                        let fresh_events: Vec<Value> = events
                            .into_iter()
                            .filter(|ev| {
                                let sq = ev.get("seq").and_then(Value::as_i64).unwrap_or(0);
                                sq == 0 || sq > prev_latest
                            })
                            .collect();
                        if fresh_events.is_empty() {
                            let is_empty = st.mission.timeline.get().is_empty();
                            st.mission.timeline_state.set(if is_empty {
                                LoadState::Empty
                            } else {
                                LoadState::Ready(())
                            });
                            return;
                        }
                        let mut is_empty = false;
                        st.mission.timeline.update(|arc_items| {
                            let items = Arc::make_mut(arc_items);
                            let mut open_tools = st.infra.timeline_open_tools.lock().unwrap();
                            let mut fallback_seq =
                                st.infra.timeline_fallback_seq.load(Ordering::SeqCst);
                            append_timeline_events_arc(
                                items,
                                &mut open_tools,
                                &mut fallback_seq,
                                fresh_events.iter(),
                                None,
                            );
                            st.infra
                                .timeline_fallback_seq
                                .store(fallback_seq, Ordering::SeqCst);
                            is_empty = items.is_empty();
                        });
                        {
                            let mut raw = st.infra.timeline_raw_events.lock().unwrap();
                            raw.insert_batch(fresh_events);
                        }
                        st.mission.timeline_state.set(if is_empty {
                            LoadState::Empty
                        } else {
                            LoadState::Ready(())
                        });
                    } else {
                        let incoming_min = min_event_seq(&events);
                        let (built, open_tools, fallback_seq, oldest_seq, update_has_more) = {
                            let mut raw = st.infra.timeline_raw_events.lock().unwrap();
                            let prev_min = raw.min_seq();
                            raw.insert_batch(events);
                            let merged_min = raw.min_seq().unwrap_or(0);
                            let should_update_has_more = match (prev_min, incoming_min) {
                                (None, _) => true,
                                (Some(pm), Some(im)) => im <= pm,
                                (Some(_), None) => false,
                            };
                            let (items, tools, fb_seq) =
                                build_timeline_arc_with_open_tools(raw.iter());
                            (items, tools, fb_seq, merged_min, should_update_has_more)
                        };
                        *st.infra.timeline_open_tools.lock().unwrap() = open_tools;
                        st.infra
                            .timeline_fallback_seq
                            .store(fallback_seq, Ordering::SeqCst);
                        st.mission.timeline_oldest_seq.set(oldest_seq);
                        if update_has_more {
                            st.mission.timeline_has_more.set(has_more);
                        }
                        let is_empty = built.is_empty();
                        st.mission.timeline.set(Arc::new(built));
                        st.mission.timeline_state.set(if is_empty {
                            LoadState::Empty
                        } else {
                            LoadState::Ready(())
                        });
                    }
                }
                Err(e) => {
                    st.mission
                        .timeline_state
                        .set(LoadState::Error(e.to_string()));
                }
            }
        });
    }

    pub fn load_older_timeline(&self) {
        let tid = self.nav.selected_id.get();
        let before_seq = self.mission.timeline_oldest_seq.get();
        if tid.is_empty()
            || before_seq <= 0
            || self.mission.timeline_loading_older.get()
            || !self.mission.timeline_has_more.get()
        {
            return;
        }
        let tid_check = tid.clone();
        self.mission.timeline_loading_older.set(true);
        self.rpc_silent::<Value, _>(
            "context.events",
            json!({"taskId": tid, "beforeSeq": before_seq, "limit": 160}),
            15,
            move |st, res| {
                if st.nav.selected_id.get() != tid_check {
                    return;
                }
                st.mission.timeline_loading_older.set(false);
                match res {
                    Ok(v) => {
                        let older_events: Vec<Value> =
                            serde_json::from_value(v.get("events").cloned().unwrap_or(json!([])))
                                .unwrap_or_default();
                        let has_more = !older_events.is_empty()
                            && v.get("hasMore").and_then(Value::as_bool).unwrap_or(false);
                        let (built, open_tools, fallback_seq, oldest_seq) = {
                            let mut raw = st.infra.timeline_raw_events.lock().unwrap();
                            raw.insert_batch(older_events);
                            let merged_min = raw.min_seq().unwrap_or(0);
                            let (items, tools, fb_seq) =
                                build_timeline_arc_with_open_tools(raw.iter());
                            (items, tools, fb_seq, merged_min)
                        };
                        *st.infra.timeline_open_tools.lock().unwrap() = open_tools;
                        st.infra
                            .timeline_fallback_seq
                            .store(fallback_seq, Ordering::SeqCst);
                        st.mission.timeline_oldest_seq.set(oldest_seq);
                        st.mission.timeline_has_more.set(has_more);
                        st.mission.timeline.set(Arc::new(built));
                    }
                    Err(e) => {
                        st.set_notice(format!("加载更早事件失败: {e}"), "bad");
                    }
                }
            },
        );
    }

    pub fn set_dock_badge(&self, count: usize) {
        self.infra.notifier.set_dock_badge(count);
    }

    pub(super) fn enrich_notification_body(
        ov: &Overview,
        ev: &crate::store_logic::PushNotificationEvent,
    ) -> String {
        let gate_title = if !ev.gate_id.is_empty() {
            ov.open_gates
                .iter()
                .find(|g| g.id == ev.gate_id)
                .map(|g| g.title.as_str())
        } else {
            None
        };
        let mission_title = if !ev.task_id.is_empty() {
            ov.missions
                .iter()
                .find(|m| m.id == ev.task_id)
                .map(|m| m.title.as_str())
        } else {
            None
        };
        workstation_desktop_core::enrich_notification_body(
            &ev.reason,
            gate_title,
            mission_title,
            &ev.body,
        )
    }

    pub fn jump_to_first_pending_gate(&self) {
        let ov = self.nav.overview.get();
        let candidates: Vec<TaskCandidate> = ov
            .missions
            .iter()
            .map(|m| TaskCandidate {
                id: m.id.clone(),
                status: m.status.clone(),
                archived: m.archived_at.is_some(),
            })
            .collect();
        let open_gate_task_ids: Vec<Option<String>> =
            ov.open_gates.iter().map(|g| g.task_id.clone()).collect();
        if let Some(id) = select_first_pending_gate_task(&candidates, &open_gate_task_ids) {
            self.select_task(&id);
        }
    }

    pub fn open_gate_in_workspace(&self, task_id: &str, gate_id: &str) {
        if task_id.is_empty() {
            return;
        }
        self.select_task(task_id);
        self.gates.focused_gate_id.set(gate_id.to_string());
    }

    pub fn select_task(&self, task_id: &str) {
        if task_id.is_empty() {
            return;
        }
        self.mission.highlighted_event_seq.set(0);
        self.gates.focused_gate_id.set(String::new());
        self.nav.selected_id.set(task_id.to_string());
        self.nav.active_tab.set("task".to_string());
        self.mission.detail_tab.set("session".to_string());
        self.mission.stream_text.set(String::new());
        self.mission.stream_thought.set(String::new());
        self.capsule.capsule_md.set(String::new());
        self.capsule.capsule_meta.set(String::new());
        self.diff.diff_sel.set(0);
        self.diff.diff_files.set(Arc::new(Vec::new()));
        self.diff.diff_patch.set(Arc::new(String::new()));
        self.diff.diff_summary.set(String::new());
        self.diff.diff_error.set(String::new());
        self.infra.diff_loaded_task_id.lock().unwrap().clear();
        self.infra.diff_loaded_paths.lock().unwrap().clear();
        self.infra.diff_patch_loaded.store(false, Ordering::SeqCst);
        self.diff.diff_discard_target.set(String::new());
        self.diff.diff_discard_untracked.set(false);
        self.diff.diff_discard_hunk_header.set(String::new());
        self.diff.diff_discard_hunk_patch.set(String::new());
        self.diff.diff_review_confirm_clear.set(false);
        self.diff.diff_review_line_range.set(String::new());
        self.diff.diff_review_input.set(String::new());
        self.diff.diff_review_queue.set(Vec::new());
        self.diff.diff_apply_feedback.set(None);
        self.diff.workspace_path_menu_open.set(false);
        self.diff.code_path_menu_open.set(false);
        self.reset_draft_pr_state();
        self.mobile.mobile_runs.set(Vec::new());
        self.infra.shot_req_seq.fetch_add(1, Ordering::SeqCst);
        self.mobile.mobile_sel_run.set(0);
        self.mobile.mobile_sel_shot.set(0);
        self.mobile.mobile_shot_uri.set(String::new());
        self.infra.last_shot_req.lock().unwrap().clear();
        self.mobile.mobile_runs_state.set(LoadState::Loading);
        let m = self.mission.ledger.get();
        if m.task.id != task_id {
            self.mission.ledger.set(Arc::new(Mission::default()));
        }
        self.mission.ledger_state.set(LoadState::Loading);
        self.infra.timeline_raw_events.lock().unwrap().clear();
        self.infra.timeline_open_tools.lock().unwrap().clear();
        self.infra.timeline_latest_seq.store(0, Ordering::SeqCst);
        self.infra.timeline_fallback_seq.store(0, Ordering::SeqCst);
        self.mission.timeline_has_more.set(false);
        self.mission.timeline_oldest_seq.set(0);
        self.mission.timeline_loading_older.set(false);
        self.mission.timeline.set(Arc::new(Vec::new()));
        self.mission.timeline_state.set(LoadState::Loading);
        self.wf.wf_graph_nodes.set(Vec::new());
        self.wf.wf_graph_version.set(0);
        self.wf.wf_graph_error.set(String::new());
        self.wf.wf_graph_supported.set(false);
        self.subscribe_streams_if_needed();
        self.refresh_ledger();
        self.load_timeline();
        self.load_task_commands();
        if self.capsule.ctx_subtab.get() == "rules" {
            self.load_task_instructions();
        }
        if self.windows.diff_window_open.get() {
            self.load_diff();
        }
    }

    pub fn select_task_at_seq(&self, task_id: &str, target_seq: i64) {
        if task_id.is_empty() {
            return;
        }
        self.select_task(task_id);
        if target_seq <= 0 {
            return;
        }
        self.mission.highlighted_event_seq.set(target_seq);
        let tid_check = task_id.to_string();
        let req_seq = self.infra.timeline_req_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let before_seq = target_seq.saturating_add(80);
        self.mission.timeline_state.set(LoadState::Loading);
        self.rpc_silent::<Value, _>(
            "context.events",
            json!({"taskId": task_id, "beforeSeq": before_seq, "limit": 160}),
            15,
            move |st, res| {
                if st.nav.selected_id.get() != tid_check
                    || st.infra.timeline_req_seq.load(Ordering::SeqCst) != req_seq
                {
                    return;
                }
                match res {
                    Ok(v) => {
                        let events: Vec<Value> =
                            serde_json::from_value(v.get("events").cloned().unwrap_or(json!([])))
                                .unwrap_or_default();
                        let has_more = v.get("hasMore").and_then(Value::as_bool).unwrap_or(false);
                        let max_seq = events
                            .iter()
                            .filter_map(|ev| ev.get("seq").and_then(Value::as_i64))
                            .max()
                            .unwrap_or(0);
                        st.infra
                            .timeline_latest_seq
                            .store(max_seq, Ordering::SeqCst);
                        let (built, open_tools, fallback_seq, oldest_seq) = {
                            let mut raw = st.infra.timeline_raw_events.lock().unwrap();
                            raw.clear();
                            raw.insert_batch(events);
                            let merged_min = raw.min_seq().unwrap_or(0);
                            let (items, tools, fb_seq) =
                                build_timeline_arc_with_open_tools(raw.iter());
                            (items, tools, fb_seq, merged_min)
                        };
                        *st.infra.timeline_open_tools.lock().unwrap() = open_tools;
                        st.infra
                            .timeline_fallback_seq
                            .store(fallback_seq, Ordering::SeqCst);
                        st.mission.timeline_oldest_seq.set(oldest_seq);
                        st.mission.timeline_has_more.set(has_more);
                        let is_empty = built.is_empty();
                        st.mission.timeline.set(Arc::new(built));
                        st.mission.timeline_state.set(if is_empty {
                            LoadState::Empty
                        } else {
                            LoadState::Ready(())
                        });
                    }
                    Err(e) => {
                        st.mission
                            .timeline_state
                            .set(LoadState::Error(e.to_string()));
                    }
                }
            },
        );
    }

    pub fn load_task_instructions(&self) {
        let tid = self.nav.selected_id.get();
        if tid.is_empty() {
            self.capsule
                .task_instructions
                .set(TaskInstructionsResp::default());
            self.capsule.task_instructions_error.set(String::new());
            return;
        }
        self.capsule.task_instructions_loading.set(true);
        self.capsule.task_instructions_error.set(String::new());
        self.rpc_silent::<TaskInstructionsResp, _>(
            "context.instructions",
            json!({ "taskId": tid }),
            15,
            |st, res| {
                st.capsule.task_instructions_loading.set(false);
                match res {
                    Ok(resp) => {
                        st.capsule.task_instructions.set(resp);
                    }
                    Err(e) => {
                        st.capsule
                            .task_instructions_error
                            .set(format!("加载项目指令与 MCP 失败: {e}"));
                    }
                }
            },
        );
    }

    pub fn load_task_commands(&self) {
        let tid = self.nav.selected_id.get();
        if tid.is_empty() {
            self.mission.task_commands.set(Vec::new());
            return;
        }
        self.rpc_silent::<TaskCommandsResp, _>(
            "context.commands",
            json!({ "taskId": tid }),
            15,
            |st, res| {
                if let Ok(resp) = res {
                    st.mission.task_commands.set(resp.commands);
                }
            },
        );
    }
    pub fn set_tab(&self, tab: &str) {
        if self.nav.active_tab.get() != tab {
            self.dismiss_toast();
        }
        if tab == "workflow_studio" {
            if self.supports_feature(workstation_desktop_core::DesktopFeature::WorkflowStudio) {
                self.studio_open_template_mode();
            } else {
                self.nav.active_tab.set(tab.to_string());
            }
            return;
        }
        self.nav.active_tab.set(tab.to_string());
        match tab {
            "task" => {
                self.refresh_overview();
                if !self.nav.selected_id.get().is_empty() {
                    self.refresh_ledger();
                    self.load_timeline();
                    if self.is_diff_surface_visible() {
                        self.load_diff();
                    }
                }
            }
            "board" => self.refresh_overview(),
            "pool" => {
                self.refresh_resources();
                if self.supports_feature(workstation_desktop_core::DesktopFeature::MobileVerify) {
                    self.load_mobile_devices();
                    self.load_recent_mobile_runs();
                }
            }
            "mr" => {
                if self.supports_feature(workstation_desktop_core::DesktopFeature::Mr) {
                    self.load_gitlab_config_and_mrs();
                }
            }
            "code" => {
                if self.supports_feature(workstation_desktop_core::DesktopFeature::Code) {
                    self.ensure_code_loaded();
                }
            }
            "settings" => {
                self.load_gitlab_settings();
                self.load_policy_rules();
                self.load_mcp_servers();
            }
            _ => {}
        }
    }

    pub fn open_term_window(&self) {
        self.windows.term_window_open.set(true);
    }

    pub fn set_detail_tab(&self, tab: &str) {
        self.mission.detail_tab.set(tab.to_string());
        match tab {
            "changes" => self.load_diff(),
            "verify" => {
                if self.supports_feature(workstation_desktop_core::DesktopFeature::MobileVerify) {
                    self.load_mobile_runs_task();
                    self.load_mobile_devices();
                }
            }
            "session" => {
                self.refresh_ledger();
                self.load_timeline();
            }
            _ => {}
        }
    }

    pub fn request_cancel_task(&self, task_id: &str) {
        if task_id.is_empty() {
            return;
        }
        let title = {
            let l = self.mission.ledger.get();
            if l.task.id == task_id && !l.task.title.is_empty() {
                l.task.title.clone()
            } else {
                self.nav
                    .overview
                    .get()
                    .missions
                    .iter()
                    .find(|m| m.id == task_id)
                    .map(|m| m.title.clone())
                    .unwrap_or_else(|| task_id.to_string())
            }
        };
        self.gates.cancel_target_id.set(task_id.to_string());
        self.gates.cancel_target_title.set(title);
        self.gates.cancel_modal_open.set(true);
    }

    pub fn dismiss_cancel_modal(&self) {
        self.gates.cancel_modal_open.set(false);
        self.gates.cancel_target_id.set(String::new());
        self.gates.cancel_target_title.set(String::new());
    }

    pub fn confirm_cancel_task(&self) {
        let tid = self.gates.cancel_target_id.get();
        self.dismiss_cancel_modal();
        if !tid.is_empty() {
            self.cancel_task(&tid);
        }
    }

    pub fn cancel_task(&self, task_id: &str) {
        if task_id.is_empty() {
            return;
        }
        let known_status = {
            let m = self.mission.ledger.get();
            if m.task.id == task_id && !m.task.status.is_empty() {
                Some(m.task.status.clone())
            } else {
                self.nav
                    .overview
                    .get()
                    .missions
                    .iter()
                    .find(|x| x.id == task_id)
                    .map(|x| x.status.clone())
            }
        };
        if let Some(st_str) = known_status
            && is_terminal_task_status(&st_str)
        {
            return;
        }
        let tid = task_id.to_string();
        self.rpc_do::<Value, _>("task.cancel", json!({"taskId": tid}), 15, |st, _| {
            st.set_notice("已请求取消任务", "info");
            st.refresh_overview();
            st.refresh_ledger();
        });
    }

    pub fn task_lifecycle_busy_action(&self, task_id: &str) -> Option<&'static str> {
        if task_id.is_empty() {
            return None;
        }
        self.gates.lifecycle_busy.get().get(task_id).copied()
    }

    pub fn is_task_lifecycle_busy(&self, task_id: &str) -> bool {
        self.task_lifecycle_busy_action(task_id).is_some()
    }

    pub(crate) fn try_begin_lifecycle_action(&self, task_id: &str, action: &'static str) -> bool {
        if task_id.is_empty()
            || self
                .gates
                .lifecycle_busy
                .get_untracked()
                .contains_key(task_id)
        {
            return false;
        }
        let mut acquired = false;
        self.gates.lifecycle_busy.update(|map| {
            if !map.contains_key(task_id) {
                map.insert(task_id.to_string(), action);
                acquired = true;
            }
        });
        acquired
    }

    pub(crate) fn finish_lifecycle_action(&self, task_id: &str) {
        if task_id.is_empty() {
            return;
        }
        self.gates.lifecycle_busy.update(|map| {
            map.remove(task_id);
        });
    }

    pub fn interrupt_turn(&self, task_id: &str) {
        if !self.try_begin_lifecycle_action(task_id, "interrupt") {
            return;
        }
        let tid = task_id.to_string();
        let tid_done = tid.clone();
        self.rpc_silent::<Value, _>(
            "turn.interrupt",
            json!({"taskId": tid}),
            15,
            move |st, res| {
                st.finish_lifecycle_action(&tid_done);
                if let Err(e) = res {
                    st.set_notice(format!("中断轮次失败: {e}"), "bad");
                } else {
                    st.set_notice("已停止当前轮次", "info");
                    st.refresh_overview();
                    st.refresh_ledger();
                }
            },
        );
    }

    pub fn pause_or_resume_task(&self, task_id: &str, pause: bool) {
        let action = if pause { "pause" } else { "resume" };
        if !self.try_begin_lifecycle_action(task_id, action) {
            return;
        }
        let method = if pause { "task.pause" } else { "task.resume" };
        let ok_msg = if pause {
            "任务已暂停"
        } else {
            "任务已恢复运行"
        };
        let tid_done = task_id.to_string();
        self.rpc_silent::<Value, _>(method, json!({"taskId": task_id}), 15, move |st, res| {
            st.finish_lifecycle_action(&tid_done);
            if let Err(e) = res {
                st.set_notice(format!("操作失败: {e}"), "bad");
            } else {
                st.set_notice(ok_msg, "info");
                st.refresh_overview();
                st.refresh_ledger();
            }
        });
    }

    pub fn retry_task(&self, task_id: &str) {
        if !self.try_begin_lifecycle_action(task_id, "retry") {
            return;
        }
        let tid = task_id.to_string();
        let tid_done = tid.clone();
        self.rpc_silent::<Value, _>("task.retry", json!({"taskId": tid}), 15, move |st, res| {
            st.finish_lifecycle_action(&tid_done);
            if let Err(e) = res {
                st.set_notice(format!("重试任务失败: {e}"), "bad");
            } else {
                st.set_notice("已重新发起任务执行", "info");
                st.refresh_overview();
                st.refresh_ledger();
            }
        });
    }

    pub fn run_verify(&self, task_id: &str) {
        if !self.try_begin_lifecycle_action(task_id, "verify") {
            return;
        }
        let tid = task_id.to_string();
        let tid_done = tid.clone();
        self.set_notice("正在执行独立验证…", "info");
        self.rpc_silent::<Value, _>("verify.run", json!({"taskId": tid}), 60, move |st, res| {
            st.finish_lifecycle_action(&tid_done);
            match res {
                Ok(v) => {
                    let status = v.get("status").and_then(Value::as_str).unwrap_or("unknown");
                    let summary = v.get("summary").and_then(Value::as_str).unwrap_or("");
                    let (msg, tone) = crate::ui_copy::format_verify_run_notice(status, summary);
                    st.set_notice(msg, tone);
                    st.refresh_overview();
                    st.refresh_ledger();
                }
                Err(e) => st.set_notice(format!("验证执行失败: {e}"), "bad"),
            }
        });
    }

    pub fn set_task_archived(&self, task_id: &str, archived: bool) {
        let action = if archived { "archive" } else { "restore" };
        if !self.try_begin_lifecycle_action(task_id, action) {
            return;
        }
        let tid = task_id.to_string();
        let tid_done = tid.clone();
        self.rpc_silent::<Value, _>(
            "task.archive",
            json!({"taskId": tid, "archived": archived}),
            15,
            move |st, res| {
                st.finish_lifecycle_action(&tid_done);
                match res {
                    Ok(_) => {
                        st.set_notice(
                            if archived {
                                "任务已归档"
                            } else {
                                "任务已恢复到列表"
                            },
                            "ok",
                        );
                        st.refresh_overview();
                        st.refresh_ledger();
                    }
                    Err(e) => {
                        let msg = e.to_string();
                        if archived && msg.contains("WORKTREE_DIRTY") {
                            st.set_notice(
                                "归档被阻止：Worktree 存在未提交或未合并改动，请先清理或在资源页强制移除",
                                "warn",
                            );
                        } else {
                            st.set_notice(
                                format!("{}失败: {msg}", if archived { "归档" } else { "恢复" }),
                                "bad",
                            );
                        }
                    }
                }
            },
        );
    }

    pub fn open_task_worktree_in_finder(&self) {
        let ledger = self.mission.ledger.get();
        let task = &ledger.task;
        let target = task
            .worktree_path
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&task.effective_cwd);
        self.open_path_in_finder(target);
    }

    pub fn remove_task_worktree(&self, task_id: &str, force: bool) {
        if task_id.is_empty() {
            return;
        }
        self.remove_worktree("", Some(task_id), force);
    }

    pub fn checkpoint_by_id(&self, checkpoint_id: &str) -> Option<Checkpoint> {
        if checkpoint_id.is_empty() {
            return None;
        }
        self.mission
            .ledger
            .get()
            .checkpoints
            .iter()
            .find(|c| c.id == checkpoint_id)
            .cloned()
    }

    pub fn checkpoint_for_verification(&self, v: &VerificationRecord) -> Option<Checkpoint> {
        let ledger = self.mission.ledger.get();
        if let Some(rid) = v.run_id.as_deref()
            && let Some(found) = ledger.checkpoints.iter().find(|c| c.run_id == rid)
        {
            return Some(found.clone());
        }
        ledger
            .checkpoints
            .iter()
            .find(|c| c.attempt == v.attempt)
            .cloned()
    }

    pub fn request_rewind(&self, cp: Checkpoint) {
        if !self.mission.ledger.get().is_git_repo {
            self.set_notice("当前工作区不是 Git 仓库，无法执行回退", "warn");
            return;
        }
        self.gates.rewind_target_checkpoint.set(Some(cp));
        self.gates.rewind_modal_open.set(true);
    }

    pub fn cancel_rewind(&self) {
        if self.gates.rewind_busy.get() {
            return;
        }
        self.gates.rewind_modal_open.set(false);
        self.gates.rewind_target_checkpoint.set(None);
    }

    pub fn confirm_rewind(&self) {
        if self.gates.rewind_busy.get() {
            return;
        }
        let tid = self.nav.selected_id.get();
        let Some(cp) = self.gates.rewind_target_checkpoint.get() else {
            return;
        };
        if tid.is_empty() || cp.id.is_empty() {
            return;
        }
        self.gates.rewind_busy.set(true);
        let attempt = cp.attempt;
        self.rpc_silent::<Value, _>(
            "task.rewind",
            json!({"taskId": tid, "checkpointId": cp.id}),
            30,
            move |st, res| {
                st.gates.rewind_busy.set(false);
                match res {
                    Ok(_) => {
                        st.gates.rewind_modal_open.set(false);
                        st.gates.rewind_target_checkpoint.set(None);
                        st.set_notice(
                            format!("已回退工作区到第 {attempt} 轮快照（对话历史已保留）"),
                            "ok",
                        );
                        st.refresh_overview();
                        st.refresh_ledger();
                        st.load_timeline();
                        st.load_diff();
                    }
                    Err(e) => {
                        st.set_notice(format!("回退失败: {e}"), "bad");
                    }
                }
            },
        );
    }

    pub fn request_fork(&self, cp: Checkpoint) {
        if !self.mission.ledger.get().is_git_repo {
            self.set_notice("当前工作区不是 Git 仓库，无法从快照分叉", "warn");
            return;
        }
        let base_title = self.mission.ledger.get().task.title.clone();
        let default_title = if base_title.trim().is_empty() {
            format!("Fork #{}", cp.attempt)
        } else {
            format!("{base_title} (Fork #{})", cp.attempt)
        };
        self.gates.fork_title.set(default_title);
        self.gates.fork_prompt.set(String::new());
        self.gates.fork_target_checkpoint.set(Some(cp));
        self.gates.fork_modal_open.set(true);
    }

    pub fn cancel_fork(&self) {
        if self.gates.fork_busy.get() {
            return;
        }
        self.gates.fork_modal_open.set(false);
        self.gates.fork_target_checkpoint.set(None);
        self.gates.fork_title.set(String::new());
        self.gates.fork_prompt.set(String::new());
    }

    pub fn confirm_fork(&self) {
        if self.gates.fork_busy.get() {
            return;
        }
        let tid = self.nav.selected_id.get();
        let Some(cp) = self.gates.fork_target_checkpoint.get() else {
            return;
        };
        if tid.is_empty() || cp.id.is_empty() {
            return;
        }
        let mut params = json!({
            "taskId": tid,
            "checkpointId": cp.id,
        });
        let title = self.gates.fork_title.get();
        if !title.trim().is_empty() {
            params["title"] = json!(title.trim());
        }
        let prompt = self.gates.fork_prompt.get();
        if !prompt.trim().is_empty() {
            params["prompt"] = json!(prompt.trim());
        }
        self.gates.fork_busy.set(true);
        let attempt = cp.attempt;
        self.rpc_silent::<Value, _>("task.fork", params, 30, move |st, res| {
            st.gates.fork_busy.set(false);
            match res {
                Ok(v) => {
                    st.gates.fork_modal_open.set(false);
                    st.gates.fork_target_checkpoint.set(None);
                    st.gates.fork_title.set(String::new());
                    st.gates.fork_prompt.set(String::new());
                    let new_id = v
                        .get("task")
                        .and_then(|t| t.get("id"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    st.set_notice(
                        format!("已从第 {attempt} 轮快照创建分叉任务（原任务未受影响）"),
                        "ok",
                    );
                    st.refresh_overview();
                    if !new_id.is_empty() {
                        st.select_task(&new_id);
                    }
                }
                Err(e) => {
                    st.set_notice(format!("分叉失败: {e}"), "bad");
                }
            }
        });
    }

    pub fn preview_capsule(&self) {
        if self.capsule.capsule_loading.get() {
            return;
        }
        let tid = self.nav.selected_id.get();
        if tid.is_empty() {
            return;
        }
        let tid_check = tid.clone();
        let driver = self.capsule.capsule_driver.get();
        let driver = if driver.is_empty() {
            "omp-rpc".to_string()
        } else {
            driver
        };
        self.capsule.capsule_loading.set(true);
        self.rpc_silent::<Value, _>(
            "context.preview",
            json!({"taskId": tid, "targetDriverKind": driver}),
            20,
            move |st, res| {
                st.capsule.capsule_loading.set(false);
                if st.nav.selected_id.get() != tid_check {
                    return;
                }
                match res {
                    Ok(v) => {
                        let md = v
                            .get("summaryMarkdown")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let est = v
                            .get("estimatedTokens")
                            .and_then(Value::as_i64)
                            .unwrap_or(0);
                        let omit = v.get("omittedCount").and_then(Value::as_i64).unwrap_or(0);
                        let preview =
                            workstation_desktop_core::format_capsule_preview(md, est, omit);
                        st.capsule.capsule_md.set(preview.markdown);
                        st.capsule.capsule_meta.set(preview.meta_text);
                    }
                    Err(e) => {
                        st.set_notice(format!("胶囊预览失败: {e}"), "bad");
                    }
                }
            },
        );
    }
}
