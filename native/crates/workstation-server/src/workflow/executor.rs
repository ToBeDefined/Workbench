use crate::AppState;
use crate::types::{LaunchRequest, truncate_chars};
use crate::verify;
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use workstation_application::workflow_policy::{
    build_agent_node_goal, is_child_hold_status, union_strings,
};
use workstation_domain::{MobileVerifySpec, WorkflowNodeSpec};

#[derive(Debug, Clone, Copy, Default)]
pub struct WorkflowWakeupStats {
    pub workflow_loop_ticks: u64,
    pub child_status_wakeups: u64,
    pub cancel_mirror_wakeups: u64,
}

pub(super) static WORKFLOW_LOOP_TICKS: AtomicU64 = AtomicU64::new(0);
pub(super) static CHILD_STATUS_WAKEUPS: AtomicU64 = AtomicU64::new(0);
pub(super) static CANCEL_MIRROR_WAKEUPS: AtomicU64 = AtomicU64::new(0);

pub fn wakeup_stats() -> WorkflowWakeupStats {
    WorkflowWakeupStats {
        workflow_loop_ticks: WORKFLOW_LOOP_TICKS.load(Ordering::Relaxed),
        child_status_wakeups: CHILD_STATUS_WAKEUPS.load(Ordering::Relaxed),
        cancel_mirror_wakeups: CANCEL_MIRROR_WAKEUPS.load(Ordering::Relaxed),
    }
}

pub fn reset_wakeup_stats() {
    WORKFLOW_LOOP_TICKS.store(0, Ordering::Relaxed);
    CHILD_STATUS_WAKEUPS.store(0, Ordering::Relaxed);
    CANCEL_MIRROR_WAKEUPS.store(0, Ordering::Relaxed);
}

const CHILD_STATUS_FALLBACK_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Debug, Clone)]
pub struct ActiveTimeoutClock {
    timeout: Duration,
    active_elapsed: Duration,
    active_since: Option<tokio::time::Instant>,
}

impl ActiveTimeoutClock {
    pub fn new(timeout: Duration) -> Self {
        Self {
            timeout,
            active_elapsed: Duration::ZERO,
            active_since: None,
        }
    }

    pub fn on_status(&mut self, status: &str, now: tokio::time::Instant) {
        if let Some(started) = self.active_since.take() {
            self.active_elapsed += now.saturating_duration_since(started);
        }
        if !is_child_hold_status(status) {
            self.active_since = Some(now);
        }
    }

    pub fn active_elapsed_at(&self, now: tokio::time::Instant) -> Duration {
        match self.active_since {
            Some(started) => self.active_elapsed + now.saturating_duration_since(started),
            None => self.active_elapsed,
        }
    }

    pub fn is_timed_out(&self, now: tokio::time::Instant) -> bool {
        self.active_elapsed_at(now) >= self.timeout
    }

    pub fn next_wait(&self, now: tokio::time::Instant, fallback: Duration) -> Duration {
        if self.active_since.is_some() {
            let remaining = self.timeout.saturating_sub(self.active_elapsed_at(now));
            remaining.min(fallback)
        } else {
            fallback
        }
    }
}

#[derive(Debug, Clone)]
pub struct NodeOutcome {
    pub node_id: String,
    pub attempt: i64,
    pub ok: bool,
    pub cancelled: bool,
    pub infra_busy: bool,
    pub summary: String,
    pub child_task_id: Option<String>,
}

#[derive(Clone)]
pub struct ParentContext {
    pub verify_commands: Vec<String>,
    pub protected_paths: Vec<String>,
    pub autonomy_profile: String,
    pub driver_kind: String,
    pub max_attempts: i64,
    pub mobile: Option<MobileVerifySpec>,
    pub objective: String,
    pub base_cwd: String,
}

#[derive(Clone)]
pub struct NodeExecutionRequest {
    pub parent_task_id: String,
    pub node: WorkflowNodeSpec,
    pub attempt: i64,
    pub base_cwd: String,
    pub upstream_md: String,
    pub prev_summary: String,
    pub directives_md: String,
    pub attachments: Vec<crate::types::PromptAttachment>,
    pub parent_context: ParentContext,
    pub cancel: Arc<AtomicBool>,
    pub cancel_rx: tokio::sync::watch::Receiver<bool>,
}

pub type NodeExecutionFuture =
    std::pin::Pin<Box<dyn std::future::Future<Output = NodeOutcome> + Send>>;

/// Injectable workflow node execution seam.
/// Production uses `AppState`; unit tests can supply an in-memory fake.
pub trait WorkflowNodeExecutor: Send + Sync {
    fn execute_node(self: Arc<Self>, req: NodeExecutionRequest) -> NodeExecutionFuture;
}

impl WorkflowNodeExecutor for AppState {
    fn execute_node(self: Arc<Self>, req: NodeExecutionRequest) -> NodeExecutionFuture {
        Box::pin(async move { execute_node_inner(self, req).await })
    }
}

pub(crate) fn resolve_node_cwd(node_cwd: Option<&str>, base_cwd: &str) -> Result<PathBuf, String> {
    let base_pb = PathBuf::from(base_cwd);
    let canon_base = std::fs::canonicalize(&base_pb).map_err(|e| {
        format!(
            "base workspace cwd '{}' cannot be canonicalized: {}",
            base_cwd, e
        )
    })?;
    let Some(raw) = node_cwd.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(canon_base);
    };
    let pb = PathBuf::from(raw);
    let candidate = if pb.is_absolute() {
        pb
    } else {
        if pb.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        }) {
            return Err(format!(
                "workflow node cwd '{}' escapes workspace root '{}' (workspace_root_forbidden)",
                raw,
                canon_base.display()
            ));
        }
        canon_base.join(pb)
    };
    let canon = std::fs::canonicalize(&candidate).map_err(|_| {
        format!(
            "workflow node cwd '{}' does not exist or escapes workspace root '{}' (workspace_root_forbidden)",
            raw,
            canon_base.display()
        )
    })?;
    if !canon.starts_with(&canon_base) || crate::drivers::has_sensitive_dir_component(&canon) {
        return Err(format!(
            "workflow node cwd '{}' escapes workspace root '{}' (workspace_root_forbidden)",
            raw,
            canon_base.display()
        ));
    }
    Ok(canon)
}

async fn execute_node_inner(state: Arc<AppState>, req: NodeExecutionRequest) -> NodeOutcome {
    let NodeExecutionRequest {
        parent_task_id,
        node,
        attempt,
        base_cwd,
        upstream_md,
        prev_summary,
        directives_md,
        attachments,
        parent_context: pctx,
        cancel,
        mut cancel_rx,
    } = req;

    let cwd_pb = match resolve_node_cwd(node.cwd.as_deref(), &base_cwd) {
        Ok(p) => p,
        Err(e) => {
            return NodeOutcome {
                node_id: node.id.clone(),
                attempt,
                ok: false,
                cancelled: false,
                infra_busy: false,
                summary: e,
                child_task_id: None,
            };
        }
    };
    let effective_cwd = cwd_pb.to_string_lossy().into_owned();
    let timeout_secs = node.effective_timeout_sec().clamp(10, 4 * 60 * 60);
    let timeout_ms = timeout_secs * 1000;

    match node.kind.as_str() {
        "agent" => {
            let verify_commands = if !node.verify_commands.is_empty() {
                node.verify_commands.clone()
            } else {
                pctx.verify_commands.clone()
            };
            let mut protected_paths = union_strings(&pctx.protected_paths, &node.protected_paths);
            for sp in verify::extract_script_protected_paths(&verify_commands, &cwd_pb) {
                if !protected_paths.contains(&sp) {
                    protected_paths.push(sp);
                }
            }
            let base_goal = build_agent_node_goal(
                &node,
                &pctx.objective,
                &pctx.base_cwd,
                attempt,
                &prev_summary,
                &upstream_md,
                &directives_md,
            );

            let driver_kind = node
                .driver_kind
                .clone()
                .or(Some(pctx.driver_kind.clone()))
                .filter(|s| !s.trim().is_empty());
            let iso = node
                .isolation_mode
                .clone()
                .unwrap_or_else(|| "in-place".into());
            let launch_req = LaunchRequest {
                goal: base_goal,
                title: Some(format!("{} · {}", node.title, parent_task_id)),
                mode: Some("autonomy".into()),
                cwd: Some(effective_cwd.clone()),
                driver_kind: driver_kind.clone(),
                isolation_mode: Some(iso),
                autonomy_profile: node
                    .autonomy_profile
                    .clone()
                    .or(Some(pctx.autonomy_profile.clone())),
                verify_commands: verify_commands.clone(),
                protected_paths,
                acceptance_contract: None,
                budget_usd: None,
                max_attempts: Some(pctx.max_attempts.clamp(1, 50)),
                idempotency_key: Some(format!("wf:{}:{}:a{}", parent_task_id, node.id, attempt)),
                auto_start: false,
                parent_task_id: Some(parent_task_id.clone()),
                pool_slot_id: None,
                driver_command: None,
                model: None,
                reasoning_effort: None,
                mobile: None,
                workflow_spec: None,
                template_id: None,
                mcp_servers: Vec::new(),
                template_version: None,
                workflow_layout: None,
                plan_mode: false,
                attachments: Vec::new(),
            };
            let is_local_trusted = state.supervisor.is_local_trusted(&parent_task_id);
            let (child, _) = match state
                .store
                .create_workflow_child_task(
                    &launch_req,
                    &parent_task_id,
                    &node.id,
                    &node.title,
                    &node.kind,
                    attempt,
                    is_local_trusted,
                )
                .await
            {
                Ok(v) => v,
                Err(e) => {
                    return NodeOutcome {
                        node_id: node.id.clone(),
                        attempt,
                        ok: false,
                        cancelled: false,
                        infra_busy: false,
                        summary: format!("创建子任务失败: {}", e.message),
                        child_task_id: None,
                    };
                }
            };
            let child_id = child.id.clone();

            // Propagate per-task driver command override and local trust (e.g. fake omp in tests or custom binary) from parent to child.
            if is_local_trusted {
                state.supervisor.authorize_local_task(&child_id);
            }
            {
                let mut extra = state.supervisor.driver_env_extra.lock().unwrap();
                if let Some(dc) = extra
                    .get(&format!("__task_driver:{}", parent_task_id))
                    .cloned()
                {
                    extra.insert(format!("__task_driver:{}", child_id), dc);
                }
                if let Some(ac) = extra
                    .get(&format!("__task_acp:{}", parent_task_id))
                    .cloned()
                {
                    extra.insert(format!("__task_acp:{}", child_id), ac);
                }
            }

            state.hub.publish_push(
                "overview",
                json!({
                    "reason": "workflow_child_started",
                    "taskId": parent_task_id,
                    "childTaskId": child_id,
                    "nodeId": node.id
                }),
            );

            let child_rt = state.supervisor.get_or_create_rt(&child_id).await;
            let mut status_rx = child_rt.status_tx.subscribe();

            if state
                .supervisor
                .spawn_loop_with_attachments(state.clone(), &child_id, None, attachments)
                .await
                .is_err()
            {
                return NodeOutcome {
                    node_id: node.id.clone(),
                    attempt,
                    ok: false,
                    cancelled: false,
                    infra_busy: true,
                    summary: "启动子任务闭环失败".into(),
                    child_task_id: Some(child_id),
                };
            }

            let mut clock = ActiveTimeoutClock::new(Duration::from_millis(timeout_ms));
            let mut need_db_refresh = false;
            loop {
                if cancel.load(Ordering::SeqCst) || *cancel_rx.borrow() {
                    state.supervisor.cancel_task(&state, &child_id).await.ok();
                    return NodeOutcome {
                        node_id: node.id.clone(),
                        attempt,
                        ok: false,
                        cancelled: true,
                        infra_busy: false,
                        summary: "节点已随工作流取消而终止".into(),
                        child_task_id: Some(child_id),
                    };
                }

                let watched_status = status_rx.borrow_and_update().clone();
                let mut fetched_task: Option<crate::types::TaskRecord> = None;
                let status = if need_db_refresh || watched_status.is_empty() {
                    need_db_refresh = false;
                    match state.store.get_task(&child_id).await {
                        Ok(Some(t)) => {
                            let st = t.status.clone();
                            fetched_task = Some(t);
                            st
                        }
                        _ => watched_status,
                    }
                } else {
                    watched_status
                };

                let now = tokio::time::Instant::now();
                clock.on_status(&status, now);

                if status == "done" {
                    let t = match fetched_task {
                        Some(t) => Some(t),
                        None => state.store.get_task(&child_id).await.ok().flatten(),
                    };
                    let (t_attempt, t_title) = t
                        .as_ref()
                        .map(|t| (t.attempt, t.title.clone()))
                        .unwrap_or((1, node.title.clone()));
                    let runs = state
                        .store
                        .recent_runs(&child_id, 3)
                        .await
                        .unwrap_or_default();
                    let ver = runs.first().map(|r| r.summary.clone()).unwrap_or_default();
                    let last_msg = state
                        .store
                        .last_agent_message(&child_id)
                        .await
                        .unwrap_or(t_title);
                    let summary = format!(
                        "子任务 {} 完成（{} 轮，验收：{}）。产出：{}",
                        child_id,
                        t_attempt,
                        truncate_chars(&ver, 400),
                        truncate_chars(&last_msg, 1200)
                    );
                    return NodeOutcome {
                        node_id: node.id.clone(),
                        attempt,
                        ok: true,
                        cancelled: false,
                        infra_busy: false,
                        summary: truncate_chars(&summary, 1400),
                        child_task_id: Some(child_id),
                    };
                }
                if matches!(status.as_str(), "failed" | "cancelled") {
                    let t = match fetched_task {
                        Some(t) => Some(t),
                        None => state.store.get_task(&child_id).await.ok().flatten(),
                    };
                    let (t_attempt, t_failure_sig) = t
                        .as_ref()
                        .map(|t| (t.attempt, t.failure_sig.clone()))
                        .unwrap_or((1, String::new()));
                    let runs = state
                        .store
                        .recent_runs(&child_id, 2)
                        .await
                        .unwrap_or_default();
                    let ver = runs
                        .iter()
                        .find(|r| !r.summary.is_empty())
                        .map(|r| r.summary.clone())
                        .unwrap_or_default();
                    let summary = format!(
                        "子任务 {} 结束于状态 {}（尝试 {} 轮）：{} {}",
                        child_id,
                        status,
                        t_attempt,
                        truncate_chars(&ver, 700),
                        truncate_chars(&t_failure_sig, 80)
                    );
                    return NodeOutcome {
                        node_id: node.id.clone(),
                        attempt,
                        ok: false,
                        cancelled: false,
                        infra_busy: false,
                        summary: truncate_chars(&summary, 1400),
                        child_task_id: Some(child_id),
                    };
                }
                if clock.is_timed_out(now) {
                    state.supervisor.cancel_task(&state, &child_id).await.ok();
                    return NodeOutcome {
                        node_id: node.id.clone(),
                        attempt,
                        ok: false,
                        cancelled: false,
                        infra_busy: false,
                        summary: format!(
                            "子任务有效执行超时（{}秒，不含人工门禁挂起时长），已自动取消",
                            timeout_secs
                        ),
                        child_task_id: Some(child_id),
                    };
                }

                let wait_dur =
                    clock.next_wait(tokio::time::Instant::now(), CHILD_STATUS_FALLBACK_INTERVAL);
                tokio::select! {
                    res = status_rx.changed() => {
                        CHILD_STATUS_WAKEUPS.fetch_add(1, Ordering::Relaxed);
                        need_db_refresh = res.is_err();
                    }
                    _ = crate::wait_for_true(&mut cancel_rx) => {
                        CHILD_STATUS_WAKEUPS.fetch_add(1, Ordering::Relaxed);
                    }
                    _ = state.supervisor.clock.sleep(wait_dur) => {
                        CHILD_STATUS_WAKEUPS.fetch_add(1, Ordering::Relaxed);
                        need_db_refresh = true;
                    }
                }
            }
        }
        "command" => {
            let cmds: Vec<String> =
                if let Some(c) = node.command.as_deref().filter(|s| !s.trim().is_empty()) {
                    vec![c.to_string()]
                } else if !node.verify_commands.is_empty() {
                    node.verify_commands.clone()
                } else if !pctx.verify_commands.is_empty() {
                    pctx.verify_commands.clone()
                } else {
                    verify::detect_verify_commands_async(&cwd_pb).await
                };
            if cmds.is_empty() {
                return NodeOutcome {
                    node_id: node.id.clone(),
                    attempt,
                    ok: false,
                    cancelled: false,
                    infra_busy: false,
                    summary: "命令节点未配置命令（节点 command / verifyCommands / 父级验收命令均为空且未探测到默认命令），拒绝默认放行；请编辑节点命令后重跑或人工跳过".into(),
                    child_task_id: None,
                };
            }
            let mut prot = union_strings(&pctx.protected_paths, &node.protected_paths);
            for sp in verify::extract_script_protected_paths(&cmds, &cwd_pb) {
                if !prot.contains(&sp) {
                    prot.push(sp);
                }
            }
            let snap = verify::snapshot_protected_async(&cwd_pb, &prot).await;
            let policy_profile = state
                .supervisor
                .effective_verify_policy_profile(&parent_task_id, &pctx.autonomy_profile);
            let res = verify::execute_verification_with_policy(
                &cmds,
                &cwd_pb,
                &snap,
                timeout_ms,
                Some(cancel),
                policy_profile,
            )
            .await;
            let ok = res.status == "passed";
            let cancelled = res.status == "cancelled";
            NodeOutcome {
                node_id: node.id.clone(),
                attempt,
                ok,
                cancelled,
                infra_busy: false,
                summary: truncate_chars(&res.summary, 1400),
                child_task_id: None,
            }
        }
        "mobile" => {
            let mut ms = node
                .mobile
                .clone()
                .or(pctx.mobile.clone())
                .unwrap_or_default();
            if ms.platform.trim().is_empty() {
                ms.platform = "ios".into();
            }
            let tools = crate::app_runtime::mobile_tool_bins(&state.config);
            let policy_profile = state
                .supervisor
                .effective_verify_policy_profile(&parent_task_id, &pctx.autonomy_profile);
            let res = crate::app_runtime::mobile_run_verify_with_policy(
                &state.store,
                &parent_task_id,
                &cwd_pb,
                &ms,
                &tools,
                policy_profile,
            )
            .await;
            NodeOutcome {
                node_id: node.id.clone(),
                attempt,
                ok: res.passed,
                cancelled: false,
                infra_busy: res.status == "infra_busy",
                summary: truncate_chars(&res.summary, 1400),
                child_task_id: None,
            }
        }
        _ => NodeOutcome {
            node_id: node.id.clone(),
            attempt,
            ok: false,
            cancelled: false,
            infra_busy: false,
            summary: format!("未知节点类型 {}", node.kind),
            child_task_id: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_timeout_clock_pauses_while_waiting_gate() {
        let t0 = tokio::time::Instant::now();
        let mut clock = ActiveTimeoutClock::new(Duration::from_secs(10));
        clock.on_status("running", t0);
        clock.on_status("waiting_gate", t0 + Duration::from_secs(4));
        // 30s spent waiting on a gate should not count toward active timeout
        assert!(!clock.is_timed_out(t0 + Duration::from_secs(34)));
        assert_eq!(
            clock.active_elapsed_at(t0 + Duration::from_secs(34)),
            Duration::from_secs(4)
        );
        clock.on_status("running", t0 + Duration::from_secs(34));
        assert!(clock.is_timed_out(t0 + Duration::from_secs(40)));
    }
}
