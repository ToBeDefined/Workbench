use crate::supervisor::LoopCtx;
use crate::supervisor::Supervisor;
use crate::types::*;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use workstation_application::ports::TaskPatch;
use workstation_domain::TaskStatus;

impl Supervisor {
    pub(super) async fn followup_interrupted(
        self: &Arc<Self>,
        state: &LoopCtx,
        tid: &str,
        choice: &str,
    ) {
        if choice == "resume_interrupted" {
            let t = state.store.repos.tasks.get_task(tid).await.ok().flatten();
            if let Some(t) = &t {
                if t.mode == "workflow" {
                    let kids = state
                        .store
                        .repos
                        .workflows
                        .list_child_paused_tasks(tid)
                        .await
                        .unwrap_or_default();
                    for cid in kids {
                        let open_g = state
                            .store
                            .repos
                            .gates
                            .list_gates(Some("open".into()), Some(cid.clone()), 50)
                            .await
                            .unwrap_or_default();
                        for og in open_g.iter().filter(|g| g.kind == "interrupted") {
                            state
                                .store
                                .repos
                                .gates
                                .cancel_gate_from_driver(&og.id)
                                .await
                                .ok();
                        }
                        state
                            .store
                            .transition_task_status(&cid, TaskStatus::Ready, None)
                            .await
                            .ok();
                        self.ensure_loop_running(state, &cid, None).await.ok();
                    }
                    state
                        .store
                        .transition_task_status(tid, TaskStatus::Ready, None)
                        .await
                        .ok();
                    self.ensure_loop_running(state, tid, None).await.ok();
                } else {
                    state
                        .store
                        .transition_task_status_with_patch(
                            tid,
                            TaskStatus::Ready,
                            TaskPatch {
                                repeat_fail_count: Some(0),
                                ..Default::default()
                            },
                            None,
                        )
                        .await
                        .ok();
                    self.ensure_loop_running(state, tid, None).await.ok();
                }
            }
        } else if choice == "abort" {
            self.cancel_task(&state.store, &state.hub, tid).await.ok();
        }
    }

    pub(super) async fn followup_workflow_node_failed(
        self: &Arc<Self>,
        state: &LoopCtx,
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
                .repos
                .gates
                .mark_gates_consumed(vec![gate.id.clone()])
                .await
                .ok();
            rt.flags.cancel_requested.store(true, Ordering::SeqCst);
            rt.set_cancel(true);
            rt.wf_notify.notify_waiters();
            if !rt.flags.loop_running.load(Ordering::SeqCst) {
                self.cancel_task(&state.store, &state.hub, tid).await.ok();
            }
        } else if choice == "fail_workflow" {
            if !rt.flags.loop_running.load(Ordering::SeqCst) {
                state
                    .store
                    .transition_task_status(tid, TaskStatus::Ready, None)
                    .await
                    .ok();
                self.spawn_loop(state, tid, None).await.ok();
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
            self.ensure_loop_running(state, tid, None).await.ok();
        }
    }

    pub(super) async fn followup_workflow_approval(
        self: &Arc<Self>,
        state: &LoopCtx,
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
                    self.spawn_loop(state, tid, None).await.ok();
                }
            } else {
                if !rt.flags.loop_running.load(Ordering::SeqCst) {
                    state
                        .store
                        .transition_task_status(tid, TaskStatus::Ready, None)
                        .await
                        .ok();
                }
                self.ensure_loop_running(state, tid, None).await.ok();
            }
        }
    }

    pub(super) async fn followup_infra_retry(
        self: &Arc<Self>,
        state: &LoopCtx,
        tid: &str,
        choice: &str,
    ) {
        if matches!(choice, "retry_launch" | "retry_pool") {
            state
                .store
                .transition_task_status_with_patch(
                    tid,
                    TaskStatus::Ready,
                    TaskPatch {
                        repeat_fail_count: Some(0),
                        ..Default::default()
                    },
                    None,
                )
                .await
                .ok();
            self.ensure_loop_running(state, tid, None).await.ok();
        } else if choice == "abort" {
            self.cancel_task(&state.store, &state.hub, tid).await.ok();
        }
    }
}
