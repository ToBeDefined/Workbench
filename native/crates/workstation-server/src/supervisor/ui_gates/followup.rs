use crate::AppState;
use crate::supervisor::Supervisor;
use crate::supervisor::helpers::short6;
use crate::types::*;
use crate::verify;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use workstation_application::supervisor_policy;
use workstation_domain::TaskStatus;

impl Supervisor {
    pub(crate) async fn handle_gate_resolved_followup(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        gate: &GateRecord,
    ) {
        self.notify_gate_resolved(gate.clone());
        let Some(tid) = &gate.task_id else { return };
        let choice = gate.choice.as_deref().unwrap_or("");
        let cur_status = state
            .store
            .get_task(tid)
            .await
            .ok()
            .flatten()
            .map(|t| t.status)
            .unwrap_or_default();
        if cur_status == "cancelled" && gate.kind != "permission" {
            return;
        }
        match gate.kind.as_str() {
            "stagnation" => self.followup_stagnation(state, tid, choice).await,
            "budget" => self.followup_budget(state, tid, gate, choice).await,
            "verify_required" => {
                self.followup_verify_required(state, tid, gate, choice)
                    .await
            }
            "plan_approval" => self.followup_plan_approval(state, gate, tid, choice).await,
            "interrupted" => self.followup_interrupted(state, tid, choice).await,
            "workflow_node_failed" => {
                self.followup_workflow_node_failed(state, tid, gate, choice, &cur_status)
                    .await
            }
            "workflow_approval" => {
                self.followup_workflow_approval(state, tid, choice, &cur_status)
                    .await
            }
            "infra_paused" | "pool_exhausted" | "device_busy" => {
                self.followup_infra_retry(state, tid, choice).await
            }
            _ => {}
        }
    }

    async fn followup_plan_approval(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        gate: &GateRecord,
        tid: &str,
        choice: &str,
    ) {
        let t_opt = state.store.get_task(tid).await.ok().flatten();
        let objective = t_opt
            .as_ref()
            .map(|t| t.objective.clone())
            .unwrap_or_default();
        if choice == "approve_implement" {
            let next_max = t_opt
                .as_ref()
                .map(|t| t.max_attempts.max(t.attempt + 4).clamp(1, 50))
                .unwrap_or(4);
            state
                .store
                .transition_task_status_with_patch(
                    tid,
                    TaskStatus::Ready,
                    json!({
                        "planPhase": "implementing",
                        "activeRunId": Value::Null,
                        "maxAttempts": next_max,
                    }),
                    None,
                )
                .await
                .ok();
            state
                .store
                .upsert_work_unit(tid, &format!("wu_{}_0", short6(tid)), "理解与设计", "done")
                .await
                .ok();
            state
                .store
                .upsert_work_unit(tid, &format!("wu_{}_1", short6(tid)), "代码实现", "running")
                .await
                .ok();
            self.emit_task_event(state, tid, "plan_approved", json!({ "gateId": gate.id }))
                .await;
            state.hub.publish_push(
                "overview",
                json!({ "reason": "plan_approved", "taskId": tid }),
            );
            let impl_prompt = supervisor_policy::build_plan_approved_prompt(&objective);
            self.ensure_loop_running(state.clone(), tid, Some(impl_prompt))
                .await
                .ok();
        } else if choice == "revise_plan" {
            let note = state
                .store
                .get_gate_note(&gate.id)
                .await
                .unwrap_or_default();
            let fb = if note.trim().is_empty() {
                "请重新审视代码库并完善分步执行计划。"
            } else {
                note.trim()
            };
            state
                .store
                .transition_task_status_with_patch(
                    tid,
                    TaskStatus::Ready,
                    json!({
                        "planPhase": "planning",
                        "activeRunId": Value::Null,
                    }),
                    None,
                )
                .await
                .ok();
            state
                .store
                .upsert_work_unit(
                    tid,
                    &format!("wu_{}_0", short6(tid)),
                    "理解与设计",
                    "running",
                )
                .await
                .ok();
            self.emit_task_event(
                state,
                tid,
                "plan_revision_requested",
                json!({ "gateId": gate.id, "feedback": fb }),
            )
            .await;
            state.hub.publish_push(
                "overview",
                json!({ "reason": "plan_revision_requested", "taskId": tid }),
            );
            let rev_prompt = supervisor_policy::build_plan_mode_prompt(&objective, Some(fb));
            self.ensure_loop_running(state.clone(), tid, Some(rev_prompt))
                .await
                .ok();
        } else if choice == "abort" {
            self.cancel_task(state, tid).await.ok();
        }
    }

    async fn followup_stagnation(self: &Arc<Self>, state: &Arc<AppState>, tid: &str, choice: &str) {
        if choice == "retry_new_direction" {
            let ma = state
                .store
                .get_task(tid)
                .await
                .ok()
                .flatten()
                .map(|t| {
                    supervisor_policy::compute_stagnation_retry_max_attempts(
                        t.attempt,
                        t.max_attempts,
                    )
                })
                .unwrap_or(20);
            state
                .store
                .transition_task_status_with_patch(
                    tid,
                    TaskStatus::Ready,
                    json!({ "repeatFailCount": 0, "maxAttempts": ma }),
                    None,
                )
                .await
                .ok();
            self.ensure_loop_running(
                state.clone(),
                tid,
                Some("人工已审阅停滞现场并批准换方向继续。请彻底放弃此前已证伪的实现思路，分析根因后采用不同方案修复，直到通过 Core 独立验收。".into()),
            )
            .await
            .ok();
        } else if choice == "abort" {
            self.cancel_task(state, tid).await.ok();
        }
    }

    async fn followup_budget(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        tid: &str,
        gate: &GateRecord,
        choice: &str,
    ) {
        let ctx = state.store.get_gate_context(&gate.id).await;
        if ctx
            .get("workflowBudget")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            let rt = self.get_or_create_rt(tid).await;
            rt.wf_notify.notify_waiters();
            if choice == "abort" {
                if !rt.flags.loop_running.load(Ordering::SeqCst) {
                    self.cancel_task(state, tid).await.ok();
                }
            } else {
                if !rt.flags.loop_running.load(Ordering::SeqCst) {
                    state
                        .store
                        .transition_task_status(tid, TaskStatus::Ready, None)
                        .await
                        .ok();
                }
                self.ensure_loop_running(state.clone(), tid, None)
                    .await
                    .ok();
            }
            return;
        }
        if choice == "continue_more" {
            let cur = state
                .store
                .get_task(tid)
                .await
                .ok()
                .flatten()
                .map(|t| t.attempt)
                .unwrap_or(4);
            let next_max = supervisor_policy::compute_budget_continue_max_attempts(cur);
            state
                .store
                .transition_task_status_with_patch(
                    tid,
                    TaskStatus::Ready,
                    json!({ "maxAttempts": next_max, "repeatFailCount": 0 }),
                    None,
                )
                .await
                .ok();
            self.ensure_loop_running(
                state.clone(),
                tid,
                Some("人工已批准追加预算轮次，请继续修复剩余失败项并通过独立验收。".into()),
            )
            .await
            .ok();
        } else if choice == "abort" {
            self.cancel_task(state, tid).await.ok();
        }
    }

    async fn followup_verify_required(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        tid: &str,
        gate: &GateRecord,
        choice: &str,
    ) {
        if choice == "accept_unverified" {
            state
                .store
                .transition_task_status_with_patch(
                    tid,
                    TaskStatus::Done,
                    json!({ "activeRunId": Value::Null, "failureSig": "", "repeatFailCount": 0 }),
                    None,
                )
                .await
                .ok();
            state
                .store
                .upsert_work_unit(
                    tid,
                    &format!("wu_{}_2", short6(tid)),
                    "独立验证与交付（人工知情接受）",
                    "done",
                )
                .await
                .ok();
            state
                .store
                .append_task_done(
                    tid,
                    None,
                    workstation_protocol::TaskDonePayload::new(
                        "人工在 verify_required 门禁明确确认接受未验证交付（未执行命令级验收）",
                    )
                    .with_verification_kind("human_accepted_unverified"),
                )
                .await
                .ok();
            state.hub.publish_push(
                "overview",
                json!({ "reason": workstation_protocol::event::TASK_DONE_KIND, "taskId": tid }),
            );
        } else if choice == "provide_and_retry" {
            let note = state
                .store
                .get_gate_note(&gate.id)
                .await
                .unwrap_or_default();
            let cmds = supervisor_policy::parse_verify_commands_from_note(&note);
            if cmds.is_empty() {
                state
                    .store
                    .transition_task_status(tid, TaskStatus::Verifying, None)
                    .await
                    .ok();
                let _ = state
                    .store
                    .create_gate(
                        Some(tid.to_string()),
                        "verify_required",
                        "补充验收命令不能为空",
                        "上一次选择了「补充命令后重验」，但备注中没有可执行的命令。请在备注/输入框中按行写入验收命令（例如：cargo test 或 ./verify.sh）后再次提交。",
                        "high",
                        &json!({ "kind": "verify_required", "retryOf": gate.id }),
                        vec![
                            GateChoice {
                                id: "provide_and_retry".into(),
                                label: "补充命令后重验（备注填写命令）".into(),
                                rule_prefixes: Vec::new(),
                            },
                            GateChoice {
                                id: "accept_unverified".into(),
                                label: "接受未验证交付（明确知情确认）".into(),
                                rule_prefixes: Vec::new(),
                            },
                            GateChoice {
                                id: "abort".into(),
                                label: "终止任务".into(),
                                rule_prefixes: Vec::new(),
                            },
                        ],
                        Some("provide_and_retry".into()),
                        json!({}),
                        None,
                    )
                    .await
                    .ok();
                return;
            }
            let t = state.store.get_task(tid).await.ok().flatten();
            let cwd = t
                .as_ref()
                .map(|x| x.effective_cwd.clone())
                .unwrap_or_else(|| ".".into());
            let mut prot = t
                .as_ref()
                .map(|x| x.protected_paths.clone())
                .unwrap_or_default();
            for sp in verify::extract_script_protected_paths(&cmds, std::path::Path::new(&cwd)) {
                if !prot.contains(&sp) {
                    prot.push(sp);
                }
            }
            state
                .store
                .transition_task_status_with_patch(
                    tid,
                    TaskStatus::Ready,
                    json!({
                        "verifyCommands": cmds,
                        "protectedPaths": prot,
                        "activeRunId": Value::Null,
                        "repeatFailCount": 0,
                        "failureSig": ""
                    }),
                    None,
                )
                .await
                .ok();
            self.ensure_loop_running(
                state.clone(),
                tid,
                Some("人工已补充独立验收命令。请核对当前实现是否满足原始目标，确认后由 Core 运行新验收命令独立复验。".into()),
            )
            .await
            .ok();
        } else if choice == "abort" {
            self.cancel_task(state, tid).await.ok();
        }
    }

    async fn followup_interrupted(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        tid: &str,
        choice: &str,
    ) {
        if choice == "resume_interrupted" {
            let t = state.store.get_task(tid).await.ok().flatten();
            if let Some(t) = &t {
                if t.mode == "workflow" {
                    let kids = state.store.list_child_paused_tasks(tid).await;
                    for cid in kids {
                        let open_g = state
                            .store
                            .list_gates(Some("open".into()), Some(cid.clone()), 50)
                            .await
                            .unwrap_or_default();
                        for og in open_g.iter().filter(|g| g.kind == "interrupted") {
                            state.store.cancel_gate_from_driver(&og.id).await.ok();
                        }
                        state
                            .store
                            .transition_task_status(&cid, TaskStatus::Ready, None)
                            .await
                            .ok();
                        self.ensure_loop_running(state.clone(), &cid, None)
                            .await
                            .ok();
                    }
                    state
                        .store
                        .transition_task_status(tid, TaskStatus::Ready, None)
                        .await
                        .ok();
                    self.ensure_loop_running(state.clone(), tid, None)
                        .await
                        .ok();
                } else {
                    state
                        .store
                        .transition_task_status_with_patch(
                            tid,
                            TaskStatus::Ready,
                            json!({ "repeatFailCount": 0 }),
                            None,
                        )
                        .await
                        .ok();
                    self.ensure_loop_running(state.clone(), tid, None)
                        .await
                        .ok();
                }
            }
        } else if choice == "abort" {
            self.cancel_task(state, tid).await.ok();
        }
    }

    async fn followup_workflow_node_failed(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        tid: &str,
        gate: &GateRecord,
        choice: &str,
        cur_status: &str,
    ) {
        let rt = self.get_or_create_rt(tid).await;
        rt.wf_notify.notify_waiters();
        if choice == "abort" {
            state
                .store
                .mark_gates_consumed(std::slice::from_ref(&gate.id))
                .await
                .ok();
            rt.flags.cancel_requested.store(true, Ordering::SeqCst);
            rt.set_cancel(true);
            rt.wf_notify.notify_waiters();
            if !rt.flags.loop_running.load(Ordering::SeqCst) {
                self.cancel_task(state, tid).await.ok();
            }
        } else if choice == "fail_workflow" {
            if !rt.flags.loop_running.load(Ordering::SeqCst) {
                state
                    .store
                    .transition_task_status(tid, TaskStatus::Ready, None)
                    .await
                    .ok();
                self.spawn_loop(state.clone(), tid, None).await.ok();
            }
        } else {
            if cur_status != "failed" {
                state
                    .store
                    .transition_task_status(tid, TaskStatus::Running, None)
                    .await
                    .ok();
            }
            if !rt.flags.loop_running.load(Ordering::SeqCst) {
                state
                    .store
                    .transition_task_status(tid, TaskStatus::Ready, None)
                    .await
                    .ok();
            }
            self.ensure_loop_running(state.clone(), tid, None)
                .await
                .ok();
        }
    }

    async fn followup_workflow_approval(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        tid: &str,
        choice: &str,
        cur_status: &str,
    ) {
        let rt = self.get_or_create_rt(tid).await;
        rt.wf_notify.notify_waiters();
        if !matches!(cur_status, "done" | "cancelled" | "failed") {
            if choice == "reject" {
                if !rt.flags.loop_running.load(Ordering::SeqCst) {
                    state
                        .store
                        .transition_task_status(tid, TaskStatus::Ready, None)
                        .await
                        .ok();
                    self.spawn_loop(state.clone(), tid, None).await.ok();
                }
            } else {
                if !rt.flags.loop_running.load(Ordering::SeqCst) {
                    state
                        .store
                        .transition_task_status(tid, TaskStatus::Ready, None)
                        .await
                        .ok();
                }
                self.ensure_loop_running(state.clone(), tid, None)
                    .await
                    .ok();
            }
        }
    }

    async fn followup_infra_retry(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        tid: &str,
        choice: &str,
    ) {
        if matches!(choice, "retry_launch" | "retry_pool") {
            state
                .store
                .transition_task_status_with_patch(
                    tid,
                    TaskStatus::Ready,
                    json!({ "repeatFailCount": 0 }),
                    None,
                )
                .await
                .ok();
            self.ensure_loop_running(state.clone(), tid, None)
                .await
                .ok();
        } else if choice == "abort" {
            self.cancel_task(state, tid).await.ok();
        }
    }
}
