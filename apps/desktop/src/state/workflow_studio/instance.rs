use super::StudioRuntimeRow;
use super::helpers::{runtime_row_from_wf_node, wf_nodes_to_studio_nodes};
use crate::state::*;
use crate::studio_model as m;
use std::collections::{HashMap, HashSet};
use workstation_desktop_core::{
    ApplyImpactInput, ApplyModifiedNode, ApplyPrecheckError, ModalKind, StudioEvent, StudioIntent,
    analyze_apply_impact, check_apply_preconditions,
};

impl Store {
    // ---------- Instance graph actions ----------

    pub fn load_studio_instance(&self, task_id: &str) {
        if task_id.is_empty() {
            return;
        }
        let s = &self.wf_studio;
        s.mode.set("instance".into());
        s.instance_task_id.set(task_id.to_string());
        self.wf_studio.busy.set(true);
        let my_seq = self.infra.studio_req_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let tid = task_id.to_string();
        self.rpc_silent::<WfGraphResp, _>(
            "workflow.getGraph",
            json!({ "taskId": task_id }),
            20,
            move |st, res| {
                if st.infra.studio_req_seq.load(Ordering::SeqCst) != my_seq {
                    return;
                }
                st.wf_studio.busy.set(false);
                let cur_target = if !st.wf_studio.instance_task_id.get().is_empty() {
                    st.wf_studio.instance_task_id.get()
                } else {
                    st.nav.selected_id.get()
                };
                match res {
                    Ok(g) => {
                        if g.task_id != cur_target && g.task_id != tid {
                            return;
                        }
                        st.apply_instance_graph_resp(&g, true);
                    }
                    Err(e) => st.set_notice(format!("加载实例工作流图失败: {}", e.message), "bad"),
                }
            },
        );
        self.refresh_studio_graph_history();
    }

    pub fn apply_instance_graph_resp(&self, g: &WfGraphResp, reset_view: bool) {
        let s = &self.wf_studio;
        s.mode.set("instance".into());
        s.instance_task_id.set(g.task_id.clone());
        let title = {
            let ov = self.nav.overview.get();
            ov.missions
                .iter()
                .find(|m| m.id == g.task_id)
                .map(|m| m.title.clone())
                .unwrap_or_else(|| g.task_id.clone())
        };
        s.instance_task_title.set(title);
        s.instance_cwd.set(g.cwd.clone());
        s.instance_verify.set(g.verify_commands.clone());
        s.instance_has_mobile.set(g.has_parent_mobile);
        s.instance_source_tpl_id
            .set(g.source_template_id.clone().unwrap_or_default());
        s.instance_source_tpl_ver
            .set(g.source_template_version.unwrap_or(0));
        s.instance_supported.set(g.supported);
        if !g.supported {
            self.infra.studio_history_seq.fetch_add(1, Ordering::SeqCst);
            s.graph_history.set(Vec::new());
            s.nodes.set(Vec::new());
            self.bump_studio_topology_and_cards();
            s.baseline_nodes.set(Vec::new());
            s.server_nodes_snapshot.set(Vec::new());
            s.positions.set(HashMap::new());
            s.graph_dirty.set(false);
            self.studio_reset_core_doc_from_signals(false);
            self.studio_set_banner_info(
                "当前任务不是 workflow 模式，没有动态工作流图。你可以从模板创建一个工作流任务。"
                    .into(),
            );
            return;
        }
        let nodes = wf_nodes_to_studio_nodes(&g.nodes);
        let map: HashMap<String, StudioRuntimeRow> = g
            .nodes
            .iter()
            .map(|n| {
                let id = if n.node_id.is_empty() {
                    n.id.clone()
                } else {
                    n.node_id.clone()
                };
                (id, runtime_row_from_wf_node(n))
            })
            .collect();
        s.runtime_map.set(map);
        s.base_graph_version.set(g.graph_version);
        s.server_graph_version.set(g.graph_version);
        let gname = if g.name.trim().is_empty() {
            format!("任务工作流（图 v{}）", g.graph_version)
        } else {
            g.name.clone()
        };
        let mp = if g.max_parallel > 0 {
            g.max_parallel.to_string()
        } else {
            "3".into()
        };
        let layout = if g.layout.is_object()
            && g.layout
                .get("nodes")
                .and_then(Value::as_object)
                .map(|o| !o.is_empty())
                .unwrap_or(false)
        {
            g.layout.clone()
        } else {
            // Merge current positions if already viewing this task so refresh doesn't jump nodes.
            let cur_pos = s.positions.get();
            if g.task_id == s.instance_task_id.get() && !cur_pos.is_empty() && !reset_view {
                let vp = s.viewport.get();
                m::layout_value(&cur_pos, &nodes, vp.pan_x, vp.pan_y, vp.zoom)
            } else {
                json!({ "nodes": {} })
            }
        };
        if reset_view {
            self.load_doc_into_canvas(nodes.clone(), &layout, gname, mp, true);
        }
        if !reset_view {
            self.studio_apply_polled_remote_graph(g);
        }
        self.studio_recompute_local_validation();
    }

    pub fn studio_refresh_instance_runtime(&self) {
        let s = &self.wf_studio;
        if s.mode.get() != "instance" {
            return;
        }
        let tid = s.instance_task_id.get();
        if tid.is_empty() {
            return;
        }
        let my_seq = self.infra.studio_rt_seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.rpc_silent::<WfGraphResp, _>(
            "workflow.getGraph",
            json!({ "taskId": tid }),
            15,
            move |st, res| {
                if st.infra.studio_rt_seq.load(Ordering::SeqCst) != my_seq {
                    return;
                }
                if let Ok(g) = res {
                    if st.wf_studio.instance_task_id.get() != g.task_id
                        || st.wf_studio.mode.get() != "instance"
                    {
                        return;
                    }
                    st.apply_instance_graph_resp(&g, false);
                }
            },
        );
    }

    pub fn refresh_studio_graph_history(&self) {
        let tid = self.wf_studio.instance_task_id.get();
        if tid.is_empty() {
            return;
        }
        let my_seq = self.infra.studio_history_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let tid_c = tid.clone();
        self.rpc_silent::<GraphHistoryResp, _>(
            "workflow.history",
            json!({ "taskId": tid, "limit": 30 }),
            15,
            move |st, res| {
                if st.infra.studio_history_seq.load(Ordering::SeqCst) != my_seq
                    || st.wf_studio.instance_task_id.get() != tid_c
                {
                    return;
                }
                if let Ok(r) = res {
                    st.wf_studio.graph_history.set(r.versions);
                }
            },
        );
    }

    pub fn studio_request_apply_instance(&self, start: bool) {
        self.flush_studio_local_validation_if_pending();
        let s = &self.wf_studio;
        let validation = s.validation.get();
        if let Err(err) = check_apply_preconditions(
            &s.instance_task_id.get(),
            start,
            validation.ok,
            validation.errors.len(),
        ) {
            if matches!(err, ApplyPrecheckError::ValidationFailed { .. }) {
                self.studio_select_right_tab("check");
            }
            self.set_notice(err.notice_message(), "warn");
            return;
        }

        let cur_nodes = s.nodes.get();
        let server_nodes = s.server_nodes_snapshot.get();
        let diff = m::compute_local_diff(&server_nodes, &cur_nodes);
        let runtime = s.runtime_map.get();

        let locked_node_ids: HashSet<String> = server_nodes
            .iter()
            .filter(|n| n.is_locked_flag())
            .map(|n| n.id.clone())
            .collect();
        let runtime_statuses: HashMap<String, String> = runtime
            .iter()
            .map(|(id, row)| (id.clone(), row.status.clone()))
            .collect();
        let modified: Vec<ApplyModifiedNode> = diff
            .modified
            .iter()
            .map(|mnode| {
                let base_n = server_nodes.iter().find(|n| n.id == mnode.id);
                let cur_n = cur_nodes.iter().find(|n| n.id == mnode.id);
                let exec_params_changed = match (base_n, cur_n) {
                    (Some(b), Some(c)) => m::exec_params_changed(b, c),
                    _ => false,
                };
                ApplyModifiedNode {
                    id: mnode.id.clone(),
                    exec_params_changed,
                    depends_on_changed: mnode.fields.iter().any(|f| f == "dependsOn"),
                }
            })
            .collect();

        let impact = analyze_apply_impact(&ApplyImpactInput {
            removed_nodes: diff.removed_nodes.clone(),
            removed_edges_count: diff.removed_edges.len(),
            modified,
            locked_node_ids,
            runtime_statuses,
            diff_summary_text: diff.summary_text(),
            diff_detail_lines: diff.detail_lines(),
        });

        if !impact.needs_confirm {
            self.studio_do_apply_instance(start, true, false, false);
            return;
        }

        s.apply_summary_text.set(impact.summary_text);
        s.apply_pending_start.set(start);
        s.apply_reset_changed_done.set(true);
        s.apply_reset_downstream.set(false);
        s.busy.set(false);
        self.studio_open_modal_core(ModalKind::ApplyConfirm);
    }

    pub fn studio_confirm_apply_modal(&self) {
        let s = &self.wf_studio;
        let start = s.apply_pending_start.get();
        let rcd = s.apply_reset_changed_done.get();
        let rds = s.apply_reset_downstream.get();
        self.studio_do_apply_instance(start, rcd, rds, true);
    }

    fn studio_do_apply_instance(
        &self,
        start: bool,
        reset_changed_done: bool,
        reset_downstream: bool,
        confirmed: bool,
    ) {
        self.flush_studio_local_validation_if_pending();
        let s = &self.wf_studio;
        let busy_applying = {
            self.wf_studio
                .studio_core
                .lock()
                .map(|c| c.apply_saving())
                .unwrap_or(false)
        };
        if busy_applying {
            return;
        }
        let tid = s.instance_task_id.get();
        if tid.is_empty() {
            return;
        }

        let cur_nodes = s.nodes.get();
        let server_nodes = s.server_nodes_snapshot.get();
        let diff = m::compute_local_diff(&server_nodes, &cur_nodes);
        let runtime = s.runtime_map.get();
        let is_done_rt = |id: &str| -> bool {
            runtime
                .get(id)
                .map(|r| matches!(r.status.as_str(), "done" | "skipped"))
                .unwrap_or(false)
        };

        let mut reset_ids: Vec<String> = Vec::new();
        if confirmed || reset_changed_done {
            for mnode in &diff.modified {
                let b = server_nodes.iter().find(|n| n.id == mnode.id);
                let c = cur_nodes.iter().find(|n| n.id == mnode.id);
                let exec_ch = match (b, c) {
                    (Some(bn), Some(cn)) => m::exec_params_changed(bn, cn),
                    _ => false,
                };
                if is_done_rt(&mnode.id) && ((exec_ch && reset_changed_done) || reset_downstream) {
                    reset_ids.push(mnode.id.clone());
                }
            }
        }
        if confirmed && reset_downstream {
            for mnode in &diff.modified {
                for d in m::downstream_closure_local(&cur_nodes, &mnode.id) {
                    if is_done_rt(&d) && !reset_ids.contains(&d) {
                        reset_ids.push(d);
                    }
                }
            }
        }
        reset_ids = m::dedup_strings(&reset_ids);

        let mut cancel_ids: Vec<String> = Vec::new();
        if confirmed {
            for id in diff
                .removed_nodes
                .iter()
                .map(|s| s.as_str())
                .chain(diff.modified.iter().map(|m| m.id.as_str()))
            {
                if runtime
                    .get(id)
                    .map(|r| r.status == "running")
                    .unwrap_or(false)
                    && !cancel_ids.iter().any(|x| x == id)
                {
                    cancel_ids.push(id.to_string());
                }
            }
        }

        let opts = workstation_domain::planner::ApplySpecOptions {
            reset_done_ids: reset_ids,
            reset_changed_done,
            force_locked: confirmed,
            cancel_node_ids: cancel_ids,
            detach_removed: false,
        };
        let win = self.studio_window_hint();
        self.studio_dispatch(
            StudioEvent::Intent(StudioIntent::Apply { start, opts }),
            &win,
        );
    }

    pub fn studio_rebase_to_latest_server(&self) {
        let win = self.studio_window_hint();
        self.studio_rebase_to_latest_server_in_window(&win);
    }

    pub fn studio_request_discard_local_edits(&self) {
        let tid = self.wf_studio.instance_task_id.get();
        if tid.is_empty() {
            return;
        }
        self.wf_studio.graph_dirty.set(false);
        self.wf_studio.draft_dirty.set(false);
        self.load_studio_instance(&tid);
    }

    pub fn studio_compare_graph_version(&self, gv: i64) {
        let tid = self.wf_studio.instance_task_id.get();
        if tid.is_empty() {
            return;
        }
        self.rpc_silent::<Value, _>(
            "workflow.getVersion",
            json!({ "taskId": tid, "graphVersion": gv }),
            15,
            move |st, res| match res {
                Ok(v) => {
                    let spec = v.get("spec").cloned().unwrap_or(Value::Null);
                    let hist_nodes: Vec<m::StudioNodeSpec> = spec
                        .get("nodes")
                        .and_then(Value::as_array)
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| {
                                    serde_json::from_value::<m::StudioNodeSpec>(x.clone()).ok()
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    let diff = m::compute_local_diff(&hist_nodes, &st.wf_studio.nodes.get());
                    st.wf_studio.history_diff_title.set(format!(
                        "图 v{} → 当前画布（{}）",
                        gv,
                        diff.summary_text()
                    ));
                    st.wf_studio.history_diff_lines.set(diff.detail_lines());
                }
                Err(e) => st.set_notice(format!("读取图版本失败: {}", e.message), "bad"),
            },
        );
    }

    pub fn studio_rollback_graph_version(&self, gv: i64) {
        let s = &self.wf_studio;
        let tid = s.instance_task_id.get();
        if tid.is_empty() || s.busy.get() {
            return;
        }
        s.busy.set(true);
        self.rpc_silent::<Value, _>(
            "workflow.rollback",
            json!({
                "taskId": tid, "targetGraphVersion": gv, "expectedGraphVersion": s.base_graph_version.get(),
                "start": false,
            }),
            20,
            move |st, res| {
                st.wf_studio.busy.set(false);
                match res {
                    Ok(v) => {
                        let ngv = v.get("graphVersion").and_then(Value::as_i64).unwrap_or(0);
                        st.set_notice(format!("已回滚到图 v{} 的拓扑并生成新图版本 v{}（未自动触发重跑，可检查后再运行）", gv, ngv), "ok");
                        st.load_studio_instance(&st.wf_studio.instance_task_id.get());
                    }
                    Err(e) => {
                        if e.code == "VERSION_CONFLICT" {
                            st.set_notice("图版本已变化导致回滚冲突，请刷新历史后重试", "warn");
                        } else {
                            st.set_notice(format!("回滚失败: {}", e.message), "bad");
                        }
                    }
                }
            },
        );
    }

    pub fn studio_open_launch_modal(&self) {
        self.flush_studio_local_validation_if_pending();
        let s = &self.wf_studio;
        let v = s.validation.get();
        if !v.ok {
            self.studio_select_right_tab("check");
            self.set_notice(
                format!("预检存在 {} 个错误，请先修复再新建任务", v.errors.len()),
                "warn",
            );
            return;
        }
        if s.launch_cwd.get().trim().is_empty() {
            let cwd = if s.mode.get() == "instance" && !s.instance_cwd.get().is_empty() {
                s.instance_cwd.get()
            } else {
                self.launch.launch_cwd.get()
            };
            s.launch_cwd.set(cwd);
        }
        if s.launch_verify.get().trim().is_empty() && !s.instance_verify.get().is_empty() {
            s.launch_verify.set(s.instance_verify.get().join("\n"));
        }
        s.busy.set(false);
        self.studio_open_modal_core(ModalKind::Launch);
    }

    pub fn studio_confirm_launch(&self) {
        self.flush_studio_local_validation_if_pending();
        let s = &self.wf_studio;
        if s.busy.get() {
            return;
        }
        let goal = s.launch_goal.get().trim().to_string();
        if goal.is_empty() {
            self.set_notice("请填写任务总目标（会注入到 {{goal}} 变量）", "warn");
            return;
        }
        if !s.validation.get().ok {
            self.studio_close_modal_core(ModalKind::Launch);
            self.studio_select_right_tab("check");
            self.set_notice("图预检存在错误，请先修复", "warn");
            return;
        }
        s.busy.set(true);
        let vc = m::split_commands_text(&s.launch_verify.get());
        let mut params = json!({
            "goal": goal, "mode": "workflow",
            "workflowSpec": self.build_studio_spec_value(),
            "workflowLayout": self.build_studio_layout_value(),
            "driverKind": if s.launch_driver.get().trim().is_empty() { "omp-rpc".to_string() } else { s.launch_driver.get().trim().to_string() },
            "isolationMode": if s.launch_iso.get().trim().is_empty() { "in-place".to_string() } else { s.launch_iso.get() },
            "autonomyProfile": s.launch_auto.get(),
            "autoStart": s.launch_autostart.get(),
            "idempotencyKey": format!("studio-launch-{}", now_ms()),
        });
        let cwd = s.launch_cwd.get().trim().to_string();
        if !cwd.is_empty() {
            params["cwd"] = json!(cwd);
        }
        if !vc.is_empty() {
            params["verifyCommands"] = json!(vc);
        }
        if let Ok(b) = s.launch_budget.get().trim().parse::<f64>()
            && b > 0.0
        {
            params["budgetUsd"] = json!(b);
        }
        if s.mode.get() == "template" && !s.current_tpl_id.get().is_empty() {
            params["templateId"] = json!(s.current_tpl_id.get());
            if s.current_tpl_head_version.get() > 0 {
                params["templateVersion"] = json!(s.current_tpl_head_version.get());
            }
        }
        self.rpc_silent::<Value, _>("workstation.launch", params, 30, move |st, res| {
            st.wf_studio.busy.set(false);
            match res {
                Ok(v) => {
                    let tid = v
                        .get("taskId")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if tid.is_empty() {
                        st.set_notice("启动响应缺少 taskId", "bad");
                        return;
                    }
                    st.studio_close_modal_core(ModalKind::Launch);
                    st.refresh_studio_templates();
                    st.select_task(&tid);
                    st.mission.detail_tab.set("context".to_string());
                    st.capsule.ctx_subtab.set("dag".to_string());
                    let auto = v.get("started").and_then(Value::as_bool).unwrap_or(false);
                    st.set_notice(
                        format!(
                            "已用当前编排图创建工作流任务 {}（{}）",
                            tid,
                            if auto {
                                "已进入自主执行"
                            } else {
                                "已创建待启动"
                            }
                        ),
                        "ok",
                    );
                    st.refresh_overview();
                    st.refresh_ledger();
                }
                Err(e) => st.set_notice(format!("从图新建任务失败: {}", e.message), "bad"),
            }
        });
    }

    pub fn studio_run_server_preflight_now(&self) {
        self.send_server_preflight_rpc(true);
    }

    fn send_server_preflight_rpc(&self, show_feedback: bool) {
        let s = &self.wf_studio;
        if self.infra.studio_val_inflight.load(Ordering::SeqCst) {
            return;
        }
        self.infra.studio_val_inflight.store(true, Ordering::SeqCst);
        self.infra.studio_val_dirty.store(false, Ordering::SeqCst);
        self.infra
            .studio_last_val_req_ms
            .store(now_ms(), Ordering::SeqCst);
        let doc_epoch = self.infra.studio_doc_epoch.load(Ordering::SeqCst);
        let mode = if s.mode.get() == "instance" {
            "instance"
        } else {
            "template"
        };
        let cwd = if s.mode.get() == "instance" {
            s.instance_cwd.get()
        } else {
            s.launch_cwd.get()
        };
        let verify = if s.mode.get() == "instance" {
            s.instance_verify.get()
        } else {
            Vec::new()
        };
        let spec = self.build_studio_spec_value();
        self.rpc_silent::<Value, _>(
            "workflow.validate",
            json!({ "spec": spec, "mode": mode, "cwd": cwd, "verifyCommands": verify, "hasParentMobile": s.instance_has_mobile.get() }),
            15,
            move |st, res| {
                st.infra.studio_val_inflight.store(false, Ordering::SeqCst);
                if let Ok(v) = res {
                    if let Some(arr) = v.get("detectedCommands").and_then(Value::as_array) {
                        let cmds: Vec<String> = arr.iter().filter_map(Value::as_str).map(|s| s.to_string()).collect();
                        if st.wf_studio.detected_commands.get() != cmds {
                            st.wf_studio.detected_commands.set(cmds);
                            st.studio_recompute_local_validation();
                        }
                    }
                    // Apply server cross-check only if document has not changed since request.
                    if doc_epoch == st.infra.studio_doc_epoch.load(Ordering::SeqCst)
                        && let Ok(parsed) = serde_json::from_value::<WorkflowValidation>(v)
                    {
                        st.set_studio_validation(parsed);
                    }
                    if show_feedback { st.set_notice("服务端预检已完成（含目录验收命令探测）", "ok"); }
                } else if show_feedback {
                    st.set_notice("服务端预检暂不可用（后台版本可能较旧），当前展示本地预检结果", "warn");
                }
            },
        );
    }

    /// Driven every ~110ms from Store::engine_tick.
    pub fn tick_workflow_studio(&self) {
        let s = &self.wf_studio;
        let active = self.nav.active_tab.get() == "workflow_studio" || s.window_open.get();
        if !active {
            return;
        }
        let now = now_ms();
        let dragging = self.infra.studio_drag.lock().unwrap().is_some();

        // 0. Debounced local preflight validation for lightweight inspector text edits.
        let local_val_due = self.infra.studio_local_val_due_ms.load(Ordering::SeqCst);
        if !dragging && local_val_due > 0 && now >= local_val_due {
            self.infra
                .studio_local_val_due_ms
                .store(0, Ordering::SeqCst);
            self.studio_recompute_local_validation();
        }

        // 1. Debounced template draft autosave (never touches builtin or unpublished in-memory id).
        let autosave_due = self.infra.studio_autosave_due_ms.load(Ordering::SeqCst);
        if !dragging && autosave_due > 0 && now >= autosave_due {
            if s.mode.get() == "template"
                && !s.current_tpl_builtin.get()
                && !s.current_tpl_id.get().is_empty()
                && s.draft_dirty.get()
                && self.studio_can_autosave_now()
            {
                self.infra.studio_autosave_due_ms.store(0, Ordering::SeqCst);
                self.save_studio_draft_now(true);
            } else if !s.draft_dirty.get() {
                self.infra.studio_autosave_due_ms.store(0, Ordering::SeqCst);
            }
        }

        // 2. Debounced instance layout save (never bumps graph_version).
        let layout_due = self.infra.studio_layout_due_ms.load(Ordering::SeqCst);
        if !dragging && layout_due > 0 && now >= layout_due {
            self.infra.studio_layout_due_ms.store(0, Ordering::SeqCst);
            if s.mode.get() == "instance" && !s.instance_task_id.get().is_empty() {
                self.studio_dispatch(StudioEvent::Intent(StudioIntent::SaveLayout), "main");
            } else {
                s.layout_dirty.set(false);
            }
        }

        // 3. Debounced authoritative server preflight cross-check.
        if self.infra.studio_val_dirty.load(Ordering::SeqCst)
            && now.saturating_sub(self.infra.studio_last_val_edit_ms.load(Ordering::SeqCst)) >= 750
            && now.saturating_sub(self.infra.studio_last_val_req_ms.load(Ordering::SeqCst)) >= 1200
        {
            self.send_server_preflight_rpc(false);
        }

        // 4. Periodic instance runtime overlay poll (updates statuses without clobbering local edits).
        if s.mode.get() == "instance"
            && !s.instance_task_id.get().is_empty()
            && now.saturating_sub(self.infra.studio_last_poll_ms.load(Ordering::SeqCst)) >= 2500
        {
            self.infra.studio_last_poll_ms.store(now, Ordering::SeqCst);
            self.studio_refresh_instance_runtime();
            self.refresh_studio_graph_history();
        }
    }
}

impl Store {
    pub fn studio_retry_live_node(&self, node_id: &str, include_downstream: bool) {
        let s = &self.wf_studio;
        let tid = s.instance_task_id.get();
        if tid.is_empty() || s.busy.get() {
            return;
        }
        s.busy.set(true);
        let mut params = json!({
            "taskId": tid,
            "ops": [{ "op": "retryNode", "nodeId": node_id, "includeDownstream": include_downstream }],
            "actor": "desktop-nsh-studio", "reason": "实例画布立即重跑节点",
            "idempotencyKey": format!("studio-live-retry-{}-{}", tid, now_ms()),
        });
        let gv = s.server_graph_version.get();
        if gv > 0 {
            params["expectedGraphVersion"] = json!(gv);
        }
        self.rpc_silent::<Value, _>("workflow.mutate", params, 20, move |st, res| {
            st.wf_studio.busy.set(false);
            match res {
                Ok(_) => {
                    st.set_notice("已提交节点重跑（立即作用于线上实例）", "ok");
                    st.studio_refresh_instance_runtime();
                    st.refresh_studio_graph_history();
                    st.refresh_ledger();
                }
                Err(e) => st.set_notice(format!("重跑失败: {}", e.message), "bad"),
            }
        });
    }

    pub fn studio_request_cancel_live_node(&self, node_id: &str) {
        let s = &self.wf_studio;
        let tid = s.instance_task_id.get();
        if tid.is_empty() || s.busy.get() || node_id.is_empty() {
            return;
        }
        let Some(row) = s.runtime_map.get().get(node_id).cloned() else {
            return;
        };
        if !matches!(row.status.as_str(), "running" | "queued") {
            return;
        }
        let title = s
            .nodes
            .get()
            .into_iter()
            .find(|n| n.id == node_id)
            .map(|n| n.title)
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| node_id.to_string());
        s.cancel_node_id.set(node_id.to_string());
        s.cancel_node_title.set(title);
        self.studio_open_modal_core(ModalKind::CancelLiveNode);
    }

    pub fn studio_confirm_cancel_live_node(&self) {
        let node_id = self.wf_studio.cancel_node_id.get();
        self.studio_close_modal_core(ModalKind::CancelLiveNode);
        if !node_id.is_empty() {
            self.studio_cancel_live_node(&node_id);
        }
    }

    pub fn studio_cancel_live_node(&self, node_id: &str) {
        let s = &self.wf_studio;
        let tid = s.instance_task_id.get();
        if tid.is_empty() || s.busy.get() {
            return;
        }
        s.busy.set(true);
        let mut params = json!({
            "taskId": tid,
            "ops": [{ "op": "cancelNode", "nodeId": node_id }],
            "actor": "desktop-nsh-studio", "reason": "实例画布立即取消节点（等待人工重跑）",
            "idempotencyKey": format!("studio-live-cancel-{}-{}", tid, now_ms()),
        });
        let gv = s.server_graph_version.get();
        if gv > 0 {
            params["expectedGraphVersion"] = json!(gv);
        }
        self.rpc_silent::<Value, _>("workflow.mutate", params, 20, move |st, res| {
            st.wf_studio.busy.set(false);
            match res {
                Ok(_) => {
                    st.set_notice(
                        "已取消该运行节点（节点进入已取消待恢复态，可随时重跑）",
                        "ok",
                    );
                    st.studio_refresh_instance_runtime();
                    st.refresh_ledger();
                }
                Err(e) => st.set_notice(format!("取消节点失败: {}", e.message), "bad"),
            }
        });
    }

    pub fn studio_save_instance_as_template(&self) {
        let tid = if self.wf_studio.mode.get() == "instance"
            && !self.wf_studio.instance_task_id.get().is_empty()
        {
            self.wf_studio.instance_task_id.get()
        } else {
            self.nav.selected_id.get()
        };
        if tid.is_empty() {
            self.set_notice("请先选择要另存为模板的任务", "warn");
            return;
        }
        self.rpc_silent::<WfGraphResp, _>(
            "workflow.getGraph",
            json!({ "taskId": tid }),
            15,
            move |st, res| match res {
                Ok(g) if g.supported => {
                    let s = &st.wf_studio;
                    let cur_nodes = s.nodes.get();
                    let (nodes, layout, name) = if s.mode.get() == "instance"
                        && s.instance_task_id.get() == tid
                        && !cur_nodes.is_empty()
                    {
                        let vp = s.viewport.get();
                        let pos_map = m::layout_value(
                            &s.positions.get(),
                            &cur_nodes,
                            vp.pan_x,
                            vp.pan_y,
                            vp.zoom,
                        );
                        (
                            cur_nodes,
                            pos_map,
                            format!(
                                "{} 模板",
                                if s.instance_task_title.get().is_empty() {
                                    "自定义工作流".into()
                                } else {
                                    s.instance_task_title.get()
                                }
                            ),
                        )
                    } else {
                        let ns = wf_nodes_to_studio_nodes(&g.nodes);
                        (
                            ns,
                            g.layout.clone(),
                            format!(
                                "工作流模板 {}",
                                crate::timeline::truncate_chars(&g.task_id, 10)
                            ),
                        )
                    };
                    st.load_doc_into_canvas(
                        nodes,
                        &layout,
                        name.clone(),
                        g.max_parallel.max(1).to_string(),
                        true,
                    );
                    let s = &st.wf_studio;
                    s.mode.set("template".into());
                    s.current_tpl_id.set(String::new());
                    s.current_tpl_builtin.set(false);
                    s.current_tpl_head_version.set(0);
                    s.current_tpl_updated_at.set(0);
                    s.published_spec.set(None);
                    s.loaded_from_draft.set(false);
                    s.left_tab.set("templates".into());
                    st.nav.active_tab.set("workflow_studio".to_string());
                    s.baseline_nodes.set(Vec::new());
                    s.baseline_name.set(String::new());
                    st.studio_sync_core_base_from_signals();
                    st.studio_open_save_as_modal();
                }
                Ok(_) => st.set_notice("该任务不是工作流模式，无法另存为工作流模板", "warn"),
                Err(e) => st.set_notice(format!("读取任务图失败: {}", e.message), "bad"),
            },
        );
    }
}
